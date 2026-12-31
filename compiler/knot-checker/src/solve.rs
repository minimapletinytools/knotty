//! The solver: walks a `Constraint` tree, unifying every `Equal`,
//! instantiating schemes at every `Lookup`, and closing each binding group
//! when its definitions are done.
//!
//! **Levels.** Each `Constraint::Let` records the level it sits at; its
//! definitions (`header_con`) are solved one level deeper, and every type
//! variable created there starts at that deeper level (see `var.rs`).
//! Unification lowers a variable's level whenever it becomes connected to
//! something from an outer scope, so once `header_con` is solved, "free
//! and still deeper than the group" is exactly the set of variables this
//! group owns and may generalize — regardless of solving order.
//!
//! **Obligations.** Interface obligations accumulate in `pending`. When a
//! group closes, every pending obligation is reduced (`interface::instance::
//! reduce`) against what is now known, and each residual is sorted by the
//! level of the variables it mentions:
//! - all outer: still pending, for an enclosing scope to deal with;
//! - on a variable this group generalizes: becomes part of the scheme;
//! - on a variable the group owns but doesn't generalize (it appears in no
//!   member's type): ambiguous — defaulted (`Int`, then `Float`) when every
//!   interface on it is numeric or `Eq`/`Ord`/`Show` and at least one is
//!   numeric, an `AmbiguousConstraint` error otherwise.
//!
//! **Record fields.** `e.field` and `e { field = v }` need the record type
//! of `e`, and there is no constraint a scheme could carry for it. A
//! `Constraint::Field` is solved at once if the type is already known.
//! Otherwise it waits in `pending_fields` and is retried when the enclosing
//! binding group has been solved, before the group is generalized. A field
//! whose record type is then still an unknown of this group is an
//! `UnknownRecordType` error. One whose record type belongs to an outer
//! scope keeps waiting for that scope, and its result type moves out to
//! that scope with it so that it is not generalized here.
//!
//! **The monomorphism restriction.** A group with no function-typed member
//! (`x = 5`) doesn't generalize its constrained variables; they stay at the
//! outer level, so a later use (`y = x + 1.0`) can still decide them, and
//! whatever is left at the end of the module is defaulted then.

use std::collections::{HashMap, HashSet};

use knot_canonical::ast::Ref;
use knot_syntax::span::Span;

use crate::constrain::{Constraint, LetMember};
use crate::error::{TypeError, TypeErrorKind, UnifyError};
use crate::interface::instance::{reduce, reduce_error_kind, InstanceTable, Residual};
use crate::print::Printer;
use crate::record::{Hidden, RecordInfo, RecordTable};
use crate::ty::{Scheme, Structure};
use crate::unify::{structure_children, unify};
use crate::var::{Substitution, TypeVarId};

/// Which namespace a `Constraint::Lookup` reference resolves against.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SchemeKey {
    TopLevel(String),
    Builtin(String),
    Imported(Vec<String>, String),
}

pub fn scheme_key(reference: &Ref) -> Option<SchemeKey> {
    match reference {
        Ref::TopLevel(name) => Some(SchemeKey::TopLevel(name.clone())),
        Ref::Builtin(name) => Some(SchemeKey::Builtin(name.clone())),
        Ref::Imported { module, name } => Some(SchemeKey::Imported(module.clone(), name.clone())),
        Ref::Local(_) | Ref::Unresolved(_) => None,
    }
}

/// Every scheme available to `Constraint::Lookup`.
#[derive(Debug, Default, Clone)]
pub struct SchemeEnv {
    schemes: HashMap<SchemeKey, Scheme>,
    /// The environment that this one extends: the Prelude's, under the
    /// environment of a check. `get` reads a key that `schemes` lacks from
    /// there, so a check copies no scheme of the Prelude.
    base: Option<&'static SchemeEnv>,
}

impl SchemeEnv {
    pub fn new() -> Self {
        SchemeEnv::default()
    }

    /// Returns an environment with no scheme of its own that extends `base`.
    pub fn over(base: &'static SchemeEnv) -> Self {
        SchemeEnv {
            schemes: HashMap::new(),
            base: Some(base),
        }
    }

    pub fn insert(&mut self, key: SchemeKey, scheme: Scheme) {
        self.schemes.insert(key, scheme);
    }

    pub fn get(&self, key: &SchemeKey) -> Option<&Scheme> {
        self.schemes.get(key).or_else(|| self.base?.get(key))
    }
}

/// An interface obligation not yet discharged.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingInstance {
    pub span: Span,
    pub interface: String,
    pub ty: TypeVarId,
}

/// For every `Lookup`/`LookupLocal`, the instantiated scheme's obligations,
/// keyed by the reference's own type — what elaboration needs to pick
/// dictionaries.
pub type ObligationMap = HashMap<TypeVarId, Vec<(String, TypeVarId)>>;

