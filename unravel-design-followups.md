<!-- 🤖🤖🤖🤖🤖🤖 -->
# Unravel design follow-ups

Updated 2026-11-26 · Open work only.

The design itself is in [unravel-design.md](unravel-design.md). What works
today, and what does not, is shown one case at a time by the
[unravelling stories](knotty-drawings/examples/unravel/); stories marked
`needs-work` are referred to below by file name.

The migration tracked here until 2026-11-16 is finished: constructor and
product rules run through the ordinary rule framework, materialization belongs
to `Constriction` instances, generated callbacks return ordinary `Maybe`
requests for one or several arguments, and `BodyRequest`, `@materialize` and
the decomposer registrations are removed. Those sections are deleted from this
file.

`Feed a` and `Unraveller a b sIn sOut` below are shorthand for the records in
unravel-design.md. The Prelude writes those records out in full; it has no such
aliases yet.

## 0. Splice, snag and lash

The design is in unravel-design.md §3. This is the second build. The first
placed lashes by "the outermost expression that produces the value" and let
splices bubble out of read-only source; both needed rules that were not rules
of the syntax tree. That build is at the tag `before-fresh-start`.

### What is built

The cases are in [corpus/unravel](corpus/unravel/), one small program each
with its request and what the edited source must contain;
`tests/unravel_corpus.rs` runs them. A case can make several requests in
order, separated by `-- then` lines, each on the source the request before it
produced, and `-- refuse` can name the kind of refusal; the header format is
described at the top of `tests/unravel_corpus.rs`. Also `tests/splice.rs` and
`tests/lash.rs` in the engine, and the stories in groups 2, 7 and 8.

- **A rule answers `Unravel`, `Splice` or `Snag`.**
- **Read-only is one test** (`Walker::editable`): library source, and source
  in a definition marked `@belay`. An edit that would land there is a snag.
  Read-only source may read a value that is not read-only, and that value is
  edited.
- **A splice happens only where it is written**: at a literal, at a call
  whose rule answers `Splice`, or at a use of a `@splice` definition after a
  snag. A use is a call to it, or its name when it has no parameters. It must
  be written in source that can be edited, so a splice never bubbles.
- **A snag** (`Walker::snag`) goes back up one level at a time. Under a rule
  argument that is not pinned yet, that argument is pinned and the whole
  request is unravelled again, so its rule may send the request to another
  input. When the rule has nowhere else to send it, unravelling has failed at
  that call: a use of a `@splice` definition is replaced with its own
  request, and any other call has itself snagged, one level up.
- **A lash goes only right after a cleat**: `@cleat (e)`, `@cleat("name")`,
  a use of a definition marked `@cleat`, or `e |> cleat` from the Prelude.
  The request carries the lasher names it is willing to use, in order, and
  optionally cleat names (`SourceEditor::with_lashing`). When the unravel
  reaches a matching cleat the lashers are tried before anything inside the
  cleat is unravelled. One is kept if the whole edit then succeeds without
  the request reaching that cleat again: the lasher took what was asked
  there. A lasher that takes nothing is not kept, even when the value that
  ends up changing is written outside the cleat.
- **Branches lash separately.** The traversal ends at the first cleat it
  reaches. With a lasher written in there, the request is unravelled again
  from the start through the new source, which may reach and lash further
  cleats. So each cleat is decided by the request that arrives at it, and
  whatever else the request does on other branches (another lash, an
  ordinary edit, a value two branches share) is the ordinary unravel of the
  source with the lasher in it. Two branches that reach one cleat lash it
  once if they ask the same, and are refused if they do not.
- **A lasher's name** is `@lasher("name")`, or the function's own name. The
  drawing library names each setter after the property it sets
  (`"stroke.width"`), and the editor sends the property being edited.
- **A new list element** is written by a lasher that makes a value, if the
  request names one (`circle default default default`); otherwise as data.

### Known limits

- **A `@splice` value is replaced before its neighbours are tried.** It has
  no inputs, so a snag inside it has failed at that use. In `mix ten shared`
  with `ten` a `@splice` library value, `ten` is replaced; `shared` is not
  asked. Without the mark on `ten` the request goes to `shared`.
- **A pin is by where the argument is written**, not by activation. An
  argument inside a function body is pinned for every call of that function.
