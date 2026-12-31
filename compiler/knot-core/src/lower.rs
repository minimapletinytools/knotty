use crate::*;
use knot_canonical::ast::{CDecl, Ref};
use knot_checker::ast::{NodeId, TDoStmt, TExpr, TPattern, TypedExpr, TypedPattern};
use knot_checker::program::{
    BindingId, Definition, DictExpr, DictParamId, EvidenceSite, ResolvedReference, TypedProgram,
};
use knot_syntax::ast::expr::SectionSide;
use knot_syntax::ast::pattern::PatternLiteral;
use std::collections::HashMap;

/// Lower checked modules together. Library code uses the same path as user code.
/// All currently checked expression forms have executable lowering; annotations
/// remain metadata and user-module loading is handled separately.
pub fn lower(modules: &[TypedProgram]) -> Program {
    let mut out = Program::default();
    lower_into(&mut out, modules);
    out
}
/// Append checked modules to an existing library arena without renumbering it.
///
/// A program names the units of the derived data family that it needs at run
/// time (`TypedProgram::demands`): the constructors and the class instance
/// that the compiler generates for a data type are in no module's
/// declarations. This lowers each unit that a module demands after the
/// module, and the units that a unit demands after it, unless `out` holds
/// the unit already.
pub fn lower_into(out: &mut Program, modules: &[TypedProgram]) {
    lower_linked(out, modules, &LinkedUnits::new());
}

/// The units of the derived data family of the user modules that a linker
/// has lowered into one program, by module: for each module, the units of
/// the checked program that the linked program holds.
pub(crate) type LinkedUnits =
    std::collections::BTreeMap<Vec<String>, std::sync::Arc<knot_checker::request::Units>>;

/// Lowers `modules` into `out` as `lower_into` does, with the units of the
/// modules in `linked` taken from `linked`.
///
/// A program names the units of an imported module that it was checked
/// against. A program that outlives an edit of a module it imports, because
/// the edit left it valid, names units of the module before the edit, with
/// the spans of the old source. `linked` has the units of the module that
/// `out` holds.
pub(crate) fn lower_linked(out: &mut Program, modules: &[TypedProgram], linked: &LinkedUnits) {
    let mut next = out.next_local;
    for module in modules {
        lower_module(out, &mut next, module, module.revision);
        lower_units(out, &mut next, module, linked);
    }
    out.next_local = next;
}

fn lower_module(
    out: &mut Program,
    next: &mut usize,
    module: &TypedProgram,
    revision: knot_checker::program::ModuleRevisionId,
) {
    let mut l = Lower {
        p: module,
        revision,
        out,
        next,
        bindings: HashMap::new(),
        params: HashMap::new(),
    };
    l.module();
}

