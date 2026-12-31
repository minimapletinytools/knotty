//! `unify()` only ever sees `TypeVarId`s, never a span — `solve.rs` wraps a
//! bare `UnifyError` into a spanned `TypeError`, rendering the types
//! involved to text at that point (a `TypeVarId` means nothing once the
//! `Substitution` it indexes into is gone).

use knot_syntax::span::Span;

use crate::var::TypeVarId;

#[derive(Debug, Clone, PartialEq)]
pub enum UnifyError {
    Mismatch {
        expected: TypeVarId,
        actual: TypeVarId,
    },
    /// `var` occurs within `in_ty`'s own structure — binding would build an
    /// infinite type.
    Occurs { var: TypeVarId, in_ty: TypeVarId },
    /// A signature's rigid type variable would leak into an outer scope.
    RigidEscape { rigid: TypeVarId, other: TypeVarId },
}

/// Collected, not fatal — every error across a whole module is reported.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeError {
    pub span: Span,
    pub kind: TypeErrorKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeErrorKind {
    InterfaceArity {
        interface: String,
        expected: usize,
        actual: usize,
    },
    /// Inference produced an obligation with no dictionary binding in its
    /// lexical scope. Such evidence must never reach executable lowering.
    UnresolvedDictionary { interface: String, ty: String },
    /// Two types that had to be equal aren't.
    Mismatch { expected: String, actual: String },
    /// Unification would build an infinite type (`f x = x x`).
    InfiniteType { ty: String },
    /// A signature's type variable was forced to unify with something from
    /// outside the signature's own scope.
    EscapedTypeVariable { name: String },
    /// A reference with no scheme — defensive; `knot-canonical` rejects
    /// genuinely unbound names first.
    UnboundValue(String),
    /// An interface obligation on a type variable that nothing ever
    /// determines and that defaulting doesn't apply to (`show empty`).
    AmbiguousConstraint { interface: String, ty: String },
    /// A rigid (signature-bound) type variable was asked to satisfy an
    /// interface its signature never granted. `ty` is the variable, as the
    /// signature or the instance head names it.
    NoInstanceForRigid { interface: String, ty: String },
    /// No instance provides `interface` for this type.
    NoInstance { interface: String, ty: String },
    /// A data type that has no instance of the derived data family
    /// (`knot_canonical::derived`) was asked for an interface that the
    /// compiler declares for each such instance. `reason` says why the type
    /// has none.
    NoDerivedInstance { interface: String, ty: String, reason: String },
    /// Two instances for the same `(interface, type)` pair.
    DuplicateInstance { interface: String },
    /// A superclass dictionary cannot be constructed from the instance context.
    MissingSuperclassInstance {
        interface: String,
        superclass: String,
    },
    /// An instance target that can't be given an instance at all (a type
    /// variable, a function type, a record, tuple, or unit).
    InstanceTargetNotNominal { interface: String },
    /// An instance head/context outside the supported v0 form.
    UnsupportedInstanceHead { reason: String },
    /// An instance defines a method its interface doesn't have.
    UnknownInstanceMethod { interface: String, method: String },
    /// An instance leaves out one of its interface's methods.
    MissingInstanceMethod { interface: String, method: String },
    /// Mutually defined defaults require an explicit implementation of at
    /// least one of these methods (currently Show's show/showsPrec pair).
    MissingMinimalInstanceMethods {
        interface: String,
        alternatives: Vec<String>,
    },
    /// An instance defines the same method twice.
    DuplicateInstanceMethod { interface: String, method: String },
    /// A `deriving` clause this checker can't derive for the type's shape.
    CannotDeriveInterface {
        interface: String,
        type_name: String,
        reason: String,
    },
    /// `e.field` or `e { field = v }` where the type of `e` is not a record
    /// with that field.
    NoField { ty: String, field: String },
    /// A field of a record from `module` that `module` does not export.
    FieldNotExported {
        module: Vec<String>,
        type_name: String,
        field: String,
    },
    /// A field that `module` exports but no import here brings in. It needs
    /// `type_name(field)` or `type_name(..)` in an import list, or an import
    /// without a list.
    FieldNotImported {
        module: Vec<String>,
        type_name: String,
        field: String,
    },
    /// `e.field` or `e { field = v }` where nothing says what record `e` is
    /// by the end of its binding group. A signature fixes it (spec §5.4).
    UnknownRecordType { field: String },
    /// Record braces on a constructor declared without field names.
    NotARecordConstructor(String),
    /// A record construction that leaves out declared fields.
    MissingFields { ctor: String, fields: Vec<String> },
    /// A `Constriction` instance without `fits` whose two types are not
    /// records with the same field names (spec §10.7).
    NoFieldwiseConstriction { reason: String },
    /// More type arguments (`f @Int`) than the name takes. `inferred` is true
    /// for a name that is polymorphic but has no signature: its type
    /// variables have no order, so it takes no type arguments.
    TooManyTypeArguments {
        expected: usize,
        actual: usize,
        inferred: bool,
    },
    /// A type argument on an expression that is not the name of a function,
    /// a value or a constructor: `(f x) @Int`.
    TypeArgumentOnExpression,
    /// A typed hole (`_` in expression position) — always an error, reported
    /// with the type the surrounding code expects there.
    Hole { expected: String },
    /// A `data instance` whose head names a type that is not a data family.
    NotADataFamily { name: String },
    /// A `data instance` with the wrong number of arguments for its family.
    DataInstanceArity {
        family: String,
        expected: usize,
        actual: usize,
    },
    /// A `data instance` head outside the supported form: each argument is a
    /// type variable or one type constructor applied to distinct variables.
    UnsupportedDataInstanceHead { family: String, reason: String },
    /// Two data instances of one family that some type matches both of.
    /// `first` and `second` are the two instances as source text, each with
    /// its module if another module declares it. The error is at `second` if
    /// the module declares it, and at `import` otherwise.
    OverlappingDataInstances {
        family: String,
        first: String,
        second: String,
        /// The import that brings `second` into the module, if the module
        /// declares neither instance: `import Shapes`.
        import: Option<String>,
    },
    /// A type used at the wrong kind (`Maybe -> Int`, `Int Int`,
    /// `instance Functor Int`).
    KindMismatch {
        expected: String,
        actual: String,
        context: String,
    },
}
