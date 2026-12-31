<!-- 🤖🤖🤖🤖🤖🤖 -->
# Knot naming and style

How Knot library code is named. The rule of thumb: write it the way Haskell
would, then apply the Knot conventions below on top.

This covers the bundled libraries (`Prelude`, `String`, `Map`), the drawing
library and the examples. There has been no release, so names that break these
rules should be fixed, not kept for compatibility.

## Follow Haskell first

- Functions and values are `camelCase`. Types, constructors, classes and
  modules are `PascalCase`.
- Prefer the name Haskell already uses. `String` follows `Data.Text`; `Map`
  follows `Data.Map`.
- Knot departs from Haskell in a few deliberate places:

| Knot | Haskell | Why |
| --- | --- | --- |
| `List a` | `[a]` | Types are always written as applications |
| `\|>` and `\|>>` | `&` and `>>>` | Pipe and forward composition, beside `$` and `.` |

`>>` is the monadic "then", as in Haskell.

## Unravel rules

A function that can be attached with `#unravel` starts with 🧶. Nothing else
does.

| The rule is for | Its name | Examples |
| --- | --- | --- |
| A named function | 🧶 plus the function's name, in the same casing | `🧶not`, `🧶fst`, `🧶growMap`, `🧶set_fill` |
| An operator or class method on one type | 🧶 plus the method's word and the type, as GHC names its specialised functions | `🧶plusFloat`, `🧶timesFloat`, `🧶negateFloat`, `🧶appendList`, `🧶mapList` |
| A method shared by several instances | The same, with the class in place of the type | `🧶plusIntegral`, `🧶timesIntegral` |
| A variant that takes the callback's rule as an argument | The rule's name plus `With` | `🧶mapWith`, `🧶concatMapListWith` |

- One rule may serve several functions when they are the same operation:
  `🧶id` is attached to `id` and to `Integer`'s `fromInteger`.
- Helpers that build rules but are not rules themselves take ordinary names,
  with an `unravel` prefix where it helps: `unravelUnary`, `unravelBinary`.
- A module that holds a library's rules is named `...Unravel`
  (`DrawingUnravel`).
- A callback's rule passed as an argument is called `rule` or `ruleF`.

## What a rule takes

- A rule with one input takes the plain value: `🧶not :: Bool -> Sensitivity Bool -> ...`.
  It never takes a feed. With one input there is nowhere else to send a
  request, so a pin tells it nothing.
- A rule with several inputs takes a tuple of plain values, or a tuple of
  `Feed`s when it wants to send its request away from an
  input that is pinned. Use feeds only when the rule reads `pinned`.
- The same holds for the `unravel` field of a callback's `Unraveller`.

## What a rule answers

A rule returns `Unravelled s`. The type is the past participle; its
constructors are what to do next.

| Answer | Meaning |
| --- | --- |
| `Unravel s` | Ask `s` of the inputs |
| `Splice` | Replace the call itself with the printed, materialized request |
| `Snag` | This cannot be done here. A `#splice` use on the way back is replaced, or the request is sent to another input |

