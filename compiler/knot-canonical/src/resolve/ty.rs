//! `Type` -> `CType`: resolves every `Named` type reference (built-in, local
//! `data`/`type`, or imported) and a signature's interface constraints.
//! Type *variables* need no lookup at all here — they're implicitly,
//! freely universally quantified wherever a signature uses one
//! (as in Haskell), so `Type::Var` passes straight through.
//! The one place a type variable name gets checked is `data`/`type`
//! declarations, in `resolve::decl`, since a variant/body using a variable
//! absent from the declaration's own parameter list is unambiguously wrong.

use std::collections::HashSet;

use knot_syntax::ast::ty::{Constraint, Type, TypeSignature};
use knot_syntax::span::{Span, Spanned};

use crate::ast::{CConstraint, CType, CTypeSignature, Ref};
use crate::env::Env;
use crate::error::{CanonError, CanonErrorKind};
use crate::prelude;
use crate::resolve::{unresolved_to_ref, NameKind};

/// `span` is the enclosing signature/alias/variant's span — `Type` itself
/// carries no per-node span (same reasoning as `knot_syntax::validate`'s tuple
/// arity checks), so every error inside one `Type` is attributed to it.
pub fn resolve_type(env: &Env, ty: &Type, span: Span, errors: &mut Vec<CanonError>) -> CType {
    match ty {
        Type::Named(name, args) => {
            let cargs = args
                .iter()
                .map(|a| resolve_type(env, a, span, errors))
                .collect();
            let r = match env.resolve_type(name) {
                Ok(r) => r,
                Err(kind) => unresolved_to_ref(kind, name, NameKind::Type, span, errors),
            };
            match r {
                // The prelude's `Unit` is another name for `()`.
                Ref::Builtin(ref n) if n == "Unit" && args.is_empty() => CType::Unit,
                r => CType::Named(r, cargs),
            }
        }
        Type::Var(v) => CType::Var(v.clone()),
        Type::VarApp(v, args) => CType::VarApp(
            v.clone(),
            args.iter()
                .map(|a| resolve_type(env, a, span, errors))
                .collect(),
        ),
        Type::Fn(a, b) => CType::Fn(
            Box::new(resolve_type(env, a, span, errors)),
            Box::new(resolve_type(env, b, span, errors)),
        ),
        Type::Tuple(ts) => CType::Tuple(
            ts.iter()
                .map(|t| resolve_type(env, t, span, errors))
                .collect(),
        ),
        Type::Unit => CType::Unit,
    }
}

/// Resolves a constraint of a class's superclass list, where every argument
/// is a type variable (spec §10.2).
pub fn resolve_constraint(
    constraint: &Constraint,
    span: Span,
    errors: &mut Vec<CanonError>,
) -> CConstraint {
    check_interface(constraint, span, errors);
    let args = constraint
        .args
        .iter()
        .map(|arg| match arg {
            Type::Var(v) => CType::Var(v.clone()),
            _ => {
                errors.push(CanonError::new(
                    CanonErrorKind::Custom(format!(
                        "the superclass constraint `{}` takes type variables only; the \
                         context of a signature or of an instance may apply a type \
                         constructor",
                        constraint.interface
                    )),
                    span,
                ));
                CType::Unit
            }
        })
        .collect();
    CConstraint {
        interface: constraint.interface.clone(),
        args,
    }
}

/// Resolves a constraint of a signature context or of an instance context,
/// where an argument may also be a type constructor applied to types:
/// `Constriction (Sensitivity a) a`.
pub fn resolve_instance_constraint(
    env: &Env,
    constraint: &Constraint,
    span: Span,
    errors: &mut Vec<CanonError>,
) -> CConstraint {
    check_interface(constraint, span, errors);
    let args: Vec<CType> = constraint
        .args
        .iter()
        .map(|arg| resolve_type(env, arg, span, errors))
        .collect();
    if let Some(reason) = crate::derived::unmeetable(&constraint.interface, &args) {
        errors.push(CanonError::new(CanonErrorKind::UnmeetableContext(reason), span));
    }
    CConstraint {
        interface: constraint.interface.clone(),
        args,
    }
}

