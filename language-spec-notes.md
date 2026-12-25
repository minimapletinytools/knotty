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
* **Module & Import System**: `module M (exports) where`, and `import` with `qualified`, `as`, import lists and `hiding` (§14).
* **`.` and `$` Operators**: Backward composition (`.`), low-precedence application (`$`) and the flipped bind (`=<<`).
* **Operator Sections**: `(+ 2)` and `(2 +)` (§7.6).
* **As-patterns**: `x@pattern` (§8.1).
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

`name@pattern` is an as-pattern (§8.1). `@name` after a space or an opening
bracket starts an annotation (§15).

Reserved words: `module`, `import`, `data`, `type`, `let`, `in`,
`if`, `then`, `else`, `case`, `of`, `do`, `deriving`, `class`, `where`,
`instance`, `infixl`, `infixr`, `infix`. `qualified`, `as` and `hiding` are
special only in an import, as in Haskell. `True` and `False` are ordinary constructors.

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
`f :: Eq b => Int -> Int` is invalid.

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

No custom tuple/unit instances. Use a nominal type for custom behavior; a
record (§5.4) is one.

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
instance-directed type inference. The closed Prelude includes:

```knot
class Constriction s t where
  fits :: s -> t -> Bool
```

Builtins: `Eq t => Constriction t t` (exact), `Constriction (Maybe t) t`
(optional exact), and `Constriction (List t) t` (alternatives); the latter two also
require `Eq t`. Authors can add relations such as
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
missing from either side is an error; omitted fields are not wildcards.

Instance patterns may use variables and nominal applications in both positions.
The complete pair selects the instance; any potentially overlapping pair is
rejected, including across imports. Contexts must decrease in size and cannot
introduce variables or repeat them more often than the head. Custom structural
and higher-kinded relation patterns remain unsupported.

Signature contexts use bare variables (`Constriction s t => ...`). Both types must
be determined by the signature or use; neither determines the other. An unresolved
relation prevents numeric defaulting of its variables. Generalized inferred
relations may retain compound arguments. See the executable
[list-constraint example](corpus/semantic/valid/interfaces/list-constraint.knot).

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

@unravel(🧶extrude)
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
- `@unravel` attaches to a host signature as it does to any function (§16.1).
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

Syntax and name resolution are implemented. `@unravel` rules are type checked
against the function they are attached to (§16). The values of other keys are
**not yet checked or evaluated**. Annotations do not affect forward execution.
Typed keys and graph-construction-time evaluation are future design, not
current guarantees.

### 15.1 Stacked single-key form: `@name(args)`

Place above a definition/signature or let binding:

```knot
@nodeId("f1")
@position(100, 200)
f x = x + 1
```

One argument becomes the key's value; multiple arguments become a tuple. A mark
with no value is written bare: `@splice`. Arguments must follow the name
directly, so `@cleat (e)` is the bare mark `@cleat` on the expression `(e)`,
and `@cleat("name")` is the mark with a value.

### 15.2 Block form: `@{ ... }`

```knot
@{ nodeId = "f1", position = (100, 200), label = "Increment" }
f x = x + 1
```

Forms may mix. For ordinary metadata, block entries override single-key entries
regardless of order; among entries of the same form, the later one wins. Values
are expressions, but cannot themselves contain annotations.

`unravel`, `whip` and `callback_body` are repeatable: every entry is kept, in
source order (top to bottom, left to right within a block). Other keys keep
their overwrite behavior.

### 15.3 Inline sub-expression annotations

Prefix annotations attach to the next **atom**, not the whole application:
`f @nodeId("n") x` annotates `x`. Use `@nodeId("n") (f x)` for the application.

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
| `callback_body` | A higher-order function | Explicit callback positions/contracts, in place of the inferred ones. Repeatable |
| `belay` | A definition | Its source is read-only |
| `splice` | A definition | A use of it may be replaced by the printed request |
| `cleat` | An expression or definition | The only place a lash goes: right after it. Takes an optional name |
| `lasher` | A function | It may be lashed on after a cleat, or written as a call to make a new value. Takes an optional name; unnamed, its name is the function's |
| `whip` | A top-level binding | A control the application binds to that value. Repeatable |

`@materialize` was removed; a declaration that still carries it is rejected when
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

`@unravel(rule)` attaches a rule to a function or instance method. For
`f :: a -> out` a rule has the shape

```knot
🧶f :: a -> sOut -> Unravelled sIn
data Unravelled s = Unravel s | Splice | Snag
```

with `Constriction sOut out` and `Constriction sIn a`. The author chooses both
request types; none is selected automatically. A function of several arguments
takes a tuple of inputs and answers a tuple of requests, in argument order,
with no arity cap. An input may be taken as `Feed a`
(`Feed { value :: a, pinned :: Maybe a }`) to see whether it is pinned. Data
constructors take rules the same way. See
[feeds and unravels](unravel-design.md#2-feeds-and-unravels).

Several rules on one function are selected by the type of the output request:
exact matches first, then polymorphic ones, then declared sensitivity
conversions, with annotation order breaking ties. A selected rule that answers
`Snag` is not replaced by another rule. See
[unravel selection](unravel-design.md#unravel-selection).

Builtins and the Prelude supply rules for their own functions. A function
without a rule is unravelled through its body.

### 16.2 What the engine does with the answer

- `Unravel s` asks `s` of the inputs, and the unravel carries on through them
  until it reaches source it can edit.
- `Splice` replaces the whole call with the printed request.
- `Snag` says the request cannot go this way. The engine then tries, one call at
  a time going up: another input of the rule the request came through, then
  replacing a use of a `@splice` definition, then the call above.

Source is read-only if it is library source or inside a definition marked
`@belay`. An edit that would land there is a snag. Nothing is spliced or lashed
unless the source says so: a splice happens only at a literal, a rule answering
`Splice`, or a use of a `@splice` definition; a lash happens only right after a
`@cleat`, using a `@lasher` the request names. The Prelude's `cleat x = x` is
marked `@cleat`, so `e |> cleat` is a cleat.

Every edit is checked by evaluating the edited program again: each request made
on the way must still fit. An edit that does not pass is refused. See
[unravelling](unravel-design.md#3-unravelling).

### 16.3 Higher-order functions

A higher-order function's rule receives its callback's rule. Callback contracts
are inferred from the forward and unravel signatures; `@callback_body` states
them explicitly. Captures and supplied arguments stay fixed. See
[higher-order functions](unravel-design.md#4-higher-order-functions).

### 16.4 Whips

`@whip(control)` on a top-level binding of concrete, non-function type declares
a control that the application binds to that value. What a control is and where
it appears is the application's to define. See
[whipping](unravel-design.md#8-whipping-unravelling-heads).

### 16.5 Not part of the language

`Sensitivity :: Type -> Type` is declared opaque in the Prelude and is an
optional helper, not the unravel contract; its expansion is not implemented.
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
