use crate::ast::Name;

#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    /// `Int`, `List a`, `Map k v`, `Maybe a`, ...
    Named(Name, Vec<Type>),
    Var(String),
    /// `f a`, `f a b` — a type application headed by a lowercase type
    /// *variable* rather than a fixed name, e.g. `Collection f => f a -> f
    /// b` (spec §10.5). Named to match `knot-checker::ty::Structure::
    /// VarApp`, the shape this eventually becomes once the variable is
    /// pinned to a concrete constructor — see that type's own doc comment.
    /// Only ever meaningful for a variable a signature's own constraint
    /// list gives `Collection`/`Context` (the only two interfaces with
    /// constructor-shaped methods); nothing here enforces that yet, since
    /// using an unconstrained or wrongly-constrained one simply has no way
    /// to ever resolve any obligation the body places on it.
    VarApp(String, Vec<Type>),
    Fn(Box<Type>, Box<Type>),
    /// Fixed arity, with at least two elements and no language-level maximum.
    Tuple(Vec<Type>),
    Unit,
}

/// A constraint of a context: `Ord a` in `Ord a => a -> a -> a`, or
/// `Constriction (Sensitivity a) a` in an instance context. A signature's
/// context takes type variables only; an instance context also takes a type
/// constructor applied to types (spec §10.7).
#[derive(Debug, Clone, PartialEq)]
pub struct Constraint {
    pub interface: String,
    /// One type per parameter of the interface.
    pub args: Vec<Type>,
}

impl Constraint {
    /// The constraint `interface v1 v2 ...` on the type variables `vars`.
    pub fn on_vars(interface: &str, vars: &[String]) -> Self {
        Constraint {
            interface: interface.to_string(),
            args: vars.iter().cloned().map(Type::Var).collect(),
        }
    }
}

/// A full `::` signature: an optional constraint list plus the type itself.
/// Constraints only ever appear as this prefix list before `=>` — they're a property
/// of the signature, not of `Type` itself, so `Type` stays unconstrained-only.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeSignature {
    /// The variables of a `forall a b.` in front of the signature. They are in
    /// scope in the types that the body writes, as with GHC's
    /// `ScopedTypeVariables`. `None` where the signature has no `forall`.
    pub forall: Option<Vec<String>>,
    pub constraints: Vec<Constraint>,
    pub ty: Type,
}

impl Type {
    /// Appends the type variables of the type to `out`, in the order of their
    /// first use, without the ones that `out` already holds.
    pub fn collect_vars(&self, out: &mut Vec<String>) {
        let mut add = |name: &String| {
            if !out.contains(name) {
                out.push(name.clone());
            }
        };
        match self {
            Type::Var(name) => add(name),
            Type::VarApp(name, args) => {
                add(name);
                args.iter().for_each(|a| a.collect_vars(out));
            }
            Type::Named(_, args) | Type::Tuple(args) => {
                args.iter().for_each(|a| a.collect_vars(out));
            }
            Type::Fn(a, b) => {
                a.collect_vars(out);
                b.collect_vars(out);
            }
            Type::Unit => {}
        }
    }
}

impl TypeSignature {
    /// The type variables of the signature in the order in which type
    /// arguments give them (`f @Int @Bool`): the order of the `forall`, or
    /// else of their first use, with the context before the type, as in GHC.
    pub fn quantified_vars(&self) -> Vec<String> {
        if let Some(vars) = &self.forall {
            return vars.clone();
        }
        let mut out = Vec::new();
        for constraint in &self.constraints {
            constraint.args.iter().for_each(|a| a.collect_vars(&mut out));
        }
        self.ty.collect_vars(&mut out);
        out
    }
}
