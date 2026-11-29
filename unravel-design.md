# Unravel design

Intended design · 2026-11-26. Open work is tracked in
[follow-ups](unravel-design-followups.md). Working examples are in the
[unravelling stories](knotty-drawings/examples/unravel/).

Unravel rules translate output requests into input requests. The engine turns these into source changes and validates the output.

## 1. Constrictions and materialization

```knot
interface Constriction c t where
  fits :: c -> t -> Bool
  materialize :: c -> Maybe t
  materialize _ = Nothing
```

`fits c value` checks if `value` satisfies the constriction `c`. `materialize c` optionally creates a fresh
`value`, which must pass `fits c value`. `Nothing` means no materialization available, not that the constriction is impossible. 

We can refer to the value `c` as a "request".

### Defaults

```knot
interface Default a where
  default :: a
```

`default` is the value to start from when one has to be created and there is no current value to adjust.
A reverse rule runs against a real forward evaluation, so creating an input needs a starting input first:
run the callback on `default`, reverse the request through it, then materialize the result.

- `materialize` turns a request into the value it describes. `default` supplies what no request describes.
  An instance's `materialize` may call `default` for the parts its request leaves open.
- Built-in types have defaults: zero for numbers, `False`, `""`, `[]`, `Nothing`.
- Tuples, closed records and unit take theirs from their parts, like `Eq` and `Show`.
- Any other type declares an instance. There is no derived default, so a sum type's author picks the constructor.
- A missing instance is not a type error where growth is optional. The edit that needs it is rejected.

## 2. Feeds and Unravels

A function can be annotated with one or more "unravel" function.

For a non higher order function:

for any `sOut` and `sIn` where `Constriction sIn a` and `Constriction sOut out` instances exist:

```knot
f :: a -> out
some_valid_unravel_for_f :: a -> sOut -> Unravelled sIn
```

similarly

```
g :: a -> b -> out
some_valid_unravel_for_g :: (a, b) -> sOut -> Unravelled (sA, sB)
-- or, when the rule wants to know which inputs are pinned (see below)
some_valid_unravel_for_g :: (Feed a, Feed b) -> sOut -> Unravelled (sA, sB)
```

Requires `Constriction sA a`, `Constriction sB b` and `Constriction sOut out`.

The rule is given the current value of each input.

The result type

```knot
type Unravelled s = Unravel s | Splice | Snag
```

- `Unravel s` requests `s` of the inputs
- `Splice` replaces the expression the rule was called on (the whole call, including its arguments). The engine materializes the rule's output request and prints that value as source. If the request does not materialize the edit fails
- `Snag` fails the edit

`Unravelled` is a monad, `Splice` and `Snag` both end a `do` block.


### Pins

An input is "pinned" when it can no longer change in this edit: every source value it depends on has already been decided (§3 Branching and Converging), or is locked or read only.

A rule with several inputs can ask to see the pins by taking a `Feed` for each input in place of the plain value

```knot
type alias Feed a = { value : a, pinned : Maybe a }
```

`value` is the current input value. If `pinned = Just p` the input is pinned at `p`, and the rule should send its request to the other inputs.

- pins are optional. A rule that takes plain values works the same, it just can not route around a pinned input
- the engine enforces pins either way. If a rule requests `s` of a pinned input then `fits s p` must hold, otherwise it is a snag
- a rule with one input never takes a `Feed`. If its only input is pinned nothing can change, so the engine does not call the rule: the request must already fit
- TODO the pinned type should be Sensitivy type rather than Maybe for more granularity

Attach rules using `@unravel(🧶rule)` on functions or data constructors. A rule is named 🧶 plus the name of the function it unravels.

### Data constructors

A data constructor is unravelled like any other function, e.g.

```knot
-- Pair :: a -> b -> Pair a b
🧶pair :: (Feed a, Feed b) -> sOut -> Unravelled (sA, sB)
```

- the rule edits the constructor's arguments, the existing constructor is kept
- when the default constructor unravel sees a request for a different constructor it returns `Splice`. A rule you attach yourself can do the same
- the engine tracks constructor identity, source field locations and reconstruction

The engine generates default rules for records, tuples and cons. These go through the same checks as a rule you write. They are generated in the engine because Knot can not yet express a transformation over the fields of an arbitrary record or tuple.

TODO source syntax for attaching a rule to a data constructor

### Unravel selection

The unravel function to be used is chosen in the following order

