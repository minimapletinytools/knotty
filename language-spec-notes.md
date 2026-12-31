<!-- 🤖🤖🤖🤖🤖🤖 -->
# Knot Language Spec — v0.1

Knot is a lazy, pure functional language for Tangle's editable node graphs.
Twine evaluates it. This document records the language rules and marks future
work explicitly; [knot_v0.md](knot_v0.md) tracks implementation scope.
Naming conventions for library code are in the [style guide](style-guide.md).
“Matches Haskell” applies to the named feature, with Knot's exceptions below.

## 1. Design Principles

- **Lazy, call-by-need evaluation:** matches Haskell, including recursive and
  infinite structures.
- **Pure functions and immutable values:** effects are described with `IO`.
- **Partial functions allowed:** `error`, `undefined`, and incomplete matches.
  Case coverage problems are warnings, not compile errors.
- **Graph representation matters:** preserve source constructs and their origins
  so Tangle can edit them (§3).

## 2. Relationship to Haskell & Elm

Knot is a subset of Haskell, tailored specifically to visual node graphs, with a few things kept from Elm.

### 2.1 From Elm
* **Pipe Operators**: Forward pipe (`|>`) and forward composition (`|>>`), beside Haskell's `$` and `.`.
* **Opaque Strings**: `String` is text, not a list of characters, and there is no `Char` (§5.7).
* **Negation by spacing**: `f -1` means `f (-1)` (§7.5). GHC's `LexicalNegation` does the same.

### 2.2 From Haskell
* **Type Declarations**: `data` for ADTs and records, `type` for aliases, `class` and `instance` (§5, §10).
* **Data Families**: `data family` and `data instance`, GHC's `TypeFamilies` restricted to data families and to a subset of instance heads. The standard library and the compiler declare them; user programs use them (§5.8).
* **Module & Import System**: `module M (exports) where`, and `import` with `qualified`, `as`, import lists and `hiding` (§14).
* **`.` and `$` Operators**: Backward composition (`.`), low-precedence application (`$`) and the flipped bind (`=<<`).
* **Operator Sections**: `(+ 2)` and `(2 +)` (§7.6).
* **As-patterns**: `x@pattern` (§8.1).
* **Type arguments**: `f @Int x`, GHC's `TypeApplications`, with `forall` in signatures and `ScopedTypeVariables` (§6.4).
* **Lazy evaluation (call-by-need)**: Values are computed only when demanded (unlike Elm's strict evaluation). This allows for infinite structures and deferred graph computation.
* **Built-in typeclasses**: Overloaded operations use Haskell's classes — the closed class list is in the prelude (§12).
* **Type Signatures**: Standard `::` syntax.
* **Records**: Nominal records as in modern GHC (`DuplicateRecordFields`, `NoFieldSelectors`, `OverloadedRecordDot`): `Point { x = 1, y = 2 }` for construction, `record { field = value }` for updates, dot access without spaces (`record.field`) (§5.4).
* **List cons operator**: list cons (`:`) preserved.
* **Monadic/List Operators**: `do` syntax and bind operator (`>>=`) preserved — `(>>=)` and `pure` are class methods (§12).
* **Holes**: `_` can be used in place of an expression as a typed hole (§17). The named form `_somename` is allowed only where a value is discarded (patterns and `let` left-hand sides, §17.2), never as an expression placeholder.
* **User-Defined Operators**

### 2.3 Omitted from Haskell
* **No user-defined typeclasses**: Unlike Haskell's typeclasses (or Elm's extensible record polymorphism), the *set* of classes in v0 is closed — fixed by the prelude (§12) — to keep compile-time dictionary passing and type checking simple; users cannot declare a brand-new class. Instances of these existing classes are open, though — see §2.4 and §10.
* **No List Comprehensions**: Haskell's list comprehension syntax (`[x | x <- xs]`) is omitted in favor of standard map/filter functions.
* **No `where` clauses**: All local scope bindings must use `let...in`. (`where` still opens the body of a module, class or instance.)
* **No Guards**: Use `if ... then ... else` inside an arm (§8.2).
* **No multi-clause function definitions**: Unlike Haskell's `f 0 = ...` / `f n = ...` style, a function name may be bound by only one equation; branch on argument patterns using `case`.
* **No user-declared data families**: A user module cannot write `data family` or `data instance`; they are reserved for the standard library and the compiler. There are no type synonym families at all (§5.8).
* **No Map Literals**: Maps are constructed using `Map.fromList`.
* **Basically anything else that's in Haskell that's not listed in 2.2**

Guards, multi-clause definitions and `where` clauses are left out because Tangle has no good representation for them yet. They may come back as a follow-up.

### 2.4 Different / Custom
* **Open Instances, Closed Classes**: The *set* of classes is closed (no new ones), but instances of the existing classes are open — users may implement them for their own types, not just built-in primitives. The classes themselves, with their methods and superclasses, are declared in the prelude (§12).
* **Unravel System (Reverse Execution)**: Backwards execution solving rule annotations (`unravel`), allowing changes to flow in reverse through the graph.
* **Holes in LHS of let bindings**: `let _ = expression` is allowed and dropped by the compiler.

---

## 3. Node Graph Model

```text
source -> surface AST -> canonical AST -> typed AST -> executable core -> Twine
                         Tangle mapping                one-way lowering
```

Retain `do` (including ordered do-let statements), lists, patterns, bindings and
annotations through checking. In particular, `do` remains a Tangle sequencing
node even when it contains only a final expression. Desugar for execution only
in `knot-core`, retaining source origins; core is not the editable document.

Source/graph round trips must preserve bindings, captures, sharing, statement/arm
order and graph metadata. Formatting may normalize. Printing, comment preservation
and round-trip tooling remain future work. Visual grouping does not itself
introduce lexical scope or a lambda.

## 4. Lexical Syntax & Layout

### 4.1 Comments

Matches Haskell: `--` line comments and nested `{- ... -}` block comments.
Knot always treats `--` as a comment start, including inside a symbol run.

### 4.2 Identifiers & Keywords

Identifiers use ASCII letters, digits, `_`, `'` and Unicode `Other_Symbol`
characters (including emoji). Lowercase or emoji starts values, fields and type
variables: `🧶plusFloat` is an ordinary function name. Uppercase ASCII starts types,
constructors and modules. Emoji sequences may include variation selectors, skin
tones and joined symbols. Names are matched exactly, without normalization.
`_` / `_name` are separate hole/discard syntax (§17). Spans count UTF-8 bytes;
layout and diagnostic columns count Unicode scalars.

Operators are maximal runs of `! # $ % & * + - . / : < = > ? ^ | ~`, except reserved
`=`, `|`, `->`, `<-`, `::`, `=>`, `..`. User `:`-leading operators are ordinary functions.

The spaces around a `.` decide its meaning, as with GHC's `OverloadedRecordDot`:

| Written | Meaning |
|---|---|
| `r.x`, `M.name` | field access (§5.4) or a qualified name |
| `f . g`, `f. g` | composition |
| `f .x`, `(.x)` | parse error; write `f . g`, or `\r -> r.x` for a field function |

The spaces around an `@` decide its meaning, as in GHC:

| Written | Meaning |
|---|---|
| `name@pattern` | an as-pattern (§8.1) |
| `f @Int`, `f @(Maybe a)` | a type argument (§6.4) |
| `f @ Int` | parse error |

`#name` or `#{` starts an annotation (§15) where a space or an opening bracket is
before the `#`. Any other `#` is an operator character:

| Written | Meaning |
|---|---|
| `f #cleat x`, `(#cleat x)`, `#{ label = "a" } x` | an annotation |
| `a # b`, `a#b`, `a #+ b` | an operator |

GHC tells `#name` from an operator in the same way for `OverloadedLabels`, which
Knot does not have.

Reserved words: `module`, `import`, `data`, `type`, `let`, `in`,
`if`, `then`, `else`, `case`, `of`, `do`, `deriving`, `class`, `where`,
`instance`, `infixl`, `infixr`, `infix`. `forall` is special only in a type. `qualified`, `as` and `hiding` are
special only in an import, as in Haskell. `family` is special only after `data`.
`True` and `False` are ordinary constructors.

### 4.3 Layout / Indentation Rule

Haskell's layout rule only: declarations and items within `let`, `case`
and `do` blocks align at their block's reference column. No explicit-brace or
semicolon alternative; braces are records.

### 4.4 File & Module Structure

Each file declares one module. Imported `Geometry.Shapes` resolves to
`Geometry/Shapes.knot` under a module root, with a matching module header.
The explicitly selected entry file may have any filename (§14).

## 5. Type System

### 5.1 Primitive Types

