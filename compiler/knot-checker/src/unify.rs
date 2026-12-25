//! Structural unification over `Structure` — `App`/`Fn`/`Tuple`/`Unit`,
//! constructor variables (`VarApp`/`Ctor`), the occurs check, rigid-variable handling, and level
//! maintenance (see `var.rs`). Interface obligations are not this module's
//! concern; it only answers "can these two types be made equal".

use crate::error::UnifyError;
use crate::ty::Structure;
use crate::var::{Substitution, TypeVarId};

pub fn unify(sub: &mut Substitution, a: TypeVarId, b: TypeVarId) -> Result<(), UnifyError> {
    let (a, b) = (sub.find(a), sub.find(b));
    if a == b {
        return Ok(());
    }
    if sub.is_rigid(a) || sub.is_rigid(b) {
        return unify_rigid(sub, a, b);
    }
    match (sub.resolve_structure(a), sub.resolve_structure(b)) {
        (None, None) => {
            sub.union_unbound(a, b);
            Ok(())
        }
        (None, Some(sb)) => bind(sub, a, sb),
        (Some(sa), None) => bind(sub, b, sa),
        (Some(sa), Some(sb)) => unify_structure(sub, a, b, sa, sb),
    }
}

/// At least one side is rigid and `a != b`. A rigid variable only ever
/// unifies with an unbound flexible variable, and only one that lives at
/// least as deep as the rigid's own signature — linking an outer variable
/// to it would let the signature's type variable escape its scope.
fn unify_rigid(sub: &mut Substitution, a: TypeVarId, b: TypeVarId) -> Result<(), UnifyError> {
    let (rigid, other) = if sub.is_rigid(a) { (a, b) } else { (b, a) };
    if sub.is_rigid(other) || sub.resolve_structure(other).is_some() {
        return Err(UnifyError::Mismatch {
            expected: a,
            actual: b,
        });
    }
    let rigid_level = sub.var_level(rigid).unwrap_or(0);
    let other_level = sub.var_level(other).unwrap_or(0);
    if other_level < rigid_level {
        return Err(UnifyError::RigidEscape { rigid, other });
    }
    sub.link_to(other, rigid);
    Ok(())
}

/// Binds unbound `var` to `structure`, after one walk over the structure
/// that does three jobs: the occurs check, lowering every unbound variable
/// inside to at most `var`'s level, and rejecting a rigid variable from a
/// deeper scope than `var` (it would escape its signature).
fn bind(sub: &mut Substitution, var: TypeVarId, structure: Structure) -> Result<(), UnifyError> {
    let level = sub.var_level(var).unwrap_or(0);
    for child in structure_children(&structure) {
        adjust(sub, var, level, child)?;
    }
    sub.bind(var, structure);
    Ok(())
}

fn adjust(
    sub: &mut Substitution,
    var: TypeVarId,
    level: u32,
    ty: TypeVarId,
) -> Result<(), UnifyError> {
    let root = sub.find(ty);
    if root == var {
        return Err(UnifyError::Occurs { var, in_ty: ty });
    }
    if sub.is_unbound(root) {
        sub.lower_level(root, level);
        return Ok(());
    }
    if sub.is_rigid(root) {
        if sub.var_level(root).unwrap_or(0) > level {
            return Err(UnifyError::RigidEscape {
                rigid: root,
                other: var,
            });
        }
        return Ok(());
    }
    if let Some(structure) = sub.resolve_structure(root) {
        for child in structure_children(&structure) {
            adjust(sub, var, level, child)?;
        }
    }
    Ok(())
}

/// Every type variable a structure directly refers to.
pub(crate) fn structure_children(structure: &Structure) -> Vec<TypeVarId> {
    match structure {
        Structure::App(_, args)
        | Structure::Ctor(_, args)
        | Structure::Tuple(args)
        | Structure::Predicate(args) => args.clone(),
        Structure::Fn(a, b) => vec![*a, *b],
        Structure::Unit => Vec::new(),
        Structure::VarApp(f, args) => {
            let mut children = vec![*f];
            children.extend(args.iter().copied());
            children
        }
    }
}