- **A pin says "cannot change at all".** A different request to the same
  input is not tried. A rule that takes plain values never sees the pin, so
  asking it again gives the same answer.
- **Each retry unravels the whole request from the start**, up to 16 pins.
  Each cleat looked at, and each lasher tried there, is likewise a whole
  traversal; after 48 of them what is left is unravelled without a lash. A
  request that is refused with several cleats on the way tries the
  combinations before it gives up.
- **One lasher per cleat.** A request for two properties of one value that
  needs two lashers is not lashed, and neither is a request that would also
  change something inside the cleat. Different cleats on different branches
  each take their own.
- **A setter in front of the cleat can stop the request reaching it.** In
  `circle … |> set_fill tomato`, asking for no fill reaches `set_fill` first;
  it snags, and the cleat at `circle` is never reached. Write `|> cleat`
  after the setter (story `02-04`).
- **A lasher that suits the cleat's type may still not be what was meant.**
  `group` is not a cleat in the drawing library for this reason: `set_fill`
  lashed onto a group answers a request for one child by changing them all.
- **`@cleat` with `@lasher` on one function is a checker warning**: each call
  a lash adds would itself be a cleat.
- **A splice needs a request that materializes.** A partial request has
  nothing to print, so the use has snagged, one level up. Not built: finding
  at check time that a `@splice` definition's type can never be printed.
- **A lasher whose `default` already is the request is written as
  `|> paint default`**, with the word `default` left in the source.
- **What a request says about lashing is set on the engine**
  (`set_lashing`), not passed with each request. The editor sets it before
  every edit.
- **A cleat or a `@splice` use inside a callback is not used.** Source there
  is pinned.
- **The lasher is written by editing text.** Whether parentheses are needed
  is decided from the neighbouring characters, and a new list element is
  added by cutting the text at `]`. The candidate is checked again, so a
  mistake is a refusal, not a wrong program. It should be a tree insertion
  followed by printing.
- **A maker argument the request does not set stays `default`** in the source.
- **Lashers whose arguments have no `Default` are skipped.** In the drawing
  library that leaves out the enum setters and the transforms.
- **Belay is an unravel idea only.** Tangle shows and edits a belayed
  definition like any other.

### Not built

- **Double lashing.** A request for two properties at one cleat, each with
  its own lasher, wants `e |> outline 4 |> paint 9`. Refused today (corpus
  case 79). Needs a way to say which part of a request a lasher takes, so
  the rest can be offered to the next one.
- **Half lashing, half unravelling.** A request at one cleat where a lasher
  can take part and the rest can be edited inside the cleat wants
  `@cleat (shape 9) |> outline 4`. Refused today (corpus case 89; in case 78
  the outer cleat is passed over for the same reason). Needs the same thing:
  a lasher that is known to have taken part of the request.
  Both are refused for now to keep one rule: a lash takes everything that
  reaches the cleat, or it is not made. Supporting either is likely to bring
  more edge cases (the order of stacked lashers, what a shared value inside
  the cleat may do, which of several valid answers is chosen).
- "Always splice": replacing a `@splice` use without unravelling through it.
- A whip that names its lashers.
- Naming the Prelude's pipeline cleat (`e |> cleat` is the unnamed cleat).

### Edge cases from the 2026-12-23 audit

About 300 small programs were run through the same path as
`tests/unravel_corpus.rs`. None hung, and no published edit failed its request
or left source that does not parse. The fixes that followed are corpus cases
100 to 155: `unravelBinary` tries its other input, a snag during a pass pins
the input and the pass runs again, a splice that does not materialize is a
snag, running out of budget is `EditError::OutOfBudget`, a user-defined
symbolic operator can be unravelled, and the pin check skips `if` and `case`
conditions and treats every kind of function call alike.

Still open:

- **A runtime error outside the request.** `(y, div x y)` asked for
  `(Just 0, Nothing)` returns the edit `y = (0)` as a success and reports no
  error, although `div x y` now fails. The design (unravel-design.md §3,
  "Failures that are not snags") has the engine evaluate the candidate's
  whole output and report the runtime error as it is, together with the
  edit, for the application to decide on. To decide: how the engine's
  interface carries the error with the edit.
