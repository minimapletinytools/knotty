//! Groups a flat infix chain (`knot_syntax::ast::expr::Expr::OpChain`) into
//! nested `CExpr::BinOp`s by fixity — the algorithm in the Haskell 2010
//! report, §10.6. It runs here, not in the parser, because an operator's
//! fixity is only known once its name is resolved: a module's own
//! `infixl 6 (+++)` can come after the operator's uses, and a shadowing
//! top-level `(+)` has its own fixity rather than the prelude's.
//!
//! Two neighbouring operators at the same precedence group only when both
//! are left- or both right-associative. Anything else (`a == b == c`, or
//! mixing an `infixl 6` with an `infixr 6`) is `CannotMixOperators`; the
//! chain is then grouped to the left so resolution can keep going.

use knot_syntax::ast::decl::{Assoc, Fixity};
use knot_syntax::ast::expr::{Expr, SectionSide};
use knot_syntax::ast::Name;
use knot_syntax::span::{Span, Spanned};
use std::sync::Arc;

use crate::ast::{CExpr, Ref};
use crate::env::Env;
use crate::error::{CanonError, CanonErrorKind};
use crate::resolve::expr::resolve_expr;
use crate::resolve::{unresolved_to_ref, NameKind};

struct Operator {
    name: String,
    reference: Ref,
    fixity: Fixity,
    span: Span,
}

pub fn resolve_chain(
    env: &mut Env,
    first: &Spanned<Expr>,
    rest: &[(Spanned<Name>, Spanned<Expr>)],
    errors: &mut Vec<CanonError>,
) -> Spanned<CExpr> {
    let first = Operand::resolve(env, first, errors);
    let mut operators = Vec::new();
    let mut operands = Vec::new();
    for (op, operand) in rest {
        let reference = match env.resolve_value(&op.node) {
            Ok(r) => r,
            Err(kind) => unresolved_to_ref(kind, &op.node, NameKind::Value, op.span, errors),
        };
        operators.push(Operator {
            name: op.node.clone(),
            fixity: env.fixity_of(&reference),
            reference,
            span: op.span,
        });
        operands.push(Operand::resolve(env, operand, errors));
    }
    let mut chain = Chain {
        operators,
        operands: operands.into_iter().map(Some).collect(),
        next: 0,
        conflict: None,
    };
    let grouped = chain.group(None, first).expr;
    errors.extend(chain.conflict);
    grouped
}

/// Resolves a section. The operand of `(e op)` or `(op e)` may be a chain of
/// its own only if writing out the missing operand would leave that chain
/// whole (Haskell 2010 report, §3.5): each of its operators binds tighter than
/// `op`, or equally tight and to the operand's side.
pub fn resolve_section(
    env: &mut Env,
    side: SectionSide,
    op: &Spanned<Name>,
    operand: &Spanned<Expr>,
    errors: &mut Vec<CanonError>,
) -> CExpr {
    let reference = match env.resolve_value(&op.node) {
        Ok(r) => r,
        Err(kind) => unresolved_to_ref(kind, &op.node, NameKind::Value, op.span, errors),
    };
    let outer = env.fixity_of(&reference);
    let toward_operand = match side {
        SectionSide::Left => Assoc::Left,
        SectionSide::Right => Assoc::Right,
    };
    for (inner, _) in operand.open_chain().map_or(&[][..], |(_, rest)| rest) {
        // `resolve_chain` reports an operator that doesn't resolve.
        let Ok(inner_reference) = env.resolve_value(&inner.node) else {
            continue;
        };
        let fixity = env.fixity_of(&inner_reference);
        let whole = fixity.precedence > outer.precedence
            || (fixity == outer && fixity.assoc == toward_operand);
        if !whole {
            errors.push(CanonError::new(
                CanonErrorKind::SectionOperandTooLoose {
                    section: op.node.clone(),
                    operand: inner.node.clone(),
                },
                inner.span,
            ));
            break;
        }
    }
    CExpr::Section(side, reference, Arc::new(resolve_expr(env, operand, errors)))
}

/// An operand of a chain.
struct Operand {
    expr: Spanned<CExpr>,
    /// The source of the operand with its parentheses. The span of a grouped
    /// chain, as in `(a + b)`, leaves them out.
    outer: Span,
}

impl Operand {
    fn resolve(env: &mut Env, operand: &Spanned<Expr>, errors: &mut Vec<CanonError>) -> Operand {
        Operand {
            expr: resolve_expr(env, operand, errors),
            outer: operand.span,
        }
    }
}

