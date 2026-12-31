//! Kind checking: every type expression must be well-formed before its
//! values are type-checked. Kinds are `Type` (the kind of values' types)
//! and `k -> k` (a type constructor awaiting arguments).
//!
//! Builtin types take `Type` arguments (`Map : Type -> Type -> Type`). A
//! user `data` declaration's parameters are inferred from how its
//! constructors' fields use them (`data Wrap f a = Wrap (f a)` gives `f :
//! Type -> Type`), all declarations together so mutual recursion works;
//! anything left undetermined defaults to `Type`. Signatures, aliases, and
//! instance heads are then checked against those kinds: an interface's own
//! variable has kind `Type` (`Eq a`) or `Type -> Type` (`Functor f`).

use std::collections::HashMap;

use knot_canonical::ast::{CConstraint, CDecl, CExpr, CType, CTypeSignature, Ref};
use knot_canonical::prelude::prelude;
use knot_syntax::span::{Span, Spanned};

use crate::error::{TypeError, TypeErrorKind};
use crate::interface::table::{interface, parameter_arity};
use crate::solve::SchemeEnv;
use crate::ty::{Scheme, Structure};
use crate::var::{Substitution, TypeVarId};

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Type,
    Arrow(Box<Kind>, Box<Kind>),
    Var(usize),
}

fn arrows(n: usize) -> Kind {
    (0..n).fold(Kind::Type, |acc, _| {
        Kind::Arrow(Box::new(Kind::Type), Box::new(acc))
    })
}

struct Kinds<'a> {
    slots: Vec<Option<Kind>>,
    /// The kinds of the host types and of the types that the module declares.
    env: HashMap<Ref, Kind>,
    /// The kinds of the types of the imported modules.
    imported: &'a HashMap<Ref, Kind>,
    errors: Vec<TypeError>,
}

/// Returns the kind of each type of the bundled library. Every check reads
/// this one map.
fn builtin_kinds() -> &'static HashMap<Ref, Kind> {
    static KINDS: std::sync::OnceLock<HashMap<Ref, Kind>> = std::sync::OnceLock::new();
    KINDS.get_or_init(|| {
        let types = prelude().types.iter();
        let kinds = types.map(|t| {
            let r = if t.module.is_empty() {
                Ref::Builtin(t.name.clone())
            } else {
                Ref::Imported {
                    module: t.module.clone(),
                    name: t.name.clone(),
                }
            };
            (r, arrows(t.params.len()))
        });
        kinds.collect()
    })
}

