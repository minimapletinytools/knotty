<!-- 🧑🧑🧑🧑🤖🤖 -->
# Unravel design

Intended design · 2026-11-26. Open work is tracked in
[follow-ups](unravel-design-followups.md). Working examples are in the
[unravelling stories](knotty-drawings/examples/unravel/).

Unravels translate output requests into input requests in a composable way. The engine turns these into source changes and validates the output.

## Terminology

| Term | Meaning |
| --- | --- |
| unravel | A function attached to another function with `#unravel`. It takes the function's inputs and a request on its output, and returns requests on its inputs (§2). Never called a "rule". |
| unravelling | The process: the engine carries a request from the program's output back through the source by calling unravels (§3). |
| request | An output that is requested. Unravelling tries to produce a candidate program whose output fits the request. |
| constriction | The same thing as a request, at the lower level: a value of a `Constriction` type, which `fits` checks values against (§1). |
| fits | A value fits a request when it satisfies the request. `fits` is also the name of the function that checks this (§1). |
| materialize | To make a value that fits a request, with the `materialize` function (§1). The engine prints a materialized value as source wherever it splices. This includes replacing a literal with another literal, not only writing new code. |
| default | The value `default` gives for a type, for when no request describes the value (§1). |
| input | One argument of the function an unravel is attached to. |
| feed | An input's current value together with its pin, as an unravel receives them (§2). |
| source value | A value written in source that the engine can replace, such as a literal. |
| pinned | A source value or an input is pinned when it can no longer change during this unravelling. A pass pins the source value that it changes. An input is pinned after a snag in it, or when every source value it depends on is pinned or read-only. A pinned input keeps the value that the program gives it with the source edits made so far: the original value if nothing under the input has changed, otherwise the value from evaluating the program with those edits (§2 Pins). |
| splice | To replace an expression with a materialized request (§3 Splicing). |
| snag | A failure at one place in the source. The engine can still try to satisfy the request another way (§3 Snags). |
| failure | The unravelling ends and the engine publishes no edit. A snag that reaches the top is a failure. Some failures are not snags and end the unravelling immediately (§3 Failures that are not snags). |
| lash, lasher, cleat | To lash is to keep an expression and add a call around it. A lasher is a function that may be added. A cleat is a place where one may be added (§3 Lashing). |
| belay | Belayed code is read-only: no edit may land in it. Library code is belayed. You can belay your own definition with `#belay` (§3 Read-only source). |
| candidate | The program that unravelling has produced, with the source edits made so far. A successful candidate type checks and its output fits the original request (§3). |
| branch, converge | A request branches when an unravel sends a request to several inputs. Branches converge when two of them reach the same source value (§3). |
| branch guard | A record of which branch of an `if` or `case` ran. The candidate must choose the same branch (§3 `if` and `case`). |
| pass | The engine unravels converging requests in passes. Each pass changes one source value and pins it (§3 Branching and Converging). |
| whip | An annotation that binds an expression to a becket in the application (§8). |
| becket | The handle of a whip: a piece of UI that the application runtime defines, e.g. a slider or a drag handle, with which the user edits an annotated expression (§8). |
| fancy whip | A whip with a whipping function (§8 Fancy whips). |
| whipping function | A function that takes the value of a becket and the located request, and returns the request on the annotated expression (§8 Fancy whips). |
| whip locating unravel | An unravel from an object in the output to an annotated expression that does not stop where a request already fits and edits no source (§8 Fancy whips). |
| located request | The request that arrives at an annotated expression in a whip locating unravel (§8 Fancy whips). |

## 1. Constrictions and materialization

Each "output request" is modeled as a "Constriction" 

```knot
class Constriction c t where
  fits :: c -> t -> Bool
  materialize :: c -> Maybe t -> Maybe t
```

`fits c value` checks if `value` satisfies the constriction `c`. `materialize c current` optionally creates a
`value`, which must pass `fits c value`. `Nothing` means no materialization available, not that the constriction is impossible. 

`current` is the value that the new value replaces. It is `Nothing` where no value exists, e.g. for a new element of a list:

| `current` | `materialize c current` returns |
| --- | --- |
| `Just v`, and `v` fits `c` | `Just v` |
| `Just v`, and `v` does not fit `c` | `v`, changed only where `c` requires it |
| `Nothing` | a value made from `c` alone |

An instance that defines only `fits` gets a `materialize` that returns `current` if it fits `c`, and `Nothing` otherwise.

We may refer to the value `c` as either a "request" or a "constriction". Do not refer to it as a "constraint".

### Combining requests

`combine` is a method of `Constriction` that takes two requests of one type and returns one request that asks for both:

```knot
class Constriction c t where
  ...
  combine :: c -> c -> Maybe c
  combine _ _ = Nothing
```

`Nothing` means that the instance has no combined request. It does not mean that no value fits both. An instance that does not define `combine` returns `Nothing` for every two requests.

`t` does not occur in the type of `combine`, so a call names both types with type arguments, as in GHC: `combine @(Maybe Int) @Int r1 r2`. The result depends on `t`: `Nothing` and `Just 3` combine to `Just 3` as `Maybe Int` requests for an `Int`, and to no request as exact requests for a `Maybe Int`.

The instances for `Sensitivity` types define `combine`. The Prelude defines it for the built-in types, and the compiler generates it for data types:

| The two `Sensitivity` requests | `combine` returns |
| --- | --- |
| `anything` and a request `r` | `Just r` |
| two requests with the same constructor | `Just` that constructor with the requests for each field combined, or `Nothing` if a field has no combined request |
| two requests for the same scalar value | `Just` that request |
| two list requests | `Just` the list request with the requests for each element combined, or `Nothing` if an element has no combined request |
| two requests for different scalar values, or with different constructors | `Nothing` |

The other request types of the Prelude define `combine` too:

| Request type | `combine` returns |
| --- | --- |
| `t`, as a request for exactly that value | `Just` the request if the two are equal, otherwise `Nothing` |
| `Maybe t` | `Just` the other request if one is `Nothing`; otherwise the same as for `t` |
| `List t`, as a list of alternatives | `Just` the alternatives that both lists have, or `Nothing` if they share none |
| `MaybeRequest s` | `Just` the other request if one is `NoRequest`; otherwise the two requests that they hold, combined |
| `ListConstriction s` | the same as for two list requests |
| a tuple of requests | `Just` the tuple of the requests for each element combined, or `Nothing` if an element has no combined request |

The compiler also writes `combine` for an instance between two records that leaves out `fits` (language-spec-notes.md §10.7), unless the instance defines `combine`. It returns `Just` the record of the requests for each field combined, or `Nothing` if a field has no combined request.

### Defaults

The default typeclass complements `materialize` 

```knot
class Default a where
  default :: a
```

`materialize` alone is also insufficient when inserting new expressions (rather than replacing them) because the unravel for the inserted expression unravels against a forward evaluation which does not exist. So `default` is useful in these cases.

- `materialize` turns a `Constriction` into a fitting value. `default` supplies what no request describes.
- An instance's `materialize` may call `default` for the parts its constriction does not constrict.
- Built-in types have defaults: zero for numbers, `False`, `""`, `[]`, `Nothing`.
- Tuples and unit take theirs from their parts.
- A record can derive its from its fields with `deriving (Default)`.
- Any other type declares an instance. A sum type has no derived default, so its author picks the constructor.
- If an `Default` instance is needed during unravelling and it's missing, it's an error. 

## 2. Feeds and Unravels