fn unify_all(
    sub: &mut Substitution,
    xs: Vec<TypeVarId>,
    ys: Vec<TypeVarId>,
) -> Result<(), UnifyError> {
    for (x, y) in xs.into_iter().zip(ys) {
        unify(sub, x, y)?;
    }
    Ok(())
}

fn unify_structure(
    sub: &mut Substitution,
    a: TypeVarId,
    b: TypeVarId,
    sa: Structure,
    sb: Structure,
) -> Result<(), UnifyError> {
    let mismatch = UnifyError::Mismatch {
        expected: a,
        actual: b,
    };
    match (sa, sb) {
        (Structure::Unit, Structure::Unit) => Ok(()),
        (Structure::App(ra, xs), Structure::App(rb, ys))
        | (Structure::Ctor(ra, xs), Structure::Ctor(rb, ys))
        // Named higher-kind arguments in signatures are represented by App;
        // inferred constructor-variable heads use Ctor. Kind checking has
        // already established the application position's kind.
        | (Structure::App(ra, xs), Structure::Ctor(rb, ys))
        | (Structure::Ctor(ra, xs), Structure::App(rb, ys))
            if ra == rb && xs.len() == ys.len() =>
        {
            unify_all(sub, xs, ys)
        }
        (Structure::Fn(a1, r1), Structure::Fn(a2, r2)) => {
            unify(sub, a1, a2)?;
            unify(sub, r1, r2)
        }
        (Structure::Tuple(xs), Structure::Tuple(ys)) | (Structure::Predicate(xs), Structure::Predicate(ys)) if xs.len() == ys.len() => {
            unify_all(sub, xs, ys)
        }
        (Structure::VarApp(fa, xs), Structure::VarApp(fb, ys)) if xs.len() == ys.len() => {
            unify(sub, fa, fb)?;
            unify_all(sub, xs, ys)
        }
        // A constructor variable meeting a concrete application: the
        // variable stands for the head partially applied to the leading
        // arguments, and the trailing ones line up with the `VarApp`'s own.
        (Structure::VarApp(f, xs), Structure::App(r, ys))
        | (Structure::App(r, ys), Structure::VarApp(f, xs))
            if ys.len() >= xs.len() =>
        {
            let split = ys.len() - xs.len();
            let leading = ys[..split].to_vec();
            let trailing = ys[split..].to_vec();
            let ctor = sub.fresh_bound(Structure::Ctor(r, leading));
            unify(sub, f, ctor)?;
            unify_all(sub, xs, trailing)
        }
        _ => Err(mismatch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use knot_canonical::ast::Ref;

    fn app0(sub: &mut Substitution, name: &str) -> TypeVarId {
        sub.fresh_bound(Structure::App(Ref::Builtin(name.to_string()), vec![]))
    }

    fn app1(sub: &mut Substitution, name: &str, arg: TypeVarId) -> TypeVarId {
        sub.fresh_bound(Structure::App(Ref::Builtin(name.to_string()), vec![arg]))
    }

    #[test]
    fn identical_builtin_apps_unify() {
        let mut sub = Substitution::new();
        let a = app0(&mut sub, "Int");
        let b = app0(&mut sub, "Int");
        assert!(unify(&mut sub, a, b).is_ok());
    }

    #[test]
    fn mismatched_builtin_apps_fail() {
        let mut sub = Substitution::new();
        let a = app0(&mut sub, "Int");
        let b = app0(&mut sub, "Float");
        assert!(matches!(
            unify(&mut sub, a, b),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn generic_apps_unify_by_unifying_their_arguments() {
        // List a ~ List Int -- a should resolve to Int.
        let mut sub = Substitution::new();
        let a = sub.fresh_unbound();
        let list_a = app1(&mut sub, "List", a);
        let int_ty = app0(&mut sub, "Int");
        let list_int = app1(&mut sub, "List", int_ty);
        assert!(unify(&mut sub, list_a, list_int).is_ok());
        assert_eq!(sub.resolve_structure(a), sub.resolve_structure(int_ty));
    }

    #[test]
    fn different_heads_fail_even_with_unifiable_args() {
        let mut sub = Substitution::new();
        let a = sub.fresh_unbound();
        let list_a = app1(&mut sub, "List", a);
        let b = sub.fresh_unbound();
        let maybe_b = app1(&mut sub, "Maybe", b);
        assert!(matches!(
            unify(&mut sub, list_a, maybe_b),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn sensitivity_unifies_by_unifying_its_argument_like_any_other_generic() {
        // Per the type-checker plan's "stub Sensitivity" note: Sensitivity a
        // ~ Sensitivity Int unifies (a := Int), with no special-casing beyond
        // the ordinary App rule -- no introspection into `a`'s own shape.
        let mut sub = Substitution::new();
        let a = sub.fresh_unbound();
        let sens_a = app1(&mut sub, "Sensitivity", a);
        let int_ty = app0(&mut sub, "Int");
        let sens_int = app1(&mut sub, "Sensitivity", int_ty);
        assert!(unify(&mut sub, sens_a, sens_int).is_ok());
        assert_eq!(sub.resolve_structure(a), sub.resolve_structure(int_ty));
    }

    #[test]
    fn sensitivity_of_different_concrete_types_do_not_unify() {
        let mut sub = Substitution::new();
        let int_ty = app0(&mut sub, "Int");
        let float_ty = app0(&mut sub, "Float");
        let sens_int = app1(&mut sub, "Sensitivity", int_ty);
        let sens_float = app1(&mut sub, "Sensitivity", float_ty);
        assert!(matches!(
            unify(&mut sub, sens_int, sens_float),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn function_types_unify_argument_and_return_independently() {
        let mut sub = Substitution::new();
        let a1 = sub.fresh_unbound();
        let r1 = sub.fresh_unbound();
        let fn1 = sub.fresh_bound(Structure::Fn(a1, r1));

        let int_ty = app0(&mut sub, "Int");
        let bool_ty = app0(&mut sub, "Bool");
        let fn2 = sub.fresh_bound(Structure::Fn(int_ty, bool_ty));

        assert!(unify(&mut sub, fn1, fn2).is_ok());
        assert_eq!(sub.resolve_structure(a1), sub.resolve_structure(int_ty));
        assert_eq!(sub.resolve_structure(r1), sub.resolve_structure(bool_ty));
    }

    #[test]
    fn mismatched_function_argument_fails() {
        let mut sub = Substitution::new();
        let int_ty = app0(&mut sub, "Int");
        let bool_ty = app0(&mut sub, "Bool");
        let string_ty = app0(&mut sub, "String");
        let fn1 = sub.fresh_bound(Structure::Fn(int_ty, bool_ty));
        let fn2 = sub.fresh_bound(Structure::Fn(string_ty, bool_ty));
        assert!(matches!(
            unify(&mut sub, fn1, fn2),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn tuples_unify_elementwise() {
        let mut sub = Substitution::new();
        let a = sub.fresh_unbound();
        let b = sub.fresh_unbound();
        let t1 = sub.fresh_bound(Structure::Tuple(vec![a, b]));

        let int_ty = app0(&mut sub, "Int");
        let bool_ty = app0(&mut sub, "Bool");
        let t2 = sub.fresh_bound(Structure::Tuple(vec![int_ty, bool_ty]));

        assert!(unify(&mut sub, t1, t2).is_ok());
        assert_eq!(sub.resolve_structure(a), sub.resolve_structure(int_ty));
        assert_eq!(sub.resolve_structure(b), sub.resolve_structure(bool_ty));
    }

    #[test]
    fn mismatched_tuple_arity_fails() {
        let mut sub = Substitution::new();
        let int_ty = app0(&mut sub, "Int");
        let bool_ty = app0(&mut sub, "Bool");
        let pair = sub.fresh_bound(Structure::Tuple(vec![int_ty, bool_ty]));
        let triple = sub.fresh_bound(Structure::Tuple(vec![int_ty, bool_ty, int_ty]));
        assert!(matches!(
            unify(&mut sub, pair, triple),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn ctor_var_pins_to_a_concrete_head_it_meets_and_unifies_arguments() {
        // f a ~ List Int should bind f := List and a := Int, mirroring an
        // ordinary generic App's own argument-unification rule, just with
        // a variable in the head position (spec §10.5, e.g.
        // `map`'s `f`).
        let mut sub = Substitution::new();
        let f = sub.fresh_unbound();
        let a = sub.fresh_unbound();
        let fa = sub.fresh_bound(Structure::VarApp(f, vec![a]));
        let int_ty = app0(&mut sub, "Int");
        let list_int = app1(&mut sub, "List", int_ty);
        assert!(unify(&mut sub, fa, list_int).is_ok());
        assert_eq!(
            sub.resolve_structure(f),
            Some(Structure::Ctor(Ref::Builtin("List".to_string()), vec![]))
        );
        assert_eq!(sub.resolve_structure(a), Some(builtin_app(&mut sub, "Int")));
    }

    #[test]
    fn ctor_var_pins_to_a_2_parameter_head_leaving_the_last_argument_free() {
        // f a ~ Result String Int (a 2-parameter constructor, unlike the
        // 1-parameter `List` above) should bind f := Result *partially
        // applied to String* and a := Int -- the exact-arity-match bug
        // this used to hit unconditionally rejected any concrete head
        // whose own argument count didn't match the VarApp's single
        // argument, which every 2-parameter constructor instance
        // (`Result e a`, `Map k v`) always failed.
        let mut sub = Substitution::new();
        let f = sub.fresh_unbound();
        let a = sub.fresh_unbound();
        let fa = sub.fresh_bound(Structure::VarApp(f, vec![a]));
        let string_ty = app0(&mut sub, "String");
        let int_ty = app0(&mut sub, "Int");
        let result_string_int = sub.fresh_bound(Structure::App(
            Ref::Builtin("Either".to_string()),
            vec![string_ty, int_ty],
        ));
        assert!(unify(&mut sub, fa, result_string_int).is_ok());
        match sub.resolve_structure(f) {
            Some(Structure::Ctor(r, leading)) => {
                assert_eq!(r, Ref::Builtin("Either".to_string()));
                assert_eq!(leading.len(), 1);
                assert_eq!(
                    sub.resolve_structure(leading[0]),
                    Some(builtin_app(&mut sub, "String"))
                );
            }
            other => panic!("expected a partially-applied Result Ctor, got {other:?}"),
        }
        assert_eq!(sub.resolve_structure(a), Some(builtin_app(&mut sub, "Int")));
    }

    fn builtin_app(sub: &mut Substitution, name: &str) -> Structure {
        let id = app0(sub, name);
        sub.resolve_structure(id).unwrap()
    }

    #[test]
    fn two_ctor_vars_unify_their_heads_and_arguments() {
        let mut sub = Substitution::new();
        let f = sub.fresh_unbound();
        let g = sub.fresh_unbound();
        let a = sub.fresh_unbound();
        let b = sub.fresh_unbound();
        let fa = sub.fresh_bound(Structure::VarApp(f, vec![a]));
        let gb = sub.fresh_bound(Structure::VarApp(g, vec![b]));
        assert!(unify(&mut sub, fa, gb).is_ok());
        assert_eq!(sub.find(f), sub.find(g));
        assert_eq!(sub.find(a), sub.find(b));
    }

    #[test]
    fn ctor_var_already_pinned_to_one_head_rejects_a_different_one() {
        let mut sub = Substitution::new();
        let f = sub.fresh_unbound();
        let a = sub.fresh_unbound();
        let fa = sub.fresh_bound(Structure::VarApp(f, vec![a]));
        let int_ty = app0(&mut sub, "Int");
        let list_int = app1(&mut sub, "List", int_ty);
        unify(&mut sub, fa, list_int).unwrap();

        let b = sub.fresh_unbound();
        let fb = sub.fresh_bound(Structure::VarApp(f, vec![b]));
        let bool_ty = app0(&mut sub, "Bool");
        let maybe_bool = app1(&mut sub, "Maybe", bool_ty);
        assert!(matches!(
            unify(&mut sub, fb, maybe_bool),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn mismatched_ctor_app_arity_fails() {
        let mut sub = Substitution::new();
        let f = sub.fresh_unbound();
        let a = sub.fresh_unbound();
        let b = sub.fresh_unbound();
        let fab = sub.fresh_bound(Structure::VarApp(f, vec![a, b]));
        let int_ty = app0(&mut sub, "Int");
        let list_int = app1(&mut sub, "List", int_ty);
        assert!(matches!(
            unify(&mut sub, fab, list_int),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn unit_unifies_with_unit() {
        let mut sub = Substitution::new();
        let u1 = sub.fresh_bound(Structure::Unit);
        let u2 = sub.fresh_bound(Structure::Unit);
        assert!(unify(&mut sub, u1, u2).is_ok());
    }

    #[test]
    fn occurs_check_rejects_an_infinite_type() {
        // a ~ List a must fail: binding a to List a would build a cycle.
        let mut sub = Substitution::new();
        let a = sub.fresh_unbound();
        let list_a = app1(&mut sub, "List", a);
        assert!(matches!(
            unify(&mut sub, a, list_a),
            Err(UnifyError::Occurs { .. })
        ));
    }

    #[test]
    fn occurs_check_catches_indirect_cycles_through_a_function_type() {
        // a ~ (a -> Int) must fail too, not just the single-level case.
        let mut sub = Substitution::new();
        let a = sub.fresh_unbound();
        let int_ty = app0(&mut sub, "Int");
        let fn_ty = sub.fresh_bound(Structure::Fn(a, int_ty));
        assert!(matches!(
            unify(&mut sub, a, fn_ty),
            Err(UnifyError::Occurs { .. })
        ));
    }

    #[test]
    fn rigid_var_unifies_with_a_fresh_flexible_var() {
        // Models ordinary body-checking against a signature: `myMax`'s rigid
        // `a` unifying with a parameter's freshly-inferred flexible type must
        // succeed, not be treated as a mismatch.
        let mut sub = Substitution::new();
        let rigid_a = sub.fresh_rigid("a".to_string());
        let param = sub.fresh_unbound();
        assert!(unify(&mut sub, rigid_a, param).is_ok());
        assert_eq!(sub.find(rigid_a), sub.find(param));
    }

    #[test]
    fn distinct_rigid_vars_never_unify() {
        let mut sub = Substitution::new();
        let a = sub.fresh_rigid("a".to_string());
        let b = sub.fresh_rigid("b".to_string());
        assert!(matches!(
            unify(&mut sub, a, b),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn rigid_var_never_unifies_with_a_concrete_type() {
        let mut sub = Substitution::new();
        let a = sub.fresh_rigid("a".to_string());
        let int_ty = app0(&mut sub, "Int");
        assert!(matches!(
            unify(&mut sub, a, int_ty),
            Err(UnifyError::Mismatch { .. })
        ));
    }

    #[test]
    fn a_flexible_var_already_linked_to_rigid_still_rejects_a_concrete_type() {
        // Guards against a signature being a lie the checker doesn't actually
        // enforce (plan §5): once `param` has been unified with rigid `a`,
        // it must behave exactly as rigid from then on.
        let mut sub = Substitution::new();
        let rigid_a = sub.fresh_rigid("a".to_string());
        let param = sub.fresh_unbound();
        unify(&mut sub, rigid_a, param).unwrap();

        let int_ty = app0(&mut sub, "Int");
        assert!(matches!(
            unify(&mut sub, param, int_ty),
            Err(UnifyError::Mismatch { .. })
        ));
    }
}
