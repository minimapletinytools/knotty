<!-- 🧑🧑🤖🤖🤖🤖 -->
# Unravel design

Intended design · 2026-11-26. Open work is tracked in
[follow-ups](unravel-design-followups.md). Working examples are in the
[unravelling stories](knotty-drawings/examples/unravel/).

Unravels translate output requests into input requests in a composable way. The engine turns these into source changes and validates the output.

## Terminology

| Term | Meaning |
| --- | --- |
| unravel | A function attached to another function with `@unravel`. It takes the function's inputs and a request on its output, and returns requests on its inputs (§2). Never called a "rule". |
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
| belay | Belayed code is read-only: no edit may land in it. Library code is belayed. You can belay your own definition with `@belay` (§3 Read-only source). |
| candidate | The program that unravelling has produced, with the source edits made so far. A successful candidate type checks and its output fits the original request (§3). |
| branch, converge | A request branches when an unravel sends a request to several inputs. Branches converge when two of them reach the same source value (§3). |
| branch guard | A record of which branch of an `if` or `case` ran. The candidate must choose the same branch (§3 `if` and `case`). |
| pass | The engine unravels converging requests in passes. Each pass changes one source value and pins it (§3 Branching and Converging). |
| whip | An annotation that binds a value to a control in the application (§8). |

## 1. Constrictions and materialization

Each "output request" is modeled as a "Constriction" 

```knot
class Constriction c t where
  fits :: c -> t -> Bool
  materialize :: c -> Maybe t
  materialize _ = Nothing
```

`fits c value` checks if `value` satisfies the constriction `c`. `materialize c` optionally creates a fresh
`value`, which must pass `fits c value`. `Nothing` means no materialization available, not that the constriction is impossible. 

We may refer to the value `c` as either a "request" or a "constriction". Do not refer to it as a "constraint".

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


TODO since we have Splice here, do we want @always_splice? Do we still want @splice_on_snag?


### Pins

An input is "pinned" when it can no longer be changed in the unravel process: every source value it depends on has already been decided (§3 Branching and Converging), or is read-only (belayed).

An unravel with several inputs can optionally choose to see the pins by taking a `Feed` for each input in place of the plain value

```knot
data Feed a = Feed { value :: a, pinned :: Maybe a }
```

`value` is the current input value. If `pinned = Just p` the input is pinned at `p`, and the unravel can decide how to handle it (for example sending the request down the other input if appropriate).

- pins are optional. An unravel that takes plain values works the same, it just can not route around a pinned input
- the engine enforces pins either way. If an unravel requests `s` of a pinned input then `fits s p` must hold, otherwise it is a snag
- an unravel with one input never takes a `Feed`. If its only input is pinned nothing can change, so the engine does not call the unravel: the request must already fit
- TODO not built: `pinned` should describe which part of the input is fixed, as a `Sensitivity` request, in place of `Maybe`. A single-input unravel would then take a `Feed` too. The problem, the proposal and what it needs are in [unravel-design-followups.md](unravel-design-followups.md), "P0: granular pins, and `Sensitivity` built for real"

#### What a pin holds in a list

A list `[a, b, c]` is `a : b : c : []`. A request can change two things in it:

- the value of an element
- the spine: which elements the list has, and in what order. For a list literal the spine is the literal expression itself

The engine pins source values, so it has these pins and no others:

- **a pin on an element** holds that element's value. The pin belongs to the element's expression, or to a definition that expression refers to. It does not hold the spine: the element can be moved or deleted (§3, List rearrangement example)
- **a pin on the whole list** holds the spine and every element. A list is pinned as a whole when its source is read-only, when a snag pinned it as an input, or when a pass has decided every source value in it
- **nothing pins the spine alone.** The spine of a literal is decided by the first request that rearranges it, and stays decided for the rest of the request (§3, List rearrangement example)

An unravel sees only `pinned : Maybe a`, so a list whose second element is pinned looks unpinned to it. The engine still enforces the element's pin after the unravel answers.

Attach unravels using `@unravel(🧶name)` on functions or data constructors. An unravel is named 🧶 plus the name of the function it unravels.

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
2. Otherwise use declared `ToSensitivity` / `FromSensitivity` conversions (§5). TODO not built: there are no such
   conversions, and the engine makes no conversion of its own. A request type that no unravel of the function
   accepts is an unsupported request. A library converts between request types in its unravels (§7, List requests).