pub struct SolveResult {
    pub errors: Vec<TypeError>,
    pub obligations: ObligationMap,
    pub given: HashMap<TypeVarId, HashSet<String>>,
    /// Final local schemes keyed by the original binding header, never its
    /// union-find root (unification may merge unrelated binding types).
    pub local_schemes: HashMap<TypeVarId, Scheme>,
}

/// Solves a whole module's constraint tree against `env` (extended in place
/// with every top-level scheme) and `table`, then closes the module scope:
/// defaulting what can be defaulted and reporting everything else that is
/// still unresolved.
pub fn solve_module(
    sub: &mut Substitution,
    env: &mut SchemeEnv,
    table: &InstanceTable,
    records: &RecordTable,
    constraint: &Constraint,
) -> SolveResult {
    let mut solver = Solver {
        sub,
        env,
        table,
        records,
        pending_fields: Vec::new(),
        local_env: HashMap::new(),
        given: HashMap::new(),
        pending: Vec::new(),
        errors: Vec::new(),
        obligations: HashMap::new(),
        holes: Vec::new(),
    };
    solver.sub.set_level(0);
    solver.solve(constraint);
    solver.close_fields(None);
    solver.close_module();
    solver.report_holes();
    SolveResult {
        errors: solver.errors,
        obligations: solver.obligations,
        given: solver.given,
        local_schemes: solver.local_env,
    }
}

/// A `Constraint::Field` whose record type is not known yet.
struct PendingField {
    span: Span,
    record: TypeVarId,
    field: String,
    result: TypeVarId,
}

struct Solver<'a> {
    sub: &'a mut Substitution,
    env: &'a mut SchemeEnv,
    table: &'a InstanceTable,
    records: &'a RecordTable,
    pending_fields: Vec<PendingField>,
    local_env: HashMap<TypeVarId, Scheme>,
    given: HashMap<TypeVarId, HashSet<String>>,
    pending: Vec<PendingInstance>,
    errors: Vec<TypeError>,
    obligations: ObligationMap,
    holes: Vec<(Span, TypeVarId)>,
}

/// One reduced obligation.
struct Reduced {
    span: Span,
    interface: String,
    residual: Residual,
}