- **Candidate, not decided: a runtime error below the output is a snag.**
  Today a runtime error ends the unravelling immediately (unravel-design.md
  §3, "Failures that are not snags"). The option is to treat a runtime error
  in the candidate as a snag when it happens at a place below the output,
  that is at a call earlier in the call stack. The engine then pins that
  input and tries another way, as it does for any other snag. When the error
  is at the final output there is nowhere else to unravel to, so the snag
  reaches the top and the engine reports it as a runtime-error failure. To
  decide: how the engine attributes a runtime error in the candidate to a
  place in the source.
- **Nested parentheses are not counted by the depth guard.** Parentheses are
  not nodes, so about 980 nested levels overflow a 2 MiB stack in a release
  build; the overflow is in the parser or the checker. A long chain such as
  `1 + 1 + …` reaches the guard at 130 terms, long before the stack runs out
  (about 3200 terms). A debug build overflows before the guard, at 50 to 100
  terms. Nothing is changed for now.
- **An operator exported by two modules, or also by the Prelude**, still can
  not be unravelled.

Decided in the engine and not written in the design. Each needs a sentence
there, and the first two need a decision:

- **A float edit must reproduce the target exactly.** `x * 49.0` asked for 1.0
  is refused because `(1.0 / 49.0) * 49.0` is not 1.0. A simulation outside the
  engine put this near one request in ten for `*`, `/` and `-`.
- **A plain exact request replaces the first constructor it meets.**
  `m = Just (a + 1)` asked for `Just 4 :: Maybe Int` writes `Just (4)` and
  loses `a + 1`. Asked through `Maybe (Maybe Int)` it edits `a`.
- Replacing a literal in parentheses deletes a comment inside them.
- A replacement is always written in parentheses, constructors are written
  qualified, and the literal's spelling is lost (`0xFF` becomes `(16)`).
- An unravel that snags does not fall back to the function's body.
- A module you import is read-only even when it is your own.
- The passes decide values depth first, left to right, then once fully
  reversed. Three branches that need the middle one decided first are refused.

Not covered by the audit: inputs supplied by the host, and `IO` programs.

### Candidate: better handling of `if` and `case` branches

Today the engine unravels into the branch that ran, never sends a request to
the condition, and rejects a candidate in which the condition chooses another
branch (unravel-design.md §3, "`if` and `case`"). So `if dark then black else
white` asked for `white` fails, although `dark = False` is the obvious edit.

Ideas, none decided:

- **Select another branch when its value already fits.** When unravelling
  into the branch that ran snags, check whether another branch's current
  value fits the request. If one does, request of the condition the value
  that selects it: `False` of an `if` condition, the arm's constructor of a
  `case` value. This covers toggles and enum switches, needs no edit inside
  the other branch, and only needs unravels for `not`, `==` against a
  literal, and constructors.
- **Treat `if` as a function with an unravel.** The unravel receives a feed
  for the condition and for each branch, with the branches lazy, and decides
  where the request goes. The default unravel requests the current value of
  the condition, which is what the branch guard checks today, and sends the
  request to the branch that ran. Another policy is then another function
  with its own unravel, like `map` and `growMap`.
- **Select another branch and unravel into it.** Request the other value of
  the condition and send the request into the other branch. This needs two
  edits that depend on each other, and the other branch was never evaluated,
  so its unravels have no current values to work from.
- **Send a request to the condition for an inequality.** `x > 5` asked for
  `False` needs a request that means "at most 5" and a materialized value for
  it. Which value to pick is arbitrary.
- **Carry the condition as a limit on the edit.** In `if x > 5 then x else
  0`, unravelling into the `then` branch would know that `x` must stay above
  5 and snag early. This needs requests that combine, which arbitrary `fits`
  functions do not allow.

### Candidate: pins that go into function bodies

Wanted sooner rather than later. With `f x = x + 5`, `(base * 2, f base * 1)`
asked for `(Just 22, Just 20)` is refused: `f base` is pinned once `base` is
pinned, although the `5` could become `9`. Writing `(base + 5) * 1` at the
use is accepted.

The design for it is one engine unravel for function application (`$`),
which covers top-level functions, local functions and lambdas with one
mechanism.

An experiment on 2026-12-23 opened bodies in the pin check directly
(`all_decided`), without such an unravel. The existing tests did not change.
On 56 new probes it fixed 15, broke 5 and changed the answer of 8. What any
design has to handle:

- **The shared function is edited before the literal at the use.**
  `(base + 1, f base + 0)` asked for `(12, 30)` writes `+ 14` today; with
  bodies open it rewrites `f` to `x + 19`, which changes every caller.