3. Break ties within each group by annotation order. No ranking by input matches.
4. If the selected unravel returns `Snag`, fail; do not try another unravel.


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
- a source value in the condition can still change when a request reaches it another way, e.g. through another use of the same variable. The guard is what stops such a change from flipping the branch

```knot
x = 10
program = if x > 5 then x else 0
-- asked for 8: the request goes into the `then` branch, `x = 8`, the guard `x > 5` still holds
-- asked for 3: `x = 3` fits the request but the guard fails, so the edit fails
-- asked for 0: the same. The engine does not consider the `else` branch
```

### Read-only source

Imported library definitions are read-only. `@belay` on a definition flags your own code as read-only too, nothing inside can be edited in an unravel.

- an edit that would land in read-only source is a snag
- read-only function can still arguments that are not read-only, and those arguments can be edited

### Splicing

A splice replaces the expression with a materialized request. A splice only happens where it is written, there are 3 places

- a literal: there are no inputs to request anything of, so the literal is replaced. If the request does not materialize it is a snag
- an unravel that returns `Splice`: the call the unravel was run on is replaced
- a use of a definition marked `@splice` (a call to it, or its name if it has no parameters): if unravelling through it snags, the use is replaced

```knot
@splice
tomato :: Color
tomato = Rgb 255 99 71

program = circle 0 0 10 |> set_fill tomato
-- asking for blue snags inside tomato (read-only), so the use is spliced
program = circle 0 0 10 |> set_fill (Rgb 0 0 255)
```

- there is no implicit splicing for now. A read only library constant is only replaced if it marked it `@splice`, otherwise it's a snag.
- the request must materialize, otherwise it is a snag

FUTURE an "always splice" mark that replaces the use without unravelling through it first
TODO explain how to materialize a request (you should do this earlier in the doc)

### Snags

Each of the following is a snag:

- an unravel answers `Snag`
- the edit would land in read-only source
- a splice whose request does not materialize (at a literal, an unravel that answered `Splice`, or a `@splice` use)
- an unravel requests something of a pinned input, and the pinned value does not fit that request
- a list request that rearranges (§7, List requests) reaches something that cannot rearrange: an unravel that keeps the list's shape, `x : xs`, a list that is computed and not written, a list that is pinned as a whole, or a callback (§4)
- a list request places a `New` element whose request does not materialize
- an unravel has no request it can send to one of its inputs, e.g. the value that input would need is not in the input's type. This is a snag in that input. No request was sent, so the unravel handles the snag itself: it treats that input as pinned and tries its other inputs, and answers `Snag` if none is left

A snag does not fail the edit right away. It goes back up one call at a time, and unravelling always comes before splicing

1. if the snag happened while unravelling into an input of an unravel, the engine pins that input at its current value and calls the unravel again. This is the same mechanism as converging requests (see Branching and Converging), and the engine does the same for a snag that happens during a pass
2. if step 1 fails and there are no other inputs to unravel into, then the call that the unravel is attached to snags. The engine handles that snag the same way one level up, where the whole call may be an input of another unravel

If the snag reaches the top the edit fails.

e.g. with `plus` marked `@splice` and `plain` read-only

```knot
plus plain shared   -- asking plain snags, so it is pinned and the `plus` unravel sends the request to shared
plus plain plain    -- both snag, so unravelling has failed at `plus` and the call is spliced
```

- a `@splice` value has no inputs, so a snag inside it has failed at that use and it is spliced. e.g. `set_fill tomato` asked for blue becomes `set_fill (Rgb 0 0 255)`
- `rings * 10` asked for 45 with `rings :: Int`. `rings` would need to be 4.5, which is not an `Int`. That is a snag in the `rings` input, so `*` sends the request to its other input and the `10` becomes `15`
- `(rings * 7) + 0` asked for 45 with `rings = 4`. `+` requests 45 of `rings * 7`. Neither 45 / 7 nor 45 / 4 is an `Int`, so both inputs of `*` snag and `*` answers `Snag`. The engine pins the left input of `+` at 28 and calls `+` again, and `+` requests 17 of the `0`

