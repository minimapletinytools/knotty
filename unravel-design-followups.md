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

`Feed a` and `Unraveller a b sIn sOut` below are the record types in
unravel-design.md, declared once in the Prelude. The Prelude's `Unraveller`
takes the plain value for its one input (`unravel :: a -> sOut -> Unravelled
sIn`), as every rule with one input does; `Unraveller2` takes a tuple of two
`Feed`s.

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

### Candidate, P0: granular pins, and `Sensitivity` built for real

Priority: P0. This is the first candidate to build. Nothing below is built.
The paragraphs on the spine of a list literal, on deletion and on
`SimpleListConstriction` describe the list rearrangement of pull request #142,
which was reverted (§6). Read them as notes on that build.

**The problem.** An unravel with several inputs sees each input as
`Feed a`, so an input is pinned as a whole or not at
all. The engine's own pins are finer: it pins source nodes. A list whose
second element is decided, or whose spine (which elements it has, in what
order) is decided while its elements are free, has `pinned = Nothing` for the
unravel. This cannot cause a wrong edit, because the engine enforces its pins
after the unravel answers: a request that reaches a pinned source value it
does not fit is a snag or a failed validation. What it costs is routing. An
unravel such as `<>` cannot send a request away from the part of an input that
is pinned, because it cannot see that part. It finds out only when the request
it sent snags, and then the whole input is pinned.

**What the code does today.**

- A pin is an assignment of a value to a source node. Its key is
  `Identity { node, activation, projection, ty }` in
  `compiler/knot-workbench/src/traversal/solver_pins.rs`: the checked source
  node, the call activation it was reached in, and a projection path. There
  are four sources of pins: a value a pass decided (`Pins::assignments`), a
  binding the application locked (`Pins::user`), an input pinned after a snag
  (`Walker::snag_pins`), and read-only source, which is never editable.
- A list literal has a source node of its own, and each element expression has
  one. A pin on the literal's node holds the whole list. A pin on an element's
  node holds that element's value. No pin holds the spine alone. An aggregate
  whose parts were decided separately is recorded in `Pins::partial`, which
  says only that the whole value must not be replaced.
- The spine of a literal is decided by the first request that rearranges it.
  That decision is not a pin: it is an entry in `Walker::arrangements`
  (`traversal/list_arrangement.rs`), keyed by the literal's span, kept for one
  traversal and cleared by `restart_attempt`.
- `Walker::is_pinned` (`traversal/callbacks.rs`) turns all of this into the
  one answer an unravel gets. An input is pinned when it has a pin of its own,
  when it is read-only source whose every part is pinned, or, in a pass, when
  `all_decided` (`traversal/passes.rs`) finds every source value in it decided.
  The last rule counts a list literal as pinned once its elements are, though
  nothing decided its spine. This is read from the code and not tested.
- Deletion relies on four things, all in `arrange_list`
  (`traversal/list_arrangement.rs`) and the walk that leads to it
  (`walk_expansion` in `traversal/mod.rs`). The literal must be editable and
  not pinned as a whole: a pass's pin on it fails validation, a snag pin or
  read-only source is a snag. A deleted element is never visited, so no pin on
  it is consulted and nothing it refers to is touched. A source change already
  made inside a deleted element is a conflict when the literal is written. The
  final validation checks every request against the new list.

**The proposal.** `pinned` becomes a description of what is fixed, of type
`Sensitivity a`. `pinned : Maybe a` stays available for an unravel that does
not need the detail, as today an unravel may take plain values and ignore pins
altogether. For a list the description is a `SimpleListConstriction`:
`Prepend Nothing (Prepend (Just 5) ExactEnd)` says the list has two elements
and the second is fixed at 5. A tail of `AnyRemainder` says the spine is free.

**What it needs.**

- `Sensitivity` does not exist. `type Sensitivity a` is declared in
  `compiler/knot-canonical/lib/Prelude.knot` with no constructors, and the
  checker treats it as an ordinary built-in type name with one argument (tests
  in `compiler/knot-canonical/src/resolve/ty.rs` and
  `compiler/knot-checker/src/unify.rs`). No type is generated from it. The
  classes `ToSensitivity` and `FromSensitivity` of unravel-design.md §5 are
  not declared in the Prelude and the engine has no code for them. So the
  generated type and the conversions of §5 have to be built first (§2 below).
