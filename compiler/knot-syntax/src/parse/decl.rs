//! Declarations: signature+def merging into `FnDef`, `data` and `type`,
//! `instance` declarations, and the top-level declaration-list layout block
//! shared by both a bare fragment (most of the test corpus) and a full module
//! (which wraps this with a header and imports — see `module.rs`).

use crate::ast::decl::{
    Assoc, DataInstanceDecl, Decl, Fixity, FixityDecl, FnDef, InstanceDecl, InterfaceDecl,
};
use crate::ast::ty::Type;
use crate::ast::ty::TypeSignature;
use crate::error::{ErrorKind, ParseError};
use crate::span::{Span, Spanned};
use crate::state::ParseState;

/// A top-level item before it's known to be a definition or a bare
/// signature.
enum FnItem {
    Def(FnDef),
    Sig(String, Spanned<TypeSignature>),
}

/// Mirrors `Decl::TypeDecl`'s own field shape: name, type params, variants
/// (each a constructor name plus its argument types), derived interfaces and
/// record field names.
type TypeDeclParts = (
    String,
    Vec<String>,
    Vec<(String, Vec<Type>)>,
    Vec<String>,
    Option<Vec<String>>,
);

/// One constructor of a type declaration, with its field names if it was
/// written with braces and the offset where they open.
type Variant = (String, Vec<Type>, Option<(Vec<String>, u32)>);

impl<'a> ParseState<'a> {
    /// A declaration list with no module header/imports required — most of the
    /// test corpus is fragments at this level (M2–M4 grammar layers were tested
    /// before the module system existed), and `parse_module` builds on top of
    /// this for the real thing.
    pub fn parse_decls(&mut self) -> Result<Vec<Spanned<Decl>>, ParseError> {
        self.skip_trivia()?;
        if self.is_eof() {
            return Ok(Vec::new());
        }
        self.with_indent(|state| {
            let col = state.pos.col;
            let mut decls = vec![state.top_level_decl(col)?];
            loop {
                let checkpoint = state.clone();
                state.skip_trivia()?;
                if state.is_eof() {
                    break;
                }
                if state.check_aligned(col).is_err() {
                    *state = checkpoint;
                    break;
                }
                decls.push(state.top_level_decl(col)?);
            }
            Ok(decls)
        })
    }

    /// A leading `#name(args)`/`#{...}` (spec §13.1) attaches to `FnDef`'s own
    /// `annotations` field. `data`/`type`/`instance` declarations don't
    /// carry annotations in v0 (a resolved open question — possible V2
    /// feature), so one appearing there is a clear error rather than being
    /// silently accepted and dropped.
    pub(crate) fn top_level_decl(&mut self, col: u32) -> Result<Spanned<Decl>, ParseError> {
        let start = self.pos;
        self.skip_trivia()?;
        self.reject_at_sign()?;
        let annotations = if self.at_annotation() {
            self.annotation_list()?
        } else {
            Vec::new()
        };
        self.skip_trivia()?;
        let decl = if self.peek_keyword("data") {
            self.data_decl()?
        } else if self.peek_keyword("type") {
            let (name, params, ty) = self.type_alias_decl()?;
            Decl::TypeAlias(name, params, ty)
        } else if self.peek_keyword("instance") {
            Decl::Instance(self.instance_decl()?)
        } else if self.peek_keyword("class") {
            Decl::Interface(self.interface_decl()?)
        } else if ["infixl", "infixr", "infix"]
            .iter()
            .any(|k| self.peek_keyword(k))
        {
            Decl::Fixity(self.fixity_decl()?)
        } else {
            self.reject_newtype_instance()?;
            let old_class = self.peek_keyword("interface");
            match self.fn_item(col) {
                Ok(FnItem::Def(f)) => Decl::Fn(f),
                Ok(FnItem::Sig(name, sig)) => Decl::Primitive(name, sig),
                // `interface` is an ordinary name, so only a failed
                // definition of it is worth explaining.
                Err(_) if old_class => {
                    return Err(ParseError::new(
                        ErrorKind::Custom(
                            "a class is declared with `class`, not `interface`".to_string(),
                        ),
                        Span::new(start.offset, start.offset),
                    )
                    .fatal())
                }
                Err(error) => return Err(error),
            }
        };
        let decl = match decl {
            Decl::Fn(mut f) => {
                f.annotations = annotations;
                Decl::Fn(f)
            }
            other if annotations.is_empty() => other,
            _ => {
                return Err(ParseError::new(
                    ErrorKind::Custom(
                        "annotations are not supported on data/type/instance/fixity declarations in v0"
                            .to_string(),
                    ),
                    Span::new(start.offset, start.offset),
                )
                .fatal());
            }
        };
        Ok(Spanned::new(Span::new(start.offset, self.pos.offset), decl))
    }

    /// A signature (`name :: Type`) and its definition (`name arg = expr`) are
    /// two source lines but one `FnDef` — after an optional signature, this
    /// requires the *next* aligned item to share the same name and treats it as
    /// the definition, rather than leaving the outer declaration-list loop to
    /// (incorrectly) treat it as an unrelated sibling declaration.
    pub(crate) fn fn_decl(&mut self, col: u32) -> Result<FnDef, ParseError> {
        self.skip_trivia()?;
        self.reject_at_sign()?;
        let annotations = if self.at_annotation() {
            self.annotation_list()?
        } else {
            Vec::new()
        };
        self.skip_trivia()?;
        match self.fn_item(col)? {
            FnItem::Def(mut f) => {
                f.annotations = annotations;
                Ok(f)
            }
            FnItem::Sig(name, _) => Err(ParseError::new(
                ErrorKind::Custom(format!(
                    "expected a definition for `{name}` after its signature"
                )),
                Span::new(self.pos.offset, self.pos.offset),
            )),
        }
    }