### Failures that are not snags

The following failures are not snags and immediately end the unravel as a failure:

- **out of budget.** The application sets limits on how many places in the source the engine visits, how many passes and pins the engine tries, and how deeply an expression may nest. When the engine reaches a limit it reports that limit, not a snag or a conflict
- **a runtime error** in an unravel, in `fits` or `materialize`, or in the parts of the candidate's output that `fits` evaluates
- **a request out of range.** The engine refuses a request that names a value outside the range of its type, e.g. an `Int` literal past the largest `Int`.
- **an invalid arrangement.** A list request that names one old index twice, or names an index the list does not have. The failure says which, with the index and the length of the list, e.g. "index 5 is outside the list of 3 elements". The engine checks the indices against the list's current value before an unravel or a list literal sees the request
- **conflicting arrangements.** Two requests that reach one list literal with arrangements that do not merge, or a request that changes an element another request deletes (§3, List rearrangement example)
- **a candidate that does not type check**, or that changes the type of a definition. This should never happen, because a source edit should never produce an invalid program. The check guards against a mistake in the engine

A candidate can fit its request and still have a runtime error in a part of the output that `fits` did not evaluate. e.g. `(y, div x y)` asked for `(Just 0, Nothing)` sets `y = 0`. The engine evaluates the whole output of the candidate and reports that runtime error as it is, together with the edit. The application decides whether to refuse the edit, or to publish it and show the error.

TODO not built: today the engine does not evaluate the parts of the output outside the request, so it returns the edit `y = (0)` as a success and reports no error.

### Lashing

A lash keeps the expression and adds a call around it, e.g. `e` becomes `e |> set_stroke blue`.

A function that can be lashed on is marked with `@lasher("name")`. The type it can lash onto is its last argument (the one `|>` feeds), which has the same type as its result.

```knot
@lasher("stroke")
@unravel(🧶set_stroke)
set_stroke :: Color -> Node -> Node
```

A lash goes after a cleat. `@cleat` or `@cleat("name")` marks an expression as a cleat.

```knot
@cleat (circle 120 80 30 |> set_fill tomato) |> rotate 30
-- asking for a blue stroke becomes
@cleat (circle 120 80 30 |> set_fill tomato) |> set_stroke blue |> rotate 30
```

`@cleat` can also go on a definition, then every use of it is a cleat. e.g. `@cleat` on `circle` makes every `circle x y r` a cleat. Prelude has `cleat x = x` marked this way so `e |> cleat` is a cleat.

The application sends with its request

- the lashers it is willing to use, by name, in the order to try them. None means never lash
- the cleats it is willing to lash onto, it will attempt to lash onto cleats in the order in which they are seen when unravelling down the execution stack 

When the unravel reaches a matching cleat it tries each of those lashers whose type fits. The engine inserts the lasher with `default` arguments everywhere but the last ragument and then unravels the request through it.

e.g. `e` -> `e |> set_stroke default` `e |> set_stroke blue`.

If lashing fails either because no lash exists or no fit could be found, then the engine unravels into the cleat.

- a setter that got lashed onto after a cleat may pick up future requests thus preventing compatible lashes from acumulating.
- a single lasher has to handle the full request by itself. We do not support double lashing yet.
- each branch of a request lashes at its own cleat. e.g. `(@cleat (a), @cleat (b))` asked for a stroke on both becomes `(@cleat (a) |> set_stroke blue, @cleat (b) |> set_stroke blue)`. A branch that does not lash is unravelled as usual, and a value shared between branches converges as usual
- if 2 branches reach the same cleat and their requsets are compatible, then it is lashed once. Otherwise the request fails
- cleats can be nested, the outer one is reached first
- a cleat in read-only source is ignored since nothing can be written after it
- a cleat inside one branch of an `if` lashes inside that branch

Creating a value with a library function uses the same marks, only the result type has to match. e.g. `circle` marked `@lasher("circle")` and a request that lists it writes a new list element as `circle default default default` and unravels through `circle`'s unravel. Otherwise the element is written using the engine's source deserialization of the element.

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
4. if a request reaches a pinned value that it does not fit, the pass fails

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

If a pass fails the engine tries once more deciding values in the other order.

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

### List rearrangement example