- **Other calls move.** A third output `f 100` that the request leaves free
  becomes 109. One the request holds (`f 0` at 5) is rewritten to `f (-4)`.
- **Recursion.** `fact base + 0` goes from accepted to refused, and
  `fact base * 1` runs out of budget.
- **A source value the request can never reach**, such as one in a branch
  that did not run, keeps the call unpinned for good.
- **A body literal is one source value for every call.** The pin check has
  to ignore which call reached it.
- **Cost.** A chain of 15 functions that each call the next twice went from
  121 ms to about 5 s without a memo for the pass.

One option that keeps every answer that works today: unravel with calls
pinned as now, and open bodies only when that is refused. Not built.

### The same fork, still decided by fixed policy

- A reference to a top-level value always edits the definition, never the one
  use. Detaching one shape from a shared size needs the definition marked
  `@splice`, and then only happens on a snag.
- `if` always follows the branch that ran (§6, branch choice).
- Replacement throws away the argument expressions (§7, wrapping).

### Converging requests inside one request (implemented)

unravel-design.md §3, "Branching and converging". `tests/converge.rs` in the
engine and the stories in group 10 show it.

How it is built:

- The ordinary single traversal runs first. The passes start when it fails
  with a conflict (two different demands on one source value) or in the final
  check (a part of the request that held when visited was broken by a later
  change, as when a drag moves x and asks y to stay).
- Within a pass, an exact request that already fits holds the source values
  under it until the pass ends, so a later request cannot break it.
- Each pass unravels from the output and stops at the first source value it
  changes. The pass pins that source value, and each expression on the way
  whose request now fits. The program is evaluated again and the next pass
  starts over.
- An input is pinned when every source value under it is pinned. A literal
  that has not been pinned keeps its input unpinned.
- If the passes fail, they are tried once deciding values in the other order.
- Branch guards from every pass are kept to the end.

Open:

- **A value neither branch asks for.** `base * 2 + base` asked for 36 needs
  `base = 12`; left first gives 13, right first gives 16.
- **Requests the passes drop.** Only pinned source values and branch guards
  carry from one pass to the next. A demand the first traversal placed on a value
  the request never mentioned is not carried. `(make shared).x` asked for 10
  with `make x = { x = x * 2, keep = x }` used to be refused because `keep`
  would change; it is accepted now, since `keep` is not in the output.
- **An unravel's wrong proposal can be made up for.** An unravel that proposes
  a bad value for one input is not accepted as it stands, but the passes pin
  the source value at that bad value. The unravel then receives a pinned
  input and may reach the request through another input. The result fits the
  request and keeps the odd value.
- **A pinned single input still runs its rule.** A rule with one input takes
  the plain value and never sees a pin. The design says the engine need not
  call it when that input is pinned; it still does, and holds the pin
  afterwards, which gives the same result.
- **Plain or feeds is decided by how the rule is written.** For several
  inputs, a tuple of `{ value, pinned }` records means feeds and anything else
  means plain values. A rule over plain values whose inputs are themselves
  such records would be misread.
- **One pin for each call that reaches a source value.** The engine pins a
  source value by its source node together with the call that reached it. A
  literal in a function body that two calls reach is one node with two pins,
  and pinning it in one call leaves it unpinned in the other. The design
  wants one pin for each source value.

### Requests that may be missed

The final check calls `fits` on the request. It only behaves as exact equality
because applications send exact requests such as `Just 43`. A request that is a
preference needs no engine change:

- a looser constriction type, whose `fits` accepts a range or anything and
  whose `materialize` gives the preferred value;
- rules that accept it. The default rules take `Maybe a`; a relaxed rule for
  `fromIntegral`, say, would turn a request for 43 into 40 where the source
  can only make multiples of ten (`01-10-whole-numbers-only`). Strict stays the
  default; the relaxed rule is named with a qualifier, `🧶fromIntegralRelaxed`;
- the application sending it and drawing both what was asked and what was
  given. Only the scale whip draws the second box today
  (`03-06-resize-changes-the-frame`, `03-08-scale-about-the-centre`). Every
  gizmo should be able to work this way, switched on by the application.

## 1. Constructor attachment syntax