1. Prefer rules accepting the output request type directly, including polymorphic specialization.
2. Otherwise use declared `ToSensitivity` / `FromSensitivity` conversions (§5).
3. Break ties within each group by annotation order. No ranking by input matches.
4. If the selected rule returns `Snag`, fail; do not try another rule.


## 3. Unravelling

Given a "request" a basic unravel is as follows:

1. Retain the request for final validation. If already satisfied, leave its source.
2. Otherwise, run the selected unravel through the source tree.
3. At a permitted replacement/creation boundary, call `materialize`, check `fits`,
   and construct source. Preserve surrounding expressions.
4. Recheck and evaluate the candidate program. Publish one atomic edit only if
   every request and retained pin/branch obligation passes. Apply/undo check revisions.

Boundaries include literals, any expression that is spliced (see Splicing), and structural
replacement such as a missing list suffix.

A function with no rule is unravelled through its body.

### Read-only source

Imported library definitions are read-only. `@belay` on a definition flags your own code as read-only too, nothing inside it is edited.

- an edit that would land in read-only source is a snag
- read-only source can still read a value that is not read-only, and that value can be edited
- the arguments of a call to a read-only function are edited as usual

### Splicing

A splice throws the expression away and replaces it with the materialized request. A splice only happens where it is written, there are 3 places

- a literal: there are no inputs to request anything of, so the literal is replaced
- a rule that returns `Splice`: the call the rule was run on is replaced
- a use of a definition marked `@splice` (a call to it, or its name if it has no parameters): if unravelling through it snags, the use is replaced

```knot
@splice
tomato :: Color
tomato = Rgb 255 99 71

program = circle 0 0 10 |> set_fill tomato
-- asking for blue snags inside tomato (read-only), so the use is spliced
program = circle 0 0 10 |> set_fill (Rgb 0 0 255)
```

- splices never bubble up. A splice inside read-only source can not be done, so it is a snag there. Only a `@splice` use that is written in source that can be edited is ever replaced
- there is no implicit splice. A use of a library value is not replaced unless the library marked it `@splice`
- `@belay` does not imply `@splice`
- the request must materialize, otherwise it is a snag

FUTURE an "always splice" mark that replaces the use without unravelling through it first

### Snags

A snag does not fail the edit right away. It goes back up one call at a time, and unravelling always comes before splicing

1. if the snag came from an input of a rule, that input is pinned and the rule is asked again. It may now send the request to another input. This is the same mechanism as converging requests (see Branching and Converging)
2. if the rule has nowhere else to send it, unravelling has failed at that call. If the call is a use of a `@splice` definition in source that can be edited, it is spliced
3. otherwise the call itself has snagged, and the same happens one call further up

If nothing takes it the edit fails.

e.g. with `mix` marked `@splice` and `plain` read-only

```knot
mix plain shared   -- asking plain snags, so it is pinned and mix sends the request to shared
mix plain plain    -- both snag, so unravelling has failed at mix and the call is spliced
```

- a `@splice` value has no inputs, so a snag inside it has failed at that use and it is spliced. e.g. `set_fill tomato` asked for blue becomes `set_fill (Rgb 0 0 255)`
- `rings * 10` asked for 45 with `rings :: Int`. Asking `rings` for 4.5 snags, so that input is pinned and `*` sends the request to the other side, the `10` becomes `15`

List insertion can preserve existing expressions through constructor-context recipes.

The final validation checks `fits` on each request and the final validation is accepted if it passes. Since fits is a looser constraint than equality, applications should be able handle the unequal case when requesting a loose constriction.

### Lashing

A lash keeps the expression and adds a call around it, e.g. `e` becomes `e |> set_stroke blue`.

A function that can be lashed on is marked with `@lasher("name")`. The expression being wrapped is its last argument (the one `|>` feeds), which has the same type as its result.

```knot
@lasher("stroke")
@unravel(🧶set_stroke)
set_stroke :: Color -> Node -> Node
```

A lash only ever goes right after a cleat. `@cleat` or `@cleat("name")` marks an expression as a cleat, the expression inside it is not changed by a lash.

```knot
@cleat (circle 120 80 30 |> set_fill tomato) |> rotate 30
-- asking for a blue stroke becomes
@cleat (circle 120 80 30 |> set_fill tomato) |> set_stroke blue |> rotate 30
```