impl Kinds<'_> {
    /// Returns the kind of the type `r`. Looks in the bundled library first,
    /// then at the host types and the module's own types, then at the
    /// imported modules: a library type replaces a host type of the same
    /// name, and a host type an imported one.
    fn kind_of(&self, r: &Ref) -> Option<&Kind> {
        builtin_kinds()
            .get(r)
            .or_else(|| self.env.get(r))
            .or_else(|| self.imported.get(r))
    }

    fn fresh(&mut self) -> Kind {
        self.slots.push(None);
        Kind::Var(self.slots.len() - 1)
    }

    fn resolve(&self, k: &Kind) -> Kind {
        match k {
            Kind::Var(v) => match &self.slots[*v] {
                Some(inner) => self.resolve(inner),
                None => k.clone(),
            },
            Kind::Arrow(a, b) => Kind::Arrow(Box::new(self.resolve(a)), Box::new(self.resolve(b))),
            other => other.clone(),
        }
    }

    fn occurs(&self, v: usize, k: &Kind) -> bool {
        match self.resolve(k) {
            Kind::Var(w) => v == w,
            Kind::Arrow(a, b) => self.occurs(v, &a) || self.occurs(v, &b),
            _ => false,
        }
    }

    fn unify(&mut self, a: &Kind, b: &Kind) -> bool {
        match (self.resolve(a), self.resolve(b)) {
            (Kind::Var(x), Kind::Var(y)) if x == y => true,
            (Kind::Var(x), other) | (other, Kind::Var(x)) => {
                if self.occurs(x, &other) {
                    return false;
                }
                self.slots[x] = Some(other);
                true
            }
            (Kind::Arrow(a1, b1), Kind::Arrow(a2, b2)) => {
                self.unify(&a1, &a2) && self.unify(&b1, &b2)
            }
            (x, y) => x == y,
        }
    }

    fn show(&self, k: &Kind) -> String {
        match self.resolve(k) {
            Kind::Type | Kind::Var(_) => "Type".to_string(),
            Kind::Arrow(a, b) => {
                let left = match self.resolve(&a) {
                    Kind::Arrow(..) => format!("({})", self.show(&a)),
                    _ => self.show(&a),
                };
                format!("{left} -> {}", self.show(&b))
            }
        }
    }

    fn expect(&mut self, span: Span, actual: &Kind, expected: &Kind, context: &str) {
        if !self.unify(actual, expected) {
            let kind = TypeErrorKind::KindMismatch {
                expected: self.show(expected),
                actual: self.show(actual),
                context: context.to_string(),
            };
            self.errors.push(TypeError { span, kind });
        }
    }

    /// Defaults every still-unknown kind to `Type`.
    fn default_all(&mut self) {
        for slot in &mut self.slots {
            if slot.is_none() {
                *slot = Some(Kind::Type);
            }
        }
    }

    fn infer(
        &mut self,
        span: Span,
        ty: &CType,
        vars: &mut HashMap<String, Kind>,
        context: &str,
    ) -> Kind {
        match ty {
            CType::Named(r, args) => {
                let head = match self.kind_of(r) {
                    Some(k) => k.clone(),
                    // Unknown (unresolved or imported): already reported
                    // elsewhere, or not checkable here — accept any kind.
                    None => self.fresh(),
                };
                self.apply(span, head, args, vars, context)
            }
            CType::Var(name) => self.var(name, vars),
            CType::VarApp(name, args) => {
                let head = self.var(name, vars);
                self.apply(span, head, args, vars, context)
            }
            CType::Fn(a, b) => {
                self.check_type(span, a, vars, context);
                self.check_type(span, b, vars, context);
                Kind::Type
            }
            CType::Tuple(elems) => {
                for e in elems {
                    self.check_type(span, e, vars, context);
                }
                Kind::Type
            }
            CType::Unit => Kind::Type,
        }
    }

    fn var(&mut self, name: &str, vars: &mut HashMap<String, Kind>) -> Kind {
        if let Some(k) = vars.get(name) {
            return k.clone();
        }
        let k = self.fresh();
        vars.insert(name.to_string(), k.clone());
        k
    }

    fn apply(
        &mut self,
        span: Span,
        head: Kind,
        args: &[CType],
        vars: &mut HashMap<String, Kind>,
        context: &str,
    ) -> Kind {
        let mut kind = head;
        for arg in args {
            let arg_kind = self.infer(span, arg, vars, context);
            let result = self.fresh();
            let wanted = Kind::Arrow(Box::new(arg_kind), Box::new(result.clone()));
            if !self.unify(&kind, &wanted) {
                let kind_str = self.show(&kind);
                let error = TypeErrorKind::KindMismatch {
                    expected: self.show(&wanted),
                    actual: kind_str,
                    context: context.to_string(),
                };
                self.errors.push(TypeError { span, kind: error });
                return self.fresh();
            }
            kind = result;
        }
        kind
    }

    fn check_type(
        &mut self,
        span: Span,
        ty: &CType,
        vars: &mut HashMap<String, Kind>,
        context: &str,
    ) {
        let k = self.infer(span, ty, vars, context);
        self.expect(span, &k, &Kind::Type, context);
    }

    fn check_signature(&mut self, name: &str, sig: &Spanned<CTypeSignature>) {
        let context = format!("the signature of {name}");
        let mut vars = HashMap::new();
        self.check_constraints(sig.span, &sig.node.constraints, &mut vars, &context);
        self.check_type(sig.span, &sig.node.ty, &mut vars, &context);
        check_constrained_vars_used(
            sig.span,
            &sig.node.constraints,
            &sig.node.ty,
            &mut self.errors,
        );
    }

    fn check_interface_arity(&mut self, span: Span, name: &str, actual: usize) {
        if let Some(i) = interface(name) {
            if actual != i.vars.len() {
                self.errors.push(TypeError {
                    span,
                    kind: TypeErrorKind::InterfaceArity {
                        interface: name.to_string(),
                        expected: i.vars.len(),
                        actual,
                    },
                });
            }
        }
    }

    fn check_constraints(
        &mut self,
        span: Span,
        constraints: &[CConstraint],
        vars: &mut HashMap<String, Kind>,
        context: &str,
    ) {
        for c in constraints {
            self.check_interface_arity(span, &c.interface, c.args.len());
            for (position, arg) in c.args.iter().enumerate() {
                let k = self.infer(span, arg, vars, context);
                self.expect(
                    span,
                    &k,
                    &arrows(parameter_arity(&c.interface, position)),
                    context,
                );
            }
        }
    }
}