A function can be annotated with one or more "unravel" functions. Each one is called an "unravel".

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
-- or, when the unravel wants to know which inputs are pinned (see below)
some_valid_unravel_for_g :: (Feed a, Feed b) -> sOut -> Unravelled (sA, sB)
```

Requires `Constriction sA a`, `Constriction sB b` and `Constriction sOut out`.

The unravel is given the current value of each input.

The result type

```knot
data Unravelled s = Unravel s | Splice | Snag
```

- `Unravel s` requests `s` of the inputs
- `Splice` replaces the expression the unravel was called on (the whole call, including its arguments). The engine materializes the unravel's output request and prints that value as source. If the request does not materialize it is a snag
- `Snag` the unravel fails at this call (§3 Snags)

An unravel that can satisfy its request by changing more than one of its inputs must try each of those inputs before it answers `Snag`. The engine calls an unravel again after a `Snag` only when one of the unravel's inputs has been pinned since.

`Unravelled` is a monad, `Splice` and `Snag` both end a `do` block.


TODO since we have Splice here, do we want #always_splice? Do we still want #splice_on_snag?


### Pins

An input is "pinned" when it can no longer be changed in the unravel process: every source value it depends on has already been decided (§3 Branching and Converging), or is read-only (belayed).

An unravel with several inputs can optionally choose to see the pins by taking a `Feed` for each input in place of the plain value

```knot
data Feed a = Feed { value :: a, pinned :: Sensitivity a }
```

`value` is the current input value. `pinned` is the request (§5) that names what is fixed in it:

| Input | `pinned` |
| --- | --- |
| pinned | `exactly value` |
| any other | `anything` |

`isExact input.pinned` is `True` for a pinned input. The unravel can decide how to handle it (for example sending the request down the other input if appropriate). Two limits:

- `isExact` evaluates every part of a pinned value. A pinned input that is infinite, or that has a part whose evaluation is an error, ends the unravel as a failure when the unravel calls `isExact`.
- `isExact` is `True` for every input that is a function or an `IO` action, pinned or not, because the only request for it is `Opaque` (§5)

- pins are optional. An unravel that takes plain values works the same, it just can not route around a pinned input
- the engine enforces pins either way. If an unravel requests `s` of a pinned input then `fits s value` must hold, otherwise it is a snag
- an unravel that calls the unravel of its callback builds the `Feed` of each argument. The generated unravel of a callback returns `Snag` for a request that a pinned argument does not fit
- an input of a type that has no `Sensitivity` (§5) cannot be a `Feed`. An unravel that takes one does not apply to the call. An unravel that takes plain values does
- an unravel with one input never takes a `Feed`. If its only input is pinned nothing can change, so the engine does not call the unravel: the request must already fit
- TODO `pinned` is `anything` for an input of which only some parts are fixed. Name the fixed parts, e.g. one field of a record. An unravel with one input then needs a `Feed` too

Attach unravels using `#unravel(🧶name)` on functions or data constructors. An unravel is named 🧶 plus the name of the function it unravels.

### Data constructors

A data constructor is unravelled like any other function, e.g.

```knot
-- Pair :: a -> b -> Pair a b
🧶pair :: (Feed a, Feed b) -> sOut -> Unravelled (sA, sB)
```

- the unravel edits the constructor's arguments, the existing constructor is kept
- when the default constructor unravel sees a request for a different constructor it returns `Splice` so that the constrnuctor expression can be replaced. An unravel you attach yourself can do the same
- the engine tracks constructor identity, source field locations and reconstruction
- the engine provides default unravels for records, tuples and cons. They are generated in the engine because Knot can not yet express a transformation over the fields of an arbitrary record or tuple.

TODO source syntax for attaching an unravel to a data constructor

### Unravel selection

The unravel function to be used is chosen in the following order

1. Prefer unravels accepting the output request type directly, including polymorphic specialization.
2. Otherwise apply one declared `ToSensitivity` / `FromSensitivity` conversion (§5). If the conversion returns `Nothing`, the result is a `Snag`.
3. Break ties within each group by annotation order. No ranking by input matches.
4. If the selected unravel returns `Snag`, fail; do not try another unravel.

### Unravel laws

The laws for a constriction hold for every constriction `s`, values `a` and `b`, and `current :: Maybe a`:

| Law | Note |
| --- | --- |
| `fits (exactly a) a` | For every `a` where `a == a`. `nan == nan` is `False`, so the law does not cover NaN |
| `fits anything a` | Every value fits `anything` |
| if `fits (exactly a) b` then `a == b` | |
| if `fits s a` then `materialize s (Just a) == Just a` | An edit to one part of a value keeps the parts that already fit |
| if `materialize s current == Just b` then `fits s b` | |
| if `combine r1 r2 == Just r` and `fits r a` then `fits r1 a` and `fits r2 a` | A combined request can accept fewer values than the two requests do, and never more |

**No-change law:** if the output of a function fits a request, an unravel of that function returns requests that the current inputs fit, or returns `Snag`.

An unravel that computes an input from the output can break the no-change law by rounding: for `Float`, `(x + y) - y` is not always `x`. The unravel must first check whether the current inputs already give the requested output, and return `exactly` the current inputs if they do. The Prelude's unravels for `+`, `-`, `*` and `/` make this check.

**Open request law:** an unravel that requests nothing of a value returns `anything` for that value. It does not return a constructor with `anything` in each field. Both requests accept every value of a type with one constructor, but the constructor shows that a request reached the value, and a fancy whip reads that difference (§8 Fancy whips).

e.g. for an `Opening` that the request does not reach, an unravel returns `Sensitivity.Main.Opening.Any`, and not `Sensitivity.Main.Opening.Opening { x = anything, y = anything, panes = anything }`.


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

A function with no unravel is unravelled through its body.

The final validation checks `fits` on each request and the final validation is accepted if it passes. Since fits is a looser constraint than equality, applications should be able handle the unequal case when requesting a loose constriction.

### `if` and `case`

The engine evaluates the condition of an `if` with the current values and unravels the request into the branch that ran. For a `case` it unravels into the arm that matched.

- the engine never sends a request to the condition, and it never changes which branch runs in order to satisfy a request
- the engine records which branch ran as a "branch guard". When the engine checks the candidate, each guard's condition must still choose the same branch. If an edit changed the choice, the candidate is rejected the same way as a candidate whose output does not fit the request
- for an `if` or `case` in the body of a callback, the generated unravel (§4) checks the choice itself, and returns `Snag` if the requested input would change it
- a source value in the condition can still change when a request reaches it another way, e.g. through another use of the same variable. The guard is what stops such a change from flipping the branch

```knot
x = 10
program = if x > 5 then x else 0
-- asked for 8: the request goes into the `then` branch, `x = 8`, the guard `x > 5` still holds
-- asked for 3: `x = 3` fits the request but the guard fails, so the edit fails
-- asked for 0: the same. The engine does not consider the `else` branch
```

### Read-only source

Imported library definitions are read-only. `#belay` on a definition flags your own code as read-only too, nothing inside can be edited in an unravel.

- an edit that would land in read-only source is a snag
- read-only function can still arguments that are not read-only, and those arguments can be edited

### Splicing

A splice replaces the expression with a materialized request. A splice only happens where it is written, there are 3 places

- a literal: there are no inputs to request anything of, so the literal is replaced. If the request does not materialize it is a snag
- an unravel that returns `Splice`: the call the unravel was run on is replaced
- a use of a definition marked `#splice` (a call to it, or its name if it has no parameters): if unravelling through it snags, the use is replaced