| Type | Meaning |
| --- | --- |
| `Bool` | `True` / `False` |
| `Int` | Signed 64-bit integer, wrapping arithmetic |
| `Integer` | Arbitrary-precision integer |
| `Float` | IEEE 754 binary64 (Haskell's `Double`, not its `Float`) |
| `String` | Unicode scalar-value text, not a list (§5.7) |
| `Unit` / `()` | The same unit type, with value `()` |

Numeric behavior matches 64-bit GHC: floor `div`/`mod`, IEEE division and signed
zero, and correctly rounded exact-ratio conversions. Integral division or exact
ratios with zero denominators error; nonfinite Float-to-Integer/Ratio conversions
error. Unordered Float `compare` returns `GT`. Float rendering is pinned to GHC
9.6.2; transcendental results may vary with host math. See the
[runtime's numeric contract](compiler/twine/README.md#core-and-dictionaries).

### 5.2 Type Aliases

Matches Haskell: `type Position = (Float, Float)` is transparent,
not a new nominal type. Aliases expand before checking.

### 5.3 Algebraic Data Types

Matches Haskell's `data` declarations, with optional `deriving` (§10.6):

```knot
data Shape = Circle Float | Rectangle Float Float deriving (Eq, Ord, Show)
data Maybe a = Just a | Nothing
```

Matches Haskell: a module declares each constructor once. A constructor that
two declarations of one module declare, `data` declarations or data instances
(§5.8), is an error at the second.

### 5.4 Records

Matches Haskell with GHC's `DuplicateRecordFields`, `NoFieldSelectors` and
`OverloadedRecordDot`. A record is a type with one constructor whose fields
are named:

```knot
data Point = Point { x :: Float, y :: Float } deriving (Eq, Show)
data Circle = Circle { center :: Point, radius :: Float }

p = Point { x = 1.0, y = 2.0 }
p2 = p { y = 3.0 }
x = p.x
c2 = c { center.x = 0.0 }
```

- Records are nominal: two records with the same fields are different types.
  There are no anonymous record types or values and no row polymorphism.
- The constructor is also an ordinary function of the fields in declaration
  order: `Point 1.0 2.0`.
- Several types may use the same field name. A field is not a function, so the
  name stays free for other definitions. Unlike GHC, there is no `(.field)`
  accessor function; use `\record -> record.field`.
- In `e.field` and `e { field = value }` the type of `e` must already be
  known from a signature, a constructor or a pattern. Otherwise it is an
  error that asks for a signature. There is no `HasField`-style constraint.
- An update returns the type it was given; it cannot change a type parameter.
  It binds tighter than application: `f r { x = 1 }` is `f (r { x = 1 })`.
- `r { a.b = v }` is shorthand for `r { a = r.a { b = v } }`, to any depth.
- Only a type with a single constructor may name its fields.
- Another module can use a field, in access, update, construction or a pattern,
  only if the record's module exports it (§14.1) and an import brings it in
  (§14.2). Positional construction and patterns need only the constructor.

### 5.5 Tuples

Fixed-size heterogeneous tuples of any arity ≥ 2, e.g. `(Int, String, Bool, Float)`.
The same arities work in types, expressions and patterns, with automatic `Eq`,
`Ord` and `Show` when their elements support them. `()` is unit; `(x)` is grouping.
No variadic tuple polymorphism or tuple spreading.

### 5.6 Other Builtin Types

The Prelude supplies `List`, `Maybe`, `Either`, `Ordering`, `Ratio`, `IO`, etc.;
`Map` supplies `Map.Map k v` (§12).

Embedders can register nominal opaque types such as `Geometry.Mesh`, with pure
monomorphic host functions. Native values are immutable snapshots; Knot can store
and pass them normally and define explicit instances for them. They have no
implicit `Eq`/`Ord`/`Show`. See the [host contract](compiler/twine/host-types.md)
for supported boundary types and v0 restrictions. Host modules (§14.4) are the
planned way to declare them, and state what a host function must guarantee.

### 5.7 Strings

Matches Haskell's `Data.Text` model, with a one-scalar `String` replacing `Char`:
`String.toList "hé"` is `["h", "é"]`. Indexes/lengths count Unicode code points,
not bytes or graphemes. `String.fromList` concatenates strings. Character predicates
return `False` for non-singletons; `ord` errors. `chr` rejects invalid scalars.

`show` matches Haskell string rendering, escaping **all non-ASCII** as decimal
escapes and using `\&` where needed. Rendered escapes need not parse as Knot
source (§7.1). Category predicates follow `Data.Char` with Unicode 16.0 tables;
case conversion uses full, context-free host Unicode mappings and may expand text.

`String.toInt` accepts `[+-]?[0-9]+`; `String.toFloat` accepts
`[+-]?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?`. Both consume the whole input with
no whitespace; invalid input returns `Nothing`. Int overflow returns `Nothing`;
Float overflow/underflow follows binary64. No hex, `NaN` or `Infinity` input.

Text operations live in [String.knot](compiler/knot-canonical/lib/String.knot),
following `Data.Text` names/behavior with the character substitution above.
`lines`, `words`, `unlines`, `unwords`, and `show` are in the Prelude.
A separate raw-byte type is future work.

### 5.8 Data Families

Matches Haskell's data families (GHC's `TypeFamilies`), in the subset below, and
reserved for the standard library and the compiler. A data family is a type
constructor with no constructors of its own. Each data instance gives the
family its constructors at one head:

```knot
data family Request a

data instance Request Int = Exactly Int | Anything
data instance Request (Maybe a) = Present (Request a) | Absent
data instance Request (Tree a)
  = Anywhere
  | At (Request (Tree a)) (Request a) (Request (Tree a))
data instance Request Size = SizeRequest { w :: Request Float, h :: Request Float }
```

Data families exist so that the compiler can generate one request type for each
data type: the Prelude's `Sensitivity` family, at the end of this section.

**Who may declare one.** Unlike GHC, a user module cannot declare a data family
or a data instance: both are an error that says data families are reserved for
the standard library. The bundled library modules declare them, and so does a
module that the compiler generates. A generated instance may name a user type in
its head. A user module uses what those modules declare: it writes `Request T`
in a signature, builds and matches values with an instance's constructors, and
declares class instances on `Request T` (§10.2).

**The family.** `data family F a b` takes one or more type variables. Every
parameter has kind `Type` and `F a b` has kind `Type`, which is what GHC infers
with no kind signature.

**The head.** A data instance has one argument for each parameter of the
family. Each argument is a type variable, or one type constructor applied to
type variables: `Int`, `Maybe a`, `Tree a`, `(a, b)`, `a -> b`, `()`. No type variable
occurs twice in a head. An alias in a head expands first (§5.2). GHC also
accepts nested heads (`F (Maybe Int)`) and repeated variables (`F a a`); Knot
rejects both.

**The constructors.** They follow `=` as in a `data` declaration (§5.3), and a
single constructor may name its fields (§5.4). A field uses only the type
variables of the head, and may mention the family, at the same head or another.
The constructors are ordinary constructors: they build and match values, a
`case` on `Request Int` is exhaustive when it covers the constructors of that
instance (§8.3), and at run time they are data constructors like any other. No
type is passed at run time.

**Namespaces.** Matches Haskell: constructors and types are in different
namespaces, so `data instance Request Int = Int (Maybe Int)` declares a
constructor `Int`. `Int (Just 6)` builds a `Request Int`, and so does the
qualified `Requests.Int (Just 6)`. A module, a module below it and a family
may share one name too: `Request`, `Request.Shapes` and `data family Request a`.

**The type.** `F` is an injective type constructor, as in GHC: `F a` and
`F Int` unify with `a` as `Int`, and `F Int` and `F Float` are different types.
`F a` is a type for any `a`, so a record may have a field `pinned :: Request a`.
A function whose argument is `Request a` for a type variable `a` cannot match a
constructor of any instance: that is a type mismatch, as it is in GHC.

**Overlap.** Two instances of one family overlap if some type matches both
heads: `Request Int` twice, `Request (Maybe a)` and `Request (Maybe b)`, or
`Request a` and anything else. An overlap is an error that names both
instances, as in GHC: in one module, with an instance of the Prelude, or
across the modules a module imports. A module that declares neither instance
reports the overlap at the import that brings in the second one.

**Modules.** Matches Haskell: an instance may be in another module than its
family and than the type in its head, so orphan instances are allowed. The type
`Request Int` needs only the family in scope. The constructors of an instance
are in scope where the instance's module is imported. Export and import lists
name them under the family's name, as they name the constructors and fields of
a type (§14.1): `Request(..)`, `Request(Exactly)`, `Request(SizeRequest, w)`.
Knot has no re-exports, so, unlike GHC, such an item in the export list of a
module that only declares instances exports those constructors and fields and
not the family; an importer gets the family from the module that declares it.
In that module `Request(..)` names the family, which has no constructors of
its own, as in GHC.

**Class instances.** A class instance on a family application is chosen by the
family's arguments, so `instance Eq (Request Int)` and
`instance Eq (Request Float)` are two instances. GHC accepts this form with
`FlexibleInstances`. For a one-parameter class, the family's arguments are
those of a data instance head: `Show (Request (Maybe a))`, and neither
`Show (Request (Maybe Int))` nor `Show (Request (a, a))`. An instance on any
other type has the same limits (§10.2); GHC accepts both forms. A family
application may also be the first or second type of a two-parameter instance,
`instance Constriction (Request Int) Int`, where it follows the pattern rules of
§10.7 and a variable may repeat. Two instances of one class overlap if some
types match both, and an overlap is an error. The context of an instance may
constrain a family application (§10.2), so an instance for `Request (Maybe a)`
can require `Eq a` or `Eq (Request a)`.

**The `Sensitivity` family.** The Prelude declares `data family Sensitivity a`,
the default request type of a value of type `a`
([unravel-design.md](unravel-design.md) §5). Knot has no counterpart of this in
GHC: the compiler declares the instances, and it resolves a qualifier of its
own for their names.

- *Built-in types.* The Prelude declares one instance for each of `Int`,
  `Integer`, `Float`, `String`, `()`, `List a`, `(a, b)` and `(a, b, c)`. Each
  of the first six has one constructor: `Sensitivity.Int (Maybe Int)`,
  `Sensitivity.Integer`, `Sensitivity.Float` and `Sensitivity.String` likewise,
  `Sensitivity.Unit (Maybe ())` and
  `Sensitivity.List (ListConstriction (Sensitivity a))`. The instance for a
  tuple has two, as a generated instance has:
  `Sensitivity.Tuple2.Tuple2 (Sensitivity a) (Sensitivity b)` holds one request
  for each element, and every pair fits `Sensitivity.Tuple2.Any`;
  `Sensitivity.Tuple3.Tuple3` and `Sensitivity.Tuple3.Any` likewise.
- *Data types.* For every `data` declaration `T` of a module `M`, the Prelude
  included, the compiler generates
  `data instance Sensitivity (T a b)`. The instance has one constructor for each
  constructor of `T`, with each field type `t` replaced by `Sensitivity t`, and
  one more constructor `Any` with no fields. A record keeps its field names. An
  alias in a field expands first. The generated declarations belong to `M`:
  they see what `M` sees and are exported as `M` exports the type, and no
  source text holds them. An implementation may generate the instance of a
  type when a program first needs it: a program cannot tell.
- *Types with no instance.* The compiler generates no instance for a type
  with no constructors, for a type with a constructor named `Any`, or for a
  type with a field whose type has no instance: a type variable applied to
  types (`f a`), a tuple of four or more, an opaque type, or
  a data type that itself has none. The Prelude declares the instances for
  `a -> b` and `IO a`, each with the one constructor `Opaque`. Types that
  refer to one another have instances together or not at all. Whether a type
  of another module has an instance does not depend on what that module
  exports: a field may have a type that its module keeps to itself and that an
  exported alias reaches. `Sensitivity T` is still a type for a `T` with no
  instance.
- *The qualifier.* `Sensitivity.Int` names the constructor of a built-in
  instance, `Sensitivity.Tuple2.C` and `Sensitivity.Tuple3.C` name the
  constructor `C` of the instance for a tuple of that size, and
  `Sensitivity.M.T.C` names the constructor `C` of the instance
  generated for the type `T` that module `M` declares; declarations with no
  module header are those of `Main` (§14.1). These are the only names the constructors have: without
  the qualifier, `Int` is not a constructor and `Any` is not in scope, so no
  generated name shadows or clashes with a name of the program. The compiler
  resolves the qualifier itself, which a Haskell compiler would do by an import
  of a module `Sensitivity.M.T`. `M` is the full name of the module, whatever
  alias an import gives it, and `Sensitivity.M.T.C` is in scope where an import
  brings in `T` from `M` (qualified or not), in `M` itself, and everywhere for
  the Prelude's types (`Sensitivity.Prelude.Maybe.Just`). A module that has
  `T` only through an alias of another module, or only as the type of a value,
  does not import `T` from `M` and cannot name the constructors. A name under the
  qualifier of a type with no instance is an error that follows the fields
  down to the one that no instance can hold.
- *Reserved names.* No module has the name `Sensitivity` or a name that starts
  with `Sensitivity.`, and no import has `Sensitivity` as its alias or as the
  start of it. Both are errors.
- *Fields.* Knot has no qualified field name. A field of a generated record
  instance has the name of the field of `T`, and the type of the record says
  which is meant, as for any two records that share a field name (§5.4):
  `Sensitivity.M.Point.Point { x = ... }`, `request.x`, `request { x = ... }`
  and the pattern `Sensitivity.M.Point.Point { x, y }`. A generated record
  instance has the constructor `Any` as well, which §5.4 does not allow a
  program to write: a field access or an update on `Any` fails at run time as
  an incomplete `case` does (GHC behaves the same for a field that a
  constructor lacks).
- *Exports and imports.* No export, import or `hiding` list names a
  constructor of a `Sensitivity` instance: an item `Sensitivity(..)` or
  `Sensitivity(C)` in one is an error. A module exports `Sensitivity.M.T.C` where it exports the
  constructor `C` of `T`, and `Sensitivity.M.T.Any` where it exports `T`. An
  import that brings in `T` brings in what the module exports of its instance,
  and a field of the instance where it brings in the field of `T`.
- *Class instances.* Every instance of the family has an instance
  `Constriction (Sensitivity T) T` and an instance `Sensitive T` (§10.7). The
  compiler generates both for a generated instance, the Prelude declares both
  for the built-in types, and an instance of either form in a module is the
  error `ReservedInstance`. The context of a generated `Sensitive (T a b)`
  holds `Sensitive a` for each type parameter `a` that a field mentions. The
  context of the generated `Constriction` instance holds `Constriction
  (Sensitivity a) a` for each such parameter, and `Sensitive a` for each one
  that a field holds in a tuple. The compiler generates no conversion of
  requests: a module declares `FromSensitivity (Maybe T) T` (§10.7) for its
  type itself where it wants it. For the `Constriction` instance of a built-in type it is that of
  the wrapped request. For a generated instance, `fits` holds when the request
  is `Any`, or when it has the constructor of the value and each field request
  fits its field. `materialize request current` (§10.7) returns, for a
  generated instance:

  | Request | `current` | Result |
  | --- | --- | --- |
  | `Any` | `Just value` | `Just value` |
  | `Any` | `Nothing` | `Just default` where the module that declares `T` gives `T` a `Default` instance with no context, by an `instance` declaration or by `deriving (Default)` on a type with no parameters; `Nothing` for every other type, also where another module declares the `Default` instance |
  | a constructor | `Just` of a value built with that constructor | the constructor applied to `materialize` of each field request with `Just` of the field |
  | a constructor | `Just` of a value built with another constructor, or `Nothing`, where `T` has a `Default` instance of the kind that `Any` uses and `default` is built with the constructor of the request | the constructor applied to `materialize` of each field request with `Just` of the field of `default` |
  | a constructor | `Just` of a value built with another constructor, or `Nothing`, in every other case | the constructor applied to `materialize` of each field request with `Nothing` |

  `materialize request Nothing` for a type with such a `Default` instance
  therefore returns the same value as `materialize request (Just default)`:

  ```knot
  data Dot = Dot { x :: Float, y :: Float, color :: Color }
  instance Default Dot where
    default = Dot { x = 0, y = 0, color = red }
  ```

  The request for a `Dot` with `x` 50, `y` 60 and any colour gives
  `Dot 50 60 red` where there is no current value, whatever `default` of
  `Color` is.

  The source editor does not depend on this rule for a new element of a list:
  it resolves `Default` for the element type with the instances of every
  module that the program loads, and writes the value of `materialize request
  (Just default)` where that value fits the request.

  The result for a constructor is `Nothing` if `materialize` returns
  `Nothing` for a field. A built-in scalar request that holds a value
  returns `Just` of that value. One that holds none returns the current
  value, and the default of its type (§10.4) where there is no current
  value. `materialize request Nothing` therefore returns the same value for
  the request for exactly the default and for the request that every value
  fits, and code that needs the value a request names reads it with
  `fromSensitivity`. The instance of a type with parameters has the context
  `Constriction (Sensitivity a) a` for each parameter `a` that a field
  mentions, and no constraint of another class.

  The generated `combine` returns `Just` the other request where one is `Any`,
  and the constructor applied to `combine` of each two field requests where
  both have one constructor. It returns `Nothing` for two constructors, and
  where `combine` returns `Nothing` for a field.

  A generated instance derives no other class: `Sensitivity T` has no
  `Eq` or `Show` instance unless a module declares one. A module cannot
  declare a `Constriction` instance whose first type is a `Sensitivity`
  application, and the checker learns the type of the value from the type
  of the request (§10.7, "Requests of the `Sensitivity` family").
  The generated `fits` matches the request and then the value with `case`, so
  it evaluates the value as far as its constructor, as any `case` on the type
  does (§8), also for a type with one constructor and no fields:
  `fits Sensitivity.M.U.U undefined` fails as `case undefined of U -> True`
  does, and `fits Sensitivity.M.U.Any undefined` is `True`.
- *Patterns.* A record pattern on a request covers the record constructor and
  not `Any`: a `case` on `Sensitivity Point` is exhaustive with an arm for
  `Sensitivity.M.Point.Point { x }` and an arm for `Sensitivity.M.Point.Any`
  (§8.3).

**Not part of the subset.** Each of these is an error where it is written:

- `newtype instance`.
- A `deriving` clause on a data instance. Write the class instance.
- An associated family in a class, and an associated instance in an instance.
- Type synonym families: `type family`, `type instance`, closed families.
- Kind signatures, on the family or on an instance.
- GADT-style instances (`data instance F Int where ...`).
- A data instance with no constructors.

Of the bundled library modules, only the Prelude can hold a data instance; the
others can declare a family. This limits the compiler's own library and no
program: a build of the compiler whose library breaks it stops when it starts,
with a message that names the module and the instance.

## 6. Type Inference & Checking

### 6.1 Let-Polymorphism / Generalization

Matches Haskell's Hindley–Milner inference: named top-level/let bindings can
be generalized; lambda, case and do-bound parameters cannot. Pattern-let bindings
and recursive groups containing them are monomorphic. Compound constraints such
as `Eq (f a)` cannot be generalized in v0.

### 6.2 Numeric-Literal Polymorphism & Defaulting

Matches Haskell: integer literals use `Num.fromInteger`; decimals use
`Fractional.fromRational`. Literals retain exact, unbounded values until instance
selection (`0.1` can be exactly `1/10` as `Ratio Integer`). Int conversion wraps;
there is no overflow warning yet.

Defaulting follows Haskell's numeric rule, using **Int then Float** instead of
Integer then Double. At least one constraint must be numeric; all others must be
numeric or `Eq`, `Ord`, `Show`, `Enum`.

Knot's monomorphism restriction is **type-based**, unlike
[Haskell's syntactic rule](https://www.haskell.org/onlinereport/haskell2010/haskellch4.html#sect4.5.5):
a group with no function-typed member keeps constrained variables shared until
later uses determine them; unresolved ones default at module end.

### 6.3 Ambiguous Constraints

Undetermined constraints that cannot default are errors, e.g. `show empty`.
A signature cannot constrain a variable absent from its type:
`f :: Eq b => Int -> Int` is invalid, although a type argument (§6.4) could give
`b`: GHC accepts such a signature only with `AllowAmbiguousTypes`.

### 6.4 Type Arguments & `forall`

A type argument gives the type of one type variable of a name. Knot follows
GHC's `TypeApplications` and `ScopedTypeVariables`, which GHC2021 includes:

```knot
pair :: (Show b, Eq a) => a -> b -> String

pair @Float @Int      -- b is Float, a is Int
fmap @Maybe           -- a type constructor for the f of Functor f
pair @_ @Int          -- the checker infers b
```

A type argument is a single type atom, so an applied type needs parentheses:
`@(Maybe Int)`. The wildcard `_` leaves a type to inference, alone or inside a
type argument (`@(Maybe _)`); it is not allowed in a signature. Type arguments
come directly after a name and before its value arguments. `f x @Int` and
`(f x) @Int` are errors.

The name decides which type variables the type arguments give, and in which
order:

| Name | Type variables, in order |
|---|---|
| a function or value with a signature | as the signature first names them, the context included |
| one whose signature has a `forall` | as the `forall` lists them |
| a class method | those of the class, then those of the method's signature |
| a constructor of a `data` type | the parameters of the type |
| a constructor of a `data instance` | as the head of the instance first names them |
| `[]` | that of the elements |
| a name without a signature, a parameter, a `let` binding | none: a type argument is an error |

A type argument has the kind of its variable: `fmap @Int` and `id @Maybe` are
errors.

`forall` lists the type variables of a signature:

```knot
describe :: forall a. (Show a, Monoid a) => a -> String
describe x = show (mempty @a) <> show x
```

It names every type variable of the signature or is left out, and it stands in
front of the whole signature: Knot has no higher-rank types. These type
variables are in scope in the type arguments of a body:

| Body | Type variables in scope |
|---|---|
| a function whose signature has a `forall` | those of the `forall` |
| a method in an instance | those of the instance head |
| a default method in a class | those of the class |

The checker does not read a signature that an instance gives for a method, so a
`forall` there brings nothing into scope. GHC checks such a signature
(`InstanceSigs`).

Constructor patterns take no type arguments; GHC accepts them with
`TypeAbstractions`.

## 7. Expressions

### 7.1 Literals

Decimal/hex integers (`5`, `0xFF`), decimals/exponents (`3.14`, `1.5e10`), and
strings (`"hello"`). A decimal point requires digits on both sides.
String escapes: `\\`, `\"`, `\n`, `\t`, `\r`, `\u{XXXX}`. No multiline strings.
Numeric expression literals are overloaded (§6.2), unlike numeric patterns (§8.1).

### 7.2 Records, Lists, Tuples

Records are built with their constructor (§5.4): `Point { x = 1, y = 2 }`.
Lists and tuples match Haskell's literal syntax: `[1, 2]`, `(1, "a")`.
No map literal; use `Map.fromList [("apple", 1)]`.

### 7.3 Let, If/Else, Case

Matches Haskell for recursive `let ... in`, `if ... then ... else`,
`case ... of`, and `\x y -> body`. Parameters may be patterns.
Bindings in a let group are mutually visible; pattern-let projections are lazy.

A lambda/if/let/case/do can be an operator's final operand
(`xs |> \x -> x + 1`, `forEach xs $ \x -> print x`); as a function argument it
needs parentheses.

### 7.4 Operators & Precedence

Matches Haskell's fixity rules: application binds tightest, precedence is 0–9,
and undeclared fixity is `infixl 9`. Equal-precedence operators must agree on
associativity; non-associative chains require parentheses.

Knot requires parentheses around symbolic names in declarations:

```knot
infixl 6 (+++)
(+++) a b = a + b
```

Fixity declarations are top-level, name a definition in the same module, and may
appear before or after its uses. Multiple names may share a declaration; duplicate
fixities are errors. **Imported definitions carry their fixities.**

Operators are ordinary functions, definable at top level or as instance methods,
not in `let`. Backticks make value names infix, including qualified names:
`` k `Map.member` m ``. Declare their fixity with backticks too:
`` infixl 7 `div`, `mod` ``. Constructors cannot be backticked.

### 7.5 Unary Negation

Kept from Elm, and the same as GHC's `LexicalNegation`: `f -1` means `f (-1)`;
`a - 1` and `a-1` are subtraction. `f- 1` is a parse error. Negation uses `negate`.

### 7.6 Operator Sections

Matches Haskell: `(+)` is a function reference, `(+ 2)` is `\x -> x + 2` and
`(2 +)` is `\x -> 2 + x`. Backticked names work the same: `` (`div` 2) ``.
`(- 2)` is the number, not a section; use `subtract 2`.

## 8. Pattern Matching

### 8.1 Supported Patterns

Variables, `_` / `_name`, constructors, unit, pairs/triples, lists (`[]`, `[x]`,
`x : xs`), Int/String literals, as-patterns (`whole@(Just x)`) and `Point { x, y }`
record shorthand, which binds each named field to a variable of the same name.
Record patterns ignore other fields; field renaming/nested field patterns and
`{..}` are unsupported. The braces belong to the constructor, so
`whole@Point { x, y }` needs no parentheses. A record also matches positionally, as any constructor
does: `Point x y`.

Integer patterns are **Int-only**, not overloaded. No Integer, custom numeric or
Float literal patterns; use explicit comparisons. Refutable matches may fail at
runtime; lazy pattern-let bindings are checked when a bound component is demanded.

### 8.2 No Guards

Use `if ... then ... else` inside an arm.

### 8.3 Exhaustiveness Checking

Matches Haskell's warning approach for incomplete/unreachable case arms.
Equivalent diagnostics for function/lambda/do patterns are not complete in v0.

## 9. Function & Value Definitions

Haskell signatures, with one equation for each name:

```knot
name :: Type
name arg1 arg2 = expr
```

Signatures are optional. Use `case` for multiple alternatives.

## 10. Classes (Typeclasses)

### 10.1 The Closed Class Set

Haskell-style constraints and dictionary passing, but the class set is fixed
by the [Prelude](compiler/knot-canonical/lib/Prelude.knot). Users add instances
and constrained signatures (`myMax :: Ord a => a -> a -> a`), not classes.

### 10.2 Instance Declarations & Coherence

Matches Haskell's instance syntax:

```knot
instance Eq Shape where
  (==) a b = ...
```

For one-parameter classes, v0 heads must be nominal constructors applied to
distinct type variables:
`Eq Shape`, `Eq (Box a)`, `Functor (Outcome e)`. Aliases expand first. No
specialized/nested/repeated arguments, bare variables, function heads, or context
variables absent from the head.

Each argument of a constraint in an instance context is a type variable, or a
type constructor or data family applied to such arguments. A tuple, a function
type or `()` is an argument only directly under a data family, as in a data
instance head (`Eq (Request (a, b))`), and `Show (a, b) => ...` is an error:
`Eq a => ...`, `Show (Maybe a) => Show (Box a b)`,
`Constriction (Sensitivity a) a => Constriction (Sensitivity (Tree a)) (Tree a)`.
This is what GHC accepts with `FlexibleContexts`, which GHC2021 includes. Each
constraint obeys the first two Paterson conditions of GHC: no type variable
occurs more often in the constraint than in the head, and the constraint has
fewer constructors and variables, counting repetitions, than the head. Knot
has no `UndecidableInstances` to lift them.

The context of a signature takes the same constraints, as in GHC with
`FlexibleContexts`: `accepts :: Constriction (Sensitivity a) a => Sensitivity a
-> List a -> List Bool`, `shown :: Show (Maybe a) => a -> String`. An argument
there is any type, a tuple included, and the Paterson conditions do not apply,
since a signature context is given and not searched for. The kind of each
argument is checked. A constraint whose variables the type does not mention is
ambiguous, and one that no instance can meet is an error where the function is
used, as in GHC. The caller passes the dictionary of the whole constraint. A
class declaration is the one context that still names type variables only:
`class Show (Maybe a) => C a` is an error, where GHC accepts it. Only the
Prelude declares classes, and no method signature of the Prelude has a
compound constraint.
Unverified against GHC: the GHC User's Guide gives a third condition, that the
constraint mentions no type function, and does not say whether a data family
application counts as one; Knot accepts it, since a data family application
cannot expand.

No custom tuple/unit instances. Use a nominal type for custom behavior; a
record (§5.4) is one.

The head of an instance on a data family application names the family's
arguments instead: `Eq (Request Int)`, `Show (Request (Maybe a))` (§5.8).

For those classes, at most one instance per `(class, nominal constructor)`
across the reachable module graph, including builtins. Orphans are allowed; overlaps are errors.
Methods are checked against the class with the instance context available.
Missing methods need defaults; unknown/duplicate methods are errors.

Unravel annotations may attach to individual instance method definitions; their
meaning follows the selected instance. Primitive declarations carry no annotations.

### 10.3 Superclasses

Matches Haskell: `Ord` requires `Eq`, etc. The instance context and visible
instances must supply superclass evidence; matching a superclass head alone is
insufficient. Declaration order within a module does not matter.

### 10.4 Structural Automatic Derivation

Knot automatically supplies `Eq`, `Ord`, `Show` and `Default` for tuples and unit
when their components support them. `Default` gives the starting value for creating one
(`default :: a`): zero, `False`, `""`, `[]` and `Nothing` for built-in types, an explicit
or derived (§10.6) instance for any other nominal type. These instances cannot be
overridden. Records are nominal and get no automatic instances; they derive theirs (§10.6).

Tuple formatting matches
[Elm](https://github.com/elm/core/blob/1.0.5/src/Elm/Kernel/Debug.js), with each
component using its own `Show` instance. ADT and record rendering/parenthesization
matches Haskell: `Just (Just (-1))`, `Point {x = 1.0, y = 2.0}`.

Knot's `showsPrec :: Int -> a -> String` returns text directly, not Haskell's
`ShowS`. An explicit `Show` instance must implement `show` or `showsPrec`;
each has a default in terms of the other.

### 10.5 Constructor Classes

Matches Haskell: classes such as `Functor` constrain type constructors;
partially applied nominal heads are supported. For example:
`countIt :: Foldable f => f Int -> Int`.

### 10.6 `deriving` for User ADTs

`data` declarations may derive `Eq`, `Ord`, `Show`, plus pointwise
`Semigroup`/`Monoid` and `Default` for **single-constructor** types, records
included. A derived `Default` takes each field's `default`. Use `deriving Eq` or
`deriving (Eq, Ord, Show)`; never on a `type` alias.

Contexts follow field requirements, including recursive fields; phantom parameters
need no constraint. Eq/Ord/Show follows Haskell's constructor/field ordering.
Unsupported field obligations (e.g. functions or unresolved `f a`) reject deriving.
No numeric or constructor-class deriving. Ordinary coherence/superclass rules
apply: deriving `Ord` still needs `Eq`.

### 10.7 Two-Parameter Relations

Matches Haskell's multi-parameter classes, without functional dependencies or
instance-directed type inference, with the one exception at the end of this
section. The closed Prelude includes:

```knot
class Constriction s t where
  fits :: s -> t -> Bool
  materialize :: s -> Maybe t -> Maybe t
  combine :: s -> s -> Maybe s
```

`fits request value` returns `True` if `value` meets `request`.
`materialize request current` returns a value that fits `request`, or
`Nothing` where the instance builds none. A caller passes `Just` of the value
at the place that it writes to, and `Nothing` where that place has no value:
a new element of a list, or a field of a constructor that the current value
was not built with.

| `current` | Result |
| --- | --- |
| `Just value`, and `value` fits | `Just value` |
| `Just value`, and `value` does not fit | `value` changed only where the request requires a change |
| `Nothing` | a value built from the request, and from `default` where the instance uses it |

`materialize` has a default, which builds no value: it returns `current`
where the current value fits and `Nothing` otherwise. An instance that
defines `fits` alone therefore checks values and changes none. An instance
whose `materialize` builds a whole value from the request calls
`fittingOr request current built`, which returns `current` where the current
value fits and `built` otherwise.

`combine first second` returns `Just` a request that asks for what both
requests ask for, or `Nothing` where the instance has none
([unravel-design.md](unravel-design.md) §1). Every value that fits the combined
request fits `first` and `second`. The default returns `Nothing`. The type of
`combine` does not name `t`, which GHC accepts with `AllowAmbiguousTypes`, so a
call gives both types (§6.4):

```knot
combine @(Maybe Int) @Int Nothing (Just 3)        -- Just (Just 3)
combine @(Maybe Int) @(Maybe Int) Nothing (Just 3)  -- Nothing
```

A call on two `Sensitivity` requests can leave the types out, because the type
of the request gives the type of the value.

Builtins: `Eq t => Constriction t t` (exact), `Constriction (Maybe t) t`
(optional exact), and `Constriction (List t) t` (alternatives); the latter two also
require `Eq t`. Exact requests compare with `==`, so the value that
`materialize (Just nan) Nothing` gives does not fit the request it came from, since
`nan == nan` is `False`; `Sensitivity.Float (Just nan)` wraps that request and
behaves the same. Authors can add relations such as
`Constriction s t => Constriction (ListConstriction s) (List t)`.

The compiler also supplies fieldwise `Constriction` for equal-arity tuples,
recursively using component relations. Identical constraint/value types keep exact
equality and require `Eq`; no fallback on a missing instance. Tuples validate
positionally, short-circuiting.

Records are nominal, so a request record and the record it constrains are two
types and need an instance. An instance that leaves out `fits` gets the fieldwise
one when both types are records with exactly the same field names:

```knot
data PointRequest = PointRequest { x :: Maybe Float, y :: Maybe Float }
instance Constriction PointRequest Point
```

Fields validate in the value type's declaration order, short-circuiting. A field
missing from either side is an error; omitted fields are not wildcards. The
compiler writes the `materialize` of such an instance as well, unless the
instance defines one. The generated `materialize` returns the record of
`materialize` of each field's request, and `Nothing` where `materialize`
returns `Nothing` for a field. The current value that it passes for a field
is:

| Current record | `Default` instance of the value record | Current value of the field |
| --- | --- | --- |
| `Just record` | any | `Just` of the field of `record` |
| `Nothing` | the module of the `Constriction` instance sees one, and the context of the `Constriction` instance is enough for it | `Just` of the field of `default` |
| `Nothing` | none | `Nothing` |

The compiler adds no constraint to the instance for `Default`. The compiler
writes the `combine` of such an instance as well, unless the instance defines
one: it returns `Just` the record of `combine` of each two field requests, or
`Nothing` where `combine` returns `Nothing` for a field. A tuple of requests has
the same `combine`. The compiler writes the same `materialize` for a tuple of
requests, with `Nothing` for each element where there is no current tuple.
`default` of a tuple is the tuple of the `default` of each element, so a tuple
needs no `Default` instance there.

Instance patterns may use variables and nominal applications in both positions.
The complete pair selects the instance; any potentially overlapping pair is
rejected, including across imports. Contexts must decrease in size and cannot
introduce variables or repeat them more often than the head; an argument of a
context constraint may be a type constructor applied to the head's variables
(§10.2). Custom structural
and higher-kinded relation patterns remain unsupported.

Signature contexts name variables or types (`Constriction s t => ...`,
`Constriction (Sensitivity a) a => ...`, §10.2). Both types must
be determined by the signature or use; neither determines the other. An unresolved
relation prevents numeric defaulting of its variables. Generalized inferred
relations may retain compound arguments. See the executable
[list-constraint example](corpus/semantic/valid/interfaces/list-constraint.knot).

The Prelude has two more two-parameter classes, for the conversions of
requests ([unravel-design.md](unravel-design.md) §5):

```knot
class ToSensitivity s t where
  toSensitivity :: s -> Maybe (Sensitivity t)
class FromSensitivity s t where
  fromSensitivity :: Sensitivity t -> Maybe s
```

`s` is a request type for values of the type `t`. The Prelude declares
`FromSensitivity (ListConstriction (Sensitivity a)) (List a)`,
`FromSensitivity (Sensitivity a, Sensitivity b) (a, b)` and
`FromSensitivity (Sensitivity a, Sensitivity b, Sensitivity c) (a, b, c)`,
with the `ToSensitivity` instance of each pair of types.

The class `Sensitive` builds the two requests of a type that name no
constructor of the request:

```knot
class Sensitive a where
  anything :: Sensitivity a        -- every value fits
  exactly :: a -> Sensitivity a    -- only this value fits
```

A type has a `Sensitive` instance exactly where it has a `Sensitivity`
instance (§5.8):

| Type | Declared by | `anything` | `exactly` |
| --- | --- | --- | --- |
| `Int`, `Integer`, `Float`, `String`, `()` | the Prelude | `Sensitivity.Float Nothing` | `Sensitivity.Float (Just v)` |
| `List a` | the Prelude | `Sensitivity.List AnyRemainder` | `Sensitivity.List` of the request `exactly` of each element and `ExactEnd` |
| `(a, b)`, `(a, b, c)` | the Prelude | `Sensitivity.Tuple2.Any` | `Sensitivity.Tuple2.Tuple2 (exactly x) (exactly y)` |
| `a -> b`, `IO a` | the Prelude | `Sensitivity.Function.Opaque`, `Sensitivity.IO.Opaque` | the same request, which every value fits |
| a data type `T` of a module `M` | the compiler | `Sensitivity.M.T.Any` | `Sensitivity.M.T.C (exactly x) (exactly y)` for `C x y` |

A module that declares an instance of `Sensitive` gets the error
`ReservedInstance`. A use at a type with no `Sensitivity` instance is one of
two errors:

| Type | Error |
| --- | --- |
| a data type whose own declaration rules the instance out, such as one with a tuple of four in a field | `NoDerivedInstance`, with the reason |
| any other, such as a tuple of four elements or more | `NoInstance` |

The type of
the request gives `a`, as it does for a constructor of the family. `Sensitive`
does not prevent the numeric default of a type variable: `fits (exactly 3) 3`
is a request for an `Int`.

The request type `Maybe T` converts to and from `Sensitivity T`. `Nothing` is
the request that every value fits, and `Just v` the request for exactly `v`.
One instance of the Prelude converts to `Sensitivity T` for every `T` with a
`Sensitivity` instance:

```knot
instance Sensitive a => ToSensitivity (Maybe a) a where
  toSensitivity wanted = Just (sensitivityOf wanted)

sensitivityOf :: Sensitive a => Maybe a -> Sensitivity a
```

`sensitivityOf (Just v)` is `exactly v` and `sensitivityOf Nothing` is
`anything`.

The instance `FromSensitivity (Maybe T) T` converts back. The Prelude declares
it for the built-in types and for its data types `Bool`, `Ordering`, `Maybe
a`, `Either e a` and `Ratio a`, with the same class at `(Maybe a) a` in the
context for each type parameter. The compiler generates none, and a module
declares the instance for a data type as it declares any instance:

```knot
data Shape = Circle Float Float | Dot

instance FromSensitivity (Maybe Shape) Shape where
  fromSensitivity request = case request of
    Sensitivity.Main.Shape.Any -> Just Nothing
    Sensitivity.Main.Shape.Dot -> Just (Just Dot)
    Sensitivity.Main.Shape.Circle x r -> case (sensitivityWanted x, sensitivityWanted r) of
      (Just (Just a), Just (Just b)) -> Just (Just (Circle a b))
      _ -> Nothing
```

`sensitivityWanted :: FromSensitivity (Maybe a) a => Sensitivity a -> Maybe (Maybe a)`
is `fromSensitivity` at the request type `Maybe a`.

The instances of the Prelude return the following, and an instance that a
module declares for a data type follows the same table:

| Request | `fromSensitivity` returns |
| --- | --- |
| a request that every value fits: `Any`, `AnyRemainder`, a scalar request with no value, or a tuple request whose every element converts to `Just Nothing` | `Just Nothing` |
| a request whose every part converts to `Just (Just x)` | `Just (Just v)` |
| any other request | `Nothing` |

The checker treats an instance of `ToSensitivity` or `FromSensitivity` as
an instance of any class with two parameters, and two instances that overlap
are the error `DuplicateInstance` at the second:

```knot
instance FromSensitivity (Maybe Shape) Shape where ... -- accepted
instance FromSensitivity Radius Shape where ...        -- accepted
instance ToSensitivity NodeConstriction Node where ... -- accepted
instance ToSensitivity (Maybe Dot) Shape where ...     -- accepted
instance ToSensitivity (List Mine) (List T) where ...  -- accepted
instance ToSensitivity (Maybe Shape) Shape where ...   -- error: overlaps the Prelude's ToSensitivity (Maybe a) a
instance ToSensitivity s Shape where ...               -- error: the same
instance FromSensitivity (Maybe Int) Int where ...     -- error: the Prelude declares it
```

The `Constriction` instance of `Sensitivity (a, b)` has the `Constriction`
and the `Sensitive` instance of each element in its context, and the same for
a triple. `materialize` of a tuple request returns:

| Request | `current` | Result |
| --- | --- | --- |
| `Sensitivity.Tuple2.Any` | `Just pair` | `Just pair` |
| `Sensitivity.Tuple2.Any` | `Nothing` | the pair of `materialize anything Nothing` for each element |
| `Sensitivity.Tuple2.Tuple2 x y` | `Just (a, b)` | the pair of `materialize x (Just a)` and `materialize y (Just b)` |
| `Sensitivity.Tuple2.Tuple2 x y` | `Nothing` | the pair of `materialize x Nothing` and `materialize y Nothing` |

The result for `Tuple2` is `Nothing` where `materialize` returns `Nothing`
for an element, and the same holds for `Any` with no current value. A
signature that reads a request for a tuple of a type variable `a`, or for a
data type that holds `a` in a tuple, states `Constriction (Sensitivity a) a`
and `Sensitive a`. The same holds for the context of a `Constriction` instance
that a module declares and for a function that calls itself at such a tuple
type. A signature whose function calls `exactly` or `anything` at `a` states
`Sensitive a`; the context `ToSensitivity (Maybe a) a` does not give it.

A tuple of `Sensitivity` requests, written `(x, y)`, is a request for a tuple
through the fieldwise `Constriction` that the compiler supplies for tuples, and the same values fit it
and the `Sensitivity.Tuple2.Tuple2 x y` that it converts to. `fromSensitivity`
at the tuple of requests returns `Nothing` for `Sensitivity.Tuple2.Any`.
A module declares the instances of its own request types; the rule against a
tuple in an instance head holds for these classes, so the Prelude's instances
are the only ones for tuples. Instance resolution takes both types, as
it does for every relation: the type of a `Sensitivity t` request does not fix
the `s` of `fromSensitivity`, and a use that fixes no result type is ambiguous.
The first argument of an instance may be a `Sensitivity` type; the limitation
below is for `Constriction` alone. The checker makes no conversion. The
unravel engine converts the request of a call through these instances (§16.1).

A signature may state two contexts that relate the same types through
different classes, such as `FromSensitivity s a` and `ToSensitivity s a`.

**Requests of the `Sensitivity` family.** This is the single case of
instance-directed inference in Knot, and a deliberate difference from GHC.

- *The limitation.* A program cannot declare an instance of `Constriction`
  whose first argument is an application of `Sensitivity` (§5.8), whether or
  not it overlaps another instance:

  ```knot
  instance Constriction (Sensitivity Int) String where ...   -- error
  instance Constriction (Sensitivity a) Shape where ...      -- error
  ```

  The error is at the instance: `the compiler declares every
  `Constriction (Sensitivity ...)` instance, one for each Sensitivity
  instance, so a module cannot declare one`. The compiler and the Prelude
  declare exactly one such instance for each type that has a `Sensitivity`
  instance, `Constriction (Sensitivity T) T`. GHC would accept both instances
  above. Instances of other classes on a `Sensitivity` application
  (`instance Show (Sensitivity Shape)`) are not restricted.
- *What it buys.* From a constraint `Constriction (Sensitivity x) y` whose
  `y` does not mention `Sensitivity`, the checker concludes that `x` and `y`
  are the same type. That conclusion is correct only because no other
  instance can match: the one instance left with a first type that fits is
  `Eq t => Constriction t t` at `t = Sensitivity x`, and its `y` is
  `Sensitivity x`. With it, the
  request gives the type of the value: in `fits (Sensitivity.Int Nothing) 6`
  the literal `6` is an `Int`; `fits Sensitivity.Prelude.Maybe.Any one` with
  `one :: Maybe Int` needs no annotation on the request; and
  `show (materialize r Nothing)` with `r :: Sensitivity Float` shows a `Maybe Float`.
  A request for another type is a type mismatch:
  `fits (Sensitivity.Int Nothing) "x"` reports `Int` against `String`. A
  functional dependency `s -> t` on the class would say more than is true: a
  `Maybe Int` request is a request for an `Int` and also the exact request
  for a `Maybe Int`.
- *Only in this direction.* Nothing follows from the second type:
  `Constriction s Int` has several instances.
- *A request as the value.* Where `y` mentions `Sensitivity`, the checker
  concludes nothing and instance resolution decides: with
  `instance Eq (Sensitivity Int)` in scope, `fits r r` for
  `r :: Sensitivity Int` uses `Constriction t t`. Where `y` is a variable of
  an enclosing scope, the constraint waits until that scope has given `y` its
  type. Where the binding itself leaves `y` open, `y` is `x`:
  `accepts value = fits (Sensitivity.Int Nothing) value` is `Int -> Bool` and
  not also a function on `Sensitivity Int`. A signature
  `accepts :: Sensitivity Int -> Bool` gives the other reading.
- *After reduction.* The conclusion also applies to a constraint that an
  instance context leaves: `fits (Prepend (Sensitivity.Int Nothing) ExactEnd)
  [6]` and `fits (JustRequest (Sensitivity.Float Nothing)) 6`.
- *Contexts.* A context `Constriction (Sensitivity x) y` whose `y` does not
  mention `Sensitivity` and is not `x` can never hold, and is an error where
  it is written: `Constriction (Sensitivity a) b => ...`,
  `Constriction (Sensitivity Int) String => ...`. GHC accepts both and
  reports nothing, or an error at the call.
- *Defaulting.* A constraint left as `Constriction (Sensitivity a) a` with `a`
  unsolved does not prevent the numeric default of `a`:
  `fits Sensitivity.M.Tree.Any (Node Leaf 3 Leaf)` is a request for a
  `Tree Int`. A constraint `Sensitive a` does not prevent it either. With no numeric constraint on `a` the constraint is ambiguous
  (`fits Sensitivity.Prelude.Maybe.Any Nothing`).
- *What to do instead.* A program that wants another request type for a value
  declares its own data type and a `Constriction` instance for it, as for any
  request type: `data ShapeRequest = ...` and
  `instance Constriction ShapeRequest Shape`.

## 11. Do-Notation

Matches Haskell's sequencing syntax:

```knot
do
  x <- someOption
  let y = x + 1
  pure y
```

Statements may bind with `<-`, discard an action's result, or introduce recursive
`let` bindings without `in`. End with an expression; `pure` is **not** inserted
implicitly. `return` is another name for `pure`. Sequencing lowers through `(>>=)`; a lone final expression remains
that expression. A failed do-pattern is a runtime match error, not `MonadFail`.
Tangle retains the original block (§3).

## 12. The Prelude

[Prelude.knot](compiler/knot-canonical/lib/Prelude.knot) defines the builtin types,
classes, methods/defaults, instances, values and fixities. It follows Haskell's
Prelude with Knot's adaptations; its actual signatures are authoritative.

Prelude names are implicitly in scope and may be shadowed; `Prelude.reverse`
still names the original. Import `Map` and `String` explicitly, and qualified,
since their names overlap the Prelude's (§14.2).

Literals use `fromInteger`/`fromRational`; conditions use `Bool`; lists use
`List`/`:`/`[]`; negation uses `negate`; sequencing uses `(>>=)`; structural
instances/defaulting/deriving use the classes above. These refer to Prelude
identities, not unrelated local names.

Only trusted library modules may declare classes, primitives without bodies,
or opaque types without constructors. Host registration is the embedding
alternative (§5.6).

## 14. Modules & Imports

Matches Haskell's module/import syntax. Local imports load, check and link end to end.

### 14.1 Module Declaration

```knot
module Geometry (Point, distance, Shape(..)) where
```

Without the list, `module Geometry where` exports all local names. `Shape`
exports the type alone; `Shape(..)` includes constructors. Re-exporting imported
names is unsupported.

A record's fields are listed with its type, like constructors, as in GHC:

| Item | Constructor | Fields |
|---|---|---|
| `Point` | no | none |
| `Point(..)` | yes | all |
| `Point(Point)` | yes | none |
| `Point(Point, x)` | yes | `x` |
| `Point(x)` | no | `x` |

In an export list, a field name outside a `T(...)` item is an error.

No module has the name `Sensitivity` or a name that starts with `Sensitivity.`:
the compiler resolves that qualifier itself (§5.8). Declarations that the
compiler checks without a module header are those of a module `Main`.

### 14.2 Imports

```knot
import Geometry
import qualified Map as M
import String (length, concat)
import Drawing hiding (circle)
```

- `import Geometry` brings every export into scope, both unqualified and as
  `Geometry.name`.
- `qualified` gives only the qualified names. `as M` changes the qualifier.
- A list brings in only the names in it; `hiding` brings in all but those.
  Operators use parentheses: `import Vector ((+++))`.
- Both lists take the items of §14.1. After `import Geometry (origin)`,
  `origin.x` is an error; `import Geometry (Point(x), origin)` allows it.
  `hiding (Point(x))` hides the type `Point` and `x`; `hiding (Point)` hides the
  type and the constructor, but no fields.
- A bare name in either list covers every export spelled that way: the field `x`
  of each type that exports one, and a value `x`. `import Geometry (x, origin)`
  allows `origin.x` without importing the type `Point`.
- A field is in scope if any import brings it in, `qualified` or not: `p.x`
  works after `import qualified Geometry`. Knot has no `p { Geometry.x = 1 }`,
  so `p { x = 1 }` works there too, unlike in GHC.
- An unqualified name that two imports provide, or an import and the Prelude,
  is an error where it is used. Qualify it, or leave it out with a list or
  `hiding`. A definition in the module itself still shadows the Prelude (§12).

Instances are visible through transitive imports, independent of import lists.
Conflicts across the reachable graph error. Import cycles are unsupported.
Module roots, filename rules and remaining loader limits are in the
[module guide](compiler/knot-workbench/modules.md).

### 14.3 Entry Point

`tip` is Knot's `main`; running requires `IO Unit` (inferred or declared):

```knot
tip :: IO Unit
tip = pure ()
```

Matches Haskell's pure IO-description model: evaluating an action does not run it;
the host runner does. Running the same action twice repeats its effects.
`print`, `putStrLn`, and `getLine` are implemented.

### 14.4 Host Modules

Not implemented; today an application declares its host functions through the
Rust registry (§5.6).

An application that embeds Twine describes the functions and types it provides
in a host module: a `.knot` file shipped with the application. A host module is
a library module (§12), so it may declare opaque types and signatures without
definitions.

```knot
module Solid where

data Solid

box :: Float -> Float -> Float -> Solid

#unravel(🧶extrude)
extrude :: Profile -> Float -> Solid
```

- Each signature without a definition is a binding point. The application must
  register a host function under the same qualified name (`Solid.box`) with the
  same signature. Each type without constructors binds to a registered native
  type the same way.
- A missing or mismatched registration is a link error, reported before any
  evaluation.
- The rest of the module is ordinary Knot: types, instances, definitions that
  call the host functions, and unravels.
- `#unravel` attaches to a host signature as it does to any function (§16.1).
  A host function has no body to unravel through, so a request that reaches one
  with no matching unravel is a snag.

A host function must behave as a pure function or be an explicit `IO` function:

- a host function whose type does not end in `IO` returns the same result for
  the same arguments and has no effect a program can observe. The values it
  returns do not change afterwards.
- anything else (reading a file, the clock, randomness, mutation) has a result
  type `IO t`, and happens only when the host runner runs the action (§14.3).

Twine cannot check this. Laziness, sharing, reuse across edits and the
validation of unravel candidates all assume it.

## 15. Metadata & Annotations

Syntax and name resolution are implemented. `#unravel` rules are type checked
against the function they are attached to (§16). The values of other keys are
**not yet checked or evaluated**. Annotations do not affect forward execution.
Typed keys and graph-construction-time evaluation are future design, not
current guarantees.

### 15.1 Stacked single-key form: `#name(args)`

Place above a definition/signature or let binding:

```knot
#nodeId("f1")
#position(100, 200)
f x = x + 1
```

One argument becomes the key's value; multiple arguments become a tuple. A mark
with no value is written bare: `#splice`. Arguments must follow the name
directly, so `#cleat (e)` is the bare mark `#cleat` on the expression `(e)`,
and `#cleat("name")` is the mark with a value.

### 15.2 Block form: `#{ ... }`

```knot
#{ nodeId = "f1", position = (100, 200), label = "Increment" }
f x = x + 1
```

Forms may mix. For ordinary metadata, block entries override single-key entries
regardless of order; among entries of the same form, the later one wins. Values
are expressions, but cannot themselves contain annotations.

`unravel` and `whip` are repeatable: every entry is kept, in source order (top
to bottom, left to right within a block). Other keys keep their overwrite
behavior.

### 15.3 Inline sub-expression annotations

Prefix annotations attach to the next **atom**, not the whole application:
`f #nodeId("n") x` annotates `x`. Use `#nodeId("n") (f x)` for the application.

### 15.4 Standard annotation keys

The key set is open: an unknown key is not an error.

Graph metadata. Proposed types; not enforced in v0:

| Key | Type | Meaning |
| --- | --- | --- |
| `nodeId` | `String` | Intended persistent source-node identity |
| `position` | `(Float, Float)` | Where the node sits in Tangle |
| `label`, `doc`, `color`, `group` | `String` | Display/documentation/grouping metadata |
| `collapsed` | `Bool` | Initially collapsed |
| `story` | `String` | Lists a definition in a storybook, under that group |

Unravel marks. Their meaning is defined by the
[unravel design](unravel-design.md); §16 summarizes them:

| Key | On | Meaning |
| --- | --- | --- |
| `unravel` | A function or instance method | A rule that unravels it. Repeatable |
| `belay` | A definition | Its source is read-only |
| `splice` | A definition | A use of it may be replaced by the printed request |
| `cleat` | An expression or definition | The only place a lash goes: right after it. Takes an optional name, and then only a request that asks for that name uses it |
| `lasher` | A function | It may be lashed on after a cleat, or written as a call to make a new value. Takes an optional name; unnamed, its name is the function's |
| `whip` | A top-level binding | A becket (the handle of a whip) that the application binds to that value. Repeatable |

`#materialize` was removed; a declaration that still carries it is rejected when
an edit is prepared. Materialization belongs to `Constriction` instances.

### 15.5 Annotation Typing & Scope

Keys are currently metadata names, **not ordinary function applications**.
How keys acquire types, for the standard keys above and for user-defined ones,
remains to be specified.

Values resolve in the enclosing lexical scope. An annotation above a function
cannot refer to that function's parameters; its lambda must bind its own inputs.
An inline annotation inside the body can reference parameters already in scope.

## 16. Unravel (Reverse Execution)

An unravel turns a request for an output value into changes to the source. The
[unravel design](unravel-design.md) is the specification; this section records
only what the language itself provides. Working examples are the
[unravelling stories](knotty-drawings/examples/unravel/) and the
[unravel corpus](corpus/unravel/); open work is in the
[follow-ups](unravel-design-followups.md). Older discussions are archived under
[archive_or_garbage/agent](archive_or_garbage/agent/).

### 16.1 Rules

`#unravel(rule)` attaches a rule to a function or instance method. For
`f :: a -> out` a rule has the shape

```knot
🧶f :: a -> sOut -> Unravelled sIn
data Unravelled s = Unravel s | Splice | Snag
```

with `Constriction sOut out` and `Constriction sIn a`. The author chooses both
request types; none is selected automatically. A function of several arguments
takes a tuple of inputs and answers a tuple of requests, in argument order,
with no arity cap. An input may be taken as `Feed a`
(`Feed { value :: a, pinned :: Sensitivity a }`) to see whether it is pinned. Data
constructors take rules the same way. See
[feeds and unravels](unravel-design.md#2-feeds-and-unravels).

Several rules on one function are selected by the type of the output request:
a rule that takes the request's type first, an exact match before a
polymorphic one, then a rule that takes the request after one declared
conversion (`FromSensitivity` or `ToSensitivity`, §10.7), with annotation order
breaking ties. The conversions are tried in the order of their declaration:
the Prelude's, then the ones that the modules declare. A conversion that answers `Nothing` is a snag at the call. A
call with a callback converts its request the same way, in source and in the
body of a callback, unless the application registers a contract for the callback. A selected rule that answers
`Snag` is not replaced by another rule. See
[unravel selection](unravel-design.md#unravel-selection).

Builtins and the Prelude supply rules for their own functions. Each unravel
of the Prelude for a function of scalars takes the `Sensitivity` request of the
output and returns the `Sensitivity` request of each input, and the engine
converts a `Maybe` request at the call through the Prelude's
`ToSensitivity (Maybe a) a` instance. A function without a rule is unravelled through its body.

A request that the engine makes itself is a `Sensitivity` request: the request
for a field of a written-out value, a pin, or the request for a
computed value that the program projects a part of. A rule that takes `Maybe
T` for a data type `T` takes such a request only where a module declares
`FromSensitivity (Maybe T) T`. For a type with no `Sensitivity` instance the
engine requests a value with the value itself, through `Eq t => Constriction t
t`, and sends `Just` of it to a rule that takes `Maybe`.

### 16.2 What the engine does with the answer

- `Unravel s` asks `s` of the inputs, and the unravel carries on through them
  until it reaches source it can edit.
- `Splice` replaces the whole call with the printed request.
- `Snag` says the request cannot go this way. The engine then tries, one call at
  a time going up: another input of the rule the request came through, then
  replacing a use of a `#splice` definition, then the call above.

Source is read-only if it is library source or inside a definition marked
`#belay`. An edit that would land there is a snag. Nothing is spliced or lashed
unless the source says so: a splice happens only at a literal, a rule answering
`Splice`, or a use of a `#splice` definition; a lash happens only right after a
`#cleat`, using a `#lasher` the request names. The Prelude's `cleat x = x` is
marked `#cleat`, so `e |> cleat` is a cleat.

Every edit is checked by evaluating the edited program again: each request made
on the way must still fit. An edit that does not pass is refused. See
[unravelling](unravel-design.md#3-unravelling).

### 16.3 Higher-order functions

A higher-order function's rule receives its callback's rule. Callback contracts
are inferred from the forward and unravel signatures. Captures and supplied arguments stay fixed. See
[higher-order functions](unravel-design.md#4-higher-order-functions).

### 16.4 Whips

`#whip(becket)` on a top-level binding of concrete, non-function type declares
a becket that the application binds to that value. What a becket is and where
it appears is the application's to define. See
[whipping](unravel-design.md#8-whipping-unravelling-heads).

### 16.5 Not part of the language

`Sensitivity` is a data family of the Prelude with an instance for each type
that can have one (§5.8). It is an optional helper, not the unravel contract:
the engine reads it to split a request that reaches a written-out value, and
to convert the request of a first-order call through the `FromSensitivity`
and `ToSensitivity` instances of [unravel-design.md](unravel-design.md) §5.
Which requests an application sends, and which lashers and cleats a request
names, are set by the application through the
[workbench API](compiler/knot-workbench/unravel.md).

## 17. Typed Holes

### 17.1 Expression holes

`_` is an expression placeholder: checking reports its inferred type and rejects
the program. Named expression holes (`_name`) are unsupported.

### 17.2 Pattern match and Binding holes (`let _ = ...`)

`_` / `_name` in patterns discard values and bind no usable name.
`let _ = expression in body` is valid and does not force the discarded expression;
it is still checked. `_name` is only a mnemonic.

### 17.3 Annotation compatibility

Holes cannot carry annotations. Annotate the enclosing expression or binding.

## 18. Diagnostics: Errors & Warnings

**Errors:** syntax/name/type/kind errors, ambiguous constraints, missing or
conflicting instances, invalid instance heads/methods/superclasses, and expression
holes. **Warnings:** incomplete or unreachable case arms.

Runtime failures include explicit errors, failed matches, invalid primitive
operations and recursive black holes. Twine resource exhaustion/cancellation is
reported separately; see the [runtime guide](compiler/twine/README.md).

## 19. Open Questions

- Annotation key typing, evaluation timing and extensibility (§15).
- Unravel: the open design points are listed in the
  [follow-ups](unravel-design-followups.md), not here.
- Source printing and round trips: a printer, comment preservation and
  source/graph round-trip guarantees (§3).
- Structured logging and richer application IO; basic console IO already works.
- Whether to add range syntax or user constructor operators. Today use
  `enumFromTo`, and user `:`-leading operators remain functions.
- Qualified field names in record braces, `p { M.x = v }` and
  `M.Point { M.x = 1 }`. GHC requires them after a qualified-only import. Knot
  finds a field by the record's type, so it accepts the unqualified form (§14.2);
  it could accept the qualified one too.
- Syntax still undecided:
  - `newtype`.
  - `[a]` beside `List a` in types.
  - A `Rational` type (it could live in the Prelude).

## 20. Planned for v2

- **Guards, multi-clause definitions and `where` clauses,** once Tangle can
  represent them (§2.3).
- **User-defined classes:** extend the existing constraint/dictionary system.
- **`HasField` for record access:** as in GHC, `p.x` would become a constraint
  that any record with an `x` field satisfies, so `\p -> p.x` needs no
  signature. Today the record's type must already be known (§5.4).
- **Unit-aware numeric types:** nominal lengths, speeds, etc., with explicit scaling.

## 21. To Address Later

Language items that are not settled or not built, beyond the open questions
(§19) and the v2 plans (§20).

Specified but not built:

- Host modules (§14.4).

Undecided:

- Whether a module's own definition should shadow an imported name (§14.2).
  Haskell reports the use as ambiguous.

Smaller gaps against Haskell:

- Record patterns have no field renaming (`Point { x = px }`), no nested field
  patterns and no `{..}` (§8.1).
- No `(.x)` selector section (§5.4).
- No re-exporting of imported names, and no import cycles (§14).
- Named expression holes (`_name`) are unsupported (§17).
- Exhaustiveness warnings are incomplete for function, lambda and `do`
  patterns (§8.3).
- Repeated entries in an import list, and hiding a name the module does not
  export, are errors. GHC only warns.

Left out on purpose so far: `Char`, list comprehensions, `MonadFail` and a
raw-byte type.