fn check_interface(constraint: &Constraint, span: Span, errors: &mut Vec<CanonError>) {
    if !prelude::is_builtin_interface(&constraint.interface) {
        errors.push(CanonError::new(
            CanonErrorKind::UnknownInterface(constraint.interface.clone()),
            span,
        ));
    }
}

pub fn resolve_signature(
    env: &Env,
    sig: &TypeSignature,
    span: Span,
    errors: &mut Vec<CanonError>,
) -> CTypeSignature {
    if let Some(binders) = &sig.forall {
        let mut used = Vec::new();
        for constraint in &sig.constraints {
            constraint.args.iter().for_each(|a| a.collect_vars(&mut used));
        }
        sig.ty.collect_vars(&mut used);
        // The variables of a class are in scope in the signatures of its methods.
        for name in used
            .into_iter()
            .filter(|name| !binders.contains(name) && !env.type_var_in_scope(name))
        {
            errors.push(CanonError::new(
                CanonErrorKind::TypeVariableNotInScope {
                    name,
                    unbound_by_forall: true,
                },
                span,
            ));
        }
    }
    CTypeSignature {
        vars: sig
            .quantified_vars()
            .into_iter()
            .filter(|name| !env.type_var_in_scope(name))
            .collect(),
        constraints: sig
            .constraints
            .iter()
            .map(|c| resolve_instance_constraint(env, c, span, errors))
            .collect(),
        ty: resolve_type(env, &sig.ty, span, errors),
    }
}

/// Gives each wildcard `_` in `ty` a name of its own: `_0`, `_1`. No type
/// variable of a source starts with `_`. An alias that uses its parameter
/// twice then repeats one wildcard, and does not turn it into two.
fn name_wildcards(ty: &mut Type, next: &mut usize) {
    let mut rename = |name: &mut String| {
        if name == "_" {
            *name = format!("_{next}");
            *next += 1;
        }
    };
    match ty {
        Type::Var(name) => rename(name),
        Type::VarApp(name, args) => {
            rename(name);
            args.iter_mut().for_each(|a| name_wildcards(a, next));
        }
        Type::Named(_, args) | Type::Tuple(args) => {
            args.iter_mut().for_each(|a| name_wildcards(a, next));
        }
        Type::Fn(a, b) => {
            name_wildcards(a, next);
            name_wildcards(b, next);
        }
        Type::Unit => {}
    }
}

/// Resolves a type argument (`f @T`). Reports each variable of `T` that is not
/// in scope, other than a wildcard.
pub fn resolve_type_argument(
    env: &Env,
    ty: &Spanned<Type>,
    errors: &mut Vec<CanonError>,
) -> Spanned<CType> {
    let mut ty = ty.clone();
    name_wildcards(&mut ty.node, &mut 0);
    let mut vars = Vec::new();
    ty.node.collect_vars(&mut vars);
    for name in vars {
        if !name.starts_with('_') && !env.type_var_in_scope(&name) {
            errors.push(CanonError::new(
                CanonErrorKind::TypeVariableNotInScope {
                    name,
                    unbound_by_forall: false,
                },
                ty.span,
            ));
        }
    }
    Spanned::new(ty.span, resolve_type(env, &ty.node, ty.span, errors))
}