```knot
#splice
tomato :: Color
tomato = Rgb 255 99 71

program = circle 0 0 10 |> set_fill tomato
-- asking for blue snags inside tomato (read-only), so the use is spliced
program = circle 0 0 10 |> set_fill (Rgb 0 0 255)
```

- there is no implicit splicing for now. A read only library constant is only replaced if it marked it `#splice`, otherwise it's a snag.
- the request must materialize, otherwise it is a snag

FUTURE an "always splice" mark that replaces the use without unravelling through it first
TODO explain how to materialize a request (you should do this earlier in the doc)

### Snags

Each of the following is a snag:

- an unravel answers `Snag`
- the edit would land in read-only source
- a splice whose request does not materialize (at a literal, an unravel that answered `Splice`, or a `#splice` use)
- an unravel requests something of a pinned input, and the pinned value does not fit that request
- a request reaches a pinned source value that does not fit it, e.g. through an `if` that is not itself pinned
- an unravel has no request it can send to one of its inputs, e.g. the value that input would need is not in the input's type. This is a snag in that input. No request was sent, so the unravel handles the snag itself: it treats that input as pinned and tries its other inputs, and answers `Snag` if none is left

A snag does not fail the edit right away. It goes back up one call at a time, and unravelling always comes before splicing

1. if the snag happened while unravelling into an input of an unravel, the engine pins that input at its current value and calls the unravel again. This is the same mechanism as converging requests (see Branching and Converging), and the engine does the same for a snag that happens during a pass
2. if step 1 fails and there are no other inputs to unravel into, then the call that the unravel is attached to snags. The engine handles that snag the same way one level up, where the whole call may be an input of another unravel

If the snag reaches the top the edit fails.

e.g. with `plus` marked `#splice` and `plain` read-only

```knot
plus plain shared   -- asking plain snags, so it is pinned and the `plus` unravel sends the request to shared
plus plain plain    -- both snag, so unravelling has failed at `plus` and the call is spliced
```

- the engine stops an attempt at its first snag, pins that one input and calls the unravel again. It does this even if there are more snags to be found in the attempt, because the next call can send different requests. e.g. `x * 2` with `x :: Int` snags for 21 and not for 22, so a pin from the request for 21 would be wrong if the next request is 22
- a `#splice` value has no inputs, so a snag inside it has failed at that use and it is spliced. e.g. `set_fill tomato` asked for blue becomes `set_fill (Rgb 0 0 255)`
- `rings * 10` asked for 45 with `rings :: Int`. `rings` would need to be 4.5, which is not an `Int`. That is a snag in the `rings` input, so `*` sends the request to its other input and the `10` becomes `15`
- `(rings * 7) + 0` asked for 45 with `rings = 4`. `+` requests 45 of `rings * 7`. Neither 45 / 7 nor 45 / 4 is an `Int`, so both inputs of `*` snag and `*` answers `Snag`. The engine pins the left input of `+` at 28 and calls `+` again, and `+` requests 17 of the `0`

### Failures that are not snags

The following failures are not snags and immediately end the unravel as a failure:

- **out of budget.** The application sets limits on how many places in the source the engine visits, how many passes and pins the engine tries, and how deeply an expression may nest. When the engine reaches a limit it reports that limit, not a snag or a conflict
- **a runtime error** in an unravel, in `fits` or `materialize`, or in the parts of the candidate's output that `fits` evaluates
- **a request out of range.** The engine refuses a request that names a value outside the range of its type, e.g. an `Int` literal past the largest `Int`
- **a candidate that does not type check**, or that changes the type of a definition. This should never happen, because a source edit should never produce an invalid program. The check guards against a mistake in the engine

A candidate can fit its request and still have a runtime error in a part of the output that `fits` did not evaluate. e.g. `(y, div x y)` asked for `(Just 0, Nothing)` sets `y = 0`. The engine evaluates the whole output of the candidate and reports that runtime error as it is, together with the edit. The application decides whether to refuse the edit, or to publish it and show the error.

TODO not built: today the engine does not evaluate the parts of the output outside the request, so it returns the edit `y = (0)` as a success and reports no error.

List insertion can preserve existing expressions through constructor-context recipes. TODO ?????

### Lashing

A lash keeps the expression and adds a call around it, e.g. `e` becomes `e |> set_stroke blue`.

A function that can be lashed on is marked with `#lasher("name")`. The type it can lash onto is its last argument (the one `|>` feeds), which has the same type as its result.

```knot
#lasher("stroke")
#unravel(🧶set_stroke)
set_stroke :: Color -> Node -> Node
```

A lash goes after a cleat. `#cleat` or `#cleat("name")` marks an expression as a cleat.

```knot
#cleat (circle 120 80 30 |> set_fill tomato) |> rotate 30
-- asking for a blue stroke becomes
#cleat (circle 120 80 30 |> set_fill tomato) |> set_stroke blue |> rotate 30
```

`#cleat` can also go on a definition, then every use of it is a cleat. e.g. `#cleat` on `circle` makes every `circle x y r` a cleat. Prelude has `cleat x = x` marked this way so `e |> cleat` is a cleat.

The application sends with its request

- the lashers it is willing to use, by name, in the order to try them. None means never lash
- the cleats it is willing to lash onto, as patterns for their names. `*` in a pattern matches any text, and an unnamed cleat has the name `""`. The default is `""`, so a named cleat is only used by a request that asks for it. It will attempt to lash onto cleats in the order in which they are seen when unravelling down the execution stack 

When the unravel reaches a matching cleat it tries each of those lashers whose type fits. The engine inserts the lasher with `default` arguments everywhere but the last ragument and then unravels the request through it.

e.g. `e` -> `e |> set_stroke default` `e |> set_stroke blue`.

If lashing fails either because no lash exists or no fit could be found, then the engine unravels into the cleat.

- a setter that got lashed onto after a cleat may pick up future requests thus preventing compatible lashes from acumulating.
- a single lasher has to handle the full request by itself. We do not support double lashing yet.
- each branch of a request lashes at its own cleat. e.g. `(#cleat (a), #cleat (b))` asked for a stroke on both becomes `(#cleat (a) |> set_stroke blue, #cleat (b) |> set_stroke blue)`. A branch that does not lash is unravelled as usual, and a value shared between branches converges as usual
- if 2 branches reach the same cleat and their requsets are compatible, then it is lashed once. Otherwise the request fails
- cleats can be nested, the outer one is reached first
- a cleat in read-only source is ignored since nothing can be written after it
- a cleat inside one branch of an `if` lashes inside that branch

Creating a value with a library function uses the same marks, only the result type has to match. e.g. `circle` marked `#lasher("circle")` and a request that lists it writes a new list element as `circle default default default` and unravels through `circle`'s unravel. Otherwise the element is written using the engine's source deserialization of the element.

### Braching and Converging

A request may "branch" (an unravel with several inputs sends a request to each) and later "converge" (2 branches reach the same source value, e.g. a variable that is used twice). The 2 branches may ask that value for different things.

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
3. the first source value that needs to change is changed and pinned. Go to 1
4. if a request reaches a pinned value that does not fit it, that is a snag (see Snags). The pass fails only if the snag reaches the top

An input whose source values are all pinned is itself pinned (§2 Pins), so an unravel with several inputs can send its request the other way.

To decide whether an input is pinned, the engine checks whether every source value is pinned in the input expression and in the definitions of the values that expression names. The engine skips two places:

