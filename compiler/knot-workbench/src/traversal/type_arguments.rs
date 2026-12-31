//! The type arguments (`f @a`) in the body of a polymorphic definition name the
//! type variables of its signature. A query module has no such names, so the
//! engine writes the types of the call into the body that it enters.
use super::*;
use knot_canonical::prelude::builtin_type_ref;
use std::collections::HashMap;

/// `body`, with each type variable in a type argument replaced by the type it
/// has where the definition has the type `actual`. `declared` is the type of
/// the definition as its signature gives it.
pub(super) fn specialized(
    body: Spanned<CExpr>,
    declared: &CType,
    actual: &Ty,
) -> Spanned<CExpr> {
    let mut names = false;
    knot_canonical::ast::walk(&body, &mut |e| names |= matches!(e.node, CExpr::TypeApp(..)));
    if !names {
        return body;
    }
    let mut types = HashMap::new();
    bind(declared, actual, &mut types);
    let mut body = body;
    knot_canonical::visit_type_arguments(&mut body, &mut |ty| {
        ty.node = knot_canonical::substitute_vars(&ty.node, &types);
    });
    body
}

/// `specialized` for the definition `f`. A definition without a signature has
/// no type variables that its body can name.
pub(super) fn specialized_body(f: &CFnDef, actual: Option<&Ty>) -> Spanned<CExpr> {
    match (&f.signature, actual) {
        (Some(signature), Some(actual)) => {
            specialized(f.body.clone(), &signature.node.ty, actual)
        }
        _ => f.body.clone(),
    }
}

/// Records the type that each variable of `declared` has in `actual`.
fn bind(declared: &CType, actual: &Ty, types: &mut HashMap<String, CType>) {
    let mut all = |declared: &[CType], actual: &[Ty]| {
        declared.iter().zip(actual).for_each(|(d, a)| bind(d, a, types));
    };
    match (declared, actual) {
        (CType::Var(name), actual) => {
            types.insert(name.clone(), written(actual));
        }
        // `f a` for `Either String Int`: `f` is `Either String`.
        (CType::VarApp(name, args), Ty::Named(head, parts)) if parts.len() >= args.len() => {
            let (leading, trailing) = parts.split_at(parts.len() - args.len());
            all(args, trailing);
            types.insert(name.clone(), written(&Ty::Named(head.clone(), leading.to_vec())));
        }
        (CType::Named(_, args), Ty::Named(_, parts)) => all(args, parts),
        (CType::Tuple(args), Ty::Tuple(parts)) => all(args, parts),
        (CType::Fn(a, b), Ty::Function(c, d)) => {
            bind(a, c, types);
            bind(b, d, types);
        }
        _ => {}
    }
}

fn written(ty: &Ty) -> CType {
    let all = |types: &[Ty]| types.iter().map(written).collect();
    match ty {
        Ty::Named(name, args) => CType::Named(builtin_type_ref(name), all(args)),
        Ty::Tuple(parts) => CType::Tuple(all(parts)),
        Ty::Function(a, b) => CType::Fn(Box::new(written(a)), Box::new(written(b))),
        Ty::Unit => CType::Unit,
    }
}