impl Solver<'_> {
    fn error(&mut self, span: Span, kind: TypeErrorKind) {
        self.errors.push(TypeError { span, kind });
    }

    fn unify_or_report(&mut self, span: Span, expected: TypeVarId, actual: TypeVarId) {
        let Err(e) = unify(self.sub, expected, actual) else {
            return;
        };
        let kind = match e {
            UnifyError::Mismatch { .. } => {
                let mut p = Printer::new();
                TypeErrorKind::Mismatch {
                    expected: p.ty(self.sub, expected),
                    actual: p.ty(self.sub, actual),
                }
            }
            UnifyError::Occurs { in_ty, .. } => TypeErrorKind::InfiniteType {
                ty: Printer::new().ty(self.sub, in_ty),
            },
            UnifyError::RigidEscape { rigid, .. } => TypeErrorKind::EscapedTypeVariable {
                name: self.sub.rigid_name(rigid).unwrap_or_default(),
            },
        };
        self.error(span, kind);
    }

    fn add_given(&mut self, var: TypeVarId, interface: &str) {
        let root = self.sub.find(var);
        let entry = self.given.entry(root).or_default();
        entry.insert(interface.to_string());
    }

    fn instantiate_into(
        &mut self,
        span: Span,
        scheme: &Scheme,
        type_args: &[(Span, TypeVarId)],
        expected: TypeVarId,
    ) {
        let (fresh_ty, fresh_vars, fresh_constraints) = instantiate_vars(self.sub, scheme);
        let given = if scheme.specified { fresh_vars.as_slice() } else { &[] };
        for (&(span, argument), &var) in type_args.iter().zip(given) {
            self.unify_or_report(span, argument, var);
        }
        if let Some((span, _)) = type_args.get(given.len()) {
            self.error(
                *span,
                TypeErrorKind::TooManyTypeArguments {
                    expected: given.len(),
                    actual: type_args.len(),
                    inferred: !scheme.specified && !scheme.vars.is_empty(),
                },
            );
        }
        self.unify_or_report(span, expected, fresh_ty);
        self.obligations.insert(
            expected,
            fresh_constraints
                .iter()
                .map(|(ty, interface)| (interface.clone(), *ty))
                .collect(),
        );
        for (ty, interface) in fresh_constraints {
            self.pending.push(PendingInstance {
                span,
                interface,
                ty,
            });
        }
    }

    fn solve(&mut self, mut constraint: &Constraint) {
        loop {
            match constraint {
                Constraint::True => {}
                Constraint::Equal {
                    span,
                    expected,
                    actual,
                } => self.unify_or_report(*span, *expected, *actual),
                Constraint::HasInstance {
                    span,
                    interface,
                    ty,
                } => self.pending.push(PendingInstance {
                    span: *span,
                    interface: interface.clone(),
                    ty: *ty,
                }),
                Constraint::Lookup {
                    span,
                    reference,
                    type_args,
                    expected,
                } => match scheme_key(reference).and_then(|k| self.env.get(&k).cloned()) {
                    Some(scheme) => self.instantiate_into(*span, &scheme, type_args, *expected),
                    None => match self.request_scheme(reference) {
                        Some(scheme) => self.instantiate_into(*span, &scheme, type_args, *expected),
                        None => self.error(
                            *span,
                            TypeErrorKind::UnboundValue(crate::print::ref_name(reference)),
                        ),
                    },
                },
                Constraint::LookupLocal {
                    span,
                    key,
                    type_args,
                    expected,
                } => {
                    // A missing entry only happens after an earlier error left a
                    // binding unsolved; treat the reference as unconstrained.
                    if let Some(scheme) = self.local_env.get(key).cloned() {
                        self.instantiate_into(*span, &scheme, type_args, *expected);
                    }
                }
                Constraint::And(cs) => {
                    for c in cs {
                        self.solve(c);
                    }
                }
                Constraint::Install(schemes) => {
                    for (key, scheme) in schemes {
                        self.env.insert(key.clone(), scheme.clone());
                    }
                }
                Constraint::Invalid { span, kind } => self.error(*span, kind.clone()),
                Constraint::Hole { span, ty } => self.holes.push((*span, *ty)),
                Constraint::Field {
                    span,
                    record,
                    field,
                    result,
                } => {
                    let pending = PendingField {
                        span: *span,
                        record: *record,
                        field: field.clone(),
                        result: *result,
                    };
                    if !self.solve_field(&pending) {
                        self.pending_fields.push(pending);
                    }
                }
                Constraint::RecordFields {
                    span,
                    ctor,
                    ctor_ty,
                    fields,
                    result,
                    complete,
                } => self.solve_record_fields(*span, ctor, *ctor_ty, fields, *result, *complete),
                Constraint::Let {
                    level,
                    top_level,
                    generalize,
                    members,
                    pattern_tys,
                    header_con,
                    body_con,
                } => {
                    for m in members {
                        if let Some(d) = &m.declared {
                            for (var, interface) in &d.given {
                                self.add_given(*var, interface);
                            }
                        }
                    }
                    self.sub.set_level(level + 1);
                    self.solve(header_con);
                    self.close_fields(Some(*level));
                    self.sub.set_level(*level);

                    let schemes = self.close_group(*level, members, pattern_tys, *generalize);
                    for (m, scheme) in members.iter().zip(schemes) {
                        if *top_level {
                            self.env.insert(SchemeKey::TopLevel(m.name.clone()), scheme);
                        } else {
                            self.local_env.insert(m.header_ty, scheme);
                        }
                    }
                    constraint = body_con;
                    continue;
                }
                Constraint::Given { level, given, body } => {
                    for (var, interface) in given {
                        self.add_given(*var, interface);
                    }
                    self.sub.set_level(level + 1);
                    self.solve(body);
                    self.close_fields(Some(*level));
                    self.sub.set_level(*level);
                    self.close_group(*level, &[], &[], true);
                }
            }
            break;
        }
    }

    /// The argument types and result type of a constructor's type.
    fn constructor_parts(&mut self, mut ty: TypeVarId) -> (Vec<TypeVarId>, TypeVarId) {
        let mut args = Vec::new();
        while let Some(Structure::Fn(arg, rest)) = self.sub.head_normal(ty) {
            args.push(arg);
            ty = rest;
        }
        (args, ty)
    }

    /// Solves a field constraint if the record's type is known. Returns
    /// false if it has to wait.
    fn solve_field(&mut self, f: &PendingField) -> bool {
        if self.sub.head_normal(f.record).is_none() && !self.sub.is_rigid(f.record) {
            return false;
        }
        let records = self.records;
        let found = records.fields_of(self.sub, f.record);
        let found = found.and_then(|(info, types)| Some((info, types[info.index(&f.field)?])));
        match found {
            Some((info, ty)) => {
                self.check_field_scope(f.span, info, &f.field);
                self.unify_or_report(f.span, f.result, ty)
            }
            None => {
                let ty = Printer::new().ty(self.sub, f.record);
                self.error(
                    f.span,
                    TypeErrorKind::NoField {
                        ty,
                        field: f.field.clone(),
                    },
                );
            }
        }
        true
    }

    /// Reports `field` of the record `info` if it is not in scope.
    fn check_field_scope(&mut self, span: Span, info: &RecordInfo, field: &str) {
        // The constructor names the module that declares the record.
        let (Some(hidden), Ref::Imported { module, .. }) = (info.hidden.get(field), &info.ctor)
        else {
            return;
        };
        let (module, type_name, field) = (module.clone(), info.type_name(), field.to_string());
        let kind = match hidden {
            Hidden::NotExported => TypeErrorKind::FieldNotExported { module, type_name, field },
            Hidden::NotImported => TypeErrorKind::FieldNotImported { module, type_name, field },
        };
        self.error(span, kind);
    }

    /// Retries the waiting field constraints until none makes progress, then
    /// settles the ones a group at `level` owns. `None` closes the module.
    fn close_fields(&mut self, level: Option<u32>) {
        loop {
            let waiting = std::mem::take(&mut self.pending_fields);
            let before = waiting.len();
            for f in waiting {
                if !self.solve_field(&f) {
                    self.pending_fields.push(f);
                }
            }
            if self.pending_fields.len() == before {
                break;
            }
        }
        for f in std::mem::take(&mut self.pending_fields) {
            match level {
                Some(level) if !self.is_inner(f.record, level) => {
                    for v in free_vars(self.sub, f.result) {
                        self.sub.lower_level(v, level);
                    }
                    self.pending_fields.push(f);
                }
                _ => self.error(
                    f.span,
                    TypeErrorKind::UnknownRecordType {
                        field: f.field.clone(),
                    },
                ),
            }
        }
    }

    fn solve_record_fields(
        &mut self,
        span: Span,
        ctor: &Ref,
        ctor_ty: TypeVarId,
        fields: &[(String, TypeVarId)],
        result: TypeVarId,
        complete: bool,
    ) {
        let name = crate::print::ref_name(ctor);
        let Some(info) = self.records.of_ctor(ctor).cloned() else {
            // Name resolution reports an unresolved constructor itself.
            if !matches!(ctor, Ref::Unresolved(_)) {
                self.error(span, TypeErrorKind::NotARecordConstructor(name));
            }
            return;
        };
        let (args, record) = self.constructor_parts(ctor_ty);
        if args.len() != info.fields.len() {
            return;
        }
        self.unify_or_report(span, result, record);
        for (field, ty) in fields {
            match info.index(field) {
                Some(index) => {
                    self.check_field_scope(span, &info, field);
                    self.unify_or_report(span, args[index], *ty)
                }
                None => {
                    let ty = Printer::new().ty(self.sub, record);
                    self.error(
                        span,
                        TypeErrorKind::NoField {
                            ty,
                            field: field.clone(),
                        },
                    );
                }
            }
        }
        let missing: Vec<String> = info
            .field_names()
            .filter(|declared| !fields.iter().any(|(given, _)| given == declared))
            .map(str::to_string)
            .collect();
        if complete && !missing.is_empty() {
            self.error(
                span,
                TypeErrorKind::MissingFields {
                    ctor: name,
                    fields: missing,
                },
            );
        }
    }

    /// The scheme of `reference` if it is a constructor of a generated
    /// instance of the derived data family (`crate::request`). No
    /// declaration gives such a constructor a scheme: the first use in a
    /// module makes it from the data type's declaration.
    fn request_scheme(&mut self, reference: &Ref) -> Option<Scheme> {
        let found = self.table.requests.of_ctor(reference)?;
        let scheme = found.scheme(self.sub, reference)?;
        self.env.insert(scheme_key(reference)?, scheme.clone());
        Some(scheme)
    }

    /// The two types that `improve_pending` unifies for the obligation of
    /// `interface` on `ty`, if it is a relation `Constriction (Sensitivity x)
    /// y` whose second type is known well enough: `(x, y)`.
    ///
    /// The instances that can match such a relation are these (spec §10.7):
    ///
    /// - `Constriction (Sensitivity T) T`, which the compiler and the Prelude
    ///   declare for each instance of the family and no module can
    ///   (`derived::owns_instance`). It needs `x ~ y`. No instance of the
    ///   family is for a type that holds an application of the family
    ///   in a field, so `y` then mentions the family only in a parameter
    ///   that no field uses.
    /// - `Eq t => Constriction t t` of the Prelude, with `t` the whole
    ///   `Sensitivity x`: `y` is then `Sensitivity x`.
    /// - An instance of a module whose first type is a variable `s`. The
    ///   overlap check refuses the ones that a module can write today
    ///   against `Constriction t t`. One that it accepted would hold `s`
    ///   under a constructor in its second type, so `y` would hold
    ///   `Sensitivity x`.
    ///
    /// `Constriction (Maybe t) t`, `Constriction (List t) t`,
    /// `Constriction (ListConstriction s) (List t)` and
    /// `Constriction (MaybeRequest s) a` have another constructor at
    /// the head of the first type and never match.
    ///
    /// So `x ~ y` follows where `y` does not mention the family. Where it
    /// does, nothing is concluded and reduction decides. Where `y` is a
    /// variable of an enclosing scope, the scope may still give it a type
    /// that mentions the family, and the obligation waits for that scope
    /// (`level` is the level of the group being closed). A variable that
    /// the group itself leaves open is taken to be `x`: a binding without a
    /// signature gets the type that the first instance gives it.
    fn improvable(
        &mut self,
        interface: &str,
        ty: TypeVarId,
        level: Option<u32>,
    ) -> Option<(TypeVarId, TypeVarId)> {
        let Some(Structure::Predicate(args)) = self.sub.head_normal(ty) else { return None };
        let [first, second] = args.as_slice() else { return None };
        let Some(Structure::App(head, inner) | Structure::Ctor(head, inner)) =
            self.sub.head_normal(*first)
        else {
            return None;
        };
        let [requested] = inner.as_slice() else { return None };
        if !knot_canonical::derived::improves(interface, &head) {
            return None;
        }
        let second = self.sub.find(*second);
        if self.sub.is_unbound(second) {
            if level.is_some_and(|level| !self.is_inner(second, level)) {
                return None;
            }
        } else if self.mentions_family(interface, second) {
            return None;
        }
        Some((*requested, second))
    }

    /// True if the type `ty`, as far as it is known, holds an application of
    /// the family whose requests `interface` relates to their values.
    fn mentions_family(&mut self, interface: &str, ty: TypeVarId) -> bool {
        let Some(structure) = self.sub.head_normal(ty) else { return false };
        if let Structure::App(head, _) | Structure::Ctor(head, _) = &structure {
            if knot_canonical::derived::improves(interface, head) {
                return true;
            }
        }
        structure_children(&structure)
            .into_iter()
            .any(|child| self.mentions_family(interface, child))
    }

    /// Learns the second type of a pending relation from its first where
    /// `improvable` allows it: `Constriction (Sensitivity x) y` gives
    /// `x ~ y`. This is the one place where a constraint refines a type
    /// (spec §10.7). Nothing follows from the second type alone:
    /// `Constriction s Int` has many instances. An obligation whose two
    /// types do not unify is reported as that mismatch and dropped. Returns
    /// whether any type changed.
    fn improve_pending(&mut self, level: Option<u32>) -> bool {
        let mut changed = false;
        let pending = std::mem::take(&mut self.pending);
        let mut kept = Vec::with_capacity(pending.len());
        for p in pending {
            let Some((requested, value)) = self.improvable(&p.interface, p.ty, level) else {
                kept.push(p);
                continue;
            };
            if crate::predicate::same(self.sub, requested, value) {
                kept.push(p);
                continue;
            }
            let errors = self.errors.len();
            self.unify_or_report(p.span, requested, value);
            if self.errors.len() == errors {
                changed = true;
                kept.push(p);
            }
        }
        // An obligation that unification added goes after the ones kept.
        kept.append(&mut self.pending);
        self.pending = kept;
        changed
    }

    /// Reduces every pending obligation, reporting the ones that fail.
    /// `improve_pending` runs first and again on what reduction leaves, until
    /// it changes no type: the context of an instance may hold a relation
    /// that it applies to. Each round binds a variable or stops, and
    /// reduction ends by the Paterson conditions.
    fn reduce_pending(&mut self, level: Option<u32>) -> Vec<Reduced> {
        loop {
            self.improve_pending(level);
            let pending = std::mem::take(&mut self.pending);
            let mut out = Vec::new();
            for p in pending {
                match reduce(self.sub, self.table, &self.given, &p.interface, p.ty) {
                    Ok(residuals) => {
                        out.extend(residuals.into_iter().map(|(interface, residual)| Reduced {
                            span: p.span,
                            interface,
                            residual,
                        }))
                    }
                    Err(e) => {
                        let kind = reduce_error_kind(self.sub, e);
                        self.error(p.span, kind);
                    }
                }
            }
            self.pending = out
                .iter()
                .map(|r| PendingInstance {
                    span: r.span,
                    interface: r.interface.clone(),
                    ty: Self::residual_ty(&r.residual),
                })
                .collect();
            let changed = self.improve_pending(level);
            if !changed && self.pending.len() == out.len() {
                self.pending.clear();
                return out;
            }
        }
    }

    fn residual_ty(r: &Residual) -> TypeVarId {
        match r {
            Residual::Var(v) | Residual::Stuck(v) | Residual::Relation(v) => *v,
        }
    }

    /// Closes a group at `level`: decides what its members generalize over
    /// and disposes of every obligation the group owns. Returns one scheme
    /// per member (a signed member's is its declared signature).
    fn close_group(
        &mut self,
        level: u32,
        members: &[LetMember],
        pattern_tys: &[TypeVarId],
        generalize: bool,
    ) -> Vec<Scheme> {
        let unsigned: Vec<TypeVarId> = members
            .iter()
            .filter(|m| m.declared.is_none())
            .map(|m| m.header_ty)
            .collect();

        if !generalize {
            for &ty in unsigned.iter().chain(pattern_tys) {
                for v in free_vars(self.sub, ty) {
                    self.sub.lower_level(v, level);
                }
            }
        }

        let reduced = self.reduce_pending(Some(level));

        // The variables this group could quantify over.
        let member_ftvs: Vec<Vec<TypeVarId>> = unsigned
            .iter()
            .map(|&ty| {
                free_vars(self.sub, ty)
                    .into_iter()
                    .filter(|v| self.is_inner(*v, level))
                    .collect()
            })
            .collect();
        let mut quantified: HashSet<TypeVarId> = member_ftvs.iter().flatten().copied().collect();

        let is_function = unsigned
            .iter()
            .any(|&ty| matches!(self.sub.resolve_structure(ty), Some(Structure::Fn(..))));

        let mut owned = Vec::new();
        for r in reduced {
            let vars = free_vars(self.sub, Self::residual_ty(&r.residual));
            if vars.iter().all(|v| !self.is_inner(*v, level)) {
                self.pending.push(PendingInstance {
                    span: r.span,
                    interface: r.interface,
                    ty: Self::residual_ty(&r.residual),
                });
                continue;
            }
            owned.push(r);
        }

        // The monomorphism restriction: a non-function group keeps its
        // constrained variables monomorphic, handing them to the outer
        // scope along with their obligations.
        if !is_function && !unsigned.is_empty() {
            let mut lowered = Vec::new();
            owned.retain(|r| {
                let ty = Self::residual_ty(&r.residual);
                let vars = free_vars(self.sub, ty);
                if vars.iter().any(|v| quantified.contains(v)) {
                    lowered.extend(vars);
                    self.pending.push(PendingInstance {
                        span: r.span,
                        interface: r.interface.clone(),
                        ty,
                    });
                    false
                } else {
                    true
                }
            });
            for v in lowered {
                self.sub.lower_level(v, level);
                quantified.remove(&v);
            }
        }

        let mut scheme_constraints: Vec<(TypeVarId, String)> = Vec::new();
        let mut ambiguous: Vec<Reduced> = Vec::new();
        for r in owned {
            match r.residual {
                Residual::Var(v) if quantified.contains(&v) => {
                    scheme_constraints.push((v, r.interface));
                }
                Residual::Var(_) => ambiguous.push(r),
                Residual::Relation(ty) => {
                    let vars = free_vars(self.sub, ty);
                    if vars
                        .iter()
                        .all(|v| quantified.contains(v) || !self.is_inner(*v, level))
                    {
                        scheme_constraints.push((ty, r.interface));
                    } else {
                        ambiguous.push(r);
                    }
                }
                Residual::Stuck(ty) => {
                    let kind = TypeErrorKind::NoInstance {
                        ty: Printer::new().ty(self.sub, ty),
                        interface: r.interface,
                    };
                    self.error(r.span, kind);
                }
            }
        }
        self.default_or_report(ambiguous);

        let mut unsigned_ftvs = member_ftvs.into_iter();
        members
            .iter()
            .map(|m| match &m.declared {
                Some(d) => Scheme {
                    vars: d.rigid_vars.clone(),
                    specified: true,
                    constraints: d.given.clone(),
                    ty: m.header_ty,
                },
                None => {
                    let ftv = unsigned_ftvs.next().unwrap_or_default();
                    let vars: Vec<TypeVarId> = ftv
                        .into_iter()
                        .filter(|v| quantified.contains(v) && self.sub.is_unbound(*v))
                        .collect();
                    let mut constraints = Vec::new();
                    for (ty, interface) in &scheme_constraints {
                        let mentioned = free_vars(self.sub, *ty);
                        if !mentioned.iter().any(|v| vars.contains(v)) {
                            continue;
                        }
                        if mentioned
                            .iter()
                            .any(|v| quantified.contains(v) && !vars.contains(v))
                        {
                            let ty = Printer::new().ty(self.sub, *ty);
                            self.error(
                                m.span,
                                TypeErrorKind::AmbiguousConstraint {
                                    interface: interface.clone(),
                                    ty,
                                },
                            );
                        } else {
                            constraints.push((*ty, interface.clone()));
                        }
                    }
                    Scheme {
                        vars,
                        specified: false,
                        constraints,
                        ty: m.header_ty,
                    }
                }
            })
            .collect()
    }

    fn is_inner(&mut self, v: TypeVarId, level: u32) -> bool {
        self.sub.is_unbound(v) && self.sub.var_level(v).is_some_and(|l| l > level)
    }

    /// The variable `v` of a residual relation that `improve_pending` has
    /// brought to the form `Constriction (Sensitivity v) v`, with `v`
    /// unsolved. Such a relation says nothing about `v` that a default could
    /// contradict: every type that has the instance has it at that form.
    fn improved_var(&mut self, interface: &str, ty: TypeVarId) -> Option<TypeVarId> {
        let Some(Structure::Predicate(args)) = self.sub.head_normal(ty) else { return None };
        let [first, second] = args.as_slice() else { return None };
        let Some(Structure::App(head, inner) | Structure::Ctor(head, inner)) =
            self.sub.head_normal(*first)
        else {
            return None;
        };
        let [inner] = inner.as_slice() else { return None };
        let (inner, second) = (self.sub.find(*inner), self.sub.find(*second));
        (knot_canonical::derived::improves(interface, &head)
            && inner == second
            && self.sub.is_unbound(inner))
        .then_some(inner)
    }

    /// Defaults each ambiguous variable if it can be, otherwise reports it.
    fn default_or_report(&mut self, ambiguous: Vec<Reduced>) {
        // A relation of the improved form waits for the default of its
        // variable, and is reduced again once the variable has one.
        let mut waiting = Vec::new();
        let mut rest = Vec::new();
        for r in ambiguous {
            let improved = match r.residual {
                Residual::Relation(ty) => self.improved_var(&r.interface, ty),
                _ => None,
            };
            match improved {
                Some(v) => waiting.push((v, r)),
                None => rest.push(r),
            }
        }
        let ambiguous = rest;
        let blocked: HashSet<_> = ambiguous
            .iter()
            .filter(|r| matches!(r.residual, Residual::Relation(_)))
            .flat_map(|r| free_vars(self.sub, Self::residual_ty(&r.residual)))
            .collect();
        let mut by_var: Vec<(TypeVarId, Span, Vec<String>)> = Vec::new();
        for r in ambiguous {
            if let Residual::Relation(ty) = r.residual {
                let ty = Printer::new().ty(self.sub, ty);
                self.error(
                    r.span,
                    TypeErrorKind::AmbiguousConstraint {
                        interface: r.interface,
                        ty,
                    },
                );
                continue;
            }
            if blocked.contains(&self.sub.find(Self::residual_ty(&r.residual))) {
                continue;
            }
            let v = self.sub.find(Self::residual_ty(&r.residual));
            match by_var.iter_mut().find(|(var, _, _)| *var == v) {
                Some((_, _, ifaces)) => ifaces.push(r.interface),
                None => by_var.push((v, r.span, vec![r.interface])),
            }
        }
        for (v, span, mut interfaces) in by_var {
            // An earlier default in this loop may already have solved it.
            if !self.sub.is_unbound(v) {
                let leftover: Vec<PendingInstance> = interfaces
                    .into_iter()
                    .map(|interface| PendingInstance {
                        span,
                        interface,
                        ty: v,
                    })
                    .collect();
                self.pending.extend(leftover);
                let reduced = self.reduce_pending(None);
                self.default_or_report(reduced);
                continue;
            }
            if let Some(default) = self.pick_default(&interfaces) {
                let default_ty = self
                    .sub
                    .fresh_bound(Structure::App(Ref::Builtin(default.to_string()), vec![]));
                self.unify_or_report(span, v, default_ty);
                continue;
            }
            interfaces.sort();
            interfaces.dedup();
            let ty = Printer::new().ty(self.sub, v);
            self.error(
                span,
                TypeErrorKind::AmbiguousConstraint {
                    interface: interfaces.join(", "),
                    ty,
                },
            );
        }
        for (v, r) in waiting {
            let ty = Self::residual_ty(&r.residual);
            if self.sub.is_unbound(v) {
                let ty = Printer::new().ty(self.sub, ty);
                self.error(
                    r.span,
                    TypeErrorKind::AmbiguousConstraint {
                        interface: r.interface,
                        ty,
                    },
                );
            } else {
                self.pending.push(PendingInstance {
                    span: r.span,
                    interface: r.interface,
                    ty,
                });
                let reduced = self.reduce_pending(None);
                self.default_or_report(reduced);
            }
        }
    }

    fn pick_default(&mut self, interfaces: &[String]) -> Option<&'static str> {
        // Haskell's rule: at least one numeric class, and every class a
        // standard one. The class that builds a request of the derived data
        // family counts as standard: the request for a number literal is the
        // request for the type that the literal defaults to.
        const NUMERIC: &[&str] = &[
            "Num",
            "Real",
            "Integral",
            "Fractional",
            "Floating",
            "RealFrac",
            "RealFloat",
        ];
        const STANDARD: &[&str] = &["Eq", "Ord", "Show", "Enum"];
        if !interfaces.iter().any(|i| NUMERIC.contains(&i.as_str()))
            || !interfaces
                .iter()
                .all(|i| {
                    NUMERIC.contains(&i.as_str())
                        || STANDARD.contains(&i.as_str())
                        || knot_canonical::derived::is_sensitive(i)
                })
        {
            return None;
        }
        ["Int", "Float"].into_iter().find(|candidate| {
            let ty = self
                .sub
                .fresh_bound(Structure::App(Ref::Builtin(candidate.to_string()), vec![]));
            interfaces.iter().all(|i| {
                matches!(reduce(self.sub, self.table, &self.given, i, ty), Ok(r) if r.is_empty())
            })
        })
    }

    /// The end of the module: every obligation still pending is owned by
    /// nothing further out, so it is defaulted or reported.
    fn close_module(&mut self) {
        let reduced = self.reduce_pending(None);
        let mut ambiguous = Vec::new();
        for r in reduced {
            match r.residual {
                Residual::Var(_) | Residual::Relation(_) => ambiguous.push(r),
                Residual::Stuck(ty) => {
                    let kind = TypeErrorKind::NoInstance {
                        ty: Printer::new().ty(self.sub, ty),
                        interface: r.interface,
                    };
                    self.error(r.span, kind);
                }
            }
        }
        self.default_or_report(ambiguous);
    }

    fn report_holes(&mut self) {
        for (span, ty) in std::mem::take(&mut self.holes) {
            let expected = Printer::new().ty(self.sub, ty);
            self.error(span, TypeErrorKind::Hole { expected });
        }
    }
}