- the body of a function that the input calls. This applies to top-level functions, local functions and lambdas alike. A call is pinned once its arguments are. e.g. with `f x = x + 5`, the input `f base` is pinned when `base` is pinned, even though the `5` could still change
- the condition of an `if` or `case`. The engine unravels into the branch that ran and never sends a request to the condition, so a source value in the condition can not change

The engine does not inline a function to unravel it. If the request should be able to change the `5`, write `base + 5` at the use.

FUTURE let the engine check function bodies when it decides whether a call is pinned. The way to do this is one engine unravel for function application (`$`), not a special case for each kind of function.

The engine handles a snag during a pass like any other snag (see Snags): it pins the input that the snag happened in and calls the unravel again.

e.g. `(base * 2, base * 3 + 1)` asked for `(Just 22, Just 40)`. Pass 1 sets `base = 11`. In pass 2 `+` asks `base * 3` for 39, and `*` snags since `base` is pinned and 39 is not a multiple of 11. So `base * 3` is pinned at 33 and `+` requests `7` of the `1`.

In the example
- pass 1: the first branch sets `base = 11` and pins it
- pass 2: the first branch fits. For `base + 5` to be `20`, `+` sees its left input pinned at `11` and requests `9` of the `5`
- pass 3: the output fits

Every unravel always runs on fresh values because each pass starts again from the output. There is no need to track which branch a value came from.

If a pass fails the engine tries once more deciding values in the other order. It also tries the other order if the first one spliced a `#splice` use after a snag, and takes that edit if it splices none.

This is not complete:
- a pinned value is never revisited. `base * 2 + base` requested to be `36` needs `base = 12`, but going left first gives `13` and going right first gives `16`, and both fail. Only an unravel for the whole expression can solve this
- a failed candidate does not prove the requests conflict. For example, ranges `[0, 10]` and `[5, 15]` overlap even if materialization chooses 0 and 15. Arbitrary `fits` predicates provide no general conflict test

- an accepted edit fits the request, but it is not always the edit you would pick. The engine unravels a recursive function with no unravel through its body like any other function, and the result can be odd: `fact 4 + 0` asked for 48 becomes `fact 8 + (-40272)`. To get a better edit, wrap the function in one that has an unravel

Any edit that is accepted is correct, the output is always checked against the request at the end.

Better unravels for producing more liekly shared candidates can be added in the future, the above is sufficient for now.


### Editable Nodes and Source Edits (creation and replacement boundaries)

Replacement/creation boundaries are hardcoded in the engine:

- it is a primitive 
- it is an atomic expression from a read only library with primitive type (TODO maybe drop the primitive type requirement and replace with request being source constructible?)
- it is a non-atomic expression from a engine-coded list of permitted expressions (e.g. a list ctor [...])

all replaceable expressions are currently hardcoded at the engine level

FUTURE User specificed policies for replacing non-atomic expressions and replacing with non-atomic expressions is deferred

FUTURE User or Caller policies for replacing with wrapped expressions is deferred (e.g. if we request n'th element of [1..100] to x could become `[1..100] & ix n .~ x` granted no normal unravel possible here, sometimes a normal unravel is premitted but we still want this "override" style which could be specified in the unravelling output handler in code or as a parameter somewhere in the application's unravelling handle)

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
data Unraveller a b sIn sOut = Unraveller
  { forward :: a -> b
  , unravel :: Feed a -> sOut -> Unravelled sIn
  }
```

A higher-order unravel receives an `Unraveller` for each "callback" instead of a `Feed`.
These packages come first, in "callback" argument order, followed by feeds for the
ordinary arguments and the output request. Callback code stays fixed, and so do arguments
already supplied to the callback (see §9). The attached unravel's signature specifies the "callback" request types;
`a -> b` alone cannot determine them.
For example, the default `map` unravel for lists has the following signature

```knot
🧶mapList :: Constriction sIn a =>
  Unraveller a b sIn sOut -> Feed (List a) ->
  ListConstriction sOut -> Unravelled (ListConstriction sIn)
```

A callback's unravel is only called by the unravel it was passed to, so that unravel decides what a `Splice` from the callback means. Passing it on splices the whole higher-order call (e.g. all of `map f xs`). The default `map` unravels turn it into a `Snag`.

`map` keeps the shape of the list. Growing a list through a callback is a different policy, so it is a different function: `growMap` uses `Default` (§1) to create the new input.

Multiple arguments are supported.

```
data Unraveller2 a b c sA sB sOut = Unraveller2
  { forward :: a -> b -> c
  , unravel :: (Feed a, Feed b) -> sOut -> Unravelled (sA, sB)
  }

```

AGENT NOTES BELOW REDUNDANT CAN DELETE
- each input has its own pin
- `Snag` fails the whole call, `Unravel (requestA, requestB)` proposes both requests together
- which side changes is up to the unravel, informed by pins. The engine does not favor one side
- the tuples are lazy, an input the unravel does not look at is not forced
- `a -> b -> c` is one call with 2 arguments, `(a, b) -> c` is one call with 1 tuple argument. These are different contracts and are not interchangeable
- for 3 or more arguments extend the tuples in argument order

### Generated callback unravels

A function with no unravel of its own (e.g. an unannotated lambda or function definition) gets an unravel generated from its body.
The engine generates this unravel when the function is passed to a higher-order unravel. The generated unravel unravels the body of the function with the source of the body held fixed, and returns the resulting requests on the inputs of the function.

The generated unravel uses the `Sensitivity` for each of its inputs. e.g. for a callback `f` with 2 arguments

```knot
f :: a -> b -> c
-- the generated unravel, where `sOut` is the request type that the higher-order unravel sends to `f`
🧶f :: (Feed a, Feed b) -> sOut -> Unravelled (Sensitivity a, Sensitivity b)
```

- the generated unravel returns `Snag` if the output can only change by editing the body
- a `Splice` inside the body is also a `Snag`. e.g. `map` calls the callback for every element, so the body has no single place for the new value of one element

TODO not built: branching and converging (§3) inside the body. Today the generated unravel walks the body once, so 2 requests that converge on one input must agree, and a snag in the body is not sent to another input. e.g. `map (\(a, b) -> (a + b, a)) [(1, 2)]` asked for `(10, 3)` in its element fails, although `(3, 7)` fits.

FUTURE let a request edit the body of a callback, e.g. the `5` in `map (\x -> circle x 10 5) xs`

Nested higher-order callbacks extend naturally with recursion. The example below
is illustrative; support is deferred for simplicity.

```
-- Unraveller for type (a -> b) -> c -> d
data HigherUnraveller a b c d sA sB sC sD = HigherUnraveller
  { forward :: (a -> b) -> c -> d
  , unravel ::
      Unraveller a b sA sB ->
      Feed c -> sD -> Unravelled sC
  }