`@cleat` can also go on a definition, then every use of it is a cleat. e.g. `@cleat` on `circle` makes every `circle x y r` a cleat. Prelude has `cleat x = x` marked this way so `e |> cleat` is a cleat.

The application sends with its request

- the lashers it is willing to use, by name, in the order to try them. None means never lash
- optionally the cleats it is willing to lash onto, by name. Default is any cleat

When the unravel reaches a matching cleat it tries each of those lashers whose type fits, before unravelling into the cleat. The engine inserts the call with `default` arguments and unravels the request through it, e.g. `e |> set_stroke default`. The lasher is kept if the request now fits without reaching the cleat again, i.e. the lasher took what was asked there and what is inside the cleat stays as written. If none is kept the unravel carries on into the cleat as usual.

- there is no "very end". No cleat, no lash
- a setter inside the cleat is not edited, a new one is added after the cleat. e.g. with `set_fill red` inside the cleat, asking for blue adds `set_fill blue` after it and keeps the red one
- a setter after the cleat is reached before the cleat, so it is edited as usual. The next request for green edits the `set_fill blue`
- a lasher has to take the request by itself. A request for 2 properties that needs 2 lashers is not lashed
- each branch of a request lashes at its own cleat. e.g. `(@cleat (a), @cleat (b))` asked for a stroke on both becomes `(@cleat (a) |> set_stroke blue, @cleat (b) |> set_stroke blue)`. A branch that does not lash is unravelled as usual, and a value shared between branches converges as usual
- if 2 branches reach the same cleat they must ask it the same thing, then it is lashed once. Otherwise the request fails
- cleats can be nested, the outer one is reached first
- a cleat in read-only source is ignored since nothing can be written after it
- a cleat inside one branch of an `if` lashes inside that branch

Creating a value with a library function uses the same marks, only the result type has to match. e.g. `circle` marked `@lasher("circle")` and a request that lists it writes a new list element as `circle default default default` and unravels through `🧶circle`. Otherwise the element is written as data.

### Braching and Converging

A request may "branch" (a rule with several inputs sends a request to each) and later "converge" (2 branches reach the same source value, e.g. a variable that is used twice). The 2 branches may ask that value for different things.

e.g.
```knot
base = 10
program = (base * 2, base + 5)
-- request: (Just 22, Just 20)
```

the first branch wants `base = 11`, the second wants `base = 15`. `base = 11` with the `5` changed to `9` satisfies both.

The engine unravels in passes. Each pass decides one source value:

1. evaluate the program with the edits made so far ("push forward"). If the output fits the request we are done
2. unravel from the output using the current values. A request that already fits stops there
3. the first source value that needs to change is changed and frozen. Go to 1
4. if a request reaches a frozen value that it does not fit, the pass fails

An input whose source values are all frozen is pinned (§2 Pins), so a rule with several inputs can send its request the other way.

In the example
- pass 1: the first branch sets `base = 11` and freezes it
- pass 2: the first branch fits. For `base + 5` to be `20`, `+` sees its left input pinned at `11` and requests `9` of the `5`
- pass 3: the output fits

Every rule always runs on fresh values because each pass starts again from the output. There is no need to track which branch a value came from.

If a pass fails the engine tries once more deciding values in the other order.

This is not complete:
- a frozen value is never revisited. `base * 2 + base` requested to be `36` needs `base = 12`, but going left first gives `13` and going right first gives `16`, and both fail. Only a rule for the whole expression can solve this
- a failed candidate does not prove the requests conflict. For example, ranges `[0, 10]` and `[5, 15]` overlap even if materialization chooses 0 and 15. Arbitrary `fits` predicates provide no general conflict test

Any edit that is accepted is correct, the output is always checked against the request at the end.

Better rules for producing more liekly shared candidates can be added in the future, the above is sufficient for now.


### Editable Nodes and Source Edits (creation and replacement boundaries)

Replacement/creation boundaries are hardcoded in the engine:

- it is a primitive 
- it is an atomic expression from a read only library with primitive type (TODO maybe drop the primitive type requirement and replace with request being source constructible?)
- it is a non-atomic expression from a engine-coded list of permitted expressions (e.g. a list ctor [...])

all replaceable expressions are currently hardcoded at the engine level

FUTURE User specificed rules for replacing non-atomic expressions and replacing with non-atomic expressions is deferred

