//! The Canonical AST: mirrors `knot_syntax::ast` shape-for-shape, except every
//! name-carrying leaf (`Var`, `Ctor`, a type's `Named`) has been resolved to a
//! `Ref` explaining *where that name comes from*, rather than a bare string that
//! might not even exist. Infix chains are grouped by fixity here too
//! (`resolve::operator`), so every `BinOp` is a single, already-nested
//! application of a resolved operator. This stage is scope resolution only,
//! not type checking (see crate root docs).

use knot_syntax::ast::decl::{Exports, Import};
use knot_syntax::ast::expr::SectionSide;
use knot_syntax::ast::pattern::PatternLiteral;
use knot_syntax::span::Spanned;
use std::sync::Arc;

/// Where a resolved name actually comes from. Local variable *names* are kept
/// as plain strings rather than uniquified/de-Bruijn-indexed — this stage's job
/// is to confirm every name resolves somewhere and record which case it was,
/// not to rename anything (a future stage can add uniquification if a specific
/// later need, e.g. the node-identity hash, ever requires it).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ref {
    /// Bound by an enclosing lambda param, `let`, `case` pattern, or do-bind.
    Local(String),
    /// A function/type/constructor defined at this module's own top level.
    TopLevel(String),
    /// Brought in from another module, either via qualification (`List.map`)
    /// or unqualified — `module` is the real dotted path, already
    /// resolved through any `as` alias.
    Imported { module: Vec<String>, name: String },
    /// Provided by the always-in-scope prelude (built-in types, constructors,
    /// and closed-interface methods) — see `prelude.rs`. Never needs an import.
    Builtin(String),
    /// Resolution failed (unbound, ambiguous, unknown qualifier, ...) — an
    /// error has already been recorded against this name. Exists purely so
    /// resolution can keep walking the rest of the tree and collect every
    /// error in one pass instead of stopping at the first, rather than as a
    /// value any later stage should ever treat as legitimate.
    Unresolved(String),
}