```

## 5. Sensitivity and adapters

TODO rename to Tension or and TensionConversion, the only thing I don't like about "Tension" is it doesn't describe the binary nature of the Constriction... So maybe we need something better (you could do `TautOrNot` or just Taut)

Applications default to `Sensitivity T`; unravels may use other constriction types.

`Sensitivity` is a data family (language-spec-notes.md). `Sensitivity T` is a type of its own
for each `T`, and the checker can work out `T` from it. Only the standard library and the
compiler declare data families and their instances, so no program writes a
`data instance Sensitivity T` of its own:

```knot
data family Sensitivity a
```

The Prelude declares the family and the instances for the built-in types. The constructor of
each instance has the name of the type it is a request for. A tuple instance also has the
constructor `Any`:

```knot
data instance Sensitivity Int = Int (Maybe Int)
data instance Sensitivity Integer = Integer (Maybe Integer)
data instance Sensitivity Float = Float (Maybe Float)
data instance Sensitivity String = String (Maybe String)
data instance Sensitivity () = Unit (Maybe ())
data instance Sensitivity (List a) = List (ListConstriction (Sensitivity a))
data instance Sensitivity (a, b) = Tuple2 (Sensitivity a) (Sensitivity b) | Any
data instance Sensitivity (a, b, c) = Tuple3 (Sensitivity a) (Sensitivity b) (Sensitivity c) | Any
data instance Sensitivity (a -> b) = Opaque
data instance Sensitivity (IO a) = Opaque
```

e.g. `Sensitivity.Int (Just 6)` requests 6, and `Sensitivity.Int Nothing` accepts any `Int`.
These are all the built-in types with an instance: a tuple of four or more has none, and
neither has an opaque type other than `IO`. The data types of the Prelude (`Bool`, `Maybe`,
`Either`, `Ordering`, ...) get generated instances as the data types of any module do, under
`Sensitivity.Prelude`: `Sensitivity.Prelude.Maybe.Just (Sensitivity.Int Nothing)`.

A program names every constructor and field of a `Sensitivity` instance with a qualifier that
starts with `Sensitivity`, and in no other way:

| Instance for | Qualifier | Example |
| --- | --- | --- |
| a built-in scalar type, `List` | `Sensitivity` | `Sensitivity.Int`, `Sensitivity.List` |
| a pair, a triple | `Sensitivity.Tuple2`, `Sensitivity.Tuple3` | `Sensitivity.Tuple2.Tuple2`, `Sensitivity.Tuple2.Any` |
| a function, `IO a` | `Sensitivity.Function`, `Sensitivity.IO` | `Sensitivity.Function.Opaque`, `Sensitivity.IO.Opaque` |
| a type `T` that module `M` declares | `Sensitivity.M.T` | `Sensitivity.Drawing.Shape.Circle` |

The compiler resolves these qualifiers itself. No module named `Sensitivity` or
`Sensitivity.M.T` exists, a program imports none, and no program declares a module whose name
starts with `Sensitivity`. The names are available in the module `M` that declares `T` and in
every module with an import that brings in `T` from `M`. The qualifier always names `M` in full: `import qualified Drawing as D`
does not make `Sensitivity.D.Shape` a qualifier, and no import takes `Sensitivity` as its alias.
A module exports the instance of `T` with `T`: the request for a constructor where it exports
the constructor, and `Any` where it exports `T`. A qualifier reads the way a Haskell module qualifier reads, so each
name is the one a Haskell program would write if the instance were in a module of that name.

Every ADT that can have an instance has one, as part of the module that declares the ADT,
whether or not a program mentions its sensitivity type. The compiler generates the instance of
a type when a program first needs it. No source text holds the generated declarations. The
instance has:

- one constructor per value constructor, with each field replaced by its sensitivity type
- one more constructor, `Any`, with no fields. `Any` accepts every value of the type

A record is an ADT with one constructor and keeps its field names. The qualifier
`Sensitivity.M.T` keeps the instance's constructor and field names apart from those of `T`,
and from those of a type `T` that another module declares. Knot has no qualified field name,
so a program writes a field of the instance as it writes the field of `T`, and the type of the
record says which one it is: `Sensitivity.M.T.Point { x = ... }`, `request.x`,
`request { x = ... }`. The record instance is the one case of a type with named fields and a
second constructor: reading a field of `Any` is the run-time error that a missing case is.
For example:

```knot
module Drawing where
data Shape = Circle Float Float Float | Rect Float Float

-- the compiler generates, with its names under Sensitivity.Drawing.Shape:
data instance Sensitivity Shape
  = Circle (Sensitivity Float) (Sensitivity Float) (Sensitivity Float)
  | Rect (Sensitivity Float) (Sensitivity Float)
  | Any