/// A constraint on a variable the type never mentions can never be
/// determined by any use (`f :: Eq b => Int -> Int`).
fn check_constrained_vars_used(
    span: Span,
    constraints: &[CConstraint],
    ty: &CType,
    errors: &mut Vec<TypeError>,
) {
    fn mentions(ty: &CType, var: &str) -> bool {
        match ty {
            CType::Var(v) => v == var,
            CType::VarApp(v, args) => v == var || args.iter().any(|a| mentions(a, var)),
            CType::Named(_, args) | CType::Tuple(args) => args.iter().any(|a| mentions(a, var)),
            CType::Fn(a, b) => mentions(a, var) || mentions(b, var),
            CType::Unit => false,
        }
    }
    for c in constraints {
        for var in c.mentioned_vars() {
            if !mentions(ty, var) {
                errors.push(TypeError {
                    span,
                    kind: TypeErrorKind::AmbiguousConstraint {
                        interface: c.interface.clone(),
                        ty: var.to_string(),
                    },
                });
            }
        }
    }
}

impl Kinds<'_> {
    /// The kind of a checked type. `vars` holds the kinds of the variables
    /// seen so far, by union-find root.
    fn infer_checked(
        &mut self,
        sub: &mut Substitution,
        ty: TypeVarId,
        vars: &mut HashMap<TypeVarId, Kind>,
    ) -> Kind {
        let root = sub.find(ty);
        let (head, args) = match sub.resolve_structure(root) {
            None => {
                let fresh = self.fresh();
                return vars.entry(root).or_insert(fresh).clone();
            }
            Some(Structure::App(r, args) | Structure::Ctor(r, args)) => {
                let head = self.kind_of(&r).cloned();
                (head.unwrap_or_else(|| self.fresh()), args)
            }
            Some(Structure::VarApp(f, args)) => (self.infer_checked(sub, f, vars), args),
            Some(other) => {
                for part in crate::unify::structure_children(&other) {
                    let kind = self.infer_checked(sub, part, vars);
                    self.unify(&kind, &Kind::Type);
                }
                return Kind::Type;
            }
        };
        args.into_iter().fold(head, |head, arg| {
            let arg = self.infer_checked(sub, arg, vars);
            let result = self.fresh();
            self.unify(&head, &Kind::Arrow(Box::new(arg), Box::new(result.clone())));
            result
        })
    }

    /// The kinds of the variables that type arguments give for `scheme`.
    fn of_scheme(&mut self, sub: &mut Substitution, scheme: &Scheme) -> Vec<Kind> {
        let mut vars = HashMap::new();
        self.infer_checked(sub, scheme.ty, &mut vars);
        for (ty, interface) in &scheme.constraints {
            let args = match sub.resolve_structure(*ty) {
                Some(Structure::Predicate(args)) => args,
                _ => vec![*ty],
            };
            for (position, arg) in args.into_iter().enumerate() {
                let kind = self.infer_checked(sub, arg, &mut vars);
                self.unify(&kind, &arrows(parameter_arity(interface, position)));
            }
        }
        scheme
            .vars
            .iter()
            .map(|v| self.infer_checked(sub, *v, &mut vars))
            .collect()
    }

    /// The kinds of the type variables of a signature that `check_signature`
    /// has checked already.
    fn of_signature(&mut self, sig: &Spanned<CTypeSignature>) -> HashMap<String, Kind> {
        let reported = self.errors.len();
        let mut vars = HashMap::new();
        self.check_constraints(sig.span, &sig.node.constraints, &mut vars, "");
        self.check_type(sig.span, &sig.node.ty, &mut vars, "");
        self.errors.truncate(reported);
        vars
    }
}

