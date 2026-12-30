//! First-order, non-overlapping instance patterns for multi-parameter
//! interfaces. Selection matches all arguments without binding caller types.
use crate::{
    error::TypeErrorKind,
    predicate,
    ty::Structure,
    unify::unify,
    var::{Substitution, TypeVarId},
};
use knot_canonical::ast::{CConstraint, CType, Ref};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationInstance {
    pub targets: Vec<CType>,
    pub context: Vec<CConstraint>,
}

/// Source-order contexts for relations; preserve the established positional
/// order for unary dictionaries (including their derived counterparts).
pub fn ordered_context(targets: &[CType], constraints: &[CConstraint]) -> Vec<CConstraint> {
    let mut result = constraints.to_vec();
    if let [CType::Named(_, args)] = targets {
        result.sort_by_key(|c| {
            args.iter()
                .position(|a| matches!(a, CType::Var(n) if c.args.first() == Some(&CType::Var(n.clone()))))
                .unwrap_or(usize::MAX)
        });
    }
    let mut unique = Vec::new();
    for constraint in result {
        if !unique.contains(&constraint) {
            unique.push(constraint);
        }
    }
    unique
}

/// Binary dictionaries are owned by the declaring module, with an alpha-
/// normalized pattern as their name. Importing them preserves that identity;
/// neither declaration order nor type-variable spelling changes it.
///
/// A unary instance on a nominal type applied to type variables is named by
/// that type alone. A unary instance on a data family application
/// (`Eq (F Int)`) has a head with a constructor in it, and gets a pattern name
/// as a binary instance does: one family has an instance per head.
///
/// The class instance that the compiler generates for a data type's instance
/// of the derived data family has the name that
/// `knot_canonical::derived::dictionary_name` gives it, which says which
/// type it is for.
pub fn dictionary_head(interface: &str, targets: &[CType]) -> Ref {
    if let Some(name) = knot_canonical::derived::dictionary_name(interface, targets) {
        return Ref::TopLevel(name);
    }
    if let [CType::Named(head, args)] = targets {
        if args.iter().all(|a| matches!(a, CType::Var(_))) {
            return head.clone();
        }
    }
    fn normalized(ty: &CType, vars: &mut HashMap<String, String>) -> CType {
        match ty {
            CType::Var(v) => {
                let next = vars.len().to_string();
                CType::Var(vars.entry(v.clone()).or_insert(next).clone())
            }
            CType::Named(r, args) => CType::Named(
                r.clone(),
                args.iter().map(|a| normalized(a, vars)).collect(),
            ),
            CType::Tuple(args) => {
                CType::Tuple(args.iter().map(|a| normalized(a, vars)).collect())
            }
            CType::Fn(from, to) => CType::Fn(
                Box::new(normalized(from, vars)),
                Box::new(normalized(to, vars)),
            ),
            other => other.clone(), // invalid patterns are diagnosed before export
        }
    }
    let mut vars = HashMap::new();
    let patterns = targets
        .iter()
        .map(|t| normalized(t, &mut vars))
        .collect::<Vec<_>>();
    Ref::TopLevel(format!("$instance:{interface}:{patterns:?}"))
}

/// `is_family` says which types are data families. A tuple, a function type
/// or `()` is a pattern only as an argument of one (`Eq (F (a, b))`): a data instance can
/// have that head, and no structural instance is for a family application.
pub fn validate(
    targets: &[CType],
    context: &[CConstraint],
    is_family: &dyn Fn(&Ref) -> bool,
) -> Result<(), TypeErrorKind> {
    fn scan(
        ty: &CType,
        vars: &mut HashMap<String, usize>,
        structural: bool,
        is_family: &dyn Fn(&Ref) -> bool,
    ) -> Option<usize> {
        match ty {
            CType::Var(v) => {
                *vars.entry(v.clone()).or_default() += 1;
                Some(1)
            }
            CType::Named(r, args) => {
                let family = is_family(r);
                let sizes = args
                    .iter()
                    .map(|a| scan(a, vars, family, is_family))
                    .collect::<Option<Vec<_>>>()?;
                Some(1 + sizes.into_iter().sum::<usize>())
            }
            CType::Tuple(args) if structural => {
                let sizes = args
                    .iter()
                    .map(|a| scan(a, vars, false, is_family))
                    .collect::<Option<Vec<_>>>()?;
                Some(1 + sizes.into_iter().sum::<usize>())
            }
            CType::Fn(from, to) if structural => {
                let from = scan(from, vars, false, is_family)?;
                Some(1 + from + scan(to, vars, false, is_family)?)
            }
            CType::Unit if structural => Some(1),
            _ => None,
        }
    }
    let bad = |reason: &str| TypeErrorKind::UnsupportedInstanceHead {
        reason: reason.into(),
    };
    let mut vars = HashMap::new();
    let size = targets.iter().map(|t| scan(t, &mut vars, false, is_family)).collect::<Option<Vec<_>>>()
        .ok_or_else(|| bad("relation instance patterns must use type variables and nominal constructors; custom structural and higher-kinded patterns are unsupported"))?
        .into_iter().sum::<usize>();
    for c in context {
        // A context argument is a first-order pattern, as a head argument is.
        let mut counts = HashMap::new();
        let context_size = c
            .args
            .iter()
            .map(|a| scan(a, &mut counts, false, is_family))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| bad("an instance context argument must be a type variable or a nominal constructor applied to such arguments"))?
            .into_iter()
            .sum::<usize>();
        if counts
            .iter()
            .any(|(v, n)| vars.get(v).is_none_or(|m| n > m))
            || context_size >= size
        {
            return Err(bad("instance contexts must be smaller than the head, and may not introduce or repeat variables more often than the head (to keep instance resolution terminating)"));
        }
    }
    Ok(())
}