-- Requests a Circle with radius 6; other fields are unconstrained:
Sensitivity.Drawing.Shape.Circle (Sensitivity.Float Nothing) (Sensitivity.Float Nothing) (Sensitivity.Float (Just 6))
-- Accepts any Shape:
Sensitivity.Drawing.Shape.Any
```

A type that has a value constructor named `Any` has no generated instance: the two
constructors would have one name. A program that names a constructor of the instance of such a
type does not check, and the error names the constructor.

Recursive types generate recursive instances:

```knot
data Box = Box Box | Empty
-- data instance Sensitivity Box = Box (Sensitivity Box) | Empty | Any
```

`Opaque` is the only request for a function or an `IO` action, and every value of the type fits
it. No request changes such a value, and the engine cannot compare two of them. A type with a
function in a field has an instance, with `Opaque` as the request for that field. `exactly` of
a value of the type compares the other fields only:

```knot
data Item = Item { run :: Int -> Int, size :: Int }
-- fits (exactly (Item { run = f, size = 3 })) (Item { run = g, size = 3 }) is True
```

To keep a pinned value that holds a function unchanged, the engine therefore pins the source
values that it reads, and does not use `exactly`.

The compiler generates no instance for an opaque type, or for a type with a field of a type
that has no instance. `Sensitivity T` is still a
type for such a `T`, as every application of a data family is, but it has no constructor and no
`Constriction` instance: a program that names a constructor under its qualifier does not
check, and the error names the field that stops the instance.

Every instance, written or generated, has a `Constriction (Sensitivity T) T` instance. `fits`
compares constructor with constructor and field with field, and `Any` fits every value.
`materialize` builds the value from the fields when every field materializes ("`materialize` for
a `Sensitivity` request", below). The instance of a type with parameters needs the instance of
each parameter:

```knot
data Tree a = Leaf | Node (Tree a) a (Tree a)
-- instance Constriction (Sensitivity a) a => Constriction (Sensitivity (Tree a)) (Tree a)
```

Only the compiler declares these instances, and the checker takes the type of the value from
the type of the request (language-spec-notes.md §10.7, "Requests of the `Sensitivity` family"):
`fits (Sensitivity.Int Nothing) 6` needs no annotation.

### The `Sensitivity` of each type

`Sensitivity T` is an engine-provided simple structural request for `T`. The table lists the
constructors of `Sensitivity T` for each kind of type `T`:

| `T` | Constructors of `Sensitivity T` |
| --- | --- |
| `Int`, `Integer`, `Float`, `String`, `()` | one constructor that holds a `Maybe T`, e.g. `Sensitivity.Float (Maybe Float)` |
| `List a` | `Sensitivity.List (ListConstriction (Sensitivity a))` |
| `(a, b)` | `Sensitivity.Tuple2.Tuple2 (Sensitivity a) (Sensitivity b)`, and `Sensitivity.Tuple2.Any` |
| `(a, b, c)` | `Sensitivity.Tuple3.Tuple3 (Sensitivity a) (Sensitivity b) (Sensitivity c)`, and `Sensitivity.Tuple3.Any` |
| a data type `T` of module `M` | `Sensitivity.M.T.C (Sensitivity f1) .. (Sensitivity fn)` for each constructor `C f1 .. fn` of `T`, and `Sensitivity.M.T.Any` |
| a record type `T` of module `M` | `Sensitivity.M.T.C { x :: Sensitivity f1, .. }` with the field names of `T`, and `Sensitivity.M.T.Any` |
| `a -> b` | `Sensitivity.Function.Opaque` |
| `IO a` | `Sensitivity.IO.Opaque` |
| `Map.Map k v` | `Sensitivity.Map.Map.Entries (Sensitivity (List (k, v)))`, a request for the pairs of the map in ascending order of their keys, and `Sensitivity.Map.Map.Any` |
| an opaque type other than `IO`, a tuple of four or more, a data type with a field of one of these | none |

The compiler generates the instance for `Map` from its instance of the library class `Keyed`,
which converts a map to its list of pairs and back. Two equal maps have the same list, so
`exactly` of one fits the other. `materialize` trusts that a request keeps the keys in ascending
order. The compiler reads `Keyed` instances of library modules only.

The unravels of the `Map` functions change values and keys and never the number of entries. A
request for an entry that the map does not have is a snag. An unravel pairs the entries of the
request with the entries of the map by position, so a request that moves a renamed key past
another key also changes the entries between them.

The engine generates no unravel for a callback (§4) with an input of a type that has no `Sensitivity`.

`Any` is the request that every value of the type fits. Every data type and every tuple has
`Any`. A data type needs `Any` in two cases: a request with a constructor rejects every other
constructor of the type, and a request for a recursive type needs a constructor without fields
to end at.

For a type with one constructor, `Any` and the request with that constructor and every field
open accept the same values. `Any` is the canonical form: the engine and `anything` build `Any`.

TODO allow `import qualified Sensitivity as S`, so that a program writes
`S.Drawing.Shape.Circle` for `Sensitivity.Drawing.Shape.Circle`.

### The engine's unravels for constructors, records, tuples and list literals

A program cannot attach an unravel to a constructor application, a record construction, a tuple
or a list literal. The engine provides the unravel for each of these four kinds of expression.
Each of these unravels takes a `Sensitivity` request and sends one request to each argument:

| Request | Expression | Requests the engine sends |
| --- | --- | --- |
| `Sensitivity.M.T.C r1 .. rn` | `C e1 .. en` | `ri` to `ei` |
| `Sensitivity.M.T.C { x = r1, .. }` | `C { x = e1, .. }`, or a record update | `r1` to `e1`, and likewise for each field |
| `Sensitivity.Tuple2.Tuple2 r1 r2` | `(e1, e2)` | `r1` to `e1` and `r2` to `e2` |
| `Sensitivity.List (Prepend r1 (Prepend r2 ExactEnd))` | `[e1, e2]` | `r1` to `e1` and `r2` to `e2` |
| `Sensitivity.List (Prepend r1 AnyRemainder)` | `[e1, e2]` | `r1` to `e1`, and none to `e2` |
| `Sensitivity.List (Prepend r1 (Prepend r2 (Prepend r3 ExactEnd)))` | `[e1, e2]` | `r1` to `e1` and `r2` to `e2`. The engine appends the value that `materialize` returns for `r3` (§3 List creation example) |
| a request that the value of the expression already fits, e.g. `Sensitivity.M.T.Any` | any | none |

#### Example: a request for a data type

With `shape = Circle 10 20 r`, the engine receives the request
`Sensitivity.Drawing.Shape.Circle (Sensitivity.Float Nothing) (Sensitivity.Float Nothing) (Sensitivity.Float (Just 6))`,
sends `Sensitivity.Float (Just 6)` to `r`, and edits neither `10` nor `20`.

#### Example: a request for another constructor of a data type

The unravel returns `Splice` when the request names a constructor other than the constructor of
the expression (§2 Data constructors). The engine then calls `materialize` with the request and
the current value of the expression, and replaces the expression with the value it returns.

With `shape = Circle 10 20 r`, the request
`Sensitivity.Drawing.Shape.Rect (Sensitivity.Float (Just 4)) (Sensitivity.Float (Just 3))`
makes the engine rewrite the source to `shape = Rect 4.0 3.0`. The engine does not edit `r`.

### `ListConstriction` and `Sensitivity (List a)`

`Sensitivity (List a)` is functionally equivalent to `ListConstriction (Sensitivity a)`.
`ListConstriction s` (§7) also takes other constriction types as `s`, e.g.
`ListConstriction NodeConstriction`, and hence is a distinct type from `Sensitivity (List a)`.
The Prelude declares the conversions between the two types (Conversions, below).

TODO `ListConstriction` will be supplemented with `FancyListConstriction`, which supports
rearrangement and deletion (unravel-design-followups.md §6). `ListConstriction` is kept for its
simplicity and because it is what `Sensitivity (List a)` holds. Or `FancyListConstriction`
replaces `ListConstriction` entirely.

### A tuple of requests and `Sensitivity (a, b)`

`(Sensitivity a, Sensitivity b)` is a request type for `(a, b)`, so a program writes the request
for a pair as `(r1, r2)`. `(r1, r2)` accepts the same pairs as `Sensitivity.Tuple2.Tuple2 r1 r2`.
The Prelude declares the conversions between the two types, for pairs and for triples
(Conversions, below). `fromSensitivity` returns `Nothing` for `Sensitivity.Tuple2.Any`.

### Conversions

`ToSensitivity` and `FromSensitivity` are the classes that convert between a request type `s`
and `Sensitivity t`:

```knot
class ToSensitivity s t where
  toSensitivity :: s -> Maybe (Sensitivity t)
class FromSensitivity s t where
  fromSensitivity :: Sensitivity t -> Maybe s
```

For example, the Prelude declares the conversions for lists:

```knot
instance FromSensitivity (ListConstriction (Sensitivity a)) (List a) where
  fromSensitivity (Sensitivity.List request) = Just request
instance ToSensitivity (ListConstriction (Sensitivity a)) (List a) where
  toSensitivity request = Just (Sensitivity.List request)
```

The Prelude also declares the conversions between `Maybe T` and `Sensitivity T`. One instance
converts a `Maybe T` request for every type `T` that has a `Sensitivity` instance. It calls
`anything` and `exactly` (below):

```knot
instance Sensitive a => ToSensitivity (Maybe a) a where
  toSensitivity Nothing = Just anything
  toSensitivity (Just value) = Just (exactly value)
```

The conversion to `Maybe T` has one instance for each type `T`. The Prelude declares it for the
scalar types, lists, pairs, triples, `Bool`, `Ordering`, `Maybe a`, `Either a b` and `Ratio a`:

```knot
instance FromSensitivity (Maybe Float) Float where
  fromSensitivity (Sensitivity.Float request) = Just request
```

A library declares instances of the two classes for its own request types. e.g. with
`instance FromSensitivity NodeConstriction Node`, an application sends `Sensitivity Node` and
the engine converts it for an unravel that takes `NodeConstriction`.

#### Automatic conversions on unravels

The engine converts a request at a call only when no unravel of the called function takes the
type of the request (§2 Unravel selection). The engine picks the conversion as follows:

| Type of the request | Instances the engine tries | Instance the engine picks |
| --- | --- | --- |
| `Sensitivity t` | the `FromSensitivity` instances for `t`, in the order of their declaration | the first instance whose result type an unravel takes |
| another type `s` | the `ToSensitivity` instances for `s`, in the order of their declaration | the first instance whose result type an unravel takes |

e.g. the unravel of `++` takes `ListConstriction s`. For a `Sensitivity (List Int)` request the
engine picks the list instance above, which returns a `ListConstriction (Sensitivity Int)`, so
`s` is `Sensitivity Int`.

The engine applies one conversion to a request. The engine does not chain two conversions and
does not synthesize an instance. The engine treats a conversion that returns `Nothing` as a
`Snag` at the call. If no instance leads to a type that an unravel takes, the edit fails and
the engine names the missing instance.

The engine converts the request of a call with a "callback" argument in the same way. e.g. for
`map f xs` and a `Sensitivity (List Int)` request, the engine picks the list instance and calls
`🧶mapList` with a `ListConstriction (Sensitivity Int)`.

**Conversion law:** if conversion from request `r` succeeds with `r'`, then
`fits r' value` must imply `fits r value`. Narrowing is allowed; widening is not.
The law applies in both directions. Runtime validation checks both requests for
the actual candidate; it cannot prove the law universally. Conversion instances must
obey it; ordinary `Constriction` instances need not provide conversions.
Round-trip identity is not required, since narrowing is allowed.