- The engine's check changes. Today a request `s` sent to an input pinned at
  `p` must satisfy `fits s p`. With a description `d` in place of `p` the
  check is "one value can satisfy both `s` and `d`", which is the convergence
  of two requests. The engine has no function that computes it. Two requests
  on one source value converge today by running: passes decide one value, pin
  it and unravel again, and two requests for one list element are both
  unravelled into it and both checked at the end. unravel-design.md says why
  there is no general test: `fits` is an arbitrary predicate. The new check
  therefore needs a way to combine two requests of one type, written per
  request type, as the drawing library's `merge` does for `Maybe`. That
  machinery would be new.

**Open questions.**

- How the simple `Maybe a` view is derived from the description. One answer:
  `Just` only when the description fixes the whole value.
- Whether an unravel with one input then needs a `Feed`. The spec's existing
  TODO says so: with a partial pin the request no longer either fits or fails
  as a whole.
- The cost on an ordinary edit, where nothing is pinned. The description
  should not be built until an unravel reads it.
- The order to build in. Lists first, since the spine is the case that has no
  pin at all today.

### Candidate: a snag that carries a reason

An unravel answers `Snag` with nothing attached, and the engine reports every
snag that reaches the top as `RuleFailed`. So an application cannot tell "this
list is read-only" from "this function keeps the list's shape" from "this
element cannot be created here". The drawing app works around it by asking a
second question before it offers a deletion. A `Snag` that carries a reason,
which the engine passes on when the snag reaches the top and drops when a
caller routes around it, would let the application say why. Open: the type of
the reason (a string, or a type the library owns), and which reason is
reported when several inputs snag.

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

### Candidate: removing and replacing a lash

The engine can add a call to a pipeline with a lash. It cannot remove a call
from a pipeline, and it cannot swap one call for another.

```knot
program = @cleat (circle 120 80 30) |> set_stroke blue |> rotate 30

-- removing the stroke
program = @cleat (circle 120 80 30) |> rotate 30

-- replacing the stroke with a dash
program = @cleat (circle 120 80 30) |> set_dash 4 |> rotate 30
```

Replacing a lash is removing it and then lashing a different lasher at the
same cleat, so removal is the missing piece.

What works today:

| Request | Result |
| --- | --- |
| A different argument for a call that is already there, e.g. a red stroke | The engine unravels through `set_stroke` and writes `set_stroke red` |
| A value in place of the call, when the call's unravel returns `Splice` or its definition is `@splice` | The engine replaces the call and everything before it in the pipeline with a literal. `f |> g |> h` becomes `<literal> |> h`, so `f` is lost |
| A different call in the same place, e.g. `set_dash 4` in place of `set_stroke blue` | Not supported |
| No call in that place | Not supported |

Questions to answer before designing it:

- **How a request says "remove".** A constriction describes a value. Removing
  `set_stroke blue` asks for a node with no stroke, and a node with the
  default stroke fits that request as well. The request needs a way to ask for
  the call to go, or the engine needs to decide that a call whose result
  equals its last argument can go.
- **Which calls may be removed.** A candidate: only a call to a function
  marked `@lasher`, directly after a cleat, whose last argument has the type
  of its result. That is exactly what a lash writes, so the engine removes
  only what it could have added.
- **Whether a lasher that now does nothing is removed without being asked.**
  The engine already declines to keep a new lasher that takes nothing. An
  existing `set_stroke` asked for the default stroke could be removed in the
  same way, or kept because the author wrote it.
- **Order of attempts at a cleat for a replace.** Today the engine tries the
  lashers and then unravels into the cleat. A replace has to remove first, or
  the new lasher lands next to the old one.
- **Two lashers that set the same property.** `e |> set_stroke blue |>
  set_stroke red` is legal source. Removing the stroke has to remove both, or
  the first one shows through.
- **Removal elsewhere.** Deleting a list element is covered by the list
  arrangement in §6. Deleting the last use of a definition, and whether the
  definition goes with it, is not covered anywhere.

### Candidate: `alreadyFits`, so a request says when nothing needs editing

Before the engine unravels a request, it checks whether the current value
already fits it. If the value fits, the engine edits nothing. That check
calls `fits`, and `fits` answers a question about a value: does this value
satisfy the request?

Some requests describe an action on the source and not only the resulting
value. For those, a value that fits does not mean that nothing needs editing:

- A list request that swaps two elements and constrains neither fits every
  list of two or more elements, including the list before the swap.
- A request to remove a lash (see the candidate above) asks for a node with no
  stroke. A node whose lash sets the default stroke fits it already.