FUTURE User or Caller rules for replacing with wrapped expressions is deferred (e.g. if we request n'th element of [1..100] to x could become `[1..100] & ix n .~ x` granted no normal unravel possible here, sometimes a normal unravel is premitted but we still want this "override" style which could be specified in the unravelling output handler in code or as a parameter somewhere in the application's unravelling handle)

### List creation example

```knot
program = [a, b, Circle 1 2 3]
```

Requesting a changed second element, changed radius and one appended circle:

```knot
Prepend Nothing
  (Prepend (Just (Circle 10 20 30))
    (Prepend (Just (Circle 1 2 9))
      (Prepend (Just (Circle 4 5 6)) ExactEnd)))
```

In order: 

- Leave `a` unconstrained; retain its reference.
- Unravel through `b`'s computation; its reference can remain while its upstream definition changes.
- Unravel the existing constructor's arguments to change `3` to `9`.
- At the empty tail, the request requires another element. Materialize the missing suffix;
  the engine reconstructs the list, preserving existing source expressions.

The result is equivalent to `[a, b, Circle 1 2 9, Circle 4 5 6]`, plus upstream
edits to `b`. 

The empty tail may have no separate source span in bracket-list syntax. The engine
can replace the enclosing list expression while retaining the existing element expressions.


## 4. Higher-order functions

```knot
type alias Unraveller a b sIn sOut =
  { forward : a -> b
  , unravel : Feed a -> sOut -> Unravelled sIn
  }
```

A higher-order rule receives an `Unraveller` for each "callback" instead of a `Feed`.
These packages come first, in "callback" argument order, followed by feeds for the
ordinary arguments and the output request. Callback code stays fixed, and so do arguments
already supplied to the callback (see §9). The attached rule's signature specifies the "callback" request types;
`a -> b` alone cannot determine them.
For example, the default `map` unravel for lists has the following signature

```knot
🧶mapList :: Constriction sIn a =>
  Unraveller a b sIn sOut -> Feed (List a) ->
  ListConstriction sOut -> Unravelled (ListConstriction sIn)
```

A callback's unravel is only called by the rule it was passed to, so that rule decides what a `Splice` from the callback means. Passing it on splices the whole higher-order call (e.g. all of `map f xs`). The default `map` rules turn it into a `Snag`.

`map` keeps the shape of the list. Growing a list through a callback is a different policy, so it is a different function: `growMap` uses `Default` (§1) to create the new input.

Multiple arguments are supported.

```
type alias Unraveller2 a b c sA sB sOut =
  { forward : a -> b -> c
  , unravel : (Feed a, Feed b) -> sOut -> Unravelled (sA, sB)
  }

```

AGENT NOTES BELOW REDUNDANT CAN DELETE
- each input has its own pin
- `Snag` fails the whole call, `Unravel (requestA, requestB)` proposes both requests together
- which side changes is up to the rule, informed by pins. The engine does not favor one side
- the tuples are lazy, an input the rule does not look at is not forced
- `a -> b -> c` is one call with 2 arguments, `(a, b) -> c` is one call with 1 tuple argument. These are different contracts and are not interchangeable
- for 3 or more arguments extend the tuples in argument order

### Generated callback unravels

A function with no rule of its own (e.g. a lambda passed to `map`) gets a rule generated from its body.
The generated rule only makes exact requests, so its input request type is `Maybe a` and it needs `Eq a`. This is the `sIn` a higher-order rule sees for such a callback.

Nested higher-order callbacks extend naturally with recursion. The example below
is illustrative; support is deferred for simplicity.

```
-- Unraveller for type (a -> b) -> c -> d
type alias HigherUnraveller a b c d sA sB sC sD =
  { forward : (a -> b) -> c -> d
  , unravel :
      Unraveller a b sA sB ->
      Feed c -> sD -> Unravelled sC
  }
```

## 5. Sensitivity and adapters

TODO rename to Tension or and TensionConversion, the only thing I don't like about "Tension" is it doesn't describe the binary nature of the Constriction... So maybe we need something better (you could do `TautOrNot` or just Taut)

Applications default to the compiler-generated `Sensitivity T`; unravels may use
other constriction types. Its expansion is:

```text
Sensitivity { f : T, ... } = { f : Sensitivity T, ... }
Sensitivity (T1, ..., Tn)  = (Sensitivity T1, ..., Sensitivity Tn)
Sensitivity (List T)      = ListConstriction (Sensitivity T)
Sensitivity primitive    = Maybe primitive
```