### `Sensitive`: building a request of any type

`Sensitive` is the class of the types that have a `Sensitivity` instance:

```knot
class Sensitive a where
  anything :: Sensitivity a
  exactly :: a -> Sensitivity a
  isExact :: Sensitivity a -> Bool
```

| Method | Returns |
| --- | --- |
| `anything` | the request that every value fits |
| `exactly v` | the request that only `v` fits |
| `isExact r` | `True` if `r` leaves no part of the value open, as `exactly v` does. The request `Opaque` for a function or an `IO` action leaves nothing open |

The Prelude declares the instances for the built-in types. The compiler generates the instance
for each data type that has a `Sensitivity` instance. e.g. for
`data Shape = Circle Float Float Float | Rect Float Float` in module `Drawing`:

```knot
instance Sensitive Shape where
  anything = Sensitivity.Drawing.Shape.Any
  exactly (Circle x y r) = Sensitivity.Drawing.Shape.Circle (exactly x) (exactly y) (exactly r)
  exactly (Rect w h) = Sensitivity.Drawing.Shape.Rect (exactly w) (exactly h)
  isExact request = case request of
    Sensitivity.Drawing.Shape.Circle x y r -> isExact x && isExact y && isExact r
    Sensitivity.Drawing.Shape.Rect w h -> isExact w && isExact h
    Sensitivity.Drawing.Shape.Any -> False
```

A program cannot declare a `Sensitive` instance.

An unravel calls `anything` for an input of unknown type that it requests nothing of. e.g. `fst`
ignores the second part of the pair:

```knot
🧶fst :: (Constriction s a, Sensitive b) => (a, b) -> s -> Unravelled (s, Sensitivity b)
🧶fst _ request = Unravel (request, anything)
```

A signature that handles a request for a tuple with a part of type `a` also states
`Sensitive a`, because `materialize` calls `anything` for the `Any` of a tuple (see
"`materialize` for a `Sensitivity` request" below).

### `fromSensitivity`: reading a request of any type

An unravel that takes `Sensitivity a` for every type `a` calls `fromSensitivity` to read the
value that the request asks for. e.g. the signature of the unravel of `+` for every integer type:

```knot
🧶plusIntegral
  :: (Integral a, FromSensitivity (Maybe a) a, Sensitive a)
  => (Feed a, Feed a) -> Sensitivity a -> Unravelled (Sensitivity a, Sensitivity a)
```

Call `fromSensitivity`, not `materialize`, to read the value that a request asks for:
`materialize` also returns a value for a request that every value fits (next section).

The compiler generates no `FromSensitivity (Maybe T) T` instance for a data type. A program that
needs one declares it, as it declares any other instance.

A `FromSensitivity (Maybe T) T` instance returns:

| Request | `fromSensitivity` returns |
| --- | --- |
| a request that every value fits, e.g. `Any` | `Just Nothing` |
| a request that only `v` fits | `Just (Just v)` |
| any other request, e.g. radius 6 with any centre | `Nothing`, because no `Maybe T` request fits the same values |

TODO consider deriving the conversion of a data type:
`deriving (FromSensitivity (Maybe Shape))` on `data Shape` would declare
`instance FromSensitivity (Maybe Shape) Shape`. A Haskell deriving clause supplies the data type
as the last parameter of the class in the same way.

### `materialize` for a `Sensitivity` request

`materialize request current` (§1) keeps the parts of `current` that the request leaves open:

| Request | `current` | `materialize` returns |
| --- | --- | --- |
| radius 6, any centre | `Just (Circle 1 2 3)` | `Just (Circle 1 2 6)` |
| `Any` | `Just (Circle 1 2 3)` | `Just (Circle 1 2 3)` |
| a `Rect` | `Just (Circle 1 2 3)` | the same as for `Nothing` |

A new value is `default` (§1 Defaults) with the request applied to it. Where `current` is
`Nothing` and the type has a `Default` instance, `materialize` uses `default` as the current
value. With `default = Circle 10 10 5` for `Shape`:

| Request | `materialize request Nothing` returns |
| --- | --- |
| radius 6, any centre | `Just (Circle 10 10 6)` |
| `Any` | `Just (Circle 10 10 5)` |
| a `Rect` of width 4 and any height | `Just (Rect 4 0)`. `default` is not a `Rect`, so the height is the `default` of `Float` |

Where the type has no `Default` instance, `materialize request Nothing` calls `materialize` with
`Nothing` for each field, and returns `Nothing` if a field returns `Nothing`. It returns
`Nothing` for `Any`.

For the `Any` of a tuple, `materialize request Nothing` returns the tuple of
`materialize anything Nothing` for each part, and `Nothing` if a part returns `Nothing`.

The compiler decides whether to use `default` when it generates the `Constriction` instance of
`T`, because a Knot program cannot test whether an instance exists. The compiler uses a
`Default T` instance only when that instance is in scope in the module that declares `T` and
has no context. The compiler ignores a `Default T` instance that another module declares.


## 7. Standard Constricitons and helpers

```knot
-- only one fitting value
instance Eq t => Constriction t t

-- one fitting value or "don't care"
instance Eq t => Constriction (Maybe t) t

-- list of fitting values
instance Eq t => Constriction (List t) t

-- see below
data ListConstriction s = AnyRemainder | ExactEnd | Prepend s (ListConstriction s)
instance Constriction s t => Constriction (ListConstriction s) (List t)

```

`AnyRemainder` accepts any tail without forcing it. `ExactEnd` requires `[]`.
`Prepend s rest` requires a head fitting `s`, then checks the tail.
`Prepend Nothing (Prepend (Just 7) AnyRemainder)` constrains only the second element.

```knot
-- a request, or no request at all
data MaybeRequest s = NoRequest | JustRequest s
instance Constriction s a => Constriction (MaybeRequest s) a
```

`MaybeRequest` is for when a constriction has no "don't care" case of its own.
`NoRequest` accepts any value and skips the input without forcing it. `JustRequest s` routes `s` as usual.
`materialize NoRequest current` returns `current`.

`JustRequest r` holds a request `r` and fits the values that `r` fits. `Just v` in a `Maybe t` request
holds a value `v` and fits the values equal to `v`. `Maybe` cannot serve for both: the instance
`Constriction s a => Constriction (Maybe s) a` would overlap `Eq t => Constriction (Maybe t) t`.
Do not wrap a `Sensitivity` request in `MaybeRequest`: every `Sensitivity` type has a request that
every value fits (§5).

Skipping an input does not waive its pin, branch guards or final output validation.


## 8. Whipping (Unravelling Heads)

By default, most runtimes will provide a default interfaces based on the program output so that the program can be unravelled based on those objects.

