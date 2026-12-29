use crate::ast::expr::{Annotation, Expr};
use crate::ast::pattern::Pattern;
use crate::ast::ty::{Constraint, Type, TypeSignature};
use crate::ast::Name;
use crate::span::{Span, Spanned};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assoc {
    Left,
    Right,
    /// `infix`: `a ~= b ~= c` is an error rather than grouping either way.
    None,
}

/// How an infix operator groups: precedence 0 (loosest) to 9 (tightest),
/// plus associativity. Application binds tighter than any operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixity {
    pub assoc: Assoc,
    pub precedence: u8,
}

impl Fixity {
    /// An operator with no fixity declaration is `infixl 9` (spec §7.4).
    pub const DEFAULT: Fixity = Fixity {
        assoc: Assoc::Left,
        precedence: 9,
    };
}

/// `infixl 6 (+++)`, `` infixl 7 `div`, `mod` ``: one fixity for one or more
/// operators, each named by its symbol or its backticked identifier.
#[derive(Debug, Clone, PartialEq)]
pub struct FixityDecl {
    pub fixity: Fixity,
    pub operators: Vec<Spanned<String>>,
}

/// A type signature (`name :: Type`) and its definition (`name arg = expr`) are two
/// source lines but *one* node: the declaration parser looks ahead after an optional
/// signature line and merges it with the following definition for the same name.
/// Stacked/block annotations sit above the signature line but conceptually annotate
/// the merged binding, so they attach here — there's no separate `TypeSig` variant.
#[derive(Debug, Clone, PartialEq)]
pub struct FnDef {
    pub name: String,
    pub signature: Option<Spanned<TypeSignature>>,
    pub params: Vec<Spanned<Pattern>>,
    pub body: Spanned<Expr>,
    pub annotations: Vec<Annotation>,
}

/// Haskell-style: `instance Eq Shape where (==) a b = ...`. Methods reuse the same
/// one-equation-per-name rule as any other function (spec §2.3) — no special-casing.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceDecl {
    pub interface: String,
    /// e.g. `Eq a =>` for `instance Eq a => Eq (Maybe a)`.
    pub constraints: Vec<Constraint>,
    /// One atom per interface parameter: `Shape`, `(Maybe a)`, or both
    /// `(Maybe t)` and `t` in a binary instance.
    pub targets: Vec<Type>,
    /// Each method's `signature` is always `None` — inherited from the interface.
    pub methods: Vec<FnDef>,
}

/// `class Eq a => Ord a where ...`: one of the closed set of classes, which
/// the compiler's own code calls interfaces. Only a library module (the prelude) may declare one. Each
/// method has a signature; a method may also have a default body, used by
/// any instance that doesn't define it (spec §10.2).
#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceDecl {
    pub name: String,
    /// The interface's own type variables (`a` in `Eq a`, `s t` in `Constriction s t`).
    pub vars: Vec<String>,
    /// `Eq a =>` for `class Eq a => Ord a`.
    pub superclasses: Vec<Constraint>,
    pub methods: Vec<(String, Spanned<TypeSignature>)>,
    /// Default bodies. Each `signature` is `None`: it's the method's.
    pub defaults: Vec<FnDef>,
}

/// A data instance, `data instance F (T a) = Leaf | Node (F (T a)) a`: the
/// constructors of the data family `F` at one head (spec §5.8).
#[derive(Debug, Clone, PartialEq)]
pub struct DataInstanceDecl {
    /// The family's name, possibly qualified (`Families.F`).
    pub family: Name,
    /// One type per parameter of the family.
    pub args: Vec<Type>,
    /// Each constructor's name and argument types.
    pub variants: Vec<(String, Vec<Type>)>,
    /// The field names of a record instance's single constructor, in
    /// declaration order.
    pub fields: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decl {
    Fn(FnDef),
    TypeAlias(String, Vec<String>, Type),
    /// ADT: name, type params, variants (each a constructor name + its
    /// argument types), derived interfaces (`deriving (Eq, Ord, Show)`,
    /// empty if no `deriving` clause at all), and the field names of a
    /// record's single constructor, in declaration order (spec §5.4).
    TypeDecl(
        String,
        Vec<String>,
        Vec<(String, Vec<Type>)>,
        Vec<String>,
        Option<Vec<String>>,
    ),
    /// `data family F a b`: the name and type parameters of a data family,
    /// which has no constructors of its own (spec §5.8).
    DataFamily(String, Vec<String>),
    DataInstance(DataInstanceDecl),
    Instance(InstanceDecl),
    Fixity(FixityDecl),
    Interface(InterfaceDecl),
    /// `primIntAdd :: Int -> Int -> Int` with no definition: a value the
    /// runtime provides. Only a library module may declare one.
    Primitive(String, Spanned<TypeSignature>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Exports {
    /// `module M where`: every local name.
    All,
    /// `module M (a, T(..)) where`
    Some(Vec<ExposedItem>),
}

/// One entry of a module's export list or of an import's list.

#[derive(Debug, Clone, PartialEq)]
pub enum ExposedItem {
    Value(String),
    /// `Foo` — the type but not its constructors or fields.
    TypeOnly(String),
    /// `Foo(..)` — the type and all its constructors and fields.
    TypeWithVariants(String),
    /// `Foo(Bar, baz)` — the type and the constructors and fields named.
    TypeWithItems(String, Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    pub module: Vec<String>,
    /// `import qualified M`: bring in `M.name` but not `name`.
    pub qualified: bool,
    /// `import M as X`: the qualifier is `X` instead of `M`.
    pub alias: Option<String>,
    pub names: ImportNames,
    /// True for an import that is not in the source: a tool added it. It
    /// brings names into scope but no record fields, so a field that the
    /// source itself does not import stays an error.
    pub generated: bool,
    /// The span of the import in the source. Empty for an import that a tool
    /// added.
    pub span: Span,
}

/// Which of a module's exports an import brings in. The choice covers both the
/// unqualified and the qualified names.
#[derive(Debug, Clone, PartialEq)]
pub enum ImportNames {
    All,
    /// `import M (a, T(..))`
    Only(Vec<ExposedItem>),
    /// `import M hiding (a)`
    Hiding(Vec<ExposedItem>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub name: Vec<String>,
    pub exports: Exports,
    pub imports: Vec<Import>,
    pub decls: Vec<Spanned<Decl>>,
}