/// Lowers the units that `program` demands and `out` does not hold. The
/// order is that of the demands, each unit before the units it demands, so
/// two links of the same programs give the same core.
///
/// A unit is code of the module that declares its data type, so its
/// expressions get the revision that the module's own code has in `out`.
fn lower_units(out: &mut Program, next: &mut usize, program: &TypedProgram, linked: &LinkedUnits) {
    if program.demands.is_empty() {
        return;
    }
    // The units of `module`: the program's own, those of the module that
    // `out` holds, or else `seen`, the units that the code with the demand
    // was checked against.
    let current = |module: &[String], seen: Option<std::sync::Arc<_>>| {
        if module == program.canonical.name {
            program.units.clone()
        } else {
            linked.get(module).cloned().or(seen)
        }
    };
    let mut pending: Vec<_> = program
        .demands
        .iter()
        .rev()
        .filter_map(|(module, ty)| Some((current(module, program.units_of(module))?, ty.clone())))
        .collect();
    while let Some((units, ty)) = pending.pop() {
        let (interface, dictionary) = units.dictionary(&ty);
        if out.globals.contains_key(&Global::Instance(interface, dictionary)) {
            continue;
        }
        // A demand names every dictionary of the class by its type: the
        // Prelude declares the ones of the built-in types in its source.
        let Some(unit) = units.unit(&ty) else { continue };
        let first = Global::Value(GlobalName {
            module: units.module().to_vec(),
            name: String::new(),
        });
        let revision = match out.globals.first_from(&first) {
            Some((Global::Value(name), id)) if name.module == units.module() => {
                out.expressions[id.0].origin.node.revision
            }
            // The module declares no value.
            _ => units.revision(),
        };
        lower_module(out, next, &unit, revision);
        for (module, ty) in unit.demands.iter().rev() {
            let seen = match module.as_slice() {
                [prelude] if prelude == "Prelude" => program.units_of(module),
                _ => units.of_module(module).cloned(),
            };
            if let Some(source) = current(module, seen) {
                pending.push((source, ty.clone()));
            }
        }
    }
}
pub(crate) struct Lower<'a> {
    pub(crate) p: &'a TypedProgram,
    /// The revision that the origins of the lowered expressions name: that
    /// of `p`, or for a unit that of the module it belongs to.
    revision: knot_checker::program::ModuleRevisionId,
    pub(crate) out: &'a mut Program,
    next: &'a mut usize,
    bindings: HashMap<BindingId, LocalId>,
    params: HashMap<DictParamId, LocalId>,
}
impl Lower<'_> {
    pub(crate) fn fresh(&mut self) -> LocalId {
        let id = LocalId(*self.next);
        *self.next += 1;
        id
    }
    fn binding(&mut self, id: BindingId) -> LocalId {
        if let Some(local) = self.bindings.get(&id) {
            return *local;
        }
        let local = self.fresh();
        self.bindings.insert(id, local);
        self.out
            .local_names
            .insert(local, self.p.bindings[&id].name.clone());
        local
    }
    fn param(&mut self, id: DictParamId) -> LocalId {
        if let Some(local) = self.params.get(&id) {
            return *local;
        }
        let local = self.fresh();
        self.params.insert(id, local);
        self.out
            .local_names
            .insert(local, format!("dictionary {id:?}"));
        local
    }
    fn origin(&self, id: NodeId) -> Origin {
        Origin {
            node: NodeRef {
                revision: self.revision,
                node: id,
            },
            span: self.p.nodes[&id].span,
            role: Role::Primary,
        }
    }
    pub(crate) fn add(&mut self, o: Origin, k: Kind) -> ExprId {
        self.out.push(o, k)
    }
    pub(crate) fn app(&mut self, o: Origin, f: ExprId, xs: Vec<ExprId>) -> ExprId {
        if xs.is_empty() {
            f
        } else {
            self.add(o, Kind::App(f, xs))
        }
    }
    pub(crate) fn lambdas(&mut self, o: Origin, params: Vec<LocalId>, mut body: ExprId) -> ExprId {
        for p in params.into_iter().rev() {
            body = self.add(o, Kind::Lam(p, body));
        }
        body
    }
    fn definition(&mut self, d: &Definition) -> ExprId {
        let body = self.expr(&d.body);
        let args = self.p.bindings[&d.binding]
            .parameters
            .iter()
            .map(|p| self.param(p.id))
            .collect();
        self.lambdas(self.origin(d.body.id).synthetic(), args, body)
    }
    pub(crate) fn dictionary(&mut self, d: &DictExpr, o: Origin) -> ExprId {
        match d {
            DictExpr::Param(id) => {
                let p = self.param(*id);
                self.add(o, Kind::Local(p))
            }
            DictExpr::Instance {
                interface,
                head,
                args,
            } => {
                let f = self.add(
                    o,
                    Kind::Global(Global::Instance(interface.clone(), head.clone())),
                );
                let xs = args.iter().map(|a| self.dictionary(a, o)).collect();
                self.app(o, f, xs)
            }
            DictExpr::Super { from, interface } => {
                let d = self.dictionary(from, o);
                self.add(o, Kind::Select(d, Field::Super(interface.clone())))
            }
            DictExpr::Structural {
                interface,
                shape,
                args,
            } => {
                let args = args.iter().map(|arg| self.dictionary(arg, o)).collect();
                self.structural(interface, shape, args, o)
            }
        }
    }
    fn reference(&mut self, site: EvidenceSite, o: Origin) -> ExprId {
        let mut args: Vec<_> = self.p.dictionaries[&site]
            .iter()
            .map(|d| self.dictionary(d, o.synthetic()))
            .collect();
        let f = match &self.p.references[&site] {
            ResolvedReference::Binding(id) => {
                if let Some(g) = &self.p.bindings[id].global {
                    self.add(o, Kind::Global(Global::Value(g.clone())))
                } else {
                    let b = self.binding(*id);
                    self.add(o, Kind::Local(b))
                }
            }
            ResolvedReference::Global(g) => {
                if let Some(signature) = self.p.hosts.functions.get(g) {
                    self.add(o, Kind::Host(g.clone(), signature.clone()))
                } else {
                    self.add(o, Kind::Global(Global::Value(g.clone())))
                }
            }
            ResolvedReference::Method {
                interface,
                name,
                dictionary_index,
            } => {
                let dict = args.remove(*dictionary_index);
                self.add(
                    o,
                    Kind::Select(dict, Field::Method(interface.clone(), name.clone())),
                )
            }
        };
        // The lookup is the primary counterpart; dictionary application is synthetic.
        self.app(o.synthetic(), f, args)
    }
    fn pattern(&mut self, p: &TypedPattern) -> Pattern {
        let ids = &self.p.pattern_bindings[&p.id];
        match &p.node {
            TPattern::Wildcard(_) => Pattern::Wildcard,
            TPattern::Var(_) => Pattern::Bind(self.binding(ids[0])),
            TPattern::As(inner, name) => {
                let id = *ids
                    .iter()
                    .find(|id| self.p.bindings[id].name == *name)
                    .unwrap();
                Pattern::As(self.binding(id), Box::new(self.pattern(inner)))
            }
            TPattern::Literal(PatternLiteral::Int(n)) => {
                Pattern::Lit(Literal::Int(wrapping_int(n)))
            }
            TPattern::Literal(PatternLiteral::Str(s)) => Pattern::Lit(Literal::String(s.clone())),
            TPattern::Unit => Pattern::Lit(Literal::Unit),
            TPattern::Ctor(r, ps) => Pattern::Ctor(
                self.p.qualify(r).unwrap(),
                ps.iter().map(|p| self.pattern(p)).collect(),
            ),
            TPattern::Tuple(ps) => Pattern::Tuple(ps.iter().map(|p| self.pattern(p)).collect()),
            TPattern::Cons(h, t) => {
                Pattern::Ctor(prelude(":"), vec![self.pattern(h), self.pattern(t)])
            }
            TPattern::Nil => Pattern::Ctor(prelude("[]"), vec![]),
            TPattern::Record(ctor, fields) => {
                let names = self.field_names(ctor);
                let slots = names
                    .iter()
                    .map(|name| {
                        if !fields.iter().any(|(field, _)| field == name) {
                            return Pattern::Wildcard;
                        }
                        let id = *ids
                            .iter()
                            .find(|id| self.p.bindings[id].name == *name)
                            .unwrap();
                        Pattern::Bind(self.binding(id))
                    })
                    .collect();
                Pattern::Ctor(self.p.qualify(ctor).unwrap(), slots)
            }
        }
    }
    /// The field names of the record built by `ctor`, in declaration order.
    fn field_names(&self, ctor: &Ref) -> Vec<String> {
        let record = self.p.records.of_ctor(ctor).expect("a record constructor");
        record.field_names().map(str::to_string).collect()
    }
    /// The constructor and field names of the record type of `e`.
    fn record_of(&self, e: &TypedExpr) -> (GlobalName, Vec<String>) {
        let ty = self.p.nodes[&e.id].ty.expect("an expression has a type");
        let record = self
            .p
            .records
            .of_value(&self.p.substitution, ty)
            .expect("a checked field belongs to a record");
        (
            self.p.qualify(&record.ctor).unwrap(),
            record.field_names().map(str::to_string).collect(),
        )
    }
    /// `case value of Ctor f0 f1 .. -> body`, where `body` is built from one
    /// local per field.
    fn open_record(
        &mut self,
        o: Origin,
        value: ExprId,
        ctor: GlobalName,
        arity: usize,
        body: impl FnOnce(&mut Self, &[LocalId]) -> ExprId,
    ) -> ExprId {
        let locals: Vec<_> = (0..arity).map(|_| self.fresh()).collect();
        let body = body(self, &locals);
        let slots = locals.iter().map(|id| Pattern::Bind(*id)).collect();
        self.add(o, Kind::Case(value, vec![(Pattern::Ctor(ctor, slots), body)]))
    }
    fn lambda(&mut self, p: &TypedPattern, body: ExprId, o: Origin) -> ExprId {
        let pattern = self.pattern(p);
        match pattern {
            Pattern::Bind(id) => self.add(o, Kind::Lam(id, body)),
            Pattern::Wildcard => {
                let id = self.fresh();
                self.add(o, Kind::Lam(id, body))
            }
            _ => {
                let id = self.fresh();
                let arg = self.add(self.origin(p.id).synthetic(), Kind::Local(id));
                let case = self.add(self.origin(p.id), Kind::Case(arg, vec![(pattern, body)]));
                self.add(o, Kind::Lam(id, case))
            }
        }
    }
    fn lets(&mut self, bindings: &[(TypedPattern, TypedExpr)], body: ExprId, o: Origin) -> ExprId {
        let mut out = Vec::new();
        for (pat, rhs) in bindings {
            let mut value = self.expr(rhs);
            if matches!(pat.node, TPattern::Var(_)) {
                let id = self.p.pattern_bindings[&pat.id][0];
                let args = self.p.bindings[&id]
                    .parameters
                    .iter()
                    .map(|p| self.param(p.id))
                    .collect();
                value = self.lambdas(self.origin(rhs.id).synthetic(), args, value);
                out.push((self.binding(id), value));
            } else {
                // A single shared match supplies all projections. Demanding any
                // projection performs the whole pattern, once; the let is lazy.
                let pattern = self.pattern(pat);
                let ids = self.p.pattern_bindings[&pat.id].clone();
                let locals: Vec<_> = ids.iter().map(|id| self.binding(*id)).collect();
                let items = locals
                    .iter()
                    .map(|id| self.add(o.synthetic(), Kind::Local(*id)))
                    .collect();
                let tuple = self.add(o.synthetic(), Kind::Tuple(items));
                let matched = self.add(
                    self.origin(pat.id),
                    Kind::Case(value, vec![(pattern, tuple)]),
                );
                let shared = self.fresh();
                out.push((shared, matched));
                for (i, id) in locals.iter().enumerate() {
                    let shared_ref = self.add(o.synthetic(), Kind::Local(shared));
                    let projection =
                        self.add(o.synthetic(), Kind::Select(shared_ref, Field::Index(i)));
                    out.push((*id, projection));
                }
            }
        }
        self.add(o, Kind::Let(out, body))
    }
    fn expr(&mut self, e: &TypedExpr) -> ExprId {
        let o = self.origin(e.id);
        let syn = o.synthetic();
        let site = EvidenceSite::Expr(e.id);
        match &e.node {
            TExpr::IntLit(n) => {
                let dict = self.dictionary(&self.p.dictionaries[&site][0], syn);
                let method = self.add(
                    syn,
                    Kind::Select(dict, Field::Method("Num".into(), "fromInteger".into())),
                );
                let raw = self.add(syn, Kind::Lit(Literal::Integer(n.clone())));
                self.app(o, method, vec![raw])
            }
            TExpr::FloatLit(n) => {
                let dict = self.dictionary(&self.p.dictionaries[&site][0], syn);
                let method = self.add(
                    syn,
                    Kind::Select(
                        dict,
                        Field::Method("Fractional".into(), "fromRational".into()),
                    ),
                );
                let raw = self.add(syn, Kind::Rational(n.clone()));
                self.app(o, method, vec![raw])
            }
            TExpr::StringLit(s) => self.add(o, Kind::Lit(Literal::String(s.clone()))),
            TExpr::Unit => self.add(o, Kind::Lit(Literal::Unit)),
            TExpr::Hole => unreachable!("checked program contains a hole"),
            TExpr::Var(_) | TExpr::Ctor(_) => self.reference(site, o),
            TExpr::App(f, x) => {
                let f = self.expr(f);
                let x = self.expr(x);
                self.app(o, f, vec![x])
            }
            TExpr::BinOp(_, a, b, _) => {
                let f = self.reference(site, o);
                let a = self.expr(a);
                let b = self.expr(b);
                self.app(syn, f, vec![a, b])
            }
            TExpr::Section(side, _, x, _) => {
                let f = self.reference(site, o);
                let x = self.expr(x);
                match side {
                    SectionSide::Left => self.app(syn, f, vec![x]),
                    // `let e = x in \left -> f left e`: every call of the
                    // section shares one evaluation of its operand.
                    SectionSide::Right => {
                        let (operand, left) = (self.fresh(), self.fresh());
                        let args = [left, operand].map(|id| self.add(syn, Kind::Local(id)));
                        let body = self.app(syn, f, args.to_vec());
                        let lambda = self.add(syn, Kind::Lam(left, body));
                        self.add(syn, Kind::Let(vec![(operand, x)], lambda))
                    }
                }
            }
            TExpr::Negate(x, _) => {
                let f = self.reference(site, o);
                let x = self.expr(x);
                self.app(syn, f, vec![x])
            }
            TExpr::Lambda(ps, b) => {
                let mut b = self.expr(b);
                for (i, p) in ps.iter().enumerate().rev() {
                    b = self.lambda(p, b, if i == 0 { o } else { syn });
                }
                b
            }
            TExpr::If(c, t, f) => {
                let c = self.expr(c);
                let t = self.expr(t);
                let f = self.expr(f);
                self.add(
                    o,
                    Kind::Case(
                        c,
                        vec![
                            (Pattern::Ctor(prelude("True"), vec![]), t),
                            (Pattern::Ctor(prelude("False"), vec![]), f),
                        ],
                    ),
                )
            }
            TExpr::Let(bs, b) => {
                let b = self.expr(b);
                self.lets(bs, b, o)
            }
            TExpr::Case(x, arms) => {
                let x = self.expr(x);
                let arms = arms
                    .iter()
                    .map(|(p, e)| (self.pattern(p), self.expr(e)))
                    .collect();
                self.add(o, Kind::Case(x, arms))
            }
            TExpr::Do(stmts, b) => {
                let mut body = self.expr(b);
                for (i, s) in stmts.iter().enumerate().rev() {
                    body = match s {
                        TDoStmt::Let(bs) => self.lets(bs, body, syn),
                        TDoStmt::Bind(p, x, _) => {
                            let bind = self.reference(
                                EvidenceSite::DoBind {
                                    block: e.id,
                                    statement: i,
                                },
                                syn,
                            );
                            let x = self.expr(x);
                            let cont = self.lambda(p, body, syn);
                            self.app(syn, bind, vec![x, cont])
                        }
                        TDoStmt::Expr(x, _) => {
                            let bind = self.reference(
                                EvidenceSite::DoBind {
                                    block: e.id,
                                    statement: i,
                                },
                                syn,
                            );
                            let x = self.expr(x);
                            let ignored = self.fresh();
                            let cont = self.add(syn, Kind::Lam(ignored, body));
                            self.app(syn, bind, vec![x, cont])
                        }
                    }
                }
                // A one-element let preserves the do node's primary origin.
                self.add(o, Kind::Let(vec![], body))
            }
            TExpr::List(xs) => {
                let mut tail = self.add(syn, Kind::Ctor(prelude("[]"), 0));
                for x in xs.iter().rev() {
                    let head = self.expr(x);
                    let cons = self.add(syn, Kind::Ctor(prelude(":"), 2));
                    tail = self.app(syn, cons, vec![head, tail]);
                }
                self.add(o, Kind::Let(vec![], tail))
            }
            TExpr::Tuple(xs) => {
                let xs = xs.iter().map(|x| self.expr(x)).collect();
                self.add(o, Kind::Tuple(xs))
            }
            TExpr::Record(ctor, fs) => {
                let names = self.field_names(ctor);
                let args: Vec<ExprId> = names
                    .iter()
                    .map(|name| {
                        let (_, x) = fs.iter().find(|(field, _)| field == name).unwrap();
                        self.expr(x)
                    })
                    .collect();
                let ctor = Kind::Ctor(self.p.qualify(ctor).unwrap(), names.len());
                // A record with no fields is the bare constructor.
                if args.is_empty() {
                    self.add(o, ctor)
                } else {
                    let ctor = self.add(syn, ctor);
                    self.add(o, Kind::App(ctor, args))
                }
            }
            TExpr::RecordUpdate(x, fs) => {
                let (ctor, names) = self.record_of(e);
                let value = self.expr(x);
                let updates: Vec<_> = fs.iter().map(|(n, x)| (n, self.expr(x))).collect();
                self.open_record(o, value, ctor.clone(), names.len(), |l, locals| {
                    let args = names
                        .iter()
                        .zip(locals)
                        .map(|(name, local)| match updates.iter().find(|(n, _)| *n == name) {
                            Some((_, update)) => *update,
                            None => l.add(syn, Kind::Local(*local)),
                        })
                        .collect();
                    let ctor = l.add(syn, Kind::Ctor(ctor, names.len()));
                    l.app(syn, ctor, args)
                })
            }
            TExpr::FieldAccess(x, n) => {
                let (ctor, names) = self.record_of(x);
                let value = self.expr(x);
                let index = names.iter().position(|name| name == n).unwrap();
                self.open_record(o, value, ctor, names.len(), |l, locals| {
                    l.add(syn, Kind::Local(locals[index]))
                })
            }
            TExpr::Annotated(_, x) => {
                let x = self.expr(x);
                self.add(o, Kind::Let(vec![], x))
            }
        }
    }
    fn module(&mut self) {
        for d in &self.p.definitions {
            let body = self.definition(d);
            let name = self.p.bindings[&d.binding].global.clone().unwrap();
            self.out.globals.insert(Global::Value(name), body);
        }
        for d in &self.p.defaults {
            let body = self.definition(&d.definition);
            let name = self.p.bindings[&d.definition.binding].name.clone();
            self.out
                .globals
                .insert(Global::Default(d.interface.clone(), name), body);
        }
        for (i, d) in self.p.canonical.decls.iter().enumerate() {
            let o = self.origin(self.p.declaration_nodes[i]).synthetic();
            match &d.node {
                CDecl::Primitive(name, _) => {
                    let k = if name == ":" {
                        Kind::Ctor(prelude(":"), 2)
                    } else {
                        Kind::Prim(name.clone())
                    };
                    let e = self.add(o, k);
                    self.out.globals.insert(
                        Global::Value(GlobalName {
                            module: self.p.canonical.name.clone(),
                            name: name.clone(),
                        }),
                        e,
                    );
                }
                // A data instance's constructors are ordinary constructors.
                node if node.constructors().is_some() => {
                    for (name, args) in node.constructors().unwrap().variants {
                        let name = GlobalName {
                            module: self.p.canonical.name.clone(),
                            name: name.clone(),
                        };
                        let e = self.add(o, Kind::Ctor(name.clone(), args.len()));
                        self.out.globals.insert(Global::Value(name), e);
                    }
                }
                _ => {}
            }
        }
        for inst in &self.p.instances {
            let o = self
                .origin(self.p.declaration_nodes[inst.declaration])
                .synthetic();
            let mut fields = Vec::new();
            let self_id = self.fresh();
            let interface = knot_canonical::prelude::prelude()
                .interfaces
                .iter()
                .find(|i| i.name == inst.interface)
                .unwrap();
            let methods = &interface.methods;
            for (name, _) in methods {
                let body = if let Some(d) = inst
                    .methods
                    .iter()
                    .find(|d| self.p.bindings[&d.binding].name == *name)
                {
                    self.definition(d)
                } else if inst.derived
                    && matches!(
                        name.as_str(),
                        "==" | "compare" | "showsPrec" | "<>" | "mempty" | "default"
                    )
                {
                    self.derived_method(inst, name, o)
                } else if let (Some(fieldwise), "fits" | "materialize" | "combine") =
                    (&inst.fieldwise, name.as_str())
                {
                    self.fieldwise_method(fieldwise, name, o)
                } else {
                    let f = self.add(
                        o,
                        Kind::Global(Global::Default(inst.interface.clone(), name.clone())),
                    );
                    let this = self.add(o, Kind::Local(self_id));
                    self.app(o, f, vec![this])
                };
                fields.push((Field::Method(inst.interface.clone(), name.clone()), body));
            }
            for (iface, d) in &inst.superclasses {
                let d = self.dictionary(d, o);
                fields.push((Field::Super(iface.clone()), d));
            }
            let dict = self.add(o, Kind::Dict(fields));
            let this = self.add(o, Kind::Local(self_id));
            let body = self.add(o, Kind::Let(vec![(self_id, dict)], this));
            let args = inst.context.iter().map(|p| self.param(p.id)).collect();
            let body = self.lambdas(o, args, body);
            self.out.globals.insert(
                Global::Instance(inst.interface.clone(), inst.head.clone()),
                body,
            );
        }
    }
}