/// Every `Type::Var` name appearing anywhere in `ty`, for the unbound type
/// variable check of `data` and `type` declarations in `resolve::decl`.
pub fn collect_type_vars(ty: &Type, out: &mut HashSet<String>) {
    match ty {
        Type::Var(v) => {
            out.insert(v.clone());
        }
        Type::VarApp(v, args) => {
            out.insert(v.clone());
            for a in args {
                collect_type_vars(a, out);
            }
        }
        Type::Named(_, args) => {
            for a in args {
                collect_type_vars(a, out);
            }
        }
        Type::Fn(a, b) => {
            collect_type_vars(a, out);
            collect_type_vars(b, out);
        }
        Type::Tuple(ts) => {
            for t in ts {
                collect_type_vars(t, out);
            }
        }
        Type::Unit => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use knot_syntax::span::Span;

    fn s() -> Span {
        Span::new(0, 0)
    }

    #[test]
    fn builtin_type_resolves() {
        let env = Env::for_decls();
        let mut errors = Vec::new();
        let ty = Type::Named(
            "List".to_string(),
            vec![Type::Named("Int".to_string(), vec![])],
        );
        let cty = resolve_type(&env, &ty, s(), &mut errors);
        assert!(errors.is_empty());
        assert!(matches!(cty, CType::Named(crate::ast::Ref::Builtin(_), _)));
    }

    #[test]
    fn unravel_input_resolves_as_an_opaque_builtin_stub() {
        let env = Env::for_decls();
        let mut errors = Vec::new();
        let ty = Type::Named("UnravelInput".to_string(), vec![Type::Var("a".to_string())]);
        let cty = resolve_type(&env, &ty, s(), &mut errors);
        assert!(errors.is_empty());
        assert!(matches!(cty, CType::Named(crate::ast::Ref::Builtin(_), _)));
    }

    #[test]
    fn unknown_type_is_an_error() {
        let env = Env::for_decls();
        let mut errors = Vec::new();
        let ty = Type::Named("Frobnicator".to_string(), vec![]);
        resolve_type(&env, &ty, s(), &mut errors);
        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0].kind, CanonErrorKind::UnboundType(_)));
    }

    #[test]
    fn type_var_never_needs_resolution() {
        let env = Env::for_decls();
        let mut errors = Vec::new();
        resolve_type(&env, &Type::Var("a".to_string()), s(), &mut errors);
        assert!(errors.is_empty());
    }

    #[test]
    fn var_app_resolves_its_own_arguments_and_needs_no_head_lookup() {
        // `f a` (spec §10.5) -- `f`'s own head is a bare variable name, never
        // resolved against anything, exactly like a plain Type::Var; only
        // its arguments get the ordinary resolve_type treatment.
        let env = Env::for_decls();
        let mut errors = Vec::new();
        let ty = Type::VarApp(
            "f".to_string(),
            vec![Type::Named("Int".to_string(), vec![])],
        );
        let cty = resolve_type(&env, &ty, s(), &mut errors);
        assert!(errors.is_empty());
        match cty {
            CType::VarApp(name, args) => {
                assert_eq!(name, "f");
                assert!(matches!(
                    args.as_slice(),
                    [CType::Named(crate::ast::Ref::Builtin(_), _)]
                ));
            }
            other => panic!("expected CType::VarApp, got {other:?}"),
        }
    }

    #[test]
    fn collect_type_vars_includes_a_var_apps_own_head() {
        let mut out = HashSet::new();
        collect_type_vars(
            &Type::VarApp("f".to_string(), vec![Type::Var("a".to_string())]),
            &mut out,
        );
        assert_eq!(out, HashSet::from(["f".to_string(), "a".to_string()]));
    }

    #[test]
    fn unknown_interface_constraint_is_an_error() {
        let mut errors = Vec::new();
        resolve_constraint(
            &Constraint {
                interface: "Frobnicable".to_string(),
                args: vec![Type::Var("a".to_string())],
            },
            s(),
            &mut errors,
        );
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            errors[0].kind,
            CanonErrorKind::UnknownInterface(_)
        ));
    }

    #[test]
    fn known_interface_constraint_is_fine() {
        let mut errors = Vec::new();
        resolve_constraint(
            &Constraint {
                interface: "Ord".to_string(),
                args: vec![Type::Var("a".to_string())],
            },
            s(),
            &mut errors,
        );
        assert!(errors.is_empty());
    }
}