struct Chain {
    operators: Vec<Operator>,
    /// `operands[i]` is the right operand of `operators[i]`; taken once used.
    operands: Vec<Option<Operand>>,
    next: usize,
    /// The first grouping conflict, reported once per chain.
    conflict: Option<CanonError>,
}

impl Chain {
    /// Extends `left` with every following operator that binds tighter than
    /// `outer` (the operator `left` is the right operand of, if any).
    fn group(&mut self, outer: Option<usize>, mut left: Operand) -> Operand {
        while self.next < self.operators.len() {
            let op = self.next;
            if let Some(outer) = outer {
                let (a, b) = (self.operators[outer].fixity, self.operators[op].fixity);
                if a.precedence == b.precedence && (a.assoc != b.assoc || a.assoc == Assoc::None) {
                    self.conflict.get_or_insert_with(|| {
                        CanonError::new(
                            CanonErrorKind::CannotMixOperators {
                                left: self.operators[outer].name.clone(),
                                right: self.operators[op].name.clone(),
                            },
                            self.operators[op].span,
                        )
                    });
                    return left;
                }
                if a.precedence > b.precedence
                    || (a.precedence == b.precedence && a.assoc == Assoc::Left)
                {
                    return left;
                }
            }
            self.next += 1;
            let operand = self.operands[op].take().expect("each operand is used once");
            let right = self.group(Some(op), operand);
            let span = Span::new(left.outer.start, right.outer.end);
            left = Operand {
                expr: Spanned::new(
                    span,
                    CExpr::BinOp(
                        self.operators[op].reference.clone(),
                        Arc::new(left.expr),
                        Arc::new(right.expr),
                    ),
                ),
                outer: span,
            };
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::{CDecl, CExpr, Ref};
    use crate::error::CanonErrorKind;

    fn canon(src: &str) -> Result<Vec<CDecl>, Vec<CanonErrorKind>> {
        let mut state = knot_syntax::ParseState::new(src);
        let decls = state.parse_decls().expect("parses");
        assert!(state.is_eof(), "leftover input in {src:?}");
        crate::canonicalize_decls(&decls)
            .map(|ds| ds.into_iter().map(|d| d.node).collect())
            .map_err(|es| es.into_iter().map(|e| e.kind).collect())
    }

    /// The source of each operator node in the binding `it`, outer nodes first.
    fn sources(src: &str) -> Vec<&str> {
        fn walk<'a>(e: &knot_syntax::span::Spanned<CExpr>, src: &'a str, out: &mut Vec<&'a str>) {
            if let CExpr::BinOp(_, l, r) = &e.node {
                out.push(&src[e.span.start as usize..e.span.end as usize]);
                walk(l, src, out);
                walk(r, src, out);
            }
        }
        let mut out = Vec::new();
        for decl in canon(src).unwrap_or_else(|e| panic!("{src}: {e:?}")) {
            if let CDecl::Fn(f) = decl {
                walk(&f.body, src, &mut out);
            }
        }
        out
    }

    #[test]
    fn an_operator_node_spans_the_parentheses_of_its_operands() {
        assert_eq!(sources("it = 1 + (2 + 3)\n"), ["1 + (2 + 3)", "2 + 3"]);
        assert_eq!(
            sources("it = ((1 + 2) + 3) * 4\n"),
            ["((1 + 2) + 3) * 4", "(1 + 2) + 3", "1 + 2"]
        );
        assert_eq!(sources("it = (1 + 2)\n"), ["1 + 2"]);
    }

    /// The body of the binding `it`, printed fully parenthesized.
    fn grouped(src: &str) -> String {
        let decls = canon(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let body = decls
            .iter()
            .find_map(|d| match d {
                CDecl::Fn(f) if f.name == "it" => Some(&f.body.node),
                _ => None,
            })
            .expect("a binding named `it`");
        show(body)
    }

    fn show(e: &CExpr) -> String {
        match e {
            CExpr::BinOp(op, l, r) => {
                let name = match op {
                    Ref::Builtin(n) | Ref::TopLevel(n) | Ref::Local(n) | Ref::Unresolved(n) => n,
                    Ref::Imported { name, .. } => name,
                };
                format!("({} {name} {})", show(&l.node), show(&r.node))
            }
            CExpr::Var(Ref::Local(n) | Ref::TopLevel(n) | Ref::Builtin(n)) => n.clone(),
            CExpr::IntLit(n) => n.to_string(),
            CExpr::List(items) if items.is_empty() => "[]".to_string(),
            CExpr::App(f, a) => format!("{} {}", show(&f.node), show(&a.node)),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn section_operands_must_bind_tighter_than_the_operator() {
        for ok in [
            "(+ a * b)", "(a * b +)", "(a + b +)", "(++ a ++ b)", "(* (a + b))", "((a + b) *)",
            "(`div` a)", "(f . g $)", "($ a + b)",
        ] {
            let src = format!("it a b f g = {ok}");
            assert!(canon(&src).is_ok(), "{ok}: {:?}", canon(&src));
        }
        for bad in ["(* a + b)", "(a + b *)", "(+ a + b)", "(a ++ b ++)", "(== a == b)"] {
            let errors = canon(&format!("it a b = {bad}")).unwrap_err();
            assert!(
                errors
                    .iter()
                    .any(|e| matches!(e, CanonErrorKind::SectionOperandTooLoose { .. })),
                "{bad}: {errors:?}"
            );
        }
        assert_eq!(
            canon("it = (<+> 1)").unwrap_err(),
            vec![CanonErrorKind::UnboundVariable("<+>".to_string())]
        );
    }

    #[test]
    fn haskell_operator_precedences() {
        assert_eq!(grouped("it f g x = f . g . f $ g $ x"), "((f . (g . f)) $ (g $ x))");
        assert_eq!(grouped("it f x y = f <$> x <*> y"), "((f <$> x) <*> y)");
        assert_eq!(grouped("it f x = f =<< f =<< x"), "(f =<< (f =<< x))");
        assert_eq!(grouped("it a b c = a ++ b ++ c == a"), "((a ++ (b ++ c)) == a)");
    }

    #[test]
    fn prelude_precedences() {
        assert_eq!(grouped("it = 1 + 2 * 3"), "(1 + (2 * 3))");
        assert_eq!(grouped("it = 1 * 2 + 3"), "((1 * 2) + 3)");
        assert_eq!(grouped("it a b c = a && b || c"), "((a && b) || c)");
        assert_eq!(grouped("it m f = m <*> f >>= f"), "((m <*> f) >>= f)");
        assert_eq!(grouped("it a b = a + 1 == b"), "((a + 1) == b)");
    }

    #[test]
    fn prelude_associativity() {
        assert_eq!(grouped("it = 2 ^ 3 ^ 2"), "(2 ^ (3 ^ 2))");
        assert_eq!(grouped("it = 1 : 2 : []"), "(1 : (2 : []))");
        assert_eq!(grouped("it = 1 - 2 - 3"), "((1 - 2) - 3)");
        assert_eq!(grouped("it x f g = x |> f |> g"), "((x |> f) |> g)");
    }

    #[test]
    fn backticked_functions_use_their_fixity() {
        assert_eq!(grouped("it = 7 `div` 2 + 1"), "((7 div 2) + 1)");
        assert_eq!(grouped("it = 1 + 7 `mod` 2"), "(1 + (7 mod 2))");
    }

    #[test]
    fn an_operator_without_a_fixity_is_infixl_9() {
        let src = "(+++) a b = a\nit = 1 + 2 +++ 3 +++ 4";
        assert_eq!(grouped(src), "(1 + ((2 +++ 3) +++ 4))");
        let src = "plus a b = a\nit = 1 * 2 `plus` 3";
        assert_eq!(grouped(src), "(1 * (2 plus 3))");
    }

    #[test]
    fn a_fixity_declaration_applies_wherever_it_is_written() {
        let src = "it = 1 +++ 2 * 3 +++ 4\n(+++) a b = a\ninfixr 5 (+++)";
        assert_eq!(grouped(src), "(1 +++ ((2 * 3) +++ 4))");
    }

    #[test]
    fn a_shadowing_operator_has_its_own_fixity() {
        let src = "(+) a b = a\nit = 1 + 2 * 3";
        assert_eq!(grouped(src), "((1 + 2) * 3)");
    }

    #[test]
    fn non_associative_operators_do_not_chain() {
        let errors = canon("it a b c = a == b == c").unwrap_err();
        assert_eq!(
            errors,
            vec![CanonErrorKind::CannotMixOperators {
                left: "==".to_string(),
                right: "==".to_string()
            }]
        );
        assert!(canon("it a b c = a == b < c").is_err());
        assert!(canon("it a b c d = a == b == c == d").unwrap_err().len() == 1);
    }

    #[test]
    fn left_and_right_associative_operators_do_not_mix() {
        let src = "(+++) a b = a\ninfixr 6 (+++)\nit = 1 + 2 +++ 3";
        assert!(matches!(
            canon(src).unwrap_err().as_slice(),
            [CanonErrorKind::CannotMixOperators { .. }]
        ));
    }

    #[test]
    fn an_unknown_operator_is_unbound() {
        assert_eq!(
            canon("it = 1 <+> 2").unwrap_err(),
            vec![CanonErrorKind::UnboundVariable("<+>".to_string())]
        );
    }
}