    /// A definition, optionally preceded by its signature, or a signature
    /// with no definition after it (a primitive, or a class method
    /// without a default). Whether a bare signature is allowed is up to the
    /// caller and `validate`.
    fn fn_item(&mut self, col: u32) -> Result<FnItem, ParseError> {
        let name = self.decl_name()?.node;
        self.skip_trivia()?;

        let signature = if self.peek() == Some(b':') && self.peek_at(1) == Some(b':') {
            let sig_start = self.pos;
            self.bump();
            self.bump();
            self.skip_trivia()?;
            let sig = self.type_signature()?;
            let sig_span = Span::new(sig_start.offset, self.pos.offset);
            let sig = Spanned::new(sig_span, sig);
            let after_sig = self.clone();
            self.skip_trivia()?;
            let same_name_follows = !self.is_eof()
                && self.check_aligned(col).is_ok()
                && self
                    .try_parse(Self::decl_name)
                    .is_ok_and(|n| n.node == name);
            if !same_name_follows {
                *self = after_sig;
                return Ok(FnItem::Sig(name, sig));
            }
            Some(sig)
        } else {
            None
        };

        let mut params = Vec::new();
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if self.peek() == Some(b'=') || !self.continues_layout() {
                *self = checkpoint;
                break;
            }
            match self.pattern_atom() {
                Ok(p) => params.push(p),
                Err(err) if err.fatal => return Err(err),
                Err(_) => {
                    *self = checkpoint;
                    break;
                }
            }
        }
        self.expect_byte(b'=')?;
        self.skip_trivia()?;
        let body = self.expr()?;
        Ok(FnItem::Def(FnDef {
            name,
            signature,
            params,
            body,
            annotations: Vec::new(),
        }))
    }

    /// `class [Context =>] Name var where` followed by an indented block
    /// of method signatures and default definitions (spec §10.2).
    fn interface_decl(&mut self) -> Result<InterfaceDecl, ParseError> {
        self.expect_keyword("class")?;
        self.skip_trivia()?;
        let superclasses = self
            .try_parse(Self::constraint_list_arrow)
            .unwrap_or_default();
        let name = self.upper_ident_segment()?.node;
        self.skip_trivia()?;
        let mut vars = vec![self.lower_ident()?.node];
        self.skip_trivia()?;
        while !self.peek_keyword("where") {
            vars.push(self.lower_ident()?.node);
            self.skip_trivia()?;
        }
        self.expect_keyword("where")?;
        let mut decl = InterfaceDecl {
            name,
            vars,
            superclasses,
            methods: Vec::new(),
            defaults: Vec::new(),
        };
        self.skip_trivia()?;
        if self.is_eof() || !self.continues_layout() {
            return Ok(decl);
        }
        self.with_indent(|state| {
            let col = state.pos.col;
            loop {
                state.reject_associated(
                    "an associated family is not supported: declare a `data family` at the top \
                     level of the module",
                )?;
                match state.fn_item(col)? {
                    FnItem::Sig(name, sig) => decl.methods.push((name, sig)),
                    FnItem::Def(mut f) => {
                        if let Some(sig) = f.signature.take() {
                            decl.methods.push((f.name.clone(), sig));
                        }
                        decl.defaults.push(f);
                    }
                }
                let checkpoint = state.clone();
                state.skip_trivia()?;
                if state.is_eof() || state.check_aligned(col).is_err() {
                    *state = checkpoint;
                    break;
                }
            }
            Ok(())
        })?;
        Ok(decl)
    }

    /// A declaration's name: an ordinary `lower_ident`, or an operator symbol
    /// wrapped in parens — a class method (`(==)`) or a user-defined
    /// operator (`(+++)`).
    pub(crate) fn decl_name(&mut self) -> Result<Spanned<String>, ParseError> {
        self.skip_trivia()?;
        if self.peek() != Some(b'(') {
            return self.lower_ident();
        }
        let start = self.pos;
        self.bump(); // '('
        let Some(symbol) = self.peek_operator_symbol() else {
            return Err(ParseError::new(
                ErrorKind::Expected("an operator symbol"),
                Span::new(self.pos.offset, self.pos.offset),
            ));
        };
        for _ in 0..symbol.len() {
            self.bump();
        }
        self.expect_byte(b')')?;
        Ok(Spanned::new(
            Span::new(start.offset, self.pos.offset),
            symbol.to_string(),
        ))
    }

    /// `infixl 6 (+++)`, `` infixr 5 (:), `cons` ``, `infix 4 (~=)`: an
    /// associativity keyword, a precedence 0-9, then one or more operators,
    /// each a parenthesized symbol or a backticked function name (spec §7.4).
    pub fn fixity_decl(&mut self) -> Result<FixityDecl, ParseError> {
        self.skip_trivia()?;
        let assoc = if self.peek_keyword("infixl") {
            self.expect_keyword("infixl")?;
            Assoc::Left
        } else if self.peek_keyword("infixr") {
            self.expect_keyword("infixr")?;
            Assoc::Right
        } else {
            self.expect_keyword("infix")?;
            Assoc::None
        };
        self.skip_trivia()?;
        let precedence = match (self.peek(), self.peek_at(1)) {
            (Some(d), next)
                if d.is_ascii_digit() && !next.is_some_and(|b| b.is_ascii_alphanumeric()) =>
            {
                self.bump();
                d - b'0'
            }
            _ => {
                return Err(ParseError::new(
                    ErrorKind::Expected("a precedence from 0 to 9"),
                    Span::new(self.pos.offset, self.pos.offset),
                )
                .fatal())
            }
        };
        let mut operators = vec![self.fixity_operator()?];
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if self.peek() != Some(b',') {
                *self = checkpoint;
                break;
            }
            self.bump();
            operators.push(self.fixity_operator()?);
        }
        Ok(FixityDecl {
            fixity: Fixity { assoc, precedence },
            operators,
        })
    }

    /// One operator in a fixity declaration: `(+++)` or `` `div` ``.
    fn fixity_operator(&mut self) -> Result<Spanned<String>, ParseError> {
        self.skip_trivia()?;
        if self.peek() == Some(b'`') {
            let start = self.pos;
            self.bump();
            let name = self.lower_ident()?.node;
            self.expect_byte(b'`')?;
            return Ok(Spanned::new(Span::new(start.offset, self.pos.offset), name));
        }
        if self.peek() != Some(b'(') {
            return Err(ParseError::new(
                ErrorKind::Expected("an operator like `(+++)` or `` `name` ``"),
                Span::new(self.pos.offset, self.pos.offset),
            )
            .fatal());
        }
        self.decl_name()
    }

    fn type_params(&mut self) -> Result<Vec<String>, ParseError> {
        let mut params = Vec::new();
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            // An opaque `data Int` ends at the line; the next declaration
            // starts back at the block's column.
            if !self.starts_value_ident() || !self.continues_layout() {
                *self = checkpoint;
                break;
            }
            params.push(self.lower_ident()?.node);
        }
        Ok(params)
    }

    fn type_alias_decl(&mut self) -> Result<(String, Vec<String>, Type), ParseError> {
        self.expect_keyword("type")?;
        self.skip_trivia()?;
        if self.peek_keyword("alias") {
            return Err(self.alias_error("a type alias is declared with `type`, not `type alias`"));
        }
        if self.peek_keyword("family") || self.peek_keyword("instance") {
            return Err(self.alias_error(
                "type synonym families are not supported: only data families exist, declared \
                 with `data family` and `data instance`",
            ));
        }
        let name = self.upper_ident_segment()?.node;
        let params = self.type_params()?;
        self.skip_trivia()?;
        if self.peek() != Some(b'=') {
            return Err(self.alias_error("`type` needs `= SomeType`; use `data` for a new type"));
        }
        self.bump();
        self.skip_trivia()?;
        let ty = self.type_arrow()?;
        let end = self.clone();
        self.skip_trivia()?;
        if self.peek() == Some(b'|') || self.peek_keyword("deriving") {
            return Err(self.alias_error(
                "`type` only names an existing type; use `data` to declare constructors",
            ));
        }
        *self = end;
        Ok((name, params, ty))
    }

    fn alias_error(&self, message: &str) -> ParseError {
        ParseError::new(
            ErrorKind::Custom(message.to_string()),
            Span::new(self.pos.offset, self.pos.offset),
        )
        .fatal()
    }

    /// A declaration that starts with `data`: a type, a data family or a data
    /// instance.
    fn data_decl(&mut self) -> Result<Decl, ParseError> {
        let start = self.clone();
        self.expect_keyword("data")?;
        self.skip_trivia()?;
        if self.peek_keyword("family") {
            return self.data_family_decl();
        }
        if self.peek_keyword("instance") {
            return self.data_instance_decl();
        }
        *self = start;
        let (name, params, variants, deriving, fields) = self.type_decl()?;
        Ok(Decl::TypeDecl(name, params, variants, deriving, fields))
    }

    /// `data family F a b`, with the cursor on `family`. The declaration ends
    /// after its parameters: it takes no kind signature and no `where`.
    fn data_family_decl(&mut self) -> Result<Decl, ParseError> {
        self.expect_keyword("family")?;
        self.skip_trivia()?;
        let name = self.upper_ident_segment()?.node;
        let mut params = Vec::new();
        let mut end = self.clone();
        loop {
            self.skip_trivia()?;
            if !self.starts_value_ident() || !self.continues_layout() || self.peek_keyword("where")
            {
                break;
            }
            params.push(self.lower_ident()?.node);
            end = self.clone();
        }
        if !self.is_eof() && self.continues_layout() {
            let message = if self.peek_keyword("where") {
                "a data family has no `where`: closed families and GADT-style declarations \
                 are not supported"
            } else if self.peek() == Some(b'=') {
                "a data family has no constructors of its own: declare them with \
                 `data instance`"
            } else {
                "a data family takes only type variable names: kind signatures are not \
                 supported, and every parameter has kind `Type`"
            };
            return Err(self.alias_error(message));
        }
        if params.is_empty() {
            return Err(self.alias_error("a data family needs at least one type parameter"));
        }
        *self = end;
        Ok(Decl::DataFamily(name, params))
    }

    /// `data instance F (T a) = Con a | ...`, with the cursor on `instance`.
    fn data_instance_decl(&mut self) -> Result<Decl, ParseError> {
        self.expect_keyword("instance")?;
        self.skip_trivia()?;
        let family = self.qualified_upper_start()?.node;
        let mut args = Vec::new();
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if self.is_eof() || !self.continues_layout() {
                *self = checkpoint;
                break;
            }
            match self.type_atom() {
                Ok(ty) => args.push(ty),
                Err(err) if err.fatal => return Err(err),
                Err(_) => {
                    *self = checkpoint;
                    break;
                }
            }
        }
        self.skip_trivia()?;
        if self.peek_keyword("where") {
            return Err(self.alias_error(
                "GADT-style data instances are not supported: list the constructors after `=`",
            ));
        }
        if self.peek() == Some(b':') && self.peek_at(1) == Some(b':') {
            return Err(self.alias_error("kind signatures are not supported on a data instance"));
        }
        if self.peek() != Some(b'=') || self.peek_at(1) == Some(b'>') {
            let message = if self.peek() == Some(b'=') {
                "a data instance takes no context before its head"
            } else {
                "a data instance needs at least one constructor after `=`"
            };
            return Err(self.alias_error(message));
        }
        self.bump();
        self.skip_trivia()?;
        let (variants, fields) = self.data_variants()?;
        let checkpoint = self.clone();
        self.skip_trivia()?;
        if self.peek_keyword("deriving") {
            return Err(self.alias_error(
                "a data instance takes no `deriving` clause: declare each class instance \
                 with `instance`",
            ));
        }
        *self = checkpoint;
        Ok(Decl::DataInstance(DataInstanceDecl {
            family,
            args,
            variants,
            fields,
        }))
    }

    /// Rejects `newtype instance`, which no other declaration can start with.
    fn reject_newtype_instance(&self) -> Result<(), ParseError> {
        if !self.peek_keyword("newtype") {
            return Ok(());
        }
        let mut ahead = self.clone();
        ahead.expect_keyword("newtype")?;
        ahead.skip_trivia()?;
        if ahead.peek_keyword("instance") {
            return Err(self.alias_error(
                "`newtype instance` is not supported: declare the instance with `data instance`",
            ));
        }
        Ok(())
    }

    /// Rejects a `data` or `type` declaration inside a class or instance body.
    fn reject_associated(&self, message: &str) -> Result<(), ParseError> {
        if self.peek_keyword("data") || self.peek_keyword("type") {
            return Err(self.alias_error(message));
        }
        Ok(())
    }

    /// The constructors after the `=` of a `data` declaration or a data
    /// instance, with the field names of a record's single constructor.
    fn data_variants(&mut self) -> Result<(Vec<(String, Vec<Type>)>, Option<Vec<String>>), ParseError> {
        let mut variants = vec![self.type_variant()?];
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if self.peek() != Some(b'|') {
                *self = checkpoint;
                break;
            }
            self.bump();
            self.skip_trivia()?;
            variants.push(self.type_variant()?);
        }
        if variants.len() > 1 {
            if let Some((_, open)) = variants.iter().find_map(|v| v.2.as_ref()) {
                return Err(ParseError::new(
                    ErrorKind::Custom(
                        "only a type with a single constructor may name its fields".to_string(),
                    ),
                    Span::new(*open, *open + 1),
                )
                .fatal());
            }
        }
        let fields = variants[0].2.take().map(|(names, _)| names);
        let variants = variants.into_iter().map(|(c, args, _)| (c, args)).collect();
        Ok((variants, fields))
    }

    fn type_decl(&mut self) -> Result<TypeDeclParts, ParseError> {
        self.expect_keyword("data")?;
        self.skip_trivia()?;
        let name = self.upper_ident_segment()?.node;
        let params = self.type_params()?;
        // `data Int`: an opaque type with no constructors, provided by the
        // runtime. Only a library module may declare one (see `validate`).
        let checkpoint = self.clone();
        self.skip_trivia()?;
        if self.peek() != Some(b'=') {
            *self = checkpoint;
            return Ok((name, params, Vec::new(), Vec::new(), None));
        }
        self.expect_byte(b'=')?;
        self.skip_trivia()?;
        let (variants, fields) = self.data_variants()?;
        let checkpoint = self.clone();
        self.skip_trivia()?;
        let deriving = if self.peek_keyword("deriving") {
            self.deriving_clause()?
        } else {
            *self = checkpoint;
            Vec::new()
        };
        Ok((name, params, variants, deriving, fields))
    }

    /// `deriving (Eq, Ord, Show)` or the single-name form `deriving Eq`, with
    /// the `deriving` keyword itself not yet consumed. Which interfaces can
    /// actually be derived (and whether a given ADT's own shape qualifies)
    /// is a semantic question for `knot-checker`, not this layer -- this
    /// only ever collects whatever uppercase names appear here, exactly
    /// like `single_constraint`'s own interface name doesn't get checked
    /// against the closed set until canonicalization either.
    fn deriving_clause(&mut self) -> Result<Vec<String>, ParseError> {
        self.expect_keyword("deriving")?;
        self.skip_trivia()?;
        if self.peek() == Some(b'(') {
            self.bump();
            self.skip_trivia()?;
            let mut names = vec![self.upper_ident_segment()?.node];
            self.skip_trivia()?;
            while self.peek() == Some(b',') {
                self.bump();
                self.skip_trivia()?;
                names.push(self.upper_ident_segment()?.node);
                self.skip_trivia()?;
            }
            self.expect_byte(b')')?;
            Ok(names)
        } else {
            Ok(vec![self.upper_ident_segment()?.node])
        }
    }

    fn type_variant(&mut self) -> Result<Variant, ParseError> {
        let ctor = self.upper_ident_segment()?.node;
        let checkpoint = self.clone();
        self.skip_trivia()?;
        if self.peek() == Some(b'{') && self.continues_layout() {
            let open = self.pos.offset;
            let (names, types) = self.record_field_decls()?.into_iter().unzip();
            return Ok((ctor, types, Some((names, open))));
        }
        *self = checkpoint;
        let mut args = Vec::new();
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if !self.continues_layout() {
                *self = checkpoint;
                break;
            }
            match self.type_atom() {
                Ok(ty) => args.push(ty),
                Err(err) if err.fatal => return Err(err),
                Err(_) => {
                    *self = checkpoint;
                    break;
                }
            }
        }
        Ok((ctor, args, None))
    }

    /// Haskell-style: `instance Eq Shape where (==) a b = ...`. Methods reuse
    /// `fn_decl` directly — since an instance method never repeats its own `::`
    /// signature (it's inherited from the interface), `fn_decl` naturally just
    /// takes the "no signature" branch for each one.
    fn instance_decl(&mut self) -> Result<InstanceDecl, ParseError> {
        self.expect_keyword("instance")?;
        self.skip_trivia()?;
        let constraints = self
            .try_parse(Self::constraint_list_arrow)
            .unwrap_or_default();
        let interface = self.upper_ident_segment()?.node;
        self.skip_trivia()?;
        let mut targets = vec![self.type_atom()?];
        // An instance may leave out `where` and its methods altogether.
        loop {
            let checkpoint = self.clone();
            self.skip_trivia()?;
            if self.is_eof() || !self.continues_layout() {
                *self = checkpoint;
                return Ok(InstanceDecl {
                    interface,
                    constraints,
                    targets,
                    methods: Vec::new(),
                });
            }
            if self.peek_keyword("where") {
                break;
            }
            targets.push(self.type_atom()?);
        }
        self.expect_keyword("where")?;
        // An empty body (nothing indented under `where`) parses fine, so a
        // missing method is reported by the checker as one, not as a parse
        // error.
        let checkpoint = self.clone();
        self.skip_trivia()?;
        if self.is_eof() || !self.continues_layout() {
            *self = checkpoint;
            return Ok(InstanceDecl {
                interface,
                constraints,
                targets,
                methods: Vec::new(),
            });
        }
        let associated = "an associated instance is not supported: declare a `data instance` \
                          at the top level of the module";
        let methods = self.with_indent(|state| {
            let col = state.pos.col;
            state.reject_associated(associated)?;
            let mut methods = vec![state.fn_decl(col)?];
            loop {
                let checkpoint = state.clone();
                state.skip_trivia()?;
                if state.check_aligned(col).is_err() {
                    *state = checkpoint;
                    break;
                }
                state.reject_associated(associated)?;
                methods.push(state.fn_decl(col)?);
            }
            Ok(methods)
        })?;
        Ok(InstanceDecl {
            interface,
            constraints,
            targets,
            methods,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::expr::Expr;
    use crate::ast::pattern::Pattern;
    use crate::ast::ty::Type;

    fn decls(src: &str) -> Vec<Decl> {
        let mut s = ParseState::new(src);
        let result = s.parse_decls().unwrap();
        assert!(
            s.is_eof(),
            "leftover input: {:?}",
            s.text_since(s.pos.offset)
        );
        result.into_iter().map(|d| d.node).collect()
    }

    #[test]
    fn fn_def_without_signature() {
        let ds = decls("myFunc x = x + 1");
        let [Decl::Fn(f)] = ds.as_slice() else {
            panic!("expected one Fn decl")
        };
        assert_eq!(f.name, "myFunc");
        assert!(f.signature.is_none());
        assert_eq!(f.params.len(), 1);
        assert!(matches!(f.body.node, Expr::OpChain(_, _)));
    }

    #[test]
    fn fn_def_with_signature_merges_into_one_decl() {
        let ds = decls("myFunc :: Int -> Int\nmyFunc x = x + 1");
        assert_eq!(ds.len(), 1);
        let [Decl::Fn(f)] = ds.as_slice() else {
            panic!("expected one merged Fn decl")
        };
        assert_eq!(f.name, "myFunc");
        assert!(f.signature.is_some());
        assert_eq!(f.params.len(), 1);
    }

    #[test]
    fn fn_def_with_constrained_signature() {
        let ds = decls("myMax :: Ord a => a -> a -> a\nmyMax x y = if x > y then x else y");
        let [Decl::Fn(f)] = ds.as_slice() else {
            panic!("expected one Fn decl")
        };
        let sig = f.signature.as_ref().unwrap();
        assert_eq!(sig.node.constraints.len(), 1);
    }

    #[test]
    fn signature_without_matching_definition_errors() {
        // It parses as a primitive, which only a library module may declare.
        let src = "module M where\nmyFunc :: Int -> Int\nother x = x";
        assert!(crate::parse(src).is_err());
        let m = crate::parse_library(src).unwrap();
        assert!(matches!(&m.decls[0].node, Decl::Primitive(n, _) if n == "myFunc"));
    }

    #[test]
    fn interface_with_signatures_and_defaults() {
        let src = "module Prelude where\n\
                   class Eq a => Ord a where\n  \
                   compare :: a -> a -> Ordering\n  \
                   (<) :: a -> a -> Bool\n  \
                   (<) x y = True\n  \
                   max :: a -> a -> a\n\
                   data Int\n\
                   x = 1";
        let m = crate::parse_library(src).unwrap();
        let Decl::Interface(i) = &m.decls[0].node else {
            panic!("expected an interface, got {:?}", m.decls[0].node)
        };
        assert_eq!((i.name.as_str(), i.vars[0].as_str()), ("Ord", "a"));
        assert_eq!(i.superclasses.len(), 1);
        let methods: Vec<&str> = i.methods.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(methods, ["compare", "<", "max"]);
        assert_eq!(i.defaults.len(), 1);
        assert!(i.defaults[0].signature.is_none());
        assert!(
            matches!(&m.decls[1].node, Decl::TypeDecl(n, _, v, _, _) if n == "Int" && v.is_empty())
        );
        assert!(crate::parse(src).is_err());
    }

    #[test]
    fn multiple_top_level_decls() {
        let ds = decls("x = 1\ny = 2");
        assert_eq!(ds.len(), 2);
    }

    #[test]
    fn fn_params_do_not_swallow_the_next_sibling_declaration() {
        // Regression guard for exactly the bug `continues_layout` prevents in
        // `fn_decl`'s params loop: without it, a malformed/missing `=` could
        // greedily consume the next declaration's name as a parameter.
        let mut s = ParseState::new("x\ny = 2");
        assert!(s.parse_decls().is_err());
    }

    #[test]
    fn type_alias_declaration() {
        let ds = decls("type Point = (Float, Float)");
        let [Decl::TypeAlias(name, params, ty)] = ds.as_slice() else {
            panic!("expected TypeAlias")
        };
        assert_eq!(name, "Point");
        assert!(params.is_empty());
        assert!(matches!(ty, Type::Tuple(_)));
    }

    #[test]
    fn type_alias_to_a_record_is_rejected() {
        let mut s = ParseState::new("type Point = { x :: Float, y :: Float }");
        assert!(s.parse_decls().is_err());
    }

    #[test]
    fn record_declaration() {
        let ds = decls("data Point = Point { x :: Float, y :: Maybe Float } deriving (Eq)");
        let [Decl::TypeDecl(name, _, variants, deriving, fields)] = ds.as_slice() else {
            panic!("expected TypeDecl")
        };
        assert_eq!(name, "Point");
        assert_eq!(variants.len(), 1);
        assert_eq!(variants[0].1.len(), 2);
        assert_eq!(deriving, &vec!["Eq".to_string()]);
        assert_eq!(fields, &Some(vec!["x".to_string(), "y".to_string()]));
    }

    #[test]
    fn record_declaration_over_several_lines() {
        let ds = decls("data Pair a b = Pair\n  { first :: a\n  , second :: a -> b\n  }\nx = 1");
        let Decl::TypeDecl(_, params, variants, _, fields) = &ds[0] else {
            panic!("expected TypeDecl")
        };
        assert_eq!(params.len(), 2);
        assert!(matches!(variants[0].1[1], Type::Fn(..)));
        assert_eq!(fields.as_ref().map(Vec::len), Some(2));
        assert_eq!(ds.len(), 2);
    }

    #[test]
    fn record_field_rejects_single_colon() {
        let mut s = ParseState::new("data Point = Point { x : Float }");
        assert!(s.parse_decls().is_err());
    }

    #[test]
    fn only_a_single_constructor_may_name_fields() {
        let mut s = ParseState::new("data Shape = Circle { radius :: Float } | Square Float");
        let err = s.parse_decls().unwrap_err();
        assert!(format!("{:?}", err.kind).contains("single constructor"));
    }

    #[test]
    fn earlier_declaration_keywords_name_their_replacement() {
        for (src, hint) in [
            ("type alias Point = Int", "`type`, not `type alias`"),
            ("type Point = Point { x :: Float }", "declare one with `data Point"),
            ("type Shape = Circle | Square", "use `data`"),
            ("type Shape = Circle deriving Eq", "use `data`"),
            ("type Shape", "use `data`"),
            ("interface Eq a where\n  same :: a -> a -> Bool", "`class`, not `interface`"),
        ] {
            let error = ParseState::new(src).parse_decls().unwrap_err();
            assert!(error.render(src).contains(hint), "{}", error.render(src));
        }
        // Neither word is reserved.
        assert_eq!(decls("interface x = x\nalias = 1").len(), 2);
    }

    #[test]
    fn data_family_declaration() {
        let ds = decls("data family Edge from to\nx = 1");
        assert_eq!(
            ds[0],
            Decl::DataFamily("Edge".to_string(), vec!["from".to_string(), "to".to_string()])
        );
        assert!(matches!(&ds[1], Decl::Fn(f) if f.name == "x"));
        // `family` is not a reserved word.
        assert_eq!(decls("family = 1\ninstances family = family").len(), 2);
    }

    #[test]
    fn data_instance_declaration() {
        let ds = decls(
            "data instance Request (Tree a)\n  = Anywhere\n  | At (Request (Tree a)) (Request a)\nx = 1",
        );
        let Decl::DataInstance(instance) = &ds[0] else {
            panic!("expected a data instance, got {:?}", ds[0])
        };
        let tree = Type::Named("Tree".to_string(), vec![Type::Var("a".to_string())]);
        assert_eq!(instance.family, "Request");
        assert_eq!(instance.args, vec![tree.clone()]);
        assert_eq!(instance.variants.len(), 2);
        assert_eq!(
            instance.variants[1].1[0],
            Type::Named("Request".to_string(), vec![tree])
        );
        assert_eq!(instance.fields, None);
        assert_eq!(ds.len(), 2);

        let ds = decls("data instance Families.Edge Int b = Edge { from :: Int, to :: b }");
        let Decl::DataInstance(instance) = &ds[0] else {
            panic!("expected a data instance")
        };
        assert_eq!(instance.family, "Families.Edge");
        assert_eq!(instance.args.len(), 2);
        assert_eq!(instance.fields, Some(vec!["from".to_string(), "to".to_string()]));
    }

    #[test]
    fn family_forms_outside_the_subset_name_what_is_unsupported() {
        for (src, hint) in [
            ("newtype instance Request Int = Exactly Int", "`newtype instance` is not supported"),
            ("type family Element c", "type synonym families are not supported"),
            ("type instance Element (List a) = a", "type synonym families are not supported"),
            ("data family Request a :: Type", "kind signatures are not supported"),
            ("data family Request (a :: Type)", "kind signatures are not supported"),
            ("data family Request a where", "closed families and GADT-style"),
            ("data family Request a = Exactly a", "declare them with `data instance`"),
            ("data family Request", "at least one type parameter"),
            ("data instance Request Int = Exactly Int deriving (Eq)", "no `deriving` clause"),
            ("data instance Request Int where\n  Exactly :: Int", "GADT-style data instances"),
            ("data instance Request Int :: Type", "kind signatures are not supported"),
            ("data instance Request Int", "at least one constructor"),
            ("data instance Eq a => Request a = Exactly a", "no context"),
            (
                "instance Eq Shape where\n  data Request Shape = AnyShape",
                "associated instance is not supported",
            ),
        ] {
            let error = ParseState::new(src).parse_decls().unwrap_err();
            assert!(error.render(src).contains(hint), "{}", error.render(src));
        }
        let class = "module Prelude where\nclass Container f where\n  data Element f\n";
        let error = crate::parse_library(class).unwrap_err();
        assert!(error.render(class).contains("associated family is not supported"));
        // `newtype` is an ordinary name anywhere else.
        assert_eq!(decls("newtype = 1").len(), 1);
    }

    #[test]
    fn only_a_library_or_generated_module_declares_a_family_or_an_instance() {
        for declaration in ["data family Request a", "data instance Request Int = Exactly Int"] {
            let src = format!("module M where\n{declaration}\n");
            let error = crate::parse(&src).unwrap_err();
            assert!(
                error.render(&src).contains("reserved for the standard library"),
                "{}",
                error.render(&src)
            );
            assert!(crate::parse_generated(&src).is_ok());
            assert!(crate::parse_library(&src).is_ok());
        }
        // A generated module is a user module in every other way.
        let class = "module M where\nclass Frob a where\n  frob :: a -> a\n";
        assert!(crate::parse_generated(class).is_err());
    }

    #[test]
    fn adt_multi_variant_declaration() {
        let src = "data Shape\n  = Circle Float\n  | Rectangle Float Float\n  | Triangle Float Float Float";
        let ds = decls(src);
        let [Decl::TypeDecl(name, params, variants, _deriving, _)] = ds.as_slice() else {
            panic!("expected TypeDecl")
        };
        assert_eq!(name, "Shape");
        assert!(params.is_empty());
        assert_eq!(variants.len(), 3);
        assert_eq!(variants[0].0, "Circle");
        assert_eq!(variants[0].1.len(), 1);
        assert_eq!(variants[2].1.len(), 3);
    }

    #[test]
    fn a_user_type_can_reuse_true_and_false_as_its_own_constructor_names() {
        // True/False are prelude constructors, not reserved words -- removed
        // from RESERVED_WORDS since they were dead entries there anyway
        // (upper_ident_segment, which parses constructor names, never
        // consulted that lowercase-only list in the first place).
        let ds = decls("data Toggle\n  = True\n  | False");
        let [Decl::TypeDecl(name, params, variants, _deriving, _)] = ds.as_slice() else {
            panic!("expected TypeDecl")
        };
        assert_eq!(name, "Toggle");
        assert!(params.is_empty());
        assert_eq!(variants[0].0, "True");
        assert_eq!(variants[1].0, "False");
    }

    #[test]
    fn adt_with_no_deriving_clause_has_an_empty_list() {
        let ds = decls("data Shape\n  = Circle Float");
        let [Decl::TypeDecl(_, _, _, deriving, _)] = ds.as_slice() else {
            panic!("expected TypeDecl")
        };
        assert!(deriving.is_empty());
    }

    #[test]
    fn adt_deriving_a_single_interface_needs_no_parens() {
        let ds = decls("data Shape\n  = Circle Float\n  deriving Eq");
        let [Decl::TypeDecl(_, _, _, deriving, _)] = ds.as_slice() else {
            panic!("expected TypeDecl")
        };
        assert_eq!(deriving, &vec!["Eq".to_string()]);
    }

    #[test]
    fn adt_deriving_multiple_interfaces_needs_parens() {
        let ds = decls("data Shape\n  = Circle Float\n  deriving (Eq, Ord, Show)");
        let [Decl::TypeDecl(_, _, _, deriving, _)] = ds.as_slice() else {
            panic!("expected TypeDecl")
        };
        assert_eq!(
            deriving,
            &vec!["Eq".to_string(), "Ord".to_string(), "Show".to_string()]
        );
    }

    #[test]
    fn generic_adt_declaration() {
        let ds = decls("data Option a\n  = Some a\n  | None");
        let [Decl::TypeDecl(name, params, variants, _deriving, _)] = ds.as_slice() else {
            panic!("expected TypeDecl")
        };
        assert_eq!(name, "Option");
        assert_eq!(params, &vec!["a".to_string()]);
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[1].1.len(), 0);
    }

    #[test]
    fn instance_declaration() {
        let src = "instance Eq Shape where\n  (==) a b = True";
        let ds = decls(src);
        let [Decl::Instance(inst)] = ds.as_slice() else {
            panic!("expected Instance")
        };
        assert_eq!(inst.interface, "Eq");
        assert!(inst.constraints.is_empty());
        assert_eq!(
            inst.targets[0],
            Type::Named("Shape".to_string(), Vec::new())
        );
        assert_eq!(inst.methods.len(), 1);
        assert_eq!(inst.methods[0].name, "==");
    }

    #[test]
    fn instance_with_an_empty_body_parses() {
        let ds = decls("instance Ord Shape where\nf x = x");
        let Decl::Instance(inst) = &ds[0] else {
            panic!("expected an instance, got {:?}", ds[0]);
        };
        assert!(inst.methods.is_empty());
        assert!(matches!(&ds[1], Decl::Fn(f) if f.name == "f"));
        let ds = decls("instance Constriction PointRequest Point\nf x = x");
        assert_eq!(ds.len(), 2);
        let Decl::Instance(inst) = &ds[0] else {
            panic!("expected Instance")
        };
        assert_eq!(inst.targets.len(), 2);
        assert!(inst.methods.is_empty());
        let Decl::Instance(inst) = &decls("instance Ord Shape where")[0] else {
            panic!("expected an instance");
        };
        assert!(inst.methods.is_empty());
    }

    #[test]
    fn instance_declaration_with_constraint_and_parenthesized_target() {
        let src = "instance Eq a => Eq (Maybe a) where\n  (==) a b = True";
        let ds = decls(src);
        let [Decl::Instance(inst)] = ds.as_slice() else {
            panic!("expected Instance")
        };
        assert_eq!(inst.constraints.len(), 1);
        assert_eq!(
            inst.targets[0],
            Type::Named("Maybe".to_string(), vec![Type::Var("a".to_string())])
        );
    }

    #[test]
    fn instance_method_reuses_pattern_grammar_for_params() {
        let src = "instance Eq Shape where\n  (==) a b =\n    case (a, b) of\n      (x, y) -> True";
        let ds = decls(src);
        let [Decl::Instance(inst)] = ds.as_slice() else {
            panic!("expected Instance")
        };
        assert!(matches!(inst.methods[0].params[0].node, Pattern::Var(_)));
        assert!(matches!(inst.methods[0].body.node, Expr::Case(_, _)));
    }

    #[test]
    fn stacked_annotations_attach_to_fn_def() {
        let src = "#nodeId(\"f1\")\n#position(100, 200)\nmyFunc :: Int -> Int\nmyFunc x = x + 1";
        let ds = decls(src);
        let [Decl::Fn(f)] = ds.as_slice() else {
            panic!("expected one Fn decl")
        };
        assert_eq!(f.name, "myFunc");
        assert_eq!(f.annotations.len(), 2);
        assert_eq!(f.annotations[0].key, "nodeId");
        assert!(f.signature.is_some());
    }

    #[test]
    fn block_annotation_attaches_to_fn_def_without_signature() {
        let src = "#{ nodeId = \"f1\", color = \"blue\" }\nmyFunc x = x + 1";
        let ds = decls(src);
        let [Decl::Fn(f)] = ds.as_slice() else {
            panic!("expected one Fn decl")
        };
        assert_eq!(f.annotations.len(), 2);
    }

    #[test]
    fn annotation_on_type_alias_is_rejected() {
        let src = "#doc(\"a point\")\ntype Point = (Float, Float)";
        let mut s = ParseState::new(src);
        assert!(s.parse_decls().is_err());
    }

    #[test]
    fn annotation_on_instance_is_rejected() {
        let src = "#doc(\"eq for shapes\")\ninstance Eq Shape where\n  (==) a b = True";
        let mut s = ParseState::new(src);
        assert!(s.parse_decls().is_err());
    }

    #[test]
    fn multiple_annotated_declarations_in_sequence() {
        // Regression guard: one declaration's annotation list must not bleed
        // into the next sibling declaration's.
        let src = "#nodeId(\"f1\")\nfirst x = x\n\n#nodeId(\"f2\")\nsecond y = y";
        let ds = decls(src);
        assert_eq!(ds.len(), 2);
        let [Decl::Fn(a), Decl::Fn(b)] = ds.as_slice() else {
            panic!("expected two Fn decls")
        };
        assert_eq!(a.annotations[0].key, "nodeId");
        assert_eq!(b.annotations[0].key, "nodeId");
        assert_ne!(a.annotations[0].value.node, b.annotations[0].value.node);
    }

    #[test]
    fn fixity_declarations() {
        use crate::ast::decl::{Assoc, Fixity};
        let ds = decls("infixl 6 (+++)\ninfixr 5 (<:), `cons`\ninfix 4 (~=)");
        let fixities: Vec<(Fixity, Vec<String>)> = ds
            .iter()
            .map(|d| match d {
                Decl::Fixity(f) => (
                    f.fixity,
                    f.operators.iter().map(|o| o.node.clone()).collect(),
                ),
                other => panic!("expected a fixity declaration, got {other:?}"),
            })
            .collect();
        assert_eq!(
            fixities,
            vec![
                (
                    Fixity {
                        assoc: Assoc::Left,
                        precedence: 6
                    },
                    vec!["+++".to_string()]
                ),
                (
                    Fixity {
                        assoc: Assoc::Right,
                        precedence: 5
                    },
                    vec!["<:".to_string(), "cons".to_string()]
                ),
                (
                    Fixity {
                        assoc: Assoc::None,
                        precedence: 4
                    },
                    vec!["~=".to_string()]
                ),
            ]
        );
    }

    #[test]
    fn fixity_declaration_needs_a_single_digit_precedence() {
        for src in ["infixl 10 (+++)", "infixl (+++)", "infixl 6 +++"] {
            let mut s = ParseState::new(src);
            assert!(s.parse_decls().is_err(), "{src}");
        }
    }

    #[test]
    fn operator_definition_with_a_signature() {
        let ds = decls("(<+>) :: Int -> Int -> Int\n(<+>) a b = a");
        let Decl::Fn(f) = &ds[0] else {
            panic!("expected Fn")
        };
        assert_eq!(f.name, "<+>");
        assert!(f.signature.is_some());
    }
}