Rules can be attached to data constructors from the host
(`SourceEditor.with_constructor_rules`), and the engine supplies defaults for
records, tuples and cons. There is no source syntax for an author to attach a
rule to a constructor.

```knot
-- Schematic: request types are chosen by the rule author.
🧶pair :: (Feed a, Feed b) -> sOut -> Maybe (sA, sB)
```

To decide: where the annotation goes in a `type` declaration, and how it reads
when a type has several constructors. A constructor's rule edits its arguments; changing
to a different constructor is replacement by the engine (§0).

## 2. Sensitivity

`Sensitivity a` is a stub type in the Prelude and the checker. Nothing is
generated from it.

- Generate recursive `Sensitivity` request types and validators for records,
  tuples of any length and ADTs; use `ListConstriction` for lists. Specify the
  generated constructor names, recursive derivation, opaque leaves and instance
  coherence. Derivation fails for function or opaque fields.
- Add `ToSensitivity` / `FromSensitivity` dispatch, tried only after direct
  rule matching fails. A failed conversion is final: no second conversion, no
  other rule.
- Enforce the converted-request-implies-original law on actual candidates by
  validating both requests.
- The name is not settled. unravel-design.md has a TODO to rename it; "tension"
  and "taut" are held in reserve for this in the style guide.

## 3. Callbacks

### Supplied arguments and captures stay fixed

In `map (f x) ys`, the callback's rule can return requests for elements of
`ys`, but not for the already supplied `x`. An edit that needs `x` to change
fails. The same holds for a value a lambda captures from outside: it is pinned.

This is the main thing the Bézier demo runs into
(`06-06-the-bezier-shapes`; `06-02-captures-stay-pinned` shows it alone). The
current way around it is a whip on the shared value (§5), or a wrapper function
with its own rule (`06-04-wrapper-with-a-rule`).

To design: unravels on function types themselves, so that a request on `f x`
can reach `x`, possibly through `f`'s own rule. Open questions:

- How shared requests are reconciled when several elements ask for different
  values of the one captured `x`.
- What provenance a generated lambda needs to carry a route back to an
  enclosing editable input. Until that exists, such captures reject; they are
  not silently treated as one more editable argument.
- (V2, to consider) Editing the callback's own code is the same idea: a
  request on the function value, unravelled into the lambda's source. In
  `map (\x -> circle x 80 18) xs`, moving one circle in `y` can only be done by
  changing the `80`, which is a request on the callback, not on any element
  (`04-01-one-element`). It is not a splice: nothing is replaced per element,
  and the change applies to every element, so the other elements' requests
  must still fit. Until then literals inside a callback stay fixed.