- Where a rule asks nothing of a value, it answers `anything`, not a constructor
  with `anything` in every field: `Sensitivity.Main.Point.Any`, not
  `Sensitivity.Main.Point.Point { x = anything, y = anything }`. This applies
  where the two accept the same values, which is the case for a record, a tuple
  and any other type with one constructor. For a type with several
  constructors, `Circle anything anything` still asks for a `Circle`, so keep
  it where the rule needs one. See the open request law in
  [Unravel laws](unravel-design.md#unravel-laws).
- Write a rule's answers natively. Where the working-out is naturally in
  `Maybe`, finish with `orSnag`, which turns `Nothing` into `Snag`.
- A rule that takes a callback decides what the callback's `Splice` means.
  `snagOnSplice` refuses it.
- The record a higher-order rule receives for a callback is an `Unraveller`,
  spelled with two l's like `Unravelled` and "unravelling".

## Constrictions and requests

These are two different things, and the names keep them apart.

- A **constriction** is a type that describes which values are acceptable. It
  has an instance of the `Constriction` class. Name a type that describes the
  parts of a value `...Constriction`: `ListConstriction`. The request type that
  the compiler generates for a type `T` is `Sensitivity T`. The type
  `MaybeRequest s` adds "no request" to a request type `s`, and its name
  follows `Maybe`.
- A **request** is a role, not a type: a constriction value travelling
  backwards through the program as a demand. Use "request" for values:
  parameter names (`request`), constructors (`JustRequest`, `NoRequest`) and
  helpers (`splitListRequest`).
- A **pin** is the same kind of value in a different role: a limit that stays
  on an input and says what it may become (`pinned`).

So a `Maybe Float` can be a request in one place and a pin in another. That is
why no request type except `MaybeRequest` is named after the role.

A module that holds a library's constriction types is named `Constrictions`.

## Defaults

`Default` gives the value to start from when one has to be created and there
is no current value to adjust.

- Built-in types have defaults: zero, `False`, `""`, `[]`, `Nothing`.
- Tuples and unit take theirs from their parts.
- A record derives its from its fields with `deriving (Default)`.
- Any other type declares `instance Default`. A sum type has no derived
  default, so its author picks the constructor.

## Words to avoid

| Don't write | Write | Note |
| --- | --- | --- |
| constraint | constriction | For the unravel idea. The type checker's own "constraint", meaning a class requirement such as `Eq a =>`, is a different thing and keeps its name. |
| `...Back`, `back` | 🧶 for a rule, `rule` for a rule passed as an argument, `...Unravel` for a module | |
| control, whipping handle | becket | For the handle of a whip |
| `...Request` as a type name | `...Constriction` | "Request" is for values |
| seed | default | For the starting value of something being created |
| replace, fail (as a rule's answer) | splice, snag | |
| `Unraveler` (one l) | `Unraveller` | |

## Words held in reserve

Don't use these for anything yet. They are set aside for ideas that are not
settled.

| Word | Possible use |
| --- | --- |
| tension, slack, taut | Evaluation order, or whether a field is under demand |
| tug | A rope-themed replacement for "request" |
| stock | `#stock`, a per-function override of `Default` |

## Annotations

A mark with no value is written bare: `#lasher`. Arguments must follow the
name directly, so `#cleat (e)` marks the expression `(e)`.

| Annotation | On | Meaning |
| --- | --- | --- |
| `#unravel(🧶rule)` | A function or instance method | The rule that unravels it |
| `#whip(becket)` | A top-level binding | A becket that the application binds to that value |
| `#position(x, y)` | An expression or definition | Where its knot sits in Tangle |
| `#story("Group")`, `#story("Group", "Description")` | A definition | Lists it in the Tangle storybook, with the description shown above its source |
| `#lasher`, `#lasher("name")` | A function | A request that names it may have it lashed on right after a cleat, or written as a call to make a new value. Unnamed, its name is the function's |
| `#belay` | A definition | Its source is read-only: nothing inside it is edited, and an edit that would land there is a snag |
| `#splice` | A definition | A use of it may be replaced by the printed request when unravelling through it snags |
| `#cleat`, `#cleat("name")` | An expression or definition | The only place a lash goes: right after it. On a definition, every use of it is a cleat. A cleat with a name is only used by a request that asks for that name |

The handle of a whip is called a **becket**. Beckets are named for what they are
(`IntSlider`, `ScaleHandle`). Anchors are named for where the becket appears
(`OnNode`, `OnNodes`).

## Tangle vocabulary

| Term | Meaning |
| --- | --- |
| Knot | A node |
| Rope | A connection between two eyelets |
| Eyelet | A dot a rope attaches to |
| Bobbin | A pill that names a value: a parameter, a pattern, a `let` or `<-` binding |
| Slub | A pill for a function on a chain |
| Band | One statement of a `do` block |

## Not yet settled

- **Casing in the drawing library.** It is `snake_case` (`set_fill`,
  `rounded_rect`) while everything else is `camelCase`. The rule above says
  `camelCase`; the library has not been converted.
- **Variants of one function with a different unravel.** `growMap` is the only
  one. A scheme is needed before there are more: a prefix (`growMap`) or a
  suffix (`mapGrowing`).
- **`Map`'s exports.** The balancing internals are exported.