```knot
program = map (\x -> x * 2) [1, 2, 3]
```

Requesting the output without its second element, with the last element first and changed:

```knot
Arranged [From 2 (Just 8), From 0 Nothing] ThenEnd
```

- `map`'s unravel unravels each `From` request through the callback and keeps its index, because
  output element `i` comes from input element `i`. It sends `Arranged [From 2 (Just 4), From 0 Nothing] ThenEnd`
  to the list.
- The list literal moves the source of element 2 to the front and unravels `Just 4` into it, keeps
  the source of element 0, and removes element 1.

The result is `map (\x -> x * 2) [(4), 1]`.

At a list literal the engine

- keeps the source text of each `From i s` element and unravels `s` into it
- removes the elements the request does not name (with `ThenEnd`) and writes them after the named
  ones in their old order (with `ThenRest`)
- writes `materialize s` for each `New s`, and snags if `s` does not materialize
- keeps the layout. When only whitespace separates the elements, each position keeps its
  indentation and line breaks, so deleting a line of a multi-line list removes that line. When
  comments or parentheses sit between the elements, the text around an element moves with it

#### The spine and pins

A rearrangement (a deletion, a move or an insertion) is a change to the spine (§2, What a pin holds in a list). What follows is what the engine does, each with its case in `corpus/unravel`.

A rearrangement snags when the spine cannot change:

- the literal is in read-only source (`251`)
- the list is an input that is pinned as a whole. The engine checks the request an unravel sends to a pinned input `p` with `fits s p`, and `[1, 2, 3]` does not fit a request that ends after two elements, so a deletion through `map` of a pinned list is a snag (`271`). A swap is a snag too, although `p` fits it, because `fits` cannot see where an element came from (`272`). Through `<>` a deletion goes to the list the element is in: it succeeds when that list can change (`273`) and snags when that list is pinned (`274`). The unravel never deletes from the other list in its place

A pin on an element does not hold the spine:

- an element that refers to read-only source can be deleted (`252`) or moved (`275`). Only the literal changes. Asking a moved element for a new value is an ordinary request to that element, and snags if the element cannot change (`276`)
- nothing is asked of a deleted element, so a pin on it is not checked. A definition the element referred to, e.g. `base` in `[base + 1, 2]`, keeps its pin, its value and its other uses (`253`, `254`, `277`)
- an element whose own expression was changed earlier in the request cannot be deleted later in that request, and an element that was deleted cannot be changed. Either order is a conflict (`257`, `282`)

The spine of a literal is decided once per request:

- the first rearrangement that reaches the literal decides its spine. A later arrangement of the same literal merges with it when the two are compatible, and is a conflict otherwise. To compare them the engine writes both in full against the old list, so a `Positional`, a `ThenRest` and a `ThenEnd` form of one arrangement are equal. Two arrangements are compatible when they keep the same old elements in the same order and have `New` entries at the same places that materialize to the same source. The merged arrangement sends each kept element both requests, and those converge as two requests on any source value do (see Branching and Converging). (`263`, `264`; different orders `256`, `267`). A positional request that grows the list is, written in full, an arrangement with a `New` entry, so it conflicts with a swap of the same literal (`283`, `284`)
- every request names elements by their index in the old list, before and after the spine is decided. A positional request that reaches a literal whose spine is decided is unravelled into the old elements at its positions. It is not shifted to the new positions
- a change by position from one use and a reorder from another use conflict. This is the design, not a gap. Both requests describe the same list. One use asks for 9 at the first position while another swaps the first two elements: after the swap the first use sees another element first, so its request no longer fits the list. Carrying the 9 onto the element that moved would read a positional request as a request about an element's identity, which it is not. The engine reports `ConflictingRequests` in either order of the two uses (`266`, `302`), and also when both requests ask one old element for different values (`268`). A use that wants its change to follow the element says so with `From i s` in the arrangement, e.g. `Arranged [From 1 Nothing, From 0 (Just 9)] ThenRest`, and that merges with the swap (`303`)
- a positional change at a position that the arrangement leaves alone is accepted. One use that changes the first element while another use deletes the last is accepted, because the changed element is still first (`265`). The final validation checks every request against the new list
- another use that holds the whole list as it is, e.g. with an exact positional request, makes the final validation fail for any rearrangement (`270`). Another use that asks nothing of the list does not (`293`, `294`)
- a list literal in a function body is one literal for every call of the function. A rearrangement that reaches it through one call rebuilds it for every call. The final validation then refuses the edit unless the output of every call still fits the request, so deleting the second element of one call's list is refused (`290`), and deleting the second element of every call's list is accepted (`291`)

