//! Refuses a request that writes an `Int` literal outside the range of `Int`.
//!
//! Knot gives an integer literal its type with `fromInteger`, and
//! `fromInteger` at `Int` wraps. A request for `Just 9223372036854775808`
//! would evaluate to the smallest `Int`, and the engine would publish a value
//! other than the one the request names.
use super::*;
use knot_checker::{
    ast::{TDoStmt, TExpr, TypedExpr},
    ty::Structure,
    var::Substitution,
};

/// Return true if `expression` has a number long enough to be outside `Int`.
/// The largest `Int` has 19 decimal digits or 16 hexadecimal digits, so a
/// shorter number fits and the request needs no check.
pub(super) fn may_exceed_int(expression: &str) -> bool {
    expression
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word.len() >= 16 && word.starts_with(|c: char| c.is_ascii_digit()))
}

/// Return `EditError::OutOfRange` if a definition of `program` holds an
/// integer literal of type `Int` that is larger than the largest `Int` or
/// smaller than the smallest. A literal under a unary minus counts as the
/// negative number.
pub(super) fn check_int_literals(
    program: &knot_checker::program::TypedProgram,
) -> Result<(), EditError> {
    program
        .definitions
        .iter()
        .try_for_each(|definition| walk(&program.substitution, &definition.body))
}

fn is_int(sub: &Substitution, e: &TypedExpr) -> bool {
    matches!(
        sub.head_normal_readonly(e.ty),
        Some(Structure::App(Ref::Builtin(name), args)) if name == "Int" && args.is_empty()
    )
}

fn out_of_range(literal: String) -> Result<(), EditError> {
    Err(EditError::OutOfRange(format!(
        "the request names {literal} as an Int; an Int is from {} to {}",
        i64::MIN,
        i64::MAX
    )))
}

fn walk(sub: &Substitution, e: &TypedExpr) -> Result<(), EditError> {
    let each = |e: &TypedExpr| walk(sub, e);
    match &e.node {
        TExpr::IntLit(n) => {
            if is_int(sub, e) && i64::try_from(n).is_err() {
                return out_of_range(n.to_string());
            }
            Ok(())
        }
        TExpr::Negate(inner, _) => match &inner.node {
            // `-9223372036854775808` is the smallest `Int`, though the
            // literal under the minus is past the largest.
            TExpr::IntLit(n) => {
                if is_int(sub, inner) && i64::try_from(-n.clone()).is_err() {
                    return out_of_range(format!("-{n}"));
                }
                Ok(())
            }
            _ => each(inner),
        },
        TExpr::FloatLit(_)
        | TExpr::StringLit(_)
        | TExpr::Unit
        | TExpr::Hole
        | TExpr::Var(_)
        | TExpr::Ctor(_) => Ok(()),
        TExpr::Lambda(_, body)
        | TExpr::Section(_, _, body, _)
        | TExpr::FieldAccess(body, _)
        | TExpr::Annotated(_, body) => each(body),
        TExpr::App(a, b) | TExpr::BinOp(_, a, b, _) => {
            each(a)?;
            each(b)
        }
        TExpr::If(c, t, f) => {
            each(c)?;
            each(t)?;
            each(f)
        }
        TExpr::Let(bindings, body) => {
            bindings.iter().try_for_each(|(_, rhs)| each(rhs))?;
            each(body)
        }
        TExpr::Case(scrutinee, arms) => {
            each(scrutinee)?;
            arms.iter().try_for_each(|(_, body)| each(body))
        }
        TExpr::Do(statements, body) => {
            for statement in statements {
                match statement {
                    TDoStmt::Bind(_, e, _) | TDoStmt::Expr(e, _) => each(e)?,
                    TDoStmt::Let(bindings) => {
                        bindings.iter().try_for_each(|(_, rhs)| each(rhs))?
                    }
                }
            }
            each(body)
        }
        TExpr::List(items) | TExpr::Tuple(items) => items.iter().try_for_each(each),
        TExpr::Record(_, fields) => fields.iter().try_for_each(|(_, e)| each(e)),
        TExpr::RecordUpdate(base, fields) => {
            each(base)?;
            fields.iter().try_for_each(|(_, e)| each(e))
        }
    }
}