/// Checks the kind of each type argument (`f @Int`) in the bodies of `decls`
/// against the variable that it is for. `kinds` holds the kinds of the types
/// that the module declares or imports, and `env` the schemes of the names
/// that it uses and does not declare.
pub(crate) fn check_type_arguments(
    decls: &[Spanned<CDecl>],
    kinds: [&HashMap<Ref, Kind>; 2],
    sub: &mut Substitution,
    env: &SchemeEnv,
) -> Vec<TypeError> {
    let mut checker = Kinds {
        slots: Vec::new(),
        env: kinds[0].clone(),
        imported: kinds[1],
        errors: Vec::new(),
    };
    let signatures: HashMap<&str, &Spanned<CTypeSignature>> = decls
        .iter()
        .filter_map(|d| match &d.node {
            CDecl::Fn(f) => Some((f.name.as_str(), f.signature.as_ref()?)),
            CDecl::Primitive(name, sig) => Some((name.as_str(), sig)),
            _ => None,
        })
        .collect();
    let mut check = |body: &Spanned<CExpr>, scope: &dyn Fn(&mut Kinds) -> HashMap<String, Kind>| {
        knot_canonical::ast::walk(body, &mut |e| {
            let CExpr::TypeApp(head, types) = &e.node else { return };
            if let (CExpr::List(_), Some(ty)) = (&head.node, types.first()) {
                let mut vars = scope(&mut checker);
                checker.check_type(ty.span, &ty.node, &mut vars, "a type argument of []");
                return;
            }
            let (CExpr::Var(r) | CExpr::Ctor(r)) = &head.node else { return };
            let own = match r {
                Ref::TopLevel(name) => signatures.get(name.as_str()),
                _ => None,
            };
            let expected: Vec<Kind> = if let Some(sig) = own {
                let vars = checker.of_signature(sig);
                let of = |name| vars.get(name).cloned().unwrap_or(Kind::Type);
                sig.node.vars.iter().map(of).collect()
            } else {
                let Some(scheme) = crate::solve::scheme_key(r).and_then(|key| env.get(&key)) else {
                    return;
                };
                checker.of_scheme(sub, scheme)
            };
            let context = format!("a type argument of {}", crate::print::ref_name(r));
            let scope = scope(&mut checker);
            for (ty, expected) in types.iter().zip(expected) {
                // The wildcards of one type argument mean nothing in the next.
                let mut vars = scope.clone();
                let kind = checker.infer(ty.span, &ty.node, &mut vars, &context);
                checker.expect(ty.span, &kind, &expected, &context);
            }
        });
    };
    for d in decls {
        match &d.node {
            CDecl::Fn(f) => check(&f.body, &|kinds| {
                f.signature.as_ref().map_or_else(HashMap::new, |sig| kinds.of_signature(sig))
            }),
            CDecl::Instance(inst) => {
                for method in &inst.methods {
                    check(&method.body, &|kinds| {
                        let mut vars = HashMap::new();
                        for target in &inst.targets {
                            kinds.infer(d.span, target, &mut vars, "");
                        }
                        vars
                    });
                }
            }
            CDecl::Interface(iface) => {
                for default in &iface.defaults {
                    check(&default.body, &|_| {
                        let arity = |(i, _): (usize, &String)| arrows(parameter_arity(&iface.name, i));
                        let names = iface.vars.iter().cloned();
                        names.zip(iface.vars.iter().enumerate().map(arity)).collect()
                    });
                }
            }
            _ => {}
        }
    }
    checker.errors
}

pub fn check_kinds(decls: &[Spanned<CDecl>]) -> Vec<TypeError> {
    check_kinds_with_hosts(decls, &crate::host::HostDeclarations::default())
}
pub(crate) fn check_kinds_with_hosts(
    decls: &[Spanned<CDecl>],
    hosts: &crate::host::HostDeclarations,
) -> Vec<TypeError> {
    check_kinds_with_imports(decls, hosts, &HashMap::new()).0
}