ADTs generate one request variant per value constructor, qualified by the sensitivity
type, with each field replaced by its sensitivity type. For example:

```knot
type Shape = Circle Float Float Float | Rect Float Float
-- Requests a Circle with radius 6; other fields are unconstrained:
Sensitivity.Shape.Circle Nothing Nothing (Just 6)
```

Note, recursive types generate recursive sensitivity types, rather than infinitely expanding:

```knot
type Box = Box Box | Empty
-- Sensitivity Box = Sensitivity.Box.Box (Sensitivity Box) | Sensitivity.Box.Empty
```

Derivation fails for function or opaque types, including fields containing them.

`Sensitivity` is an optional shared conversion representation. Conversions may
narrow a request; they need not represent every constriction losslessly.

```knot
interface ToSensitivity s t where
  toSensitivity :: s -> Maybe (Sensitivity t)
interface FromSensitivity s t where
  fromSensitivity :: Sensitivity t -> Maybe s
```

Use declared conversions to sensitivity and, if needed, from sensitivity to the
selected rule's request type. No arbitrary conversion chains or instance synthesis.

**Conversion law:** if conversion from request `r` succeeds with `r'`, then
`fits r' value` must imply `fits r value`. Narrowing is allowed; widening is not.
The law applies in both directions. Runtime validation checks both requests for
the actual candidate; it cannot prove the law universally. Adapter instances must
obey it; ordinary `Constriction` instances need not provide adapters.
Round-trip identity is not required, since narrowing is allowed.


## 7. Standard Constricitons and helpers

```knot
-- only one fitting value
instance Eq t => Constriction t t

-- one fitting value or "don't care"
instance Eq t => Constriction (Maybe t) t

-- list of fitting values
instance Eq t => Constriction (List t) t

-- see below
type ListConstriction s = AnyRemainder | ExactEnd | Prepend s (ListConstriction s)
instance Constriction s t => Constriction (ListConstriction s) (List t)

```

`AnyRemainder` accepts any tail without forcing it. `ExactEnd` requires `[]`.
`Prepend s rest` requires a head fitting `s`, then checks the tail.
`Prepend Nothing (Prepend (Just 7) AnyRemainder)` constrains only the second element.

```knot
-- a request, or no request at all
type FieldConstriction s = NoRequest | RequestField s
instance Constriction s a => Constriction (FieldConstriction s) a
```

`FieldConstriction` is for when a constriction has no "don't care" case of its own.
`NoRequest` accepts any value and skips the input without forcing it. `RequestField s` routes `s` as usual.
`materialize` gives `Nothing` for `NoRequest`.
Skipping an input does not waive its pin, branch guards or final output validation.


## 8. Whipping (Unravelling Heads)

By default, most runtimes will provide a default interfaces based on the program output so that the program can be unravelled based on those objects.

We also want to allow such interafces to be manually declared in the program. A `@whip` annotation uses a "whipping" function to tie a variable of concrete non-function type to be unravelled to an "output object" which is application defined. 
The application will interpret this as it desires, in most cases binding the unravelling UI to some object in the program output or to some UI at the application scope

e.g. 
```
@whip(object_size_dragger wheel)
my_radius = 5

@whip(object_center_dragger "x" wheel)
some_number = 4

@whip(object_center_dragger "y" wheel)
my_expression = some_number + 1

wheel = Circle some_number my_expression my_radius

program = [wheel]
```

(this example essentially illustrates how to reimplement what a reasonable default applicatio unravelling behavior for Circle might be)

- several whips on one expression are allowed
- the application defines the controls, where they are anchored, their UI and how they behave across program revisions
- a whip previews its edit live like any other edit

e.g. the drawing library has `IntSlider` and `ScaleHandle` controls and `OnNode` / `OnNodes` anchors:

```knot
@whip(OnNodes decorations (ScaleHandle "Shape scale"))
shapeScale :: Float = 1.0
```

Whips are implemented by the application. The engine only parses the annotation.

FUTURE a whip's control is data the application reads, so it could also say which lashers (§3) to use, e.g. `@whip(Lash ["stroke"] (ColourPicker "Outline"))`


# 9. Unsupported Features

## Unravelling functional types

e.g. 

```
f x y = x + y
```

unravelling the expression

```
map (f 5) nums  
```

has no way of touching the expression `f 5 :: Int -> Int` right now 