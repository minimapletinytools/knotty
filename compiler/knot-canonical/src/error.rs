//! One flat `CanonError` per problem, in the same spirit as `knot_syntax::ParseError`
//! (see that crate's own reasoning) — a small fixed set of kinds rather than a
//! bespoke type per check. Unlike parsing, name resolution doesn't need a `fatal`
//! flag or a context stack: there's no backtracking/alternative-grammar concept
//! here, so every error found is simply collected and reported (see `lib.rs`).

use knot_syntax::span::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanonErrorKind {
    UnboundVariable(String),
    UnboundConstructor(String),
    UnboundType(String),
    /// A constraint (`Foo a =>`) or `instance Foo ...` names a class
    /// outside the closed built-in set (spec §2.3/§10).
    UnknownInterface(String),
    /// The same variable name bound twice within one pattern, e.g. `(x, x)` or
    /// `\x x -> ...` — always wrong regardless of type, so this is a scope-level
    /// check rather than something deferred to type checking.
    DuplicateBindingInPattern(String),
    /// A constructor pattern applied to the wrong number of sub-patterns, e.g.
    /// `Circle r w` when `Circle` was declared with one field. Purely a count
    /// check against the constructor's declared arity — doesn't need type
    /// inference, unlike over/under-application of a constructor as an
    /// *expression*, which is genuinely a type error (partial application is
    /// legal there) and is correctly left to the type checker.
    ConstructorArityMismatch {
        name: String,
        expected: usize,
        found: usize,
    },
    /// A type variable used in a `data`/`type` body that doesn't appear
    /// in that declaration's own parameter list, e.g. `data Option a = Some b`.
    /// Signature-position type variables need no such check — those are always
    /// implicitly, freely universally quantified (matches Elm/Haskell).
    UnboundTypeVariable {
        name: String,
        decl: String,
    },
    /// A type variable that nothing brings into scope: in a type argument
    /// (`f @a`), or in a signature whose `forall` does not name it
    /// (`unbound_by_forall`).
    TypeVariableNotInScope {
        name: String,
        unbound_by_forall: bool,
    },
    /// The qualifier on `Foo.bar` doesn't match any import's alias or module
    /// path in scope. Always checkable locally (needs only this module's own
    /// import list, never another module's contents) — see `lib.rs` on why this
    /// only applies in `canonicalize_module`, not `canonicalize_decls`.
    UnknownQualifier(String),
    /// Two or more imports, or an import and the implicit Prelude, bring in
    /// the same name. Reported where the name is used; `modules` lists them.
    /// The qualified form is ambiguous too if imports of different modules
    /// share the qualifier.
    AmbiguousImport {
        name: String,
        modules: Vec<Vec<String>>,
    },
    /// Only ever produced when a `ModuleRegistry` was supplied and it positively
    /// knows the named module doesn't export this name — see `env.rs`.
    NotExportedByModule {
        module: Vec<String>,
        name: String,
    },
    /// The module exports the name, but the import's own list doesn't bring it
    /// in: `Map.insert` after `import Map (Map)`.
    LeftOutOfImport {
        module: Vec<String>,
        name: String,
    },
    /// A `type` alias whose own expansion never terminates, e.g. `type
    /// Bad = Bad`, or a longer cycle through several aliases — see
    /// `resolve::alias`'s own module doc comment on why this can't just be
    /// expanded like a recursive ADT can.
    CyclicTypeAlias(String),
    /// A type alias used with the wrong number of type arguments, e.g. `type
    /// Pair a = (a, a)` referenced as bare `Pair` or as `Pair Int
    /// Bool` — checked once during `resolve::alias`'s own expansion, the
    /// same spirit as `ConstructorArityMismatch` above.
    TypeAliasArityMismatch {
        name: String,
        expected: usize,
        found: usize,
    },
    /// Record braces on a constructor that was not declared with named
    /// fields, e.g. `Just { value = 1 }`.
    NotARecordConstructor(String),
    /// A field name the record's constructor does not declare.
    UnknownField {
        ctor: String,
        field: String,
    },
    /// A section whose operand would not group with its operator if both were
    /// written out: `(* a + b)`, where `x * a + b` is `(x * a) + b`. The
    /// operand needs parentheses.
    SectionOperandTooLoose {
        section: String,
        operand: String,
    },
    /// A constructor that two declarations of one module declare, or one
    /// declaration twice. `first` and `second` are the declarations, as
    /// `data A` or `data instance F Int`.
    DuplicateConstructor {
        name: String,
        first: String,
        second: String,
    },
    /// The same field named twice in one construction, update or pattern.
    DuplicateField(String),
    /// `Point { x = 1 }` leaves out a field `Point` declares.
    MissingFields {
        ctor: String,
        fields: Vec<String>,
    },
    /// Two operators at the same precedence that can't be grouped: both
    /// non-associative (`a == b == c`), or one left- and one
    /// right-associative. Parentheses are needed (spec §7.4).
    CannotMixOperators {
        left: String,
        right: String,
    },
    /// A name under the qualifier of the derived data family
    /// (`Sensitivity.M.T.Con`) whose type has no instance of the family.
    /// `reason` says why the compiler generates none.
    NoDerivedInstance {
        name: String,
        reason: String,
    },
    /// A module name, or the alias of an import, that the qualifier of the
    /// derived data family reserves: `Sensitivity`, or a name below it.
    ReservedQualifier(String),
    /// An instance that only the compiler declares (`derived::owns_instance`).
    /// The text says which instances those are.
    ReservedInstance(String),
    /// A constraint in a context that no instance can meet
    /// (`derived::unmeetable`).
    UnmeetableContext(String),
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonError {
    pub kind: CanonErrorKind,
    pub span: Span,
}

impl CanonError {
    pub fn new(kind: CanonErrorKind, span: Span) -> Self {
        CanonError { kind, span }
    }
}