#### Other decisions at the edges

- **`fits` at read-only source.** A request that the current value fits stops where it is, read-only or not. This holds for a `Positional` request and for an arrangement that keeps every element in place (`260`, `261`). It does not hold for a rearrangement: every list of two elements fits a swap, and the swap is still carried to the list and snags if the list is read-only (`262`). A request that fits and holds a rearrangement deeper inside is carried down as well (`269`, `280`), also when a function sits beside the rearrangement in the request (`301`). An arrangement that names `From 0`, `From 1`, ... in order does not count as one deeper inside: a list that fits it has every element in place (`298`, `300`)
- **Bad indices** are an invalid arrangement (see Failures that are not snags), refused before any unravel runs (`246`, `247`, `248`).
- **`x : xs`, computed lists, shape-keeping unravels** snag on a rearrangement. A positional request, and an arrangement that keeps the list's shape, still reach them (`243`, `244`, `245`, `278`, `279`).
- **Callbacks.** An arrangement inside the request of a value that goes through a callback snags, because the unravel generated for a callback answers with a new input value and cannot keep an element's source (`281`). A list literal in a callback's body snags on a rearrangement for the same reason (`292`).
- **Splicing.** An arrangement with a `From` entry does not materialize, so a splice point that
  receives one snags.

TODO not built:

- A `New` element is only made by `materialize`. Makers and lashers (see Lashing) are not asked for it.
- A rearrangement is refused as unsupported in a pass (see Branching and Converging) and when the edit has more
  than one candidate value, because the indices name the list before the edit. So a rearrangement is only
  handled by the first traversal of a request, and a request that needs passes for another reason cannot rearrange.
- Deleting every element of a literal leaves `[]`. When the definition has no type annotation and the elements
  gave the list its type, the edit changes the definition's inferred type and is refused as a candidate that does
  not type check (`297`). With an annotation it is accepted (`203`). It should be a snag.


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

A function has one unravel. A list function's unravel takes the general list request and sends the general list
request to its list inputs (§7, List requests).

A callback's unravel is only called by the unravel it was passed to, so that unravel decides what a `Splice` from the callback means. Passing it on splices the whole higher-order call (e.g. all of `map f xs`). The default `map` unravel turns it into a `Snag`.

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

A function with no unravel of its own (e.g. a lambda passed to `map`) gets an unravel generated from its body.
The generated unravel only makes exact requests, so its input request type is `Maybe a` and it needs `Eq a`. This is the `sIn` a higher-order unravel sees for such a callback.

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

TODO not built: nothing in this section exists. `Sensitivity a` is an opaque type with no constructors, declared in
the Prelude (`type Sensitivity a` in `compiler/knot-canonical/lib/Prelude.knot`) and resolved as a built-in type name by
the checker. No request type is generated from it, and the `ToSensitivity` and `FromSensitivity` classes are not
declared anywhere. Applications write their request types by hand. The follow-up that builds it is in
[unravel-design-followups.md](unravel-design-followups.md), "P0: granular pins, and `Sensitivity` built for real".

Applications default to the compiler-generated `Sensitivity T`; unravels may use
other constriction types. Its expansion is (TODO not built):

```text
Sensitivity (T1, ..., Tn)  = (Sensitivity T1, ..., Sensitivity Tn)
Sensitivity (List T)      = ListConstriction (Sensitivity T)   -- the general list request of §7
Sensitivity primitive    = Maybe primitive
```

ADTs generate one request variant per value constructor, qualified by the sensitivity
type, with each field replaced by its sensitivity type. A record is an ADT with one constructor and keeps its field names. For example:

```knot
data Shape = Circle Float Float Float | Rect Float Float
-- Requests a Circle with radius 6; other fields are unconstrained:
Sensitivity.Shape.Circle Nothing Nothing (Just 6)
```