pub(crate) fn check_kinds_with_imports(
    decls: &[Spanned<CDecl>],
    hosts: &crate::host::HostDeclarations,
    imported: &HashMap<Ref, Kind>,
) -> (Vec<TypeError>, HashMap<Ref, Kind>) {
    let mut kinds = Kinds {
        slots: Vec::new(),
        env: HashMap::new(),
        imported,
        errors: Vec::new(),
    };
    for n in &hosts.types {
        kinds.env.insert(
            Ref::Imported {
                module: n.module.clone(),
                name: n.name.clone(),
            },
            Kind::Type,
        );
    }

    // User type declarations: infer parameter kinds together.
    let mut params_of: Vec<(usize, HashMap<String, Kind>)> = Vec::new();
    for (i, d) in decls.iter().enumerate() {
        if let CDecl::TypeDecl(name, params, _, _, _) = &d.node {
            let vars: HashMap<String, Kind> =
                params.iter().map(|p| (p.clone(), kinds.fresh())).collect();
            let kind = params.iter().rev().fold(Kind::Type, |acc, p| {
                Kind::Arrow(Box::new(vars[p].clone()), Box::new(acc))
            });
            kinds.env.insert(Ref::TopLevel(name.clone()), kind);
            params_of.push((i, vars));
        }
        // A data family has no kind signature: every parameter has kind `Type`.
        if let CDecl::DataFamily(name, params) = &d.node {
            kinds
                .env
                .insert(Ref::TopLevel(name.clone()), arrows(params.len()));
        }
    }
    for (i, mut vars) in params_of {
        let d = &decls[i];
        if let CDecl::TypeDecl(name, _, variants, _, _) = &d.node {
            let context = format!("data {name}");
            for (_, fields) in variants {
                for f in fields {
                    kinds.check_type(d.span, f, &mut vars, &context);
                }
            }
        }
    }
    kinds.default_all();

    for d in decls {
        match &d.node {
            CDecl::TypeAlias(name, _, body) => {
                let context = format!("type {name}");
                kinds.check_type(d.span, body, &mut HashMap::new(), &context);
            }
            CDecl::Fn(f) => {
                if let Some(sig) = &f.signature {
                    kinds.check_signature(&f.name, sig);
                }
            }
            CDecl::Primitive(name, sig) => kinds.check_signature(name, sig),
            CDecl::Interface(iface) => {
                // The interface's own variable has the kind its arity says
                // (`f` in `Functor f` is `Type -> Type`) in every method.
                let context = format!("interface {}", iface.name);
                let class = CConstraint::on_vars(&iface.name, &iface.vars);
                for (_, sig) in &iface.methods {
                    let mut vars = HashMap::new();
                    kinds.check_constraints(
                        sig.span,
                        std::slice::from_ref(&class),
                        &mut vars,
                        &context,
                    );
                    kinds.check_constraints(sig.span, &sig.node.constraints, &mut vars, &context);
                    kinds.check_type(sig.span, &sig.node.ty, &mut vars, &context);
                }
            }
            CDecl::Instance(inst) => {
                check_constrained_vars_used(
                    d.span,
                    &inst.constraints,
                    &CType::Tuple(inst.targets.clone()),
                    &mut kinds.errors,
                );
                let context = format!("instance {}", inst.interface);
                let mut vars = HashMap::new();
                kinds.check_constraints(d.span, &inst.constraints, &mut vars, &context);
                kinds.check_interface_arity(d.span, &inst.interface, inst.targets.len());
                for (position, target) in inst.targets.iter().enumerate() {
                    let k = kinds.infer(d.span, target, &mut vars, &context);
                    kinds.expect(
                        d.span,
                        &k,
                        &arrows(parameter_arity(&inst.interface, position)),
                        &context,
                    );
                }
            }
            // `family::check` reports a head with the wrong number of
            // arguments, so each argument is checked by itself here.
            CDecl::DataInstance(instance) => {
                let context = format!("data instance {}", crate::print::ref_name(&instance.family));
                let mut vars = HashMap::new();
                let fields = instance.variants.iter().flat_map(|(_, fields)| fields);
                for ty in instance.args.iter().chain(fields) {
                    kinds.check_type(d.span, ty, &mut vars, &context);
                }
            }
            CDecl::TypeDecl(..) | CDecl::DataFamily(..) => {}
        }
        kinds.default_all();
    }
    // Export the `TopLevel` kinds of `imported` too: `check_unit` passes the
    // kinds of the unit's module there, and those are the module's own types.
    let exports = imported
        .iter()
        .chain(&kinds.env)
        .filter(|(r, _)| matches!(r, Ref::TopLevel(_)))
        .map(|(r, k)| (r.clone(), kinds.resolve(k)))
        .collect();
    (kinds.errors, exports)
}