/// Every free (unbound) variable reachable from `ty`, in first-occurrence
/// order, deduplicated. Rigid variables are not included.
pub fn free_vars(sub: &mut Substitution, ty: TypeVarId) -> Vec<TypeVarId> {
    fn go(
        sub: &mut Substitution,
        ty: TypeVarId,
        seen: &mut HashSet<TypeVarId>,
        out: &mut Vec<TypeVarId>,
    ) {
        let root = sub.find(ty);
        match sub.resolve_structure(root) {
            Some(structure) => {
                for child in structure_children(&structure) {
                    go(sub, child, seen, out);
                }
            }
            None => {
                if sub.is_unbound(root) && seen.insert(root) {
                    out.push(root);
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    go(sub, ty, &mut seen, &mut out);
    out
}

/// A fresh copy of `scheme.ty`, with a fresh variable (at the current
/// level) for each quantified one, plus the scheme's constraints rewritten
/// onto those fresh variables.
pub fn instantiate(
    sub: &mut Substitution,
    scheme: &Scheme,
) -> (TypeVarId, Vec<(TypeVarId, String)>) {
    let (ty, _, constraints) = instantiate_vars(sub, scheme);
    (ty, constraints)
}

/// Does the work of `instantiate`, and also returns the fresh variable of
/// each of `scheme.vars`, in their order.
fn instantiate_vars(
    sub: &mut Substitution,
    scheme: &Scheme,
) -> (TypeVarId, Vec<TypeVarId>, Vec<(TypeVarId, String)>) {
    if scheme.vars.is_empty() {
        return (scheme.ty, Vec::new(), scheme.constraints.clone());
    }
    let mut mapping = HashMap::new();
    let mut fresh_vars = Vec::with_capacity(scheme.vars.len());
    for &v in &scheme.vars {
        let root = sub.find(v);
        let fresh = sub.fresh_unbound();
        mapping.insert(root, fresh);
        fresh_vars.push(fresh);
    }
    let fresh_ty = copy_structure(sub, scheme.ty, &mapping);
    let fresh_constraints = scheme
        .constraints
        .iter()
        .map(|(v, interface)| {
            let root = sub.find(*v);
            (copy_structure(sub, root, &mapping), interface.clone())
        })
        .collect();
    (fresh_ty, fresh_vars, fresh_constraints)
}

fn copy_structure(
    sub: &mut Substitution,
    ty: TypeVarId,
    mapping: &HashMap<TypeVarId, TypeVarId>,
) -> TypeVarId {
    let root = sub.find(ty);
    if let Some(&fresh) = mapping.get(&root) {
        return fresh;
    }
    let Some(structure) = sub.resolve_structure(root) else {
        // Not quantified: an outer variable or a rigid one, shared as-is.
        return root;
    };
    let copied = match structure {
        Structure::App(r, args) => Structure::App(
            r,
            args.iter()
                .map(|a| copy_structure(sub, *a, mapping))
                .collect(),
        ),
        Structure::Ctor(r, args) => Structure::Ctor(
            r,
            args.iter()
                .map(|a| copy_structure(sub, *a, mapping))
                .collect(),
        ),
        Structure::Fn(a, b) => {
            let a = copy_structure(sub, a, mapping);
            let b = copy_structure(sub, b, mapping);
            Structure::Fn(a, b)
        }
        Structure::Predicate(elems) => Structure::Predicate(
            elems
                .iter()
                .map(|e| copy_structure(sub, *e, mapping))
                .collect(),
        ),
        Structure::Tuple(elems) => Structure::Tuple(
            elems
                .iter()
                .map(|e| copy_structure(sub, *e, mapping))
                .collect(),
        ),
        Structure::Unit => Structure::Unit,
        Structure::VarApp(f, args) => {
            let f = copy_structure(sub, f, mapping);
            Structure::VarApp(
                f,
                args.iter()
                    .map(|a| copy_structure(sub, *a, mapping))
                    .collect(),
            )
        }
    };
    sub.fresh_bound(copied)
}