Note, recursive types generate recursive sensitivity types, rather than infinitely expanding:

```knot
data Box = Box Box | Empty
-- Sensitivity Box = Sensitivity.Box.Box (Sensitivity Box) | Sensitivity.Box.Empty
```

Derivation fails for function or opaque types, including fields containing them.

`Sensitivity` is an optional shared conversion representation. Conversions may
narrow a request; they need not represent every constriction losslessly. TODO not built: the two classes below
are not declared, and the engine converts no request.

```knot
class ToSensitivity s t where
  toSensitivity :: s -> Maybe (Sensitivity t)
class FromSensitivity s t where
  fromSensitivity :: Sensitivity t -> Maybe s
```

Use declared conversions to sensitivity and, if needed, from sensitivity to the
selected unravel's request type. No arbitrary conversion chains or instance synthesis.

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
data SimpleListConstriction s = AnyRemainder | ExactEnd | Prepend s (SimpleListConstriction s)
instance Constriction s t => Constriction (SimpleListConstriction s) (List t)

```

`AnyRemainder` accepts any tail without forcing it. `ExactEnd` requires `[]`.
`Prepend s rest` requires a head fitting `s`, then checks the tail.
`Prepend Nothing (Prepend (Just 7) AnyRemainder)` constrains only the second element.

```knot
-- a request, or no request at all
data FieldConstriction s = NoRequest | RequestField s
instance Constriction s a => Constriction (FieldConstriction s) a
```

### List requests

```knot
data Placed s = From Int s | New s
data ArrangedTail = ThenEnd | ThenRest
data ListConstriction s
  = Positional (SimpleListConstriction s)
  | Arranged (List (Placed s)) ArrangedTail
instance Constriction s t => Constriction (ListConstriction s) (List t)
```

`SimpleListConstriction` matches elements by position: it can change elements and grow the list at its end.
`ListConstriction` is the general list request. `Positional r` is the simple request `r`. `Arranged entries tail`
lists the wanted elements in order and says where each comes from:

- `From i s` is the element at index `i` of the list as it is before the edit, and it must fit `s`
- `New s` is an element that is not in the list yet, and it must fit `s`
- `ThenEnd` means the list ends after the entries, so an old element that no entry names is deleted
- `ThenRest` means the old elements that no entry names follow the entries, in their old order

e.g. on `[a, b, c]`, `Arranged [From 0 Nothing, From 2 Nothing] ThenEnd` deletes `b`,
`Arranged [From 2 Nothing] ThenRest` moves `c` to the front, and
`Arranged [From 0 Nothing, New (Just 7)] ThenRest` inserts a 7 after `a`.

`fits` only sees the result, so it checks each entry's request against the element at that entry's position and
ignores the indices: with `ThenEnd` the list must have exactly as many elements as entries, with `ThenRest` at
least as many. `materialize` gives a list for an arrangement of `New` entries with `ThenEnd`, and `Nothing` for
any arrangement with a `From` entry, because there is no old list to take the element from.

An index always names an element of the list an unravel's own output had before the edit. An unravel that sends an
arrangement to an input rewrites the indices to that input's list.

A request either keeps the list's shape or rearranges it. It keeps the shape when it is `Positional`, or an
arrangement that keeps every old element in its place, deletes none and only adds at the end. Such an arrangement
is equal to a simple request, so appending is the same edit whichever way it is asked. Any other arrangement is a
rearrangement.

#### One unravel, on the general request

A list function has one unravel. It takes `ListConstriction` and sends `ListConstriction` to its list inputs, so
an application can always send the general request and the engine never converts one list request to the other.
The Prelude has the conversions an unravel needs:

```knot
-- wrap a simple request
makeListConstrictionFromSimpleListConstriction :: SimpleListConstriction s -> ListConstriction s
-- the simple request a general one is equal to, or Nothing for a rearrangement
makeSimpleListConstrictionFromListConstriction :: List a -> ListConstriction s -> Maybe (SimpleListConstriction s)
-- any general request written as an arrangement: old elements in order, then `New` for growth
makeArrangedListConstrictionFromListConstriction :: List a -> ListConstriction s -> ListConstriction s
-- either of the two above, chosen by what the request does
data ClassifiedListConstriction s = KeepsShape (SimpleListConstriction s) | Rearranged (List (Placed s)) ArrangedTail
classifyListConstriction :: List a -> ListConstriction s -> ClassifiedListConstriction s
-- turn an unravel written for the simple request into one for the general request
makeListConstrictionUnravelFromSimpleListConstrictionUnravel ::
  (SimpleListConstriction s -> Unravelled r) -> List a -> ListConstriction s -> Unravelled r
