//! Type-expression grammar: arrows, application, tuples, the field list of
//! a record declaration, and constrained signatures (`Ord a => ...`).
//!
//! Scope note: unlike the expression grammar, this one doesn't thread layout
//! (`check_indent`) through multi-line type expressions yet — every fixture in the
//! corpus is a single-line signature, and adding indent-checking here before
//! anything actually needs it would be complexity with no test behind it. Trivia
//! (including newlines) is skipped freely between tokens for now; tightening this
//! later is a small, local change if a real multi-line signature ever needs it.

use crate::ast::ty::{Constraint, Type, TypeSignature};
use crate::error::{ErrorKind, ParseError};
use crate::span::{Span, Spanned};
use crate::state::ParseState;

impl<'a> ParseState<'a> {
    /// A full `::` signature: an optional constraint list, then the type itself.
    /// The constraint list is tried first and discarded on failure (see
    /// `ParseState::try_parse`) — `(Integral a, Num b)` looks exactly like the
    /// start of an ordinary tuple type until we know whether `=>` follows it.
    pub fn type_signature(&mut self) -> Result<TypeSignature, ParseError> {
        let forall = self.forall_binders()?;
        let constraints = self
            .try_parse(Self::constraint_list_arrow)
            .unwrap_or_default();
        let ty = self.type_arrow()?;
        Ok(TypeSignature {
            forall,
            constraints,
            ty,
        })
    }