The list rearrangement of pull request #142, which was reverted (§6), handled
the list case by name. Its engine looked through the type of each request for
the Prelude's arranged list request and asked a Prelude function whether the
request moves, deletes or inserts an element. No other type could take part.

The proposal is one more method on `Constriction`, with a default:

```knot
class Constriction s t where
  fits :: s -> t -> Bool
  materialize :: s -> Maybe t
  materialize _ = Nothing
  alreadyFits :: s -> t -> Bool
  alreadyFits = fits
```

- `alreadyFits request current` is True if the engine has nothing to edit:
  `current` is the value before the edit, it fits `request`, and `request`
  asks for no change to the source beyond that.
- The engine calls `alreadyFits` in place of `fits` for the check before an
  unravel. It still calls `fits` to validate a candidate.
- `alreadyFits request current` must imply `fits request current`.
- The list request that names element origins defines it: True for a
  positional request that fits, and for an arrangement that keeps every
  element in place and fits; False for any arrangement that moves, deletes
  or inserts an element.
- A request type that holds other requests passes the question to its parts:
  a record, a tuple, `Maybe`, `FieldConstriction`, a list of requests. Each
  of those instances defines `alreadyFits` from the `alreadyFits` of its
  parts.

What the engine drops: the search through request types for the arranged
list request, and the call to the Prelude function that classifies it. The
engine still rebuilds a list literal and `head : tail` itself, because no
unravel is written for that syntax.

Questions to answer before building it:

- **An instance that forgets.** An instance for a type that holds other
  requests and keeps the default answers with `fits`, and a swap nested
  inside it becomes an edit that does nothing. The engine's search through
  the type cannot forget. A checker warning for an instance whose request
  type holds another request type and does not define `alreadyFits` would
  cover it.
- **Generated request types.** A `Sensitivity` type that the compiler
  generates (see the granular pins follow-up) needs a generated
  `alreadyFits` as well.
- **Whether lash removal needs it.** Lash removal is the second case. Design
  the two together, and add the method only if both use it.