/// A child expression is held in an `Arc`, so cloning a node shares its
/// children, and `==` on two clones of one node compares their children by
/// address before it compares them by value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CExpr {
    IntLit(num_bigint::BigInt),
    FloatLit(knot_syntax::decimal::DecimalLiteral),
    StringLit(String),
    Unit,
    Var(Ref),
    Ctor(Ref),
    Hole,
    Lambda(Vec<Spanned<CPattern>>, Arc<Spanned<CExpr>>),
    App(Arc<Spanned<CExpr>>, Arc<Spanned<CExpr>>),
    /// `f @Int @(Maybe a)`. A variable of a type argument whose name starts
    /// with `_` is a wildcard, `_0` for the first one of the type argument;
    /// every other variable is in scope.
    TypeApp(Arc<Spanned<CExpr>>, Vec<Spanned<CType>>),
    /// `l op r`, with `op` resolved like any other value name (a builtin
    /// operator, a user-defined one, or a backticked function). Kept apart
    /// from `App` because it was written infix; it means `op l r`. A bare
    /// `(op)` needs no such variant: it is just `Var`.
    BinOp(Ref, Arc<Spanned<CExpr>>, Arc<Spanned<CExpr>>),
    /// `(e op)` or `(op e)`, kept as written; `knot-core` lowers it. The
    /// operand is already grouped, and resolution has checked that it binds
    /// tighter than the operator.
    Section(SectionSide, Ref, Arc<Spanned<CExpr>>),
    Negate(Arc<Spanned<CExpr>>),
    If(
        Arc<Spanned<CExpr>>,
        Arc<Spanned<CExpr>>,
        Arc<Spanned<CExpr>>,
    ),
    Let(
        Vec<(Spanned<CPattern>, Spanned<CExpr>)>,
        Arc<Spanned<CExpr>>,
    ),
    Case(
        Arc<Spanned<CExpr>>,
        Vec<(Spanned<CPattern>, Spanned<CExpr>)>,
    ),
    Do(Vec<CDoStmt>, Arc<Spanned<CExpr>>),
    List(Vec<Spanned<CExpr>>),
    Tuple(Vec<Spanned<CExpr>>),
    /// `Point { x = 1.0, y = 2.0 }`, fields in source order. Every declared
    /// field is present exactly once.
    Record(Ref, Vec<(String, Spanned<CExpr>)>),
    /// `r { x = 1.0 }`. A nested `r { a.b = v }` is already rewritten to
    /// `r { a = r.a { b = v } }`, whose inner update has the span of
    /// `a.b = v` and whose `r.a` has the span of `r`.
    RecordUpdate(Arc<Spanned<CExpr>>, Vec<(String, Spanned<CExpr>)>),
    FieldAccess(Arc<Spanned<CExpr>>, String),
    Annotated(Vec<CAnnotation>, Arc<Spanned<CExpr>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CDoStmt {
    Let(Vec<(Spanned<CPattern>, Spanned<CExpr>)>),
    Bind(Spanned<CPattern>, Spanned<CExpr>),
    Expr(Spanned<CExpr>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CAnnotation {
    pub key: String,
    pub value: Spanned<CExpr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CPattern {
    Wildcard(Option<String>),
    Var(String),
    Literal(PatternLiteral),
    /// Arity against the constructor's declared field count is already checked
    /// during resolution (see `resolve::pattern`) — by the time a `CPattern`
    /// exists, `Vec<Spanned<CPattern>>`'s length is known-correct.
    Ctor(Ref, Vec<Spanned<CPattern>>),
    Tuple(Vec<Spanned<CPattern>>),
    Cons(Box<Spanned<CPattern>>, Box<Spanned<CPattern>>),
    Nil,
    /// `Point { x, y }` — see `knot_syntax::ast::pattern::Pattern::Record`.
    /// Each name is a declared field of the constructor and binds a variable
    /// of the same name.
    Record(Ref, Vec<String>),
    As(Box<Spanned<CPattern>>, String),
    Unit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CType {
    Named(Ref, Vec<CType>),
    Var(String),
    /// `f a`, `f a b` — a constructor-*variable* application (spec §10.5),
    /// only ever meaningful for a variable a signature's own constraint
    /// list gives a constructor interface (`Functor f`). The head is a bare `String`, not
    /// a `Ref` — unlike `Named`'s head, it's never resolved against
    /// anything (no lookup makes sense for an ordinary type variable name),
    /// exactly like `Var`'s own head.
    VarApp(String, Vec<CType>),
    Fn(Box<CType>, Box<CType>),
    Tuple(Vec<CType>),
    Unit,
}

/// `interface` stays a plain `String`, not a `Ref` — interfaces are never
/// qualified or imported (the closed built-in set is always in scope by name),
/// so the only thing to check is membership in that set, done once during
/// resolution rather than carried around as a resolved reference afterward.
///
/// `args` holds one type per parameter of the interface. A signature's context
/// takes type variables only; an instance context also takes a type
/// constructor applied to types (spec §10.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CConstraint {
    pub interface: String,
    pub args: Vec<CType>,
}

impl CConstraint {
    /// The constraint `interface v1 v2 ...` on the type variables `vars`.
    pub fn on_vars(interface: &str, vars: &[String]) -> Self {
        CConstraint {
            interface: interface.to_string(),
            args: vars.iter().cloned().map(CType::Var).collect(),
        }
    }

    /// The name of the type variable at each argument, or `None` for an
    /// argument that is not a bare type variable.
    pub fn var_names(&self) -> Vec<Option<&str>> {
        self.args
            .iter()
            .map(|a| match a {
                CType::Var(v) => Some(v.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Every type variable the arguments mention, with repetitions.
    pub fn mentioned_vars(&self) -> Vec<&str> {
        fn collect<'a>(ty: &'a CType, out: &mut Vec<&'a str>) {
            match ty {
                CType::Var(v) => out.push(v),
                CType::VarApp(v, args) => {
                    out.push(v);
                    args.iter().for_each(|a| collect(a, out));
                }
                CType::Named(_, args) | CType::Tuple(args) => {
                    args.iter().for_each(|a| collect(a, out))
                }
                CType::Fn(a, b) => {
                    collect(a, out);
                    collect(b, out);
                }
                CType::Unit => {}
            }
        }
        let mut out = Vec::new();
        self.args.iter().for_each(|a| collect(a, &mut out));
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CTypeSignature {
    /// The type variables in the order in which type arguments give them. See
    /// `knot_syntax::ast::ty::TypeSignature::quantified_vars`.
    pub vars: Vec<String>,
    pub constraints: Vec<CConstraint>,
    pub ty: CType,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CFnDef {
    pub name: String,
    pub signature: Option<Spanned<CTypeSignature>>,
    pub params: Vec<Spanned<CPattern>>,
    pub body: Spanned<CExpr>,
    pub annotations: Vec<CAnnotation>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CInstanceDecl {
    pub interface: String,
    pub constraints: Vec<CConstraint>,
    pub targets: Vec<CType>,
    pub methods: Vec<CFnDef>,
}

/// See `knot_syntax::ast::decl::InterfaceDecl`; only a library module has
/// one.
#[derive(Debug, Clone, PartialEq)]
pub struct CInterfaceDecl {
    pub name: String,
    pub vars: Vec<String>,
    pub superclasses: Vec<CConstraint>,
    pub methods: Vec<(String, Spanned<CTypeSignature>)>,
    pub defaults: Vec<CFnDef>,
}

/// A data instance (`data instance F (T a) = Con a`): the constructors of a
/// data family at one head. See `knot_syntax::ast::decl::DataInstanceDecl`.
#[derive(Debug, Clone, PartialEq)]
pub struct CDataInstance {
    /// The data family. Name resolution does not check that the type is one;
    /// `knot-checker` does.
    pub family: Ref,
    /// The head: one type per parameter of the family.
    pub args: Vec<CType>,
    pub variants: Vec<(String, Vec<CType>)>,
    /// The field names of a record instance's first constructor. An instance
    /// that the compiler generates for a record has a second constructor,
    /// which has no fields.
    pub fields: Option<Vec<String>>,
}

impl CDataInstance {
    /// The type variables of the head, in order of first appearance.
    pub fn params(&self) -> Vec<String> {
        fn collect(ty: &CType, out: &mut Vec<String>) {
            match ty {
                CType::Var(v) => {
                    if !out.contains(v) {
                        out.push(v.clone());
                    }
                }
                CType::VarApp(v, args) => {
                    if !out.contains(v) {
                        out.push(v.clone());
                    }
                    args.iter().for_each(|a| collect(a, out));
                }
                CType::Named(_, args) | CType::Tuple(args) => {
                    args.iter().for_each(|a| collect(a, out))
                }
                CType::Fn(a, b) => {
                    collect(a, out);
                    collect(b, out);
                }
                CType::Unit => {}
            }
        }
        let mut params = Vec::new();
        self.args.iter().for_each(|a| collect(a, &mut params));
        params
    }

    /// The type every constructor of the instance builds: the family applied
    /// to the head.
    pub fn result(&self) -> CType {
        CType::Named(self.family.clone(), self.args.clone())
    }
}

/// The constructors one declaration makes.
pub struct Constructors<'a> {
    /// Each constructor's name and argument types.
    pub variants: &'a [(String, Vec<CType>)],
    /// The field names of a record's single constructor.
    pub fields: Option<&'a [String]>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CDecl {
    Fn(CFnDef),
    TypeAlias(String, Vec<String>, CType),
    /// Name, type params, variants, and derived interfaces (mirrors
    /// `knot_syntax::ast::decl::Decl::TypeDecl` — see its own doc comment).
    /// Each name here is already confirmed to be a real, known interface
    /// (`UnknownInterface` reported otherwise, same as an instance's own
    /// constraint list); whether the ADT's own shape actually qualifies for
    /// it is a `knot-checker` policy question, not checked here.
    /// The last field holds a record's field names in declaration order.
    TypeDecl(
        String,
        Vec<String>,
        Vec<(String, Vec<CType>)>,
        Vec<String>,
        Option<Vec<String>>,
    ),
    /// `data family F a b`: the family's name and type parameters.
    DataFamily(String, Vec<String>),
    DataInstance(CDataInstance),
    Instance(CInstanceDecl),
    Interface(CInterfaceDecl),
    /// A value the runtime provides: a signature with no definition.
    Primitive(String, Spanned<CTypeSignature>),
}

impl CDecl {
    /// The constructors of a `data` declaration or a data instance; `None` for
    /// every other declaration. A consumer that only needs constructor names,
    /// arities and field names reads both kinds through this function.
    pub fn constructors(&self) -> Option<Constructors<'_>> {
        match self {
            CDecl::TypeDecl(_, _, variants, _, fields) => Some(Constructors {
                variants,
                fields: fields.as_deref(),
            }),
            CDecl::DataInstance(instance) => Some(Constructors {
                variants: &instance.variants,
                fields: instance.fields.as_deref(),
            }),
            _ => None,
        }
    }
}

/// `imports`/`exports` are carried over verbatim from the source module —
/// they're bookkeeping consumed while building the `Env` (see `env.rs`), not
/// something with names left to resolve on the `CModule` itself.
#[derive(Debug, Clone, PartialEq)]
pub struct CModule {
    pub name: Vec<String>,
    pub exports: Exports,
    pub imports: Vec<Import>,
    /// The declarations of the source, in source order. The module of one
    /// unit of the derived data family (`crate::derived`) holds the two
    /// declarations that the compiler generated instead.
    pub decls: Vec<Spanned<CDecl>>,
    /// The data types of the module that have an instance of the derived
    /// data family, and the reason for each one that has none.
    pub requests: std::sync::Arc<crate::derived::Requests>,
}

impl CType {
    /// Appends the type variables of the type to `out`, in the order of their
    /// first use, without the ones that `out` already holds.
    pub fn collect_vars(&self, out: &mut Vec<String>) {
        let mut add = |name: &String| {
            if !out.contains(name) {
                out.push(name.clone());
            }
        };
        match self {
            CType::Var(name) => add(name),
            CType::VarApp(name, args) => {
                add(name);
                args.iter().for_each(|a| a.collect_vars(out));
            }
            CType::Named(_, args) | CType::Tuple(args) => {
                args.iter().for_each(|a| a.collect_vars(out));
            }
            CType::Fn(a, b) => {
                a.collect_vars(out);
                b.collect_vars(out);
            }
            CType::Unit => {}
        }
    }
}

/// Calls `f` on `expr` and on every expression in it, other than the values of
/// annotations.
pub fn walk<'a>(expr: &'a Spanned<CExpr>, f: &mut dyn FnMut(&'a Spanned<CExpr>)) {
    f(expr);
    match &expr.node {
        CExpr::App(a, b) | CExpr::BinOp(_, a, b) => {
            walk(a, f);
            walk(b, f);
        }
        CExpr::Lambda(_, e)
        | CExpr::Negate(e)
        | CExpr::Section(_, _, e)
        | CExpr::FieldAccess(e, _)
        | CExpr::Annotated(_, e)
        | CExpr::TypeApp(e, _) => walk(e, f),
        CExpr::If(a, b, c) => {
            walk(a, f);
            walk(b, f);
            walk(c, f);
        }
        CExpr::Let(bindings, body) => {
            bindings.iter().for_each(|(_, e)| walk(e, f));
            walk(body, f);
        }
        CExpr::Case(value, arms) => {
            walk(value, f);
            arms.iter().for_each(|(_, e)| walk(e, f));
        }
        CExpr::Do(statements, result) => {
            for statement in statements {
                match statement {
                    CDoStmt::Bind(_, e) | CDoStmt::Expr(e) => walk(e, f),
                    CDoStmt::Let(bindings) => bindings.iter().for_each(|(_, e)| walk(e, f)),
                }
            }
            walk(result, f);
        }
        CExpr::List(es) | CExpr::Tuple(es) => es.iter().for_each(|e| walk(e, f)),
        CExpr::Record(_, fields) => fields.iter().for_each(|(_, e)| walk(e, f)),
        CExpr::RecordUpdate(base, fields) => {
            walk(base, f);
            fields.iter().for_each(|(_, e)| walk(e, f));
        }
        CExpr::Var(_)
        | CExpr::Ctor(_)
        | CExpr::IntLit(_)
        | CExpr::FloatLit(_)
        | CExpr::StringLit(_)
        | CExpr::Unit
        | CExpr::Hole => {}
    }
}

impl CExpr {
    /// The expression without its type arguments: `f` for `f @Int`.
    pub fn without_type_arguments(&self) -> &CExpr {
        match self {
            CExpr::TypeApp(head, _) => &head.node,
            other => other,
        }
    }
}