```

Each takes the old list, which is the function's current output, because `ThenEnd` only deletes nothing when the
entries name every old element. An unravel computes the old list with its forward function.

A function that keeps the list's shape is written against the simple request and wrapped. A rearrangement is a `Snag`:

```knot
@unravel(🧶take)
take :: Int -> List a -> List a

🧶take :: Constriction s a => (Feed Int, Feed (List a)) -> ListConstriction s -> Unravelled (Maybe Int, ListConstriction s)
🧶take (count, input) =
  makeListConstrictionUnravelFromSimpleListConstrictionUnravel (\simple -> do
    (wantedCount, wanted) <- 🧶takeSimple (count, input) simple
    pure (wantedCount, makeListConstrictionFromSimpleListConstriction wanted)) (take count.value input.value)
```

A function that handles rearrangements classifies the request, calls its simple unravel when the shape is kept,
and handles the arrangement otherwise:

```knot
🧶reverse input request = case classifyListConstriction (reverse input) request of
  KeepsShape simple -> map makeListConstrictionFromSimpleListConstriction (🧶reverseSimple input simple)
  Rearranged entries tail -> ...
```

Library and application code follows the same pattern. `knotty-drawings` has one `🧶editableShapes`, and its
shape-keeping unravels are wrapped the same way.

#### What the engine knows about the general request

The engine knows `ListConstriction` in these places and no others:

1. **Before the `fits` shortcut.** A request that the current value fits is skipped (§3). For a list request the
   engine first asks the Prelude's `checkArrangement` with the current value. This is where a bad index becomes an
   invalid arrangement, and a rearrangement is not skipped, because `fits` cannot see where the elements came from:
   `[1, 1]` fits `Arranged [From 1 (Just 1), From 0 (Just 1)] ThenEnd` and is still swapped. For the same reason
   a request that fits is not skipped when it holds an `Arranged` deeper inside, unless that `Arranged` names
   `From 0`, `From 1`, ... in order. The engine searches the request's constructors, tuples and records for one
   and skips functions. These checks go by the name of the type. The `alreadyFits` candidate in
   `unravel-design-followups.md` replaces them with a method that the request's own type answers.
2. **At a list literal.** The engine unravels a request that keeps the shape into the elements by position, and
   rebuilds the literal for a rearrangement (§3, List rearrangement example).
3. **At `head : tail`.** A request that keeps the shape is unravelled by position. A rearrangement is a snag.
4. **In the unravel generated for a callback** (§4). A list literal or `head : tail` in the callback's body takes
   a request that keeps the shape. A call in the body is given the general request as it is. The engine snags
   before it runs a callback on a request that holds a rearrangement.
5. **Where the application's request is built and checked**, which is the application's own code.

`Sensitivity` is not involved: it is not built (§5).

#### What each unravel does with a rearrangement

| Function | A rearrangement of the output |
| --- | --- |
| `map`, `growMap` on lists | is the same rearrangement of the input list, each request unravelled through the callback. `growMap` also unravels a `New` through the callback; `map` snags on a `New` |
| `<>` on lists | splits by old index. An element stays in the list it came from, so an order that mixes the two lists is a snag. A `New` between left elements goes to the left list and one between right elements to the right list. A `New` between the two lists goes to the front of the right list, or to the end of the left list when the right list is pinned or `ThenRest` keeps unnamed left elements after it |
| `filter` | rewrites each index to the index of the passing element. The unravel keeps every element that did not pass, removes a deleted element where it stands, and fills the places of the other passing elements with the kept elements in the order asked. e.g. `filter odd [1, 2, 3, 4, 5]` without its first element is `[2, 3, 4, 5]` |
| `reverse` | is the mirrored rearrangement of the input |
| `take`, `drop`, `zipWith`, `concatMap` | snags. These keep the list's shape |

### Field requests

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