- **Cost.** The check runs at every call an unravel reaches. `alreadyFits`
  does the work of `fits` plus the test for an action, so the cost of an
  ordinary edit has to be measured.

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
  with `make x = Pair { x = x * 2, keep = x }` used to be refused because `keep`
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
  inputs, a tuple of `Feed` values means feeds and anything else means plain
  values.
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
data HigherUnraveler a b c d sA sB sC sD = HigherUnraveler
  { forward :: (a -> b) -> c -> d
  , unravel :: Unraveller a b sA sB -> Feed c -> sD -> Maybe sC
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

Today's list request, `ListConstriction`, describes the new list position by
position. That is enough to say what the list should be, and `fits` only needs
that. It is not enough to edit source well: asking `[a, b, c]` to become
`[a, c]` reads as "change `b` into `c`, then drop the last element", so the
engine rewrites `b`'s expression to look like `c` and throws `c`'s own
expression away.

The proposal has two request types for a list:

| Type | Identifies an element by | Use it when |
| --- | --- | --- |
| `SimpleListConstriction s` | its position in the new list | the unravel keeps the list's shape, or only grows it at the end |
| `ListConstriction s` | its index in the old list | the unravel can move, delete or insert elements |

`SimpleListConstriction` is today's `ListConstriction` under a new name, with
no other change. The name `ListConstriction` goes to the new type.

```knot
data SimpleListConstriction s
    = AnyRemainder
    | ExactEnd
    | Prepend s (SimpleListConstriction s)

data Placed s = From Int s | New s
data ArrangedTail = ThenEnd | ThenRest

data ListConstriction s
    = Positional (SimpleListConstriction s)
    | Arranged (List (Placed s)) ArrangedTail
```

- `From i s` is the element that was at index `i`, now fitting `s`.
- `New s` is an element that did not exist.
- `ThenEnd` deletes every old element that no `From` names.
- `ThenRest` keeps every old element that no `From` names, in the old order,
  after the listed elements.
- An old index may appear in one `From` at most.
- `Positional r` is a request that names no origins. It means what `r` means
  today.

Examples on `[a, b, c]`:

| Gesture | Request |
| --- | --- |
| Delete `b` | `Arranged [From 0 any, From 2 any] ThenEnd` |
| Swap the first two | `Arranged [From 1 any, From 0 any] ThenRest` |
| Move `c` to the front | `Arranged [From 2 any] ThenRest` |
| Insert after `a` | `Arranged [From 0 any, New s] ThenRest` |
| Delete `b`, move `c` to the front and set its radius | `Arranged [From 2 (radius 6), From 0 any] ThenEnd` |
| Set the third element's radius | `Positional (Prepend any (Prepend any (Prepend (radius 6) AnyRemainder)))` |

`ListConstriction` is a `Constriction`:

- `fits` checks the result only. For `Arranged` with `ThenEnd`, the new list
  has one element per entry and each element fits its `s`. With `ThenRest`
  the listed entries are a prefix of the new list. `fits` cannot check where
  an element came from and does not need to.
- `materialize` returns `Nothing` for an `Arranged` request that has a
  `From` entry. `From 2 any` names an existing expression and not a value to
  write. So an arrangement snags where there is no list to rearrange, for
  example at a splice. An `Arranged` request of only `New` entries with
  `ThenEnd` materializes when every entry does. `Positional r` materializes as
  `r` does.

Conversions between the two types:

| From | To | Conversion |
| --- | --- | --- |
| `SimpleListConstriction` | `ListConstriction` | Wrap in `Positional`. Always succeeds and needs no list. |
| `Positional r` | `Arranged` | A helper that takes the old list: position `i` inside the old list becomes `From i s`, a position past its end becomes `New s`, `ExactEnd` becomes `ThenEnd`, `AnyRemainder` becomes `ThenRest`. An unravel that handles arrangements calls this first and then has one case to handle. |
| `ListConstriction` | `SimpleListConstriction` | Succeeds for `Positional r`, and for an `Arranged` request whose entries are `From 0`, `From 1`, ... in order with `New` entries only after them. Every other arrangement fails to convert, and the unravel snags: a function that keeps the list's shape cannot rearrange it. |

`Sensitivity (List T)` becomes `ListConstriction (Sensitivity T)`, so the
application can ask for moves and deletions. An unravel written for
`SimpleListConstriction` receives its request through the conversion above,
declared as a `FromSensitivity` instance. Both conversions narrow or keep the
request, so they obey the conversion law.

What each place does with an arrangement:

| Where | Behaviour |
| --- | --- |
| A list literal | The engine rebuilds the literal: each `From i s` keeps expression `i` and unravels `s` into it; each `New s` is created (with a lasher, §0); the engine removes the expressions that the request deletes. |
| `map` | `From i s` runs the callback's unravel on element `i` and passes `From i` on with the callback's answer. The arrangement of the input has the same shape. `New s` needs growth, so plain `map` snags and `growMap` creates from `default`. |
| `<>` | Split by old index: entries from the left list stay left. A `New` between the two goes to the side the unravel prefers, informed by pins. An entry that moves from one side to the other snags. |
| `filter` | `From i` maps back to the input index it came from. Deleting removes the input element. `New` snags: the unravel cannot know the element would pass. Elements that did not pass the filter keep their places. |
| `reverse` | `From i` maps to index `n - 1 - i`, and the order of the entries reverses. |
| A range or other computed list | Snags, as now. |

Decisions this proposal makes that are open to change:

- The powerful type has the short name. Most unravels in the Prelude are
  written against the simple type, so the rename touches each of them (167
  uses in 49 files on 2026-12-24).
- There is no entry that deletes one element. Deleting one element of a long
  list with `ThenRest` is not expressible; the request lists the survivors
  with `ThenEnd`. A `Drop Int` entry would fix that and can be added later.
- An old index appears once. Duplicating an element would need a decision on
  whether the engine copies the source expression.

Open questions:

- How the application identifies elements. The drawing app keys nodes by
  position today, so it has to send old indices from the scene it shows.
- An unravel sees indices of its own output. Through a pipeline such as
  `xs |> filter p |> map f`, each unravel rewrites the indices for its input.
  Whether every list unravel in the Prelude can do that needs a pass over
  them.
- `Map`: deleting or inserting a key is the same idea keyed by key instead of
  index. Decide lists first.
- Editor gestures: delete, reorder in the layers view, insert at a position.

Order to build it in: deletion on a list literal and through `map`, then
reordering in the layers view, then insertion.

### The proposal was built once and reverted

Pull request #142 built the proposal above: the two types, deletion,
reordering and insertion at a list literal and through `map`, `growMap`, `<>`,
`filter` and `reverse`, and a Delete command in the drawing app. It was merged
on 2026-12-25 and reverted the same day, because the open question in the next
section showed that the request type needs more thought. The pull request
holds the code, the specification text and corpus cases `200` to `303`.

What that build found, for whoever builds it again:

- **One unravel per list function.** Each list function had one `@unravel`,
  typed on `ListConstriction`, and converted a positional request with a
  Prelude helper. Two unravels per function were not needed.
- **The engine still knew the type by name.** It looked for an arrangement
  inside a request before it took the shortcut for a value that already fits,
  at a list literal, at `head : tail`, and in the unravels it generates for
  callbacks. The `alreadyFits` candidate in §0 removes the first of these.
- **A rearrangement of read-only source is a snag,** with no shortcut for a
  value that already fits. A request that changes nothing does take the
  shortcut.
- **Two arrangements of one literal** merge when they keep the same old
  elements in the same order, and conflict otherwise. A change by position
  from one use and a reorder from another use conflict by design. The use
  that wants its change to follow the element says so with `From i s`.
- **A repeated old index** is its own failure, an invalid arrangement, and
  not a snag.
- **A literal in a function body** is shared by every call. Deleting an
  element for one call fails validation, and deleting it for every call is
  accepted. A literal in a callback body takes no rearrangement.
- **Not solved:** passes and several candidate values, because the indices
  name the list before the edit; `take`, `drop`, `zipWith` and `concatMap`;
  makers for `New`; deleting every element of a list with no type annotation,
  which fails to type check instead of snagging.
- **Cost.** Drags in the drawing app took 1 to 3% longer and small benchmark
  edits about 10% longer. The causes were two more checked queries at each
  list literal and 48 more Prelude globals, which every edit pays for in
  session setup and linking.

### Open question, needs more thought: a list request that does not care which elements exist

The proposed `ListConstriction` cannot say "delete this element, and accept any
other change to the list". Nothing here is decided. Do not build the proposal
again, or add `Drop` or a new tail to it, until this question has an answer.

The case that raised it is a list literal in a function body that several
calls share:

```
row y = [circle 0 y, circle 10 y, circle 20 y]
scene = row 0 <> row 50
```

The scene shows six circles and the source holds three. The only edit that
deletes the middle circle of the first row removes `circle 10 y` from the
literal, and that also deletes the middle circle of the second row. The
drawing app of #142 sent
`Arranged [From 0 s, From 2 s, From 3 s, From 4 s, From 5 s] ThenEnd`. The
engine reran the program, found four circles where the request names five,
and reported `ValidationFailed`. A request that deletes the middle circle of
both rows is accepted.

`From i s` has two parts, and only one of them can be left open:

| Part | What it states | Can the request leave it open? |
| --- | --- | --- |
| `s` | the value of the element | Yes, with the "don't care" case of the element's constriction. |
| `From i` at a position | old element `i` exists in the new list, at this position | No. |

Neither tail leaves the unnamed elements open:

| Tail | What it states about old elements that no entry names |
| --- | --- |
| `ThenEnd` | The edit deletes them, and the new list has exactly as many elements as the request has entries. |
| `ThenRest` | The edit keeps them, after the entries, in their old order. |

Questions to answer before any change:

- **What the request states.** One reading is "old element 1 is gone and
  every other element is open". Another is "old element 1 is gone, the
  elements I name are kept, and the others are open". The first is `Drop 1`
  with a tail that accepts anything. The second needs entries that are open
  about existence.
- **How a list function splits an open request.** `<>` sends each list the
  entries whose old index came from it. An open tail has no index, so `<>`
  needs a way to decide which list receives it, and `map`, `filter` and
  `reverse` need an answer too.
- **How open requests converge.** Two calls of `row` send the same literal two
  requests. The engine of #142 merged them only when they keep the same old
  elements in the same order. An open request has to merge with a delete, or
  the second call's "anything" conflicts with the first call's delete.
- **What `fits` checks.** `fits` ignores indices and looks at the new list
  only. A request that is open about existence fits almost every list, so the
  check after the rerun no longer catches an edit that went wrong.
- **Whether the request type is the place for it.** The drawing app could
  send the exact request first and, when the engine refuses, ask for every
  element that shares the same source to be deleted, after telling the user
  how many other shapes go. That needs the app to know which output elements
  share a source element, and no change to the proposed `ListConstriction`.
- **How this meets the P0 work on pins.** A pin on part of a list says which
  elements an edit must leave alone, which is the opposite statement from the
  same kind of request. Design the two together.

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
mapping over a type's fields. Prefer Knot-authored definitions if the language gains it.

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