fn build(sub: &mut Substitution, ty: &CType, vars: &mut HashMap<String, TypeVarId>) -> TypeVarId {
    match ty {
        CType::Var(v) => *vars.entry(v.clone()).or_insert_with(|| sub.fresh_unbound()),
        CType::Named(r, args) => {
            let args = args.iter().map(|a| build(sub, a, vars)).collect();
            sub.fresh_bound(Structure::App(r.clone(), args))
        }
        CType::Tuple(args) => {
            let args = args.iter().map(|a| build(sub, a, vars)).collect();
            sub.fresh_bound(Structure::Tuple(args))
        }
        CType::Fn(from, to) => {
            let (from, to) = (build(sub, from, vars), build(sub, to, vars));
            sub.fresh_bound(Structure::Fn(from, to))
        }
        CType::Unit => sub.fresh_bound(Structure::Unit),
        _ => unreachable!("validated first-order instance pattern"),
    }
}

/// The type that the context argument `ty` of an instance is when the
/// instance's head variables stand for `vars`. A variable that the head does
/// not bind never reaches here: `validate` rejects such a context.
pub fn instantiate(
    sub: &mut Substitution,
    ty: &CType,
    vars: &HashMap<String, TypeVarId>,
) -> TypeVarId {
    match ty {
        CType::Var(v) => vars[v],
        CType::Named(r, args) => {
            let args = args.iter().map(|a| instantiate(sub, a, vars)).collect();
            sub.fresh_bound(Structure::App(r.clone(), args))
        }
        CType::Tuple(args) => {
            let args = args.iter().map(|a| instantiate(sub, a, vars)).collect();
            sub.fresh_bound(Structure::Tuple(args))
        }
        CType::Fn(from, to) => {
            let (from, to) = (instantiate(sub, from, vars), instantiate(sub, to, vars));
            sub.fresh_bound(Structure::Fn(from, to))
        }
        CType::Unit => sub.fresh_bound(Structure::Unit),
        _ => unreachable!("validated first-order instance context"),
    }
}

/// True if `a` and `b` have different constructors at the same position, so
/// that no substitution makes them equal. `overlaps` asks this first: it
/// answers for most pairs of instances without building a type.
fn clashes(a: &CType, b: &CType) -> bool {
    match (a, b) {
        (CType::Named(r, xs), CType::Named(s, ys)) => {
            r != s || xs.len() != ys.len() || xs.iter().zip(ys).any(|(x, y)| clashes(x, y))
        }
        (CType::Tuple(xs), CType::Tuple(ys)) => {
            xs.len() != ys.len() || xs.iter().zip(ys).any(|(x, y)| clashes(x, y))
        }
        (CType::Fn(a, b), CType::Fn(c, d)) => clashes(a, c) || clashes(b, d),
        (CType::Unit, CType::Unit) => false,
        (
            CType::Named(..) | CType::Tuple(_) | CType::Fn(..) | CType::Unit,
            CType::Named(..) | CType::Tuple(_) | CType::Fn(..) | CType::Unit,
        ) => true,
        _ => false,
    }
}