    /// `forall a b.` in front of a signature, or `None` if there is none.
    fn forall_binders(&mut self) -> Result<Option<Vec<String>>, ParseError> {
        self.skip_trivia()?;
        if !self.peek_keyword("forall") {
            return Ok(None);
        }
        self.expect_keyword("forall")?;
        let mut binders: Vec<String> = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.peek() == Some(b'.') {
                self.bump();
                return Ok(Some(binders));
            }
            if !self.starts_value_ident() {
                return Err(ParseError::new(
                    ErrorKind::Expected("a type variable or the `.` that ends the `forall`"),
                    Span::new(self.pos.offset, self.pos.offset),
                )
                .fatal());
            }
            let binder = self.lower_ident()?;
            if binders.contains(&binder.node) {
                return Err(ParseError::new(
                    ErrorKind::Custom(format!("the `forall` names `{}` twice", binder.node)),
                    binder.span,
                )
                .fatal());
            }
            binders.push(binder.node);
        }
    }

    /// `@T`, a type argument, with the cursor on its `@`. `T` is a single
    /// atom: `@Int`, `@(Maybe Int)`, `@_`.
    pub(crate) fn type_argument(&mut self) -> Result<Spanned<Type>, ParseError> {
        self.bump(); // '@'
        let start = self.pos.offset;
        if self.peek().is_none_or(|b| b.is_ascii_whitespace()) {
            return Err(ParseError::new(
                ErrorKind::Custom("a type argument has no space after its `@`: `f @Int`".into()),
                Span::new(start - 1, start),
            )
            .fatal());
        }
        let outer = std::mem::replace(&mut self.in_type_argument, true);
        let ty = self.type_atom();
        self.in_type_argument = outer;
        let ty = ty.map_err(ParseError::fatal)?;
        Ok(Spanned::new(Span::new(start, self.pos.offset), ty))
    }

    /// `pub` because M5's `instance` declarations reuse it directly for their
    /// own optional constraint list (`instance Eq a => Eq (Maybe a) where ...`).
    pub fn constraint_list_arrow(&mut self) -> Result<Vec<Constraint>, ParseError> {
        self.skip_trivia()?;
        let constraints = if self.peek() == Some(b'(') {
            self.bump(); // '('
            self.skip_trivia()?;
            let mut constraints = vec![self.single_constraint()?];
            self.skip_trivia()?;
            while self.peek() == Some(b',') {
                self.bump();
                self.skip_trivia()?;
                constraints.push(self.single_constraint()?);
                self.skip_trivia()?;
            }
            self.expect_byte(b')')?;
            constraints
        } else {
            vec![self.single_constraint()?]
        };
        self.skip_trivia()?;
        if !(self.peek() == Some(b'=') && self.peek_at(1) == Some(b'>')) {
            return Err(ParseError::new(
                ErrorKind::Expected("`=>`"),
                Span::new(self.pos.offset, self.pos.offset),
            ));
        }
        self.bump(); // '='
        self.bump(); // '>'
        self.skip_trivia()?;
        Ok(constraints)
    }

    fn single_constraint(&mut self) -> Result<Constraint, ParseError> {
        self.skip_trivia()?;
        let interface = self.upper_ident_segment()?.node;
        self.skip_trivia()?;
        // Each argument is a type atom: a variable, a type name, or a
        // parenthesized type (`Constriction (Sensitivity a) a`).
        let mut args = vec![self.type_atom()?];
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if !self.continues_layout() {
                *self = checkpoint;
                break;
            }
            if let Ok(arg) = self.try_parse(Self::type_atom) {
                args.push(arg);
            } else {
                *self = checkpoint;
                break;
            }
        }
        Ok(Constraint { interface, args })
    }

    /// `T -> T -> T`, right-associative.
    pub fn type_arrow(&mut self) -> Result<Type, ParseError> {
        let left = self.type_app()?;
        self.skip_trivia()?;
        if self.peek() == Some(b'-') && self.peek_at(1) == Some(b'>') {
            self.expect_arrow()?;
            let right = self.type_arrow()?;
            Ok(Type::Fn(Box::new(left), Box::new(right)))
        } else {
            Ok(left)
        }
    }

    /// One or more atoms in a row: `Int`, `List a`, `Map k v`, or (spec
    /// §10.5) `f a`, `f a b` for a lowercase constructor-*variable* head --
    /// only these two head shapes can take arguments this way, since a
    /// tuple or `Unit` is always an atom on its own (`a b` where
    /// `a` isn't the *head* of anything is not valid Knot; `(a, b) c` isn't
    /// either). A variable head with zero trailing atoms stays a bare
    /// `Type::Var` (unchanged from before this could ever take arguments at
    /// all) rather than becoming a vacuous zero-arg `VarApp` -- the two
    /// shapes mean different things downstream (an ordinary type variable
    /// vs. one a constraint must give `Collection`/`Context` for anything
    /// to ever resolve against it), so they should never collapse into one
    /// representation just because they happen to coincide at zero args.
    fn type_app(&mut self) -> Result<Type, ParseError> {
        let head = self.type_atom()?;
        let name = match &head {
            Type::Named(name, _) => name.clone(),
            Type::Var(name) => name.clone(),
            _ => return Ok(head),
        };
        // A parenthesized head can already carry arguments: `(Maybe Float)`
        // must retain Float when the enclosing application has no new atoms.
        let mut args = match &head {
            Type::Named(_, args) => args.clone(),
            _ => Vec::new(),
        };
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if !self.continues_layout() {
                *self = checkpoint;
                break;
            }
            match self.type_atom() {
                Ok(arg) => args.push(arg),
                Err(err) if err.fatal => return Err(err),
                Err(_) => {
                    *self = checkpoint;
                    break;
                }
            }
        }
        match head {
            Type::Named(..) => Ok(Type::Named(name, args)),
            Type::Var(..) if args.is_empty() => Ok(Type::Var(name)),
            Type::Var(..) => Ok(Type::VarApp(name, args)),
            _ => unreachable!("matched above"),
        }
    }

    /// `pub` because M5's `instance` declarations reuse it directly for the
    /// target type (`instance Eq Shape where` / `instance Eq (Maybe a) where`) --
    /// a single atom, same reasoning as constructor/lambda arguments elsewhere:
    /// anything with its own type arguments must be parenthesized there.
    pub fn type_atom(&mut self) -> Result<Type, ParseError> {
        self.skip_trivia()?;
        match self.peek() {
            Some(b'(') => self.type_paren_or_tuple(),
            Some(b'{') => Err(ParseError::new(
                ErrorKind::Custom(
                    "there are no anonymous record types: declare one with \
                     `data Point = Point { x :: Float, y :: Float }`"
                        .to_string(),
                ),
                Span::new(self.pos.offset, self.pos.offset + 1),
            )
            .fatal()),
            Some(b) if b.is_ascii_uppercase() => {
                let name = self.qualified_upper_start()?.node;
                Ok(Type::Named(name, Vec::new()))
            }
            Some(b'_') if self.in_type_argument && !self.value_ident_at(1) => {
                self.bump();
                Ok(Type::Var("_".to_string()))
            }
            _ if self.peek_keyword("forall") => Err(ParseError::new(
                ErrorKind::Custom(
                    "a `forall` belongs in front of a whole signature: \
                     `f :: forall a. a -> a`"
                        .to_string(),
                ),
                Span::new(self.pos.offset, self.pos.offset),
            )
            .fatal()),
            _ if self.starts_value_ident() => {
                let name = self.lower_ident()?.node;
                Ok(Type::Var(name))
            }
            _ => Err(ParseError::new(
                ErrorKind::Expected("a type"),
                Span::new(self.pos.offset, self.pos.offset),
            )),
        }
    }

    /// `()` (Unit), `(T)` (parens are pure grouping, transparent), or `(T, T, ...)`
    /// (a fixed-size tuple, with no upper arity limit).
    fn type_paren_or_tuple(&mut self) -> Result<Type, ParseError> {
        self.bump(); // '('
        self.skip_trivia()?;
        if self.peek() == Some(b')') {
            self.bump();
            return Ok(Type::Unit);
        }
        let first = self.type_arrow()?;
        self.skip_trivia()?;
        if self.peek() == Some(b',') {
            let mut elements = vec![first];
            while self.peek() == Some(b',') {
                self.bump();
                self.skip_trivia()?;
                elements.push(self.type_arrow()?);
                self.skip_trivia()?;
            }
            self.expect_byte(b')')?;
            Ok(Type::Tuple(elements))
        } else {
            self.expect_byte(b')')?;
            Ok(first)
        }
    }

    /// The braces of a record declaration, `{ x :: Float, y :: Float }`, with
    /// the cursor on the `{`.
    pub(crate) fn record_field_decls(&mut self) -> Result<Vec<(String, Type)>, ParseError> {
        self.bump(); // '{'
        self.skip_trivia()?;
        let mut fields = Vec::new();
        if self.peek() != Some(b'}') {
            fields.push(self.record_field_decl()?);
            self.skip_trivia()?;
            while self.peek() == Some(b',') {
                self.bump();
                self.skip_trivia()?;
                fields.push(self.record_field_decl()?);
                self.skip_trivia()?;
            }
        }
        self.expect_byte(b'}')?;
        Ok(fields)
    }

    fn record_field_decl(&mut self) -> Result<(String, Type), ParseError> {
        let name = self.lower_ident()?.node;
        self.skip_trivia()?;
        if !(self.peek() == Some(b':') && self.peek_at(1) == Some(b':')) {
            return Err(ParseError::new(
                ErrorKind::Custom("a record field is written `name :: Type`".to_string()),
                Span::new(self.pos.offset, self.pos.offset),
            )
            .fatal());
        }
        self.bump();
        self.bump();
        self.skip_trivia()?;
        let ty = self.type_arrow()?;
        Ok((name, ty))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(src: &str) -> Type {
        let mut s = ParseState::new(src);
        let result = s.type_arrow().unwrap();
        assert!(
            s.is_eof(),
            "leftover input: {:?}",
            s.text_since(s.pos.offset)
        );
        result
    }

    fn named(name: &str) -> Type {
        Type::Named(name.to_string(), Vec::new())
    }

    #[test]
    fn plain_named_type() {
        assert_eq!(ty("Int"), named("Int"));
    }

    #[test]
    fn type_variable() {
        assert_eq!(ty("a"), Type::Var("a".to_string()));
    }

    #[test]
    fn a_lowercase_head_applied_to_one_argument_is_a_var_app() {
        assert_eq!(
            ty("f a"),
            Type::VarApp("f".to_string(), vec![Type::Var("a".to_string())])
        );
    }

    #[test]
    fn a_lowercase_head_applied_to_two_arguments_collects_both() {
        assert_eq!(
            ty("f a b"),
            Type::VarApp(
                "f".to_string(),
                vec![Type::Var("a".to_string()), Type::Var("b".to_string())]
            )
        );
    }

    #[test]
    fn a_lowercase_head_with_no_trailing_atoms_stays_a_bare_var() {
        // Zero args must not collapse into a vacuous VarApp("f", []) -- see
        // type_app's own doc comment on why these stay distinct shapes.
        assert_eq!(ty("f"), Type::Var("f".to_string()));
    }

    #[test]
    fn unit_type() {
        assert_eq!(ty("()"), Type::Unit);
    }

    #[test]
    fn parens_are_transparent_grouping() {
        assert_eq!(ty("(Int)"), named("Int"));
    }

    #[test]
    fn tuple_pair() {
        assert_eq!(
            ty("(Int, String)"),
            Type::Tuple(vec![named("Int"), named("String")])
        );
    }

    #[test]
    fn tuple_triple() {
        assert_eq!(
            ty("(Float, Float, Float)"),
            Type::Tuple(vec![named("Float"), named("Float"), named("Float")])
        );
    }

    #[test]
    fn arrow_is_right_associative() {
        assert_eq!(
            ty("Int -> Int -> Bool"),
            Type::Fn(
                Box::new(named("Int")),
                Box::new(Type::Fn(Box::new(named("Int")), Box::new(named("Bool"))))
            )
        );
    }

    #[test]
    fn single_argument_application() {
        assert_eq!(
            ty("List a"),
            Type::Named("List".to_string(), vec![Type::Var("a".to_string())])
        );
        assert_eq!(ty("(Maybe Float)"), ty("Maybe Float"));
        assert_eq!(ty("((Maybe Float))"), ty("Maybe Float"));
        assert_eq!(ty("(Map String) Int"), ty("Map String Int"));
    }

    #[test]
    fn multi_argument_application() {
        assert_eq!(
            ty("Map k v"),
            Type::Named(
                "Map".to_string(),
                vec![Type::Var("k".to_string()), Type::Var("v".to_string())]
            )
        );
    }

    #[test]
    fn parenthesized_argument() {
        assert_eq!(
            ty("Map (List Int) String"),
            Type::Named(
                "Map".to_string(),
                vec![
                    Type::Named("List".to_string(), vec![named("Int")]),
                    named("String")
                ]
            )
        );
    }

    #[test]
    fn qualified_type_name() {
        assert_eq!(
            ty("List.List Int"),
            Type::Named("List.List".to_string(), vec![named("Int")])
        );
    }

    #[test]
    fn a_lowercase_head_does_consume_trailing_atoms_as_a_var_app() {
        // Was "a b is not valid Knot at the type level" before spec §10.5's
        // constructor-variable support -- `a` applied to `b` is now a real
        // VarApp, consuming the whole input, not two separate leftover atoms.
        let mut s = ParseState::new("a b");
        let result = s.type_arrow().unwrap();
        assert_eq!(
            result,
            Type::VarApp("a".to_string(), vec![Type::Var("b".to_string())])
        );
        assert!(s.is_eof());
    }

    #[test]
    fn anonymous_record_types_are_rejected() {
        for src in ["{ x :: Float }", "{ x : Float }", "{ r | x : Float }"] {
            let mut s = ParseState::new(src);
            assert!(s.type_arrow().is_err(), "{src}");
        }
    }

    #[test]
    fn signature_without_constraints() {
        let mut s = ParseState::new("a -> a -> Bool");
        let sig = s.type_signature().unwrap();
        assert!(sig.constraints.is_empty());
        assert_eq!(
            sig.ty,
            Type::Fn(
                Box::new(Type::Var("a".to_string())),
                Box::new(Type::Fn(
                    Box::new(Type::Var("a".to_string())),
                    Box::new(named("Bool"))
                ))
            )
        );
    }

    #[test]
    fn signature_with_single_unparenthesized_constraint() {
        let mut s = ParseState::new("Ord a => a -> a -> a");
        let sig = s.type_signature().unwrap();
        assert_eq!(
            sig.constraints,
            vec![Constraint {
                interface: "Ord".to_string(),
                args: vec![Type::Var("a".to_string())]}]
        );
    }

    #[test]
    fn signature_with_multiple_parenthesized_constraints() {
        let mut s = ParseState::new("(Integral a, Num b) => a -> b");
        let sig = s.type_signature().unwrap();
        assert_eq!(
            sig.constraints,
            vec![
                Constraint {
                    interface: "Integral".to_string(),
                    args: vec![Type::Var("a".to_string())]},
                Constraint {
                    interface: "Num".to_string(),
                    args: vec![Type::Var("b".to_string())]},
            ]
        );
        assert_eq!(
            sig.ty,
            Type::Fn(
                Box::new(Type::Var("a".to_string())),
                Box::new(Type::Var("b".to_string()))
            )
        );
    }

    #[test]
    fn signature_constrained_by_collection_over_a_var_app() {
        let mut s = ParseState::new("Collection f => f a -> f b");
        let sig = s.type_signature().unwrap();
        assert_eq!(
            sig.constraints,
            vec![Constraint {
                interface: "Collection".to_string(),
                args: vec![Type::Var("f".to_string())]}]
        );
        assert_eq!(
            sig.ty,
            Type::Fn(
                Box::new(Type::VarApp(
                    "f".to_string(),
                    vec![Type::Var("a".to_string())]
                )),
                Box::new(Type::VarApp(
                    "f".to_string(),
                    vec![Type::Var("b".to_string())]
                ))
            )
        );
    }

    #[test]
    fn plain_tuple_signature_is_not_mistaken_for_constraints() {
        // The critical backtracking-correctness case: `(Int, String)` looks
        // exactly like the start of a constraint list until the parser discovers
        // there's no `=>` after the closing paren -- it must fall back to parsing
        // the whole thing as an ordinary tuple type, not fail or misparse.
        let mut s = ParseState::new("(Int, String)");
        let sig = s.type_signature().unwrap();
        assert!(sig.constraints.is_empty());
        assert_eq!(sig.ty, Type::Tuple(vec![named("Int"), named("String")]));
    }
}