- Generated bodies for a partial application need a concrete source body
  today ("generated callback partial application needs a concrete source
  body").

### Function-valued inputs and results

A callback contract describes one call with a fixed number of ordinary
arguments and a non-function result. Function-valued inputs and results are
rejected.

### Recursively higher-order callbacks (specified, not implemented)

A companion can itself describe a function that accepts callbacks. Its
`forward` field keeps the original function type; its `unravel` field receives
companions for its callback arguments, then the grouped ordinary feeds, then
the output request. It returns requests for ordinary arguments only. Apply this
rule recursively.

For a callback of type `(a -> b) -> c -> d`:

```knot
type alias HigherUnraveler a b c d sA sB sC sD =
  { forward : (a -> b) -> c -> d
  , unravel : Unraveller a b sA sB -> Feed c -> sD -> Maybe sC
  }
```

The nested unary companion needs `Constriction sA a` and `Constriction sB b`;
the enclosing companion needs `Constriction sC c` and `Constriction sD d`.
For example, a rule can forward these capabilities without new runtime syntax:

```knot
useHigher :: ((a -> b) -> c -> d) -> (a -> b) -> c -> d
useHigher higher callback x = higher callback x

🧶useHigher ::
  HigherUnraveler a b c d sA sB sC sD ->
  Unraveller a b sA sB -> Feed c -> sD -> Maybe sC
🧶useHigher higher callback input request =
  higher.unravel callback input request
```

- A callback's own callback may have several arguments or itself take
  callbacks; substitute its companion shape recursively. Different levels may
  choose different request types.
- Each call site must supply compatible companion contracts or an explicit
  supported adapter. No searching for contracts, and no trying another rule
  after the selected one fails.
- This is a finite tree of checked contracts. It does not need a recursive type
  alias, rank-n polymorphism, dependent types, function equality or
  function-valued requests. Packages are monomorphic at their use sites to
  begin with; a callback that must work at several instantiations is out of
  scope.
- Callback code stays fixed at every level. A nested rule may request changes
  to ordinary inputs, not to callback code or unrelated captures.
- Dynamic callbacks must carry a companion for the closure actually selected.
  None is rebuilt from a function name or a forward type alone.
- A contract with no ordinary inputs has nothing upstream to edit. Its unravel
  signature omits the feed group and returns `Maybe Unit`; success only accepts
  an invocation that is already valid. Current preparation requires an ordinary
  input.
- Checking and generation share explicit depth, node and work limits.
  Recursive source definitions must not cause unbounded contract expansion;
  unsupported recursion rejects.

Tests to add with it: zero-value-input preparation, nested closure provenance,
contract compatibility and bounded generation.

## 4. Rules the standard library still lacks

`reverse`, `take`, `drop`, `filter`, `zipWith` and the drawing library's `hsl`
have rules now. `filter`'s rule takes its test as a plain function, so the test
needs no reverse rule (see unravel-design.md §4). Still missing:

| Function | Story | Note |
| --- | --- | --- |
| `foldl` and other accumulators | | A request on the accumulator routes to the preceding call, and in the end to the initial value; a request on an element routes to that element. The rule must keep obligations across repeated calls. |
| `Map` | `05-04-map-value`, `05-05-map-insert`, `05-06-map-delete`, `05-07-map-retarget` | No rules at all. Insert and delete share the list gaps in §6. Nothing chooses between editing a value and editing the key that reads it. |
| `enumFromTo` and other ranges | `04-15-generated-list`, `06-06-the-bezier-shapes` | A rule could change the ends, never one element in the middle. |
| `take` and `drop` changing their count | | Asking for a longer or shorter result could change the count. Today it is a snag. |

## 5. Whips

`@whip` is implemented in the drawing application, not in the engine. The
engine parses the annotation and hands it over; the application evaluates the
control, places it and turns a gesture into a request on the bound value.

Working today: `IntSlider` and `ScaleHandle` controls; `OnNode` and `OnNodes`
anchors; a live preview for every whip through
the same preview session as other edits.

Decided but not exercised: several whips on one expression are allowed.

Open:

- **An engine-level contract.** Expose evaluated anchor references and an
  evaluation identity, so an application can resolve repeated or absent output
  occurrences and reject or refresh stale handles. Define evaluation
  dependencies before execution; do not introduce output cycles. With two
  controls written, it is time to decide what is general and what is the
  drawing library's own.
- **Non-proportional scale handles.** `ScaleHandle` asks for a new value by
  proportion, which is only right when size is proportional to the bound
  value. Anything else needs a numeric solve.
- **More controls.** A colour control (`09-06-a-colour-whip`) and a point
  handle bound to two numbers (`09-05-a-position-handle`).
- **Whips on local values.** `@whip` attaches to top-level bindings only
  (`09-07-a-whip-on-a-local`).
- **Gestures that change their own frame.** A resize that also rescales the
  view can never follow the pointer, so the canvas refuses it
  (`03-06-resize-changes-the-frame`). Related: no canvas gesture asks only for
  a size and lets the position land where the program puts it
  (`03-08-scale-about-the-centre`); the scale handle does this for a whip only.

## 6. Lists: growth, insertion, deletion, order

- **Growth through `map`.** `growMap` grows and uses `Default`; plain `map`
  keeps the list's shape. Still to decide: which of the two should be the
  default spelling, and a naming scheme for "same function, different unravel".
  Making plain `map` grow needs the engine to look up `Default` optionally, so
  that element types without one still unravel.
- **Insertion, deletion and reordering** (`04-05-insert-in-the-middle`,
  `04-06-delete-an-element`, `04-07-reorder-elements`). See the proposal below.
- **Branch choice** (`08-04-create-the-other-branch`). The default value fixes
  which branch of a callback runs, so creation only reaches outputs on that
  branch. Lifting this needs the engine to try other branches, not a different
  default.
- **`@stock(value)`** (V2, to consider). An annotation on a function that
  overrides the default for its input, for when one type needs different
  starting values in different places. Deferred because `materialize`
  instances are ordinary code: they can call `default` but cannot see an
  annotation, so the two would disagree. Open questions if revisited: a wrapper
  such as `\d -> f d` loses the inner function's stock; what the expression may
  refer to on a local lambda; several arguments take a tuple.

### Proposal: a list request that says where each element came from

A `ListConstriction` describes the new list position by position. That is
enough to say what the list should be, and `fits` only needs that. It is not
enough to edit source well: asking `[a, b, c]` to become `[a, c]` reads as
"change `b` into `c`, then drop the last element", so `b`'s expression is
rewritten to look like `c` and `c`'s own expression is thrown away.

Keep `ListConstriction` as it is and add a second request type that names the
origin of each element:

```knot
type Placed s = From Int s | New s
type ListArrangement s = Arranged (List (Placed s)) | Unarranged
```

- `From i s` is the element that was at index `i`, now fitting `s`.
- `New s` is an element that did not exist.
- An old index that appears nowhere is deleted. An index may appear once.
- `fits` checks only the result: the new list has one element per entry, each
  fitting its `s`. So it is an ordinary `Constriction`.

`[a, b, c]` to `[a, c]` is `Arranged [From 0 any, From 2 any]`. Swapping two
elements is `Arranged [From 1 any, From 0 any]`. Inserting in the middle is
`Arranged [From 0 any, New s, From 1 any]`.

What each piece does with it:

| Where | Behaviour |
| --- | --- |
| A list literal | The engine rebuilds the literal: each `From i` keeps expression `i` and unravels `s` into it; each `New s` is created (with a lasher, §0); the rest are removed. |
| `map` | `From i s` runs the callback's rule on element `i`; the arrangement of the input is the same shape. `New s` needs growth, so plain `map` snags and `growMap` creates from `default`. |
| `<>` | Split by old index: entries from the left list stay left. A `New` between the two goes to the side the rule prefers, informed by pins. |
| `filter` | `From i` maps back to the input index it came from. Deleting removes the input element. `New` snags: the rule cannot know the element would pass. |
| A range or other computed list | Snags, as now. |

Open questions:

- Whether `ListArrangement` replaces `ListConstriction` or sits beside it with
  a conversion. Positional requests are still the natural thing for "the third
  element's radius is 6".
- How the application identifies elements. The drawing app keys nodes by
  position today, which is what makes a reorder look like two edits.
- `Map`: deleting or inserting a key is the same idea keyed by key instead of
  index. Decide lists first.
- Editor gestures: delete, reorder in the layers view, insert at a position.

## 7. Source edits

- **Replacement boundaries.** Settle the primitive-type TODO in
  unravel-design.md. The implementation already goes further than the design
  text: it reconstructs supported nominal data at editable read-only
  references.
- **Wrapping existing source.** A policy that stops traversal and wraps what is
  there, such as `original <> [newItem]`. Candidate values alone cannot keep an
  original expression or pick a particular spelling of a call.
- **Inserting a call that is not there** (`02-02-no-setter`). The editor
  changes arguments that exist; it cannot add a `set_fill` to a shape that has
  none.
- **Printing new values as code** (`04-09-tidy-source-after-growth`). A created
  value is printed from its data on one line, not as the code a person would
  write.

## 8. Types Knot cannot express yet

The engine generates the default rules for records and tuples because Knot
cannot write a transformation over an arbitrary record's fields, or a tuple of
any length, that produces the matching request shape. That needs type-level
mapping over rows. Prefer Knot-authored definitions if the language gains it.

## 9. Editor work the stories asked for

None of this needs unravel changes.

| What | Story |
| --- | --- |
| Type into text on the canvas | `01-08-text-and-size` |
| Edit an id in the layers view, not only in properties | `02-05-optional-id` |
| A rotate gizmo | `03-02-inside-a-rotated-group` |
| Add and remove points on a polyline or path | `03-04-polyline-points`, `04-08-add-a-point` |
| Gizmos that show both the box asked for and the box that resulted | `03-06-resize-changes-the-frame`, `03-08-scale-about-the-centre` |
| One name for a rect's corner radius in place of `rx` and `ry` | `03-03-shared-corner-radius` |
| One `set_fill` taking a paint, in place of `set_fill` and `set_fill_paint` | `02-04-setter-cannot-clear` |
| Grown lists printed as plain lists, not a `twineConstruction` `let` | `04-03-append-a-record` |