/// Existential overlap test with fresh variables on each side and an occurs
/// check. Thus `Constriction t t` and `Constriction (Maybe t) t` are disjoint.
pub fn overlaps(a: &[CType], b: &[CType]) -> bool {
    if a.len() != b.len() || a.iter().zip(b).any(|(a, b)| clashes(a, b)) {
        return false;
    }
    let mut sub = Substitution::new();
    let mut av = HashMap::new();
    let mut bv = HashMap::new();
    let aa = a.iter().map(|t| build(&mut sub, t, &mut av)).collect();
    let bb = b.iter().map(|t| build(&mut sub, t, &mut bv)).collect();
    let aa = predicate::pack(&mut sub, aa);
    let bb = predicate::pack(&mut sub, bb);
    unify(&mut sub, aa, bb).is_ok()
}

/// The constructors at the top of a type, read once from a substitution.
/// `resolve_relation` compares one outline with the head of every instance of
/// an interface, and calls `matches` only on a head that the outline admits.
pub enum Outline {
    Named(Ref, Vec<Outline>),
    Tuple(Vec<Outline>),
    /// A function type, with the outlines of its argument and its result.
    Fn(Vec<Outline>),
    Unit,
    /// A type that only a variable of a head matches: an unsolved variable,
    /// or a type that no head can name.
    Opaque,
    /// A type below the depth that the outline covers.
    Unread,
}

/// The outline of `ty`, down to `depth` constructors.
pub fn outline(sub: &mut Substitution, ty: TypeVarId, depth: usize) -> Outline {
    if depth == 0 {
        return Outline::Unread;
    }
    let head = sub.head_normal(ty);
    let mut below = |args: Vec<TypeVarId>| -> Vec<Outline> {
        args.into_iter().map(|a| outline(sub, a, depth - 1)).collect()
    };
    match head {
        Some(Structure::App(r, args) | Structure::Ctor(r, args)) => Outline::Named(r, below(args)),
        Some(Structure::Tuple(args)) => Outline::Tuple(below(args)),
        Some(Structure::Fn(from, to)) => Outline::Fn(below(vec![from, to])),
        Some(Structure::Unit) => Outline::Unit,
        _ => Outline::Opaque,
    }
}

/// False if `matches` certainly rejects the head argument `pattern` for a
/// type with the outline `ty`.
pub fn admits(pattern: &CType, ty: &Outline) -> bool {
    match (pattern, ty) {
        (_, Outline::Unread) | (CType::Var(_), _) => true,
        (CType::Named(r, ps), Outline::Named(s, args)) => {
            r == s && ps.len() == args.len() && ps.iter().zip(args).all(|(p, a)| admits(p, a))
        }
        (CType::Tuple(ps), Outline::Tuple(args)) => {
            ps.len() == args.len() && ps.iter().zip(args).all(|(p, a)| admits(p, a))
        }
        (CType::Fn(from, to), Outline::Fn(args)) => {
            [from, to].into_iter().zip(args).all(|(p, a)| admits(p, a))
        }
        (CType::Unit, Outline::Unit) => true,
        _ => false,
    }
}

pub fn matches(
    sub: &mut Substitution,
    patterns: &[CType],
    args: &[TypeVarId],
) -> Option<HashMap<String, TypeVarId>> {
    fn go(
        sub: &mut Substitution,
        pattern: &CType,
        ty: TypeVarId,
        vars: &mut HashMap<String, TypeVarId>,
    ) -> bool {
        match pattern {
            CType::Var(v) => match vars.get(v) {
                Some(previous) => predicate::same(sub, *previous, ty),
                None => {
                    vars.insert(v.clone(), ty);
                    true
                }
            },
            CType::Named(r, ps) => match sub.head_normal(ty) {
                Some(Structure::App(s, args) | Structure::Ctor(s, args))
                    if *r == s && ps.len() == args.len() =>
                {
                    ps.iter().zip(args).all(|(p, a)| go(sub, p, a, vars))
                }
                _ => false,
            },
            CType::Tuple(ps) => match sub.head_normal(ty) {
                Some(Structure::Tuple(args)) if ps.len() == args.len() => {
                    ps.iter().zip(args).all(|(p, a)| go(sub, p, a, vars))
                }
                _ => false,
            },
            CType::Fn(from, to) => match sub.head_normal(ty) {
                Some(Structure::Fn(a, b)) => go(sub, from, a, vars) && go(sub, to, b, vars),
                _ => false,
            },
            CType::Unit => matches!(sub.head_normal(ty), Some(Structure::Unit)),
            _ => false,
        }
    }
    let mut vars = HashMap::new();
    (patterns.len() == args.len()
        && patterns
            .iter()
            .zip(args)
            .all(|(p, &a)| go(sub, p, a, &mut vars)))
    .then_some(vars)
}