We also want to allow such interafces to be manually declared in the program. A `#whip` annotation uses a "whipping" function to tie a variable of concrete non-function type to be unravelled to an "output object" which is application defined. 
The application will interpret this as it desires, in most cases binding the unravelling UI to some object in the program output or to some UI at the application scope

e.g. 
```
#whip(object_size_dragger wheel)
my_radius = 5

#whip(object_center_dragger "x" wheel)
some_number = 4

#whip(object_center_dragger "y" wheel)
my_expression = some_number + 1

wheel = Circle some_number my_expression my_radius

program = [wheel]
```

(this example essentially illustrates how to reimplement what a reasonable default applicatio unravelling behavior for Circle might be)

- several whips on one expression are allowed
- the application defines the beckets, where they are anchored, their UI and how they behave across program revisions
- a whip previews its edit live like any other edit

e.g. the drawing library has `IntSlider` and `ScaleHandle` beckets and `OnNode` / `OnNodes` anchors:

```knot
#whip(OnNodes decorations (ScaleHandle "Shape scale"))
shapeScale :: Float = 1.0
```

Whips are implemented by the application. The engine only parses the annotation.

FUTURE a becket is data the application reads, so it could also say which lashers (§3) to use, e.g. `#whip(Lash ["stroke"] (ColourPicker "Outline"))`

### Fancy whips

The drawing application has fancy whips for `IntSlider` beckets, e.g. the story `09-08-a-whip-on-one-window`.

A fancy whip is a `#whip` with a whipping function. The whipping function returns the request on the annotated expression. It takes the value of the becket, and the request that arrives at the annotated expression when the engine unravels from the object that the whip is bound to.

In the program below, every group in `facade_windows` comes from one element of `windows`. A plain whip on `windows` requests a value for the whole list, and cannot request a new `panes` for the selected window alone. A fancy whip can.

```knot
data Opening = Opening { x :: Float, y :: Float, panes :: Int } deriving (Eq)

#whip(Fancy set_panes (OnNodes facade_windows (IntSlider "Panes" 1 6)))
windows :: List Opening
windows =
    [ Opening { x = 45, y = 45, panes = 2 }
    , Opening { x = 105, y = 45, panes = 3 }
    ]

facade_windows = map draw_window windows
```

`Fancy` is a constructor that takes a whipping function and a plain whip's argument:

```knot
data FancyWhip h s1 s2 = Fancy (h -> s1 -> s2) DrawingWhip
```

#### The whipping function

For any `s1` and `s2` where `Constriction s1 t` and `Constriction s2 t` instances exist, and an annotated expression of type `t`:

```knot
some_valid_whipping_function :: h -> s1 -> s2
```

| Type | Value |
| --- | --- |
| `h` | The value of the becket, e.g. an `Int` for `IntSlider`. The application runtime defines its beckets and the type of the value that each one gives |
| `s1` | The located request: a request on the annotated expression that shows which parts of it the object comes from |
| `s2` | The request that the engine unravels from the annotated expression |

`s1` and `s2` are concrete types. A function that is generic over `Constriction s1 t` can call only `fits` and `materialize`, so it cannot find the located part.

The engine converts the located request to `s1` as it converts a request for an unravel (§2 Unravel selection). A whipping function that takes a `Sensitivity t` works with every request type that has a `ToSensitivity` instance. Several `#whip` annotations on one expression are separate beckets, not alternatives for one becket.

e.g. `set_panes` requests `count` panes of each window that the located request reaches, and leaves every other window open:

```knot
set_panes :: Int -> ListConstriction (Sensitivity Opening) -> ListConstriction (Sensitivity Opening)
set_panes count located = case located of
  Prepend Sensitivity.Main.Opening.Any rest -> Prepend anything (set_panes count rest)
  Prepend _ rest -> Prepend (Sensitivity.Main.Opening.Opening { x = anything, y = anything, panes = exactly count }) (set_panes count rest)
  _ -> AnyRemainder
```

#### The located request

The engine makes the located request with a whip locating unravel, which is `SourceEditor::locate`:

1. Request `exactly` the current value of the object that the whip is bound to, and `anything` of the rest of the output. For a whip bound to a list of objects, the object is the one that the user selected.
2. Unravel that request to the annotated expression. A normal unravel stops where the current value already fits the request. A whip locating unravel does not stop there. It stops only at a request for `anything`.
3. Return the request that arrives at the annotated expression. A whip locating unravel edits no source.

Step 1 is the default. An application runtime can start from a different request.

| Part of the annotated expression | Located request for that part |
| --- | --- |
| One request reaches it | The request that reaches it |
| Several requests reach it | The combination of the requests (Requests that meet, below) |
| No request reaches it | `anything` |
| The request snags on the way to it, or reaches an expression that the engine cannot unravel | `anything`. The whip locating unravel continues with the other parts of the output, and reports the reason |

e.g. the user selects the second window. The located request is `anything` for the first window, which is `Sensitivity.Main.Opening.Any`, and requests `exactly` the current `x` and `y` of the second.

The located request shows where unravelling the object leads. It does not list every value that the object depends on. e.g. `panes` can be `anything` for the selected window when `draw_window` uses `panes` only to choose how many bars to draw.

A callback can read the annotated expression as a name and not through its argument, e.g. `k` in `map (\x -> x + k) xs`. The engine does not unravel through a callback to a name that it captures, so the located request on `k` is `anything`, and the engine reports the reason.

The located request can also ask for the length of a list alone. e.g. the door comes after the windows in `map draw_window windows <> [draw_door door]`, so its position depends on the number of windows. The located request on `windows` for the door is `anything` for each window, followed by `ExactEnd`.

The located request can reach several elements, e.g. when the position of a window depends on the window before it. The whipping function decides which of them to edit.

#### Requests that meet

Several requests can reach one part of the annotated expression, e.g. when `draw_window` uses `w.x` twice. The passes of §3 converge requests by editing a source value and evaluating the program again, so they do not combine two requests into one. A whip locating unravel edits no source, so it calls `combine` (§1 Combining requests):

| The requests that meet | What the engine does |
| --- | --- |
| All have one type `s` | Calls `combine` of `Constriction s t` |
| They have different types | Converts each one to `Sensitivity t` with its `ToSensitivity` instance, and calls `combine` of `Constriction (Sensitivity t) t` |

The engine then converts the combined request to `s1`, the type that the whipping function takes, unless the request already has that type.

The whip fails, and the engine reports why, in the following cases:

- a request has no conversion that the engine needs
- a conversion returns `Nothing`
- `combine` returns `Nothing`

`combine` of two `Sensitivity` requests does not return `Nothing` when every unravel on the way follows the no-change law: the current value fits both requests, so they cannot name different values.

#### The current value of a becket

The application runtime decides how a becket finds and shows its current value. It can use the whipping function: an `h` is the current value if the annotated expression fits `whipping_function h located`. A becket with few values, such as `IntSlider`, can try every value.

e.g. with the second window selected, `windows` fits `set_panes 3 located` and does not fit `set_panes` of any other count, so the slider shows 3.

#### Requests that fail

An unravel from a becket can fail for any value of the becket. Every becket must expect this and show the failure to the user.

FUTURE a way for a program to restrict the values that a becket offers

#### Open questions

- **Typing:** the checker does not type annotation values yet (unravel-design-followups.md §5). For a fancy whip it must check that `s1` and `s2` are request types for the annotated expression, and that `h` is the type of the value that the becket gives.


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