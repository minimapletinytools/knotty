//! Module header, export list and imports. Wraps `parse_decls` (decl.rs) with
//! the pieces that only a full module needs; the bare declaration list is kept
//! reusable on its own since most of the test corpus is fragments below the
//! module level (see decl.rs's doc comment).

use crate::ast::decl::{ExposedItem, Exports, Import, ImportNames, Module};
use crate::error::{ErrorKind, ParseError};
use crate::span::Span;
use crate::state::ParseState;

impl<'a> ParseState<'a> {
    /// A full module: header, imports, then declarations. Bails on the first
    /// error and on any trailing content left after the last declaration,
    /// matching Elm's own v0 behavior rather than attempting multi-error
    /// recovery.
    pub fn parse_module(&mut self) -> Result<Module, ParseError> {
        self.skip_trivia()?;
        let (name, exports) = self.module_header()?;
        self.skip_trivia()?;
        let mut imports = Vec::new();
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if self.peek_keyword("import") {
                imports.push(self.import_decl()?);
            } else {
                *self = checkpoint;
                break;
            }
        }
        let decls = self.parse_decls()?;
        self.skip_trivia()?;
        if !self.is_eof() {
            return Err(ParseError::new(
                ErrorKind::Custom(
                    "unexpected trailing content after the last declaration".to_string(),
                ),
                Span::new(self.pos.offset, self.pos.offset),
            ));
        }
        Ok(Module {
            name,
            exports,
            imports,
            decls,
        })
    }

    fn module_header(&mut self) -> Result<(Vec<String>, Exports), ParseError> {
        self.expect_keyword("module")?;
        self.skip_trivia()?;
        let name = self.dotted_upper_path()?;
        self.skip_trivia()?;
        self.reject_exposing("a module header is `module M (names) where`, or `module M where` to export everything")?;
        let exports = if self.peek() == Some(b'(') {
            Exports::Some(self.name_list()?)
        } else {
            Exports::All
        };
        self.expect_keyword("where")?;
        Ok((name, exports))
    }

    /// `import [qualified] M [as X] [(names) | hiding (names)]`. The import ends
    /// at the first token that is not indented past the `import` keyword.
    fn import_decl(&mut self) -> Result<Import, ParseError> {
        let start = self.pos.offset;
        self.with_indent(|state| {
            state.expect_keyword("import")?;
            let qualified = state.import_word("qualified")?;
            state.skip_trivia()?;
            let module = state.dotted_upper_path()?;
            let alias = if state.import_word("as")? {
                state.skip_trivia()?;
                Some(state.upper_ident_segment()?.node)
            } else {
                None
            };
            let names = if state.import_word("hiding")? {
                state.skip_trivia()?;
                ImportNames::Hiding(state.name_list()?)
            } else {
                let end = state.clone();
                state.skip_trivia()?;
                if state.continues_layout() {
                    state.reject_exposing("an import list follows the module name: `import M (names)`; `import M` brings in everything")?;
                }
                if state.continues_layout() && state.peek() == Some(b'(') {
                    ImportNames::Only(state.name_list()?)
                } else {
                    *state = end;
                    ImportNames::All
                }
            };
            Ok(Import {
                module,
                qualified,
                alias,
                names,
                generated: false,
                span: Span::new(start, state.pos.offset),
            })
        })
    }

    /// Consumes `word` if it is the import's next token. These words are
    /// ordinary identifiers everywhere else.
    fn import_word(&mut self, word: &'static str) -> Result<bool, ParseError> {
        let checkpoint = self.clone();
        self.skip_trivia()?;
        if self.continues_layout() && self.peek_keyword(word) {
            self.expect_keyword(word)?;
            Ok(true)
        } else {
            *self = checkpoint;
            Ok(false)
        }
    }

    fn reject_exposing(&self, message: &str) -> Result<(), ParseError> {
        if !self.peek_keyword("exposing") {
            return Ok(());
        }
        Err(ParseError::new(
            ErrorKind::Custom(message.to_string()),
            Span::new(self.pos.offset, self.pos.offset + "exposing".len() as u32),
        ))
    }

    /// A dot-separated all-uppercase path (`Geometry`, `Geometry.Shapes`). Not
    /// the same helper as `qualified_upper_start` (used for *value* references
    /// like `List.map`) — a module path never ends in a lowercase segment.
    fn dotted_upper_path(&mut self) -> Result<Vec<String>, ParseError> {
        let mut segments = vec![self.upper_ident_segment()?.node];
        while self.peek() == Some(b'.')
            && matches!(self.peek_at(1), Some(b) if b.is_ascii_uppercase())
        {
            self.bump();
            segments.push(self.upper_ident_segment()?.node);
        }
        Ok(segments)
    }

    /// The parenthesized names of an export list, an import list or a `hiding`
    /// list. It may be empty.
    fn name_list(&mut self) -> Result<Vec<ExposedItem>, ParseError> {
        self.expect_byte(b'(')?;
        self.skip_trivia()?;
        let mut items = Vec::new();
        if self.peek() != Some(b')') {
            items.push(self.exposed_item()?);
            self.skip_trivia()?;
            while self.peek() == Some(b',') {
                self.bump();
                self.skip_trivia()?;
                items.push(self.exposed_item()?);
                self.skip_trivia()?;
            }
        }
        self.expect_byte(b')')?;
        Ok(items)
    }

    /// `distance`, `(+++)`, `Point`, `Shape(..)`, or `Point(Point, x)`, which
    /// names constructors and fields of the type. An operator is listed
    /// by its parenthesized name, like Haskell's `module M ((+++)) where`.
    fn exposed_item(&mut self) -> Result<ExposedItem, ParseError> {
        self.skip_trivia()?;
        if self.starts_value_ident() || self.peek() == Some(b'(') {
            return Ok(ExposedItem::Value(self.decl_name()?.node));
        }
        let name = self.upper_ident_segment()?.node;
        self.skip_trivia()?;
        if self.peek() == Some(b'(') {
            self.bump();
            self.skip_trivia()?;
            if self.peek() == Some(b'.') {
                self.expect_dotdot()?;
                self.skip_trivia()?;
                self.expect_byte(b')')?;
                return Ok(ExposedItem::TypeWithVariants(name));
            }
            let mut items = Vec::new();
            if self.peek() != Some(b')') {
                items.push(self.type_item()?);
                self.skip_trivia()?;
                while self.peek() == Some(b',') {
                    self.bump();
                    self.skip_trivia()?;
                    items.push(self.type_item()?);
                    self.skip_trivia()?;
                }
            }
            self.expect_byte(b')')?;
            Ok(ExposedItem::TypeWithItems(name, items))
        } else {
            Ok(ExposedItem::TypeOnly(name))
        }
    }

    /// A constructor or a field, inside the parentheses of `Point(Point, x)`.
    fn type_item(&mut self) -> Result<String, ParseError> {
        if self.starts_value_ident() {
            Ok(self.lower_ident()?.node)
        } else {
            Ok(self.upper_ident_segment()?.node)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(src: &str) -> Module {
        ParseState::new(src)
            .parse_module()
            .unwrap_or_else(|e| panic!("{src}: {}", e.render(src)))
    }

    /// The single import of a module that holds only that import.
    fn import(src: &str) -> Import {
        let m = module(&format!("module Example where\n\n{src}\n\nx = 1"));
        assert_eq!((m.imports.len(), m.decls.len()), (1, 1), "{src}");
        m.imports.into_iter().next().unwrap()
    }

    fn value(name: &str) -> ExposedItem {
        ExposedItem::Value(name.to_string())
    }

    fn message(src: &str) -> String {
        ParseState::new(src).parse_module().unwrap_err().render(src)
    }

    #[test]
    fn export_lists_name_values_types_and_operators() {
        let m = module("module Geometry (Point, distance, Shape(..), (|+|)) where");
        assert_eq!(m.name, vec!["Geometry".to_string()]);
        assert_eq!(
            m.exports,
            Exports::Some(vec![
                ExposedItem::TypeOnly("Point".to_string()),
                value("distance"),
                ExposedItem::TypeWithVariants("Shape".to_string()),
                value("|+|"),
            ])
        );
        assert_eq!(module("module M () where").exports, Exports::Some(vec![]));
    }

    #[test]
    fn a_type_may_list_its_constructors_and_fields() {
        let with = |items: &[&str]| {
            ExposedItem::TypeWithItems(
                "Point".to_string(),
                items.iter().map(|i| i.to_string()).collect(),
            )
        };
        for (list, items) in [
            ("Point(Point)", &["Point"][..]),
            ("Point ( Point , x )", &["Point", "x"]),
            ("Point(x)", &["x"]),
            ("Point()", &[]),
        ] {
            let expected = vec![with(items)];
            assert_eq!(
                module(&format!("module M ({list}) where")).exports,
                Exports::Some(expected.clone()),
                "{list}"
            );
            assert_eq!(
                import(&format!("import M ({list})")).names,
                ImportNames::Only(expected.clone())
            );
            assert_eq!(
                import(&format!("import M hiding ({list})")).names,
                ImportNames::Hiding(expected)
            );
        }
        for list in ["Point(x,)", "Point(.., x)", "Point(x y)", "Point((+))", "Point(M.x)"] {
            let source = format!("module M ({list}) where");
            assert!(ParseState::new(&source).parse_module().is_err(), "{list}");
        }
    }

    #[test]
    fn a_header_without_a_list_exports_everything() {
        let m = module("module Geometry.Shapes where\n\ndata Point = Point { x :: Float, y :: Float }");
        assert_eq!(m.name, vec!["Geometry".to_string(), "Shapes".to_string()]);
        assert_eq!(m.exports, Exports::All);
        assert_eq!(m.decls.len(), 1);
    }

    #[test]
    fn plain_qualified_and_renamed_imports() {
        for (src, qualified, alias) in [
            ("import Map", false, None),
            ("import qualified Map", true, None),
            ("import qualified Map as M", true, Some("M")),
            ("import Map as M", false, Some("M")),
        ] {
            let i = import(src);
            assert_eq!(i.module, vec!["Map".to_string()]);
            assert_eq!((i.qualified, i.alias.as_deref()), (qualified, alias), "{src}");
            assert_eq!(i.names, ImportNames::All);
        }
    }

    #[test]
    fn import_and_hiding_lists() {
        let items = vec![
            value("a"),
            value("b"),
            ExposedItem::TypeWithVariants("T".to_string()),
            value("+++"),
        ];
        assert_eq!(
            import("import M (a, b, T(..), (+++))").names,
            ImportNames::Only(items.clone())
        );
        assert_eq!(
            import("import M hiding\n  (a, b, T(..), (+++))").names,
            ImportNames::Hiding(items)
        );
        assert_eq!(import("import M ()").names, ImportNames::Only(vec![]));
        let i = import("import qualified M as N hiding (a)");
        assert!(i.qualified && i.alias.as_deref() == Some("N"));
        assert_eq!(i.names, ImportNames::Hiding(vec![value("a")]));
    }

    #[test]
    fn an_import_ends_before_the_next_declaration() {
        let m = module(
            "module M where\nimport A\nimport B as C\n(+++) a b = a\nas = 1\nhiding = 2\nexposing = 3",
        );
        assert_eq!((m.imports.len(), m.decls.len()), (2, 4));
        let m = module("module M where\nimport A\nqualified = 1");
        assert_eq!((m.imports.len(), m.decls.len()), (1, 1));
    }

    #[test]
    fn exposing_names_its_replacement() {
        assert!(message("module M exposing (..)\nx = 1").contains("module M where"));
        assert!(message("module M where\nimport N exposing (a)\nx = 1").contains("import M (names)"));
        assert!(ParseState::new("module M (..) where").parse_module().is_err());
        assert!(ParseState::new("module M (a)\nx = 1").parse_module().is_err());
    }

    #[test]
    fn full_module_with_multiple_declarations() {
        let src = "module Geometry (Point, distance) where\n\nimport qualified List\n\ndata Point = Point { x :: Float, y :: Float }\n\ndistance :: Point -> Point -> Float\ndistance a b = 0.0";
        assert_eq!(module(src).decls.len(), 2);
    }

    #[test]
    fn trailing_content_after_last_declaration_is_rejected() {
        let src = "module Example where\n\nx = 1\n@@@";
        assert!(ParseState::new(src).parse_module().is_err());
    }
}
