//! The expressions of a module whose value is the same in every call.
//!
//! When a pass changes such an expression, its pin holds for every call
//! (`solver_pins.rs`). An expression in a function body has one value for every
//! call when it reads no parameter:
//!
//! | Expression in the body of `f n` | Reads a parameter |
//! | --- | --- |
//! | a literal | no |
//! | `w`, where `let w = 3` binds it | no |
//! | `m`, where `let m = n + 1` binds it | yes |
//! | `a`, where `case n of (a, b)` binds it | yes |
//! | `x + n` inside `\x -> x + n` | yes |
//! | `\x -> x + 1` | no: `x` belongs to the lambda itself |
use knot_canonical::ast::{CDecl, CExpr, CModule, CPattern, Ref};
use knot_syntax::{ast::expr::SectionSide, span::Spanned};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The number of functions around a parameter, its own included. A parameter
/// of a top-level function has the level 1.
type Level = usize;
/// The level of an expression that reads no parameter.
const NONE: Level = Level::MAX;
/// The level of an expression that this module does not look into. It counts
/// as an expression that reads a parameter of every function around it.
const UNKNOWN: Level = 0;

/// The local names that depend on a parameter, each with the lowest level of
/// a parameter that it depends on. A local name that is not in the map
/// depends on no parameter.
type Dependent = BTreeMap<String, Level>;

/// The spans of the expressions in the top-level definitions of a module,
/// each with true if the expression reads no parameter.
pub(super) struct Places(HashMap<(u32, u32), bool>);

impl Places {
    pub(super) fn of(module: &CModule) -> Self {
        let mut places = Self(HashMap::new());
        for decl in &module.decls {
            if let CDecl::Fn(f) = &decl.node {
                places.function(&f.params, &f.body, &Dependent::new(), 0);
            }
        }
        places
    }

    /// Returns true if the expression at `span` has one value for every call.
    /// Returns false for an expression that `Places::of` did not read.
    pub(super) fn same_in_every_call(&self, span: knot_syntax::Span) -> bool {
        self.0
            .get(&(span.start, span.end))
            .copied()
            .unwrap_or(false)
    }

    /// Read the body of a function that `around` functions enclose. Returns
    /// the level of the function itself, which its own parameters do not count
    /// towards.
    fn function(
        &mut self,
        params: &[Spanned<CPattern>],
        body: &Spanned<CExpr>,
        names: &Dependent,
        around: Level,
    ) -> Level {
        if params.is_empty() {
            return self.read(body, names, around);
        }
        let mut names = names.clone();
        for param in params {
            bind(&param.node, around + 1, &mut names);
        }
        let level = self.read(body, &names, around + 1);
        if level <= around {
            level
        } else {
            NONE
        }
    }

    /// Record `e` and the expressions in it. Returns the lowest level of a
    /// parameter that `e` reads.
    fn read(&mut self, e: &Spanned<CExpr>, names: &Dependent, around: Level) -> Level {
        let level = match &e.node {
            CExpr::IntLit(_)
            | CExpr::FloatLit(_)
            | CExpr::StringLit(_)
            | CExpr::Unit
            | CExpr::Ctor(_) => NONE,
            CExpr::Var(name) => local(name, names),
            CExpr::App(a, b) => self.read(a, names, around).min(self.read(b, names, around)),
            CExpr::BinOp(op, a, b) => local(op, names)
                .min(self.read(a, names, around))
                .min(self.read(b, names, around)),
            CExpr::Section(SectionSide::Left | SectionSide::Right, op, a) => {
                local(op, names).min(self.read(a, names, around))
            }
            CExpr::Negate(a)
            | CExpr::Annotated(_, a)
            | CExpr::FieldAccess(a, _)
            | CExpr::TypeApp(a, _) => {
                self.read(a, names, around)
            }
            CExpr::If(a, b, c) => self
                .read(a, names, around)
                .min(self.read(b, names, around))
                .min(self.read(c, names, around)),
            CExpr::List(es) | CExpr::Tuple(es) => self.all(es, names, around),
            CExpr::Record(_, fields) => self.all(fields.iter().map(|(_, e)| e), names, around),
            CExpr::RecordUpdate(base, fields) => self.read(base, names, around).min(self.all(
                fields.iter().map(|(_, e)| e),
                names,
                around,
            )),
            CExpr::Lambda(params, body) => self.function(params, body, names, around),
            CExpr::Case(value, arms) => {
                let matched = self.read(value, names, around);
                let mut level = matched;
                for (pattern, body) in arms {
                    let mut names = names.clone();
                    bind(&pattern.node, matched, &mut names);
                    level = level.min(self.read(body, &names, around));
                }
                level
            }
            CExpr::Let(bindings, body) => {
                // A binding can read its own name or one that a later binding
                // binds. Until that binding is read, count the name as one
                // that depends on the outermost parameter.
                let mut names = names.clone();
                let unread = if around == 0 { NONE } else { 1 };
                for (pattern, _) in bindings {
                    bind(&pattern.node, unread, &mut names);
                }
                let mut level = NONE;
                for (pattern, value) in bindings {
                    let bound = self.read(value, &names, around);
                    bind(&pattern.node, bound, &mut names);
                    level = level.min(bound);
                }
                level.min(self.read(body, &names, around))
            }
            // The engine does not unravel into these.
            CExpr::Do(..) | CExpr::Hole => UNKNOWN,
        };
        // Two expressions can have one span: the update `a = r.a { b = v }`
        // that `r { a.b = v }` stands for repeats the span of `r`.
        self.0
            .entry((e.span.start, e.span.end))
            .and_modify(|same| *same &= level == NONE)
            .or_insert(level == NONE);
        level
    }

    fn all<'e>(
        &mut self,
        es: impl IntoIterator<Item = &'e Spanned<CExpr>>,
        names: &Dependent,
        around: Level,
    ) -> Level {
        es.into_iter()
            .fold(NONE, |level, e| level.min(self.read(e, names, around)))
    }
}

/// The lowest level of a parameter that `name` depends on.
fn local(name: &Ref, names: &Dependent) -> Level {
    match name {
        Ref::Local(name) => names.get(name).copied().unwrap_or(NONE),
        _ => NONE,
    }
}

/// Bind the names of `pattern` to a value that depends on parameters down to
/// `level`. A name that was bound before now stands for this value.
fn bind(pattern: &CPattern, level: Level, names: &mut Dependent) {
    let mut bound = BTreeSet::new();
    super::syntax::bind_names(pattern, &mut bound);
    for name in bound {
        if level == NONE {
            names.remove(&name);
        } else {
            names.insert(name, level);
        }
    }
}
