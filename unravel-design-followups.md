<!-- 🧑🤖🤖🤖🤖🤖 -->
# Unravel design follow-ups

Updated 2026-11-26 · Open work only.

The design itself is in [unravel-design.md](unravel-design.md). What works
today, and what does not, is shown one case at a time by the
[unravelling stories](knotty-drawings/examples/unravel/); stories marked
`needs-work` are referred to below by file name.

The migration tracked here until 2026-11-16 is finished: constructor and
product rules run through the ordinary rule framework, materialization belongs
to `Constriction` instances, generated callbacks return ordinary `Maybe`
requests for one or several arguments, and `BodyRequest`, `#materialize` and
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
  in a definition marked `#belay`. An edit that would land there is a snag.
  Read-only source may read a value that is not read-only, and that value is
  edited.
- **A splice happens only where it is written**: at a literal, at a call
  whose rule answers `Splice`, or at a use of a `#splice` definition after a
  snag. A use is a call to it, or its name when it has no parameters. It must
  be written in source that can be edited, so a splice never bubbles.
- **A snag** (`Walker::snag`) goes back up one level at a time. Under a rule
  argument that is not pinned yet, that argument is pinned and the whole
  request is unravelled again, so its rule may send the request to another
  input. When the rule has nowhere else to send it, unravelling has failed at
  that call: a use of a `#splice` definition is replaced with its own
  request, and any other call has itself snagged, one level up.
- **A lash goes only right after a cleat**: `#cleat (e)`, `#cleat("name")`,
  a use of a definition marked `#cleat`, or `e |> cleat` from the Prelude.
  The request carries the lasher names it is willing to use, in order, and
  optionally patterns for cleat names (`SourceEditor::with_lashing`). When the unravel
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
- **A lasher's name** is `#lasher("name")`, or the function's own name. The
  drawing library names each setter after the property it sets
  (`"stroke.width"`), and the editor sends the property being edited.
- **A new list element** is written by a lasher that makes a value, if the
  request names one (`circle default default default`); otherwise as data.

### Known limits

- **A `#splice` value is replaced before its neighbours are tried.** It has
  no inputs, so a snag inside it has failed at that use. In `mix ten shared`
  with `ten` a `#splice` library value, `ten` is replaced; `shared` is not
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
  `set_fill` lashed onto a group answers a request for one child by changing
  them all. In the drawing library `group` is `#cleat("transform")` for this
  reason: only a request that asks for that name uses it.
- **`#cleat` with `#lasher` on one function is a checker warning**: each call
  a lash adds would itself be a cleat.
- **A splice needs a request that materializes.** A `Sensitivity` request
  with an open part materializes where the type of the value, or the type of
  every open part, has a `Default` instance (§2, "Materializing a request that leaves a part
  open"). A request that does not materialize has nothing to print, so the
  use has snagged, one level up. Not built: finding
  at check time that a `#splice` definition's type can never be printed.
- **A lasher whose `default` already is the request is written as
  `|> paint default`**, with the word `default` left in the source.
- **What a request says about lashing is set on the engine**
  (`set_lashing`), not passed with each request. The editor sets it before
  every edit.
- **A cleat or a `#splice` use inside a callback is not used.** Source there
  is pinned.
- **The lasher is written by editing text.** Whether parentheses are needed
  is decided from the neighbouring characters, and a new list element is
  added by cutting the text at `]`. The candidate is checked again, so a
  mistake is a refusal, not a wrong program. It should be a tree insertion
  followed by printing.
- **A maker argument the request does not set stays `default`** in the source.
- **Lashers whose arguments have no `Default` are skipped.** In the drawing
  library that leaves out the enum setters.
- **Belay is an unravel idea only.** Tangle shows and edits a belayed
  definition like any other.

### Not built

- **Double lashing.** A request for two properties at one cleat, each with
  its own lasher, wants `e |> outline 4 |> paint 9`. Refused today (corpus
  case 79). Needs a way to say which part of a request a lasher takes, so
  the rest can be offered to the next one.
- **Half lashing, half unravelling.** A request at one cleat where a lasher
  can take part and the rest can be edited inside the cleat wants
  `#cleat (shape 9) |> outline 4`. Refused today (corpus case 89; in case 78
  the outer cleat is passed over for the same reason). Needs the same thing:
  a lasher that is known to have taken part of the request.
  Both are refused for now to keep one rule: a lash takes everything that
  reaches the cleat, or it is not made. Supporting either is likely to bring
  more edge cases (the order of stacked lashers, what a shared value inside
  the cleat may do, which of several valid answers is chosen).
- "Always splice": replacing a `#splice` use without unravelling through it.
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

### Deferred: partial pins

Partial pins were built in
[pull request #202](https://github.com/minimapletinytools/knot/pull/202) and are
deferred: the pull request is not merged. It has the code, the measurements and the
discussion.

**The limitation without them.** A function with an unravel of its own cannot learn
which part of an input is stuck. It learns only that the whole input is. With a
read-only `k = 10` and `m = 3`, asked for `Vec 20 9 50`:

```knot
add a b = Vec (a.x + b.x) (a.y + b.y) (a.z + b.z)
program = add (Vec k 1 k) (Vec 2 m 5)      -- the edit: add (Vec k 6 k) (Vec 10 m 40)
```

If `add` has no attached unravel, the engine goes through its body and finds the edit.
Each of the three `+` has two inputs of its own, so a snag in one does not affect the
others.

If `add` has an attached `🧶add`, the engine makes one call for all three fields, and
refuses the edit:

1. `🧶add` requests `Vec 18 6 45` of the left input. The first `k` cannot become 18 and
   snags.
2. The constructor `Vec` has no other place to send that request, so the whole left
   input snags, and the engine pins all of it. The `1` is now pinned too.
3. `🧶add` runs again and requests `Vec 10 8 40` of the right input. `m` cannot become
   8 and snags. Both inputs are stuck.

A partial pin tells `🧶add` which fields are fixed: `pinned` is
`Vec (exactly 10) anything (exactly 10)` for the left input. `zipWith` and `map` have
the same limitation, because they divide a request over the elements of a list:
`zipWith (+) [k, 1, k] [2, m, 5]` asked for `[20, 9, 50]` is refused.

**Why it is deferred.** Partial pins gained 250 edits in 16,900 random programs with
many read-only values, of which the engine edits about 8,000.
The cost is a second search step, which makes a refused edit
about 20% slower, and a walk over the source that finds the fixed parts.

The paragraphs below on the spine of a list literal and on deletion describe the
list rearrangement of pull request #142, which was reverted (§6). Read them as notes on
that build.

**What the code does today.**

- A pin is an assignment of a value to a source node. Its key is
  `Identity { node, activation, projection, ty }` in
  `compiler/knot-workbench/src/traversal/solver_pins.rs`: the checked source
  node, the call activation it was reached in, and a projection path. There
  are three sources of pins: a value a pass decided (`Pins::assignments`), an
  input pinned after a snag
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

### Candidate, promising: pin read-only values from the start

The measurements below use the partial pins of pull request #202 (Deferred: partial
pins, above). Coarse pinning is what the engine does today: an input is pinned as a
whole or not at all.

An input is pinned for one of three reasons:

| Reason | When the engine knows it |
| --- | --- |
| it is read-only: it is written in belayed or library source, and so is everything it depends on | from the source, before it calls the first unravel |
| a pass decided every source value it depends on | after that pass |
| a request for it snagged | after that snag |

Outside the passes, the engine does not use the first reason. It sends a request to
a read-only value, which snags, and then calls the unravel again. The proposal
is to give `pinned` for the first reason in the first call.

| The input is | `pinned` |
| --- | --- |
| a read-only primitive | `exactly value` |
| a constructor application, a list, a tuple or a record | built from the pin of each part |
| a name | the pin of its definition |
| a function call where the function, its arguments and everything they use are read-only | `exactly value`. The engine has the value from running the program, so it does not have to know how the function works |
| any other function call | `anything` |

A read-only definition can use a value that can change. With a belayed
`xs = [p, 2]` and a `p` that can change, only the `2` and the length of `xs` are fixed.
The engine must therefore follow every name that a definition reaches, also through a
function, a lambda or an instance method of the entry file. A use marked `#splice`
or `#cleat` is not pinned: the engine can replace the first, and can write a lasher
after the second.

**Measured on 2026-12-30**, with a prototype and 16,900 random programs:

| The engine pins read-only values from the start, and uses | Lost edits | Gained edits |
| --- | --- | --- |
| coarse pinning only | 0 | 2 |
| coarse pinning, then partial pins | 0 | 253, against 250 without the change |

The change mostly saves attempts, because the engine finds the same pins later
through snags. It helps an edit that is close to a limit: 17 uses of a read-only `k`
exceed the limit of 16 snag pins today, and fit with the change. It is worth more if
the engine gives partial pins in every call: an edit of a belayed list of 2,000
elements then took 2.9 s in place of 11.3 s.

### Candidate, promising: partial snags

Partial snags need partial pins (above) to pass the stuck parts on to an unravel.

A snag is about the whole output of a call, so the engine pins the whole input
that the call is. That also pins the parts that could change. With a belayed `k = 7`:

```knot
zipWith (+) (zipWith (+) [k, k, k] [k, 5, k]) [1, k, 1]   -- request: exactly [22, 22, 22]
```

The inner `zipWith` returns `[14, 12, 14]`. Its first and last elements are stuck at
14, and its second becomes 15 if the `5` becomes `8`. The snag at the first element pins
all three, and the edit fails. Partial pins do not help: the inner list is a
function call, so its pin is `anything`.

A partial snag holds a `Sensitivity` of the output, in the same form as `pinned`:
`exactly` the current value for a part that is stuck, and `anything` for every other
part.

```knot
SnagIn (Sensitivity.List (Prepend (exactly 14) (Prepend anything (Prepend (exactly 14) AnyRemainder))))
```

The engine adds it to the pin of the input that the call is, and calls the unravel
above again. In the example the outer `zipWith` then sends the first and last
requests to its right input, where both `1`s become `8`, and the second to the inner
`zipWith`, where the `5` becomes `8`.

- `Snag` still means that the whole output is stuck. An unravel does not have to
  name parts.
- If the unravel above takes plain values, it cannot see the parts, and the
  engine pins the whole input.
- `Unravelled s` becomes `Unravelled out s`, so the signature of every unravel changes.
- A `do` block ends at the first snag. An unravel that names parts has to try each
  part and combine the answers itself.

**Measured on 2026-12-30**, with a prototype and 3,000 random programs with nested
calls. All rows pin read-only values from the start:

| The engine uses | Lost edits | Gained edits |
| --- | --- | --- |
| coarse pinning, then partial pins | 0 | 33 |
| coarse pinning, then partial pins and partial snags | 0 | 33 |
| partial pins in every call | 18 | 109 |
| partial pins and partial snags in every call | 15 | 123 |

In the first two rows both steps share one limit of 512 queries, and coarse pinning uses
most of it. A second measurement gave the step with partial pins limits of its own, of
the same size. It compares each variant with coarse pinning, then partial pins, under
the shared limits, on all 16,900 programs:

| The second step has its own limits, and uses | Lost edits | Gained edits, nested programs | Gained edits, other programs | Time of refused edits, other programs |
| --- | --- | --- | --- | --- |
| partial pins | 0 | 84 | 150 | 17% longer |
| partial pins and partial snags | 0 | 98 | 149 | 27% longer |

- Limits of its own for the second step give most of the gain, and need no change to the
  language.
- Partial snags add 13 edits to that. Most of them have the pattern of the example above:
  the inner list is stuck at one element, and the other input of the outer call is
  stuck at another.
- No limit that was tried, up to 4 times the size, finds the edit of the example without
  partial snags.
- Only `map` and `zipWith` returned partial snags in this measurement.

Partial snags therefore wait until programs need this pattern. The gain does not yet
pay for a change to the signature of every unravel.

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
  5 and snag early. This needs a request for "above 5" and a `combine` for it.

### Candidate: removing and replacing a lash

The engine can add a call to a pipeline with a lash. It cannot remove a call
from a pipeline, and it cannot swap one call for another.

```knot
program = #cleat (circle 120 80 30) |> set_stroke blue |> rotate 30

-- removing the stroke
program = #cleat (circle 120 80 30) |> rotate 30

-- replacing the stroke with a dash
program = #cleat (circle 120 80 30) |> set_dash 4 |> rotate 30
```

Replacing a lash is removing it and then lashing a different lasher at the
same cleat, so removal is the missing piece.

What works today:

| Request | Result |
| --- | --- |
| A different argument for a call that is already there, e.g. a red stroke | The engine unravels through `set_stroke` and writes `set_stroke red` |
| A value in place of the call, when the call's unravel returns `Splice` or its definition is `#splice` | The engine replaces the call and everything before it in the pipeline with a literal. `f |> g |> h` becomes `<literal> |> h`, so `f` is lost |
| A different call in the same place, e.g. `set_dash 4` in place of `set_stroke blue` | Not supported |
| No call in that place | Not supported |

Questions to answer before designing it:

- **How a request says "remove".** A constriction describes a value. Removing
  `set_stroke blue` asks for a node with no stroke, and a node with the
  default stroke fits that request as well. The request needs a way to ask for
  the call to go, or the engine needs to decide that a call whose result
  equals its last argument can go.
- **Which calls may be removed.** A candidate: only a call to a function
  marked `#lasher`, directly after a cleat, whose last argument has the type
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
  materialize :: s -> Maybe t -> Maybe t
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
  a record, a tuple, `Maybe`, `MaybeRequest`, a list of requests. Each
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
  generates (see Deferred: partial pins) needs a generated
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
- **A body literal is one source value for every call.** The pin of a literal
  ignores which call reached it (see "Converging requests inside one
  request"), so a check that opens bodies can use that pin.
- **Cost.** A chain of 15 functions that each call the next twice went from
  121 ms to about 5 s without a memo for the pass.

One option that keeps every answer that works today: unravel with calls
pinned as now, and open bodies only when that is refused. Not built.

### The same fork, still decided by fixed policy

- A reference to a top-level value always edits the definition, never the one
  use. Detaching one shape from a shared size needs the definition marked
  `#splice`, and then only happens on a snag.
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
- A pin belongs to a place in the source (`Walker::source_identity`). A source
  value that a pass changed is one place for every call if it reads no
  parameter of a function around it, so all calls of `scale n = 3 * n` share
  the pin of the `3`. `places.rs` finds the expressions that read no parameter.
  Every other expression is a place for each call: an expression that reads a
  parameter, a source value that a pass holds, and an expression on the way to
  a changed value. A parameter is not a place: its request goes to the argument
  of the call. Corpus cases 200 to 333 show this.
- If the passes fail, they are tried once deciding values in the other order.
- The requests for several outputs are branches of one edit. The engine settles
  them one after the other, then in the reverse order, and then runs the passes,
  where each pass starts from every request
  ([shared-input-solving.md](compiler/knot-workbench/shared-input-solving.md)).
- If both orders of the passes fail for several requests, they run again and hold
  the source values under every request that already fits before a pass visits
  any request (`Walker::kept_outputs`).
- Branch guards from every pass are kept to the end.

Open:

- **A value neither branch asks for.** `base * 2 + base` asked for 36 needs
  `base = 12`; left first gives 13, right first gives 16.
- **An unravel that must keep a value that it computes.** With `base = 2` and
  `size = base * 2`, the request `(9, 4)` for `(size + base, size)` ends in
  `ValidationFailed`. `base = 5` with `size = base * 0.8` fits it. The unravel of
  `+` keeps `size` at 4 and requests 5 for `base`, and that edit makes `size` 10.
  With a third term, `((size + base) + other, size)`, the passes find `other`.
- **A hold covers more source than the value depends on.** `hold_values` holds
  every field of a record where the program reads one field, and both branches of
  an `if`. A request that keeps `r.x` then prevents a change of `r.y`. A narrower
  hold finds some of these edits, and it changes or loses about 1 in 50 edits of
  a random set that the passes accept.
- **A hold does not follow a call.** `hold_values` holds no source value that
  only the body of a function, a `case`, a `let` or a record update reads. With
  `gap = 10`, `at b = P { x = gap, y = gap }`, `k = at True` and
  `width = gap * 20`, the requests `width = 220` and `k = exactly (P 10 10)` end
  in `ValidationFailed`, and `width = gap * 22` fits them. A hold that follows
  the bodies of functions and `let` finds this edit. Of 2,667 random requests
  for a tuple over programs with such expressions, it accepts 66 more, loses 10
  and changes 13; with `case` and record update, 93 more, 25 lost, 23 changed.
  A hold that follows them only in the last two orders is not measured.
- **Only two orders of the requests.** With `base = 10`, `result = base + 5` and
  `kept = base + 100`, the requests `result = 20`, `base = 11`, `kept = 110` fail
  because `base` is not first in the order of the caller or in its reverse.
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
- **A snag uses up queries.** Each snag in a pass runs the pass again, and all
  orders of an edit share one budget of 512 queries. Of 5,000 random programs,
  the engine loses 1 edit to this that it finds when a request that reaches a
  pinned value ends the order. About 1 in 100 refused requests reports
  `OutOfBudget` instead of the cause.
- **A lasher that takes nothing can stay when the request goes through a field.**
  `(shape x |> cleat).size + 5`, with `x` changed by another request, keeps
  `|> outline default` although `outline` changes nothing.
- **A held element holds its whole list.** When a request that names one value
  fits an expression, the pass holds the source values that the expression
  reads. For a name that a pattern takes from a list, a tuple or a record, the
  pass holds every part of that value. In
  `f n = let (a, b) = (3, n) in a * b`, a request that fits `a` also holds the
  argument of the call. (Corpus cases 256, 257 and 323 to 325.)
- **A snag pins an input for every call.** The engine keeps the pin of a snag
  by the place where the input is written, and by the pattern that names it and
  the name, also for an input that reads a parameter. The pin lasts for the rest of
  the order, so it also stands when a later pass changes the values that caused
  the snag. A pin for each call finds
  the edit of corpus case 355, but it loses more edits than it finds: on 1,200
  random programs with recursive functions it found 1 edit and lost 12, 10 of
  them with `OutOfBudget`.
- **A recursion over a long list of read-only elements runs out of queries.**
  In `go [k, k, ..] + 2` with `go (x : xs) = x + go xs` and `go` and `k`
  read-only, the engine follows the recursion to its end before it asks the 2.
  It finds the edit with 40 elements and reports `OutOfBudget` with 60. A `go`
  that can be edited has the same limit.
- **A pin on the way to a changed value.** A pass pins each expression on the
  way whose request now fits, also when a part of the expression is not decided.
  A later pass can change that part, and a request that then reaches the pin
  is a snag. With `w = 3` and `h = w + 1` in the body of `f n = h * n`,
  `(f 2, f 4)` asked for `(10, 40)` is refused. A pin on decided source values
  alone leads to `w = 4`, `h = w + 6`, `f 1` and `f 4`. With `w` and `h` at the
  top level, the pin keeps `h` at 5, and the engine finds `w = 4` and `f 8`.
  (Corpus case 238.)
- **Two literals in one expression of a shared body.** In `f n = (8 + 8) + n`,
  one call changes the first 8 and another call changes the second. The engine
  accepts the same program with `s = 8 + 8` at the top level, where the pin of
  `s` holds for both calls. A pin of `8 + 8` for every call loses other edits:
  the engine counts a call as pinned when its arguments are pinned, so a pinned
  argument hides the literals in the body of the called function. (Corpus cases
  328 to 330.)
- **A top-level value that a recursion counts down by.** For
  `y i = if i == 0 then 10 else y (i - one) + gap i`, the pass holds `one` for
  every call, counts each deeper `y (i - one)` as pinned, and never reaches the
  10. With the literal 1 in the body, the pass holds it for one call. (Corpus
  case 322.)
- **A literal in an instance method.** The checker records two expressions at
  the span of a method body. `source_identity` then finds no single node, and
  the engine ends the passes. (Corpus case 326.)
- **An answer that no request leads to.** The engine takes each new value from
  one request and tries two orders, so it misses a value that fits all the
  requests together. (Corpus cases 208, 211, 288 and 298.)
- **A lash at a cleat in a shared body.** A lash for one call takes the
  requests that the other calls send through the same cleat. (Corpus case 300.)
- **An accepted edit can be larger than needed.** The first value that a pass
  gives a shared literal holds for every call, and later passes change other
  values to fit it. `f n m = 7 * m + 5 * n` with `(f (f 7 7) 1 + 4, f 4 6 + 4)`
  asked for `(503, 78)` needs only `9 * m`. The engine sets the 7 to 79 and
  changes three more literals. (Corpus case 331.)
- **The passes can reach the query budget.** A pin that holds for every call
  lets an order go on where it would otherwise end in a conflict. An edit that
  only the second order finds is then lost if the first order uses up the
  budget of 512 queries.
- **An order can reach a program that does not end.** For
  `y i = if i == 0 then 4 else gap i + y (i - 1)`, one order can set the 3 of
  `y 3` to -3. All evaluations of an edit share one allowance of steps and one
  runtime session. The recursion uses up both, so the engine cannot try the
  other order, also when that order finds an edit. (Corpus cases 332 and 333.)
- **To consider: a runtime session and an allowance of steps for each order.**
  The second order can then run after the first order reaches a program that
  does not end. In 6,000 random recursions beside other uses of their step
  function, the shared pin of a changed value lost 18 edits for this reason, of
  2,683 that the engine accepted without it. The cost falls on an edit that uses
  up the allowance and still fails: it can take about twice as long. This is an
  estimate. Measure the time of such edits before the change is accepted. A
  query budget for each order is a separate choice: 11 other edits end at the
  budget of 512 queries, and all 11 succeed with 1,500.
- **A record with a pinned field, as an input of an unravel.** An unravel that
  takes the whole record cannot see a pin on one field, so the engine refuses
  the call (`reject_partial_solver_pin`). The refusal applies to a top-level
  record. A record literal in a function body has no such refusal in a later
  pass: the engine keeps the mark for a partly pinned value by the call that
  reached it, because the mark only refuses edits and the pins of the fields
  hold without it. (Corpus cases 302 and 303.)
- **Only two orders.** When only the middle one of three calls leads to a
  value of the shared literal that all three can fit, neither order decides
  the literal first. (Corpus case 208.)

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

`Sensitivity a` is a data family of the Prelude
([unravel-design.md](unravel-design.md) §5, language-spec-notes.md §5.8). The
Prelude declares the instances for the built-in types, every ADT or record
has an instance that the compiler generates, and every instance has a
`Constriction` instance. The Prelude declares the two conversions between
`Maybe T` and `Sensitivity T` for the built-in types and for its own data
types, and a module declares them for its own data types ("The conversions between `Maybe T` and
`Sensitivity T`" below). `corpus/sensitivity` holds the cases.

The engine splits a `Sensitivity` request that reaches a written-out value
into the requests for the parts of the value (unravel-design.md §5,
"Written-out values"):

- `Walker::select_split_rule`
  (`compiler/knot-workbench/src/traversal/whole_values.rs`) handles a
  constructor application, a tuple and a list, in source and in the body of a
  callback. It finds the constructor of the generated instance through
  `Walker::find_declaration` and writes a field rule that sends the request of
  each field to the argument of that field. The rule answers `Splice` for a
  request that names another constructor. A request `Maybe T` that a program
  sends goes through the same rule, which matches `sensitivityOf request`:
  the instance `ToSensitivity (Maybe a) a` makes the same conversion.
- `Walker::select_record_rule` (`traversal/records.rs`) handles any other
  request that is a record with the field names of the value, one field for
  one field. The engine calls it after `select_split_rule`, because
  `Sensitivity P` of a record type `P` is itself a record with the field names
  of `P`.
- `Walker::default_product_rule` (`traversal/products.rs`) takes a tuple of
  one request for each element, with no conversion.
- `Walker::list_sensitivity` unwraps `Sensitivity.List` at a list literal or
  a `:`, and `route_constructor` continues with the `ListConstriction` inside
  it, also on the route that `with_list_routes` enables.
- `Any` fits every value, so the check of `fits` at the site of the request
  ends the unravel there with no edit.

`compiler/knot-workbench/tests/sensitivity_requests.rs` holds the cases.

Limits of the engine's use:

- A pass holds the source values of an expression that fits its request for
  three requests: one that names one whole value (`Site::whole`, below), a
  `Just` of `Maybe`, and the `Sensitivity` request of `Int`, `Integer`,
  `Float`, `String` or `()` that holds `Just value`
  (`Walker::names_one_value` in `traversal/mod.rs`). The unravels of the
  Prelude for arithmetic return the third for an input that keeps its value. If
  a pass held the source values for every request that fits, the request
  `(Nothing, Just 300)` could not change a value that the first element reads. A
  pass holds nothing for another `Sensitivity` request of a data type, a list or
  a tuple, also where only one value fits the request.
- A held value stays the same for the rest of the pass, also where another
  part of the request needs it to change. An edit can therefore fail although
  the program has values that fit the whole request. With `a = -3` and
  `b = 1`, the request for `(4, 8)` of `(a + b, const b a)` ends in
  `ValidationFailed`, and `a = -4`, `b = 8` fit it. The result is the same
  for the `Maybe` request and for the `Sensitivity` request.
- A constructor that has a rule registered with
  `SourceEditor::with_constructor_rules` uses only those rules: a
  `Sensitivity` request that none of them takes is unsupported there.

#### Requests for exactly one value

The engine makes a request for exactly one value for a pinned input
(`retain_argument_pins`), for a source value that a pass decided
(`pin_solutions`) and for a computed value with one part changed
(`lift_projection`, `computed_projection`). `Walker::exact_request` and `Walker::exact_type`
(`traversal/whole_values.rs`) choose the request from the type of the value:

| Type of the value | Request |
| --- | --- |
| a type with a `Sensitivity` instance, with or without an `Eq` instance | `exactly value` |
| any other with an `Eq` instance: a tuple of four elements or more, a data type that holds one | `value`, through `Eq t => Constriction t t` |
| any other: a function, a data type that holds one | none |

In the last row a pinned input keeps the source that it reads
(`pin_source_dependencies`). A changed part of a computed value of
such a type is an unsupported edit, and the message names the type and the
reason.

`Site::whole` records that a request names one whole value. The parts of a
`Maybe` request, which name whole values too, have it as well. A `Sensitivity`
request that has it differs from any other `Sensitivity` request in three
ways:

| Expression | The request names one whole value | Any other request |
| --- | --- | --- |
| a list with more elements than the request | the engine writes `[]` over the rest of the list | the unravel of `:` snags |
| a part of a computed value | the request for the computed value names the current value of every other part | the request for the computed value leaves every other part open |
| an expression that fits its request during a pass | the pass holds its source values | the pass holds them for a scalar |

- An unravel that takes `Maybe T` for a data type `T` of a program takes the
  request of a whole expression as it is. It takes the engine's request for a
  field, an element or a computed value after the conversion that the program
  declares, `FromSensitivity (Maybe T) T`. Without the instance the edit is
  unsupported, and the message names it. When only the second attempt of the
  engine, one value at a time, reaches the unravel, the edit reports the error
  of the first attempt instead.
- No program can declare that conversion for a type with no `Sensitivity`
  instance. The engine sends an unravel that takes `Maybe` of such a type
  `Just` of the plain value (`Walker::names_plain_value`).
- The engine converts a program's `Maybe` request to `Sensitivity` requests
  where it splits the request: at a tuple, a list, a record or another
  constructor, and at a part of a computed value. An unravel that takes
  `Sensitivity T`, or any request, needs no conversion there. The engine
  selects it before an unravel that takes `Maybe T`, also where the annotation
  of the `Maybe` unravel comes first. With `g v w = v + w`, `a = 3`, `b = 4`,
  an unravel on `Maybe Int` that changes `v`, and after it one on
  `Sensitivity Int` that changes `w`, the request `Just 20` for `g a b` gives
  `a = (16)`, and the request `Just (20, 1)` for `(g a b, 1)` gives `b = (17)`.
- `exactly value` compares every field of a value, also a field that a
  hand-written `Eq` instance ignores. A pin therefore evaluates such
  a field, and the edit fails if the field is undefined or infinite. The edit
  also fails if it changes the field: with a pin on `b = C 1 a`, no edit can
  change `a`, although `==` of `C` ignores the second field.
- A program that sends a plain value as a request replaces the whole
  expression with it. The engine splits only its own plain values.
- `compiler/knot-workbench/tests/whole_values.rs` holds the cases.

The compiler generates the instance of a data type when a program first needs
it, and no module's declarations hold one:

- `compiler/knot-canonical/src/derived.rs` finds, for each module, the data
  types that have an instance and the reason for each one that has none. It
  writes the three declarations of one type when something asks for them: the
  `data instance`, the `Constriction` instance and the `Sensitive` instance.
- `compiler/knot-checker/src/request.rs` reads from those declarations what a
  module's check needs at the first use: the scheme of a constructor, the
  constructors that a `case` must cover, and the class instance. The instance
  of a record type is a record. A record is a few names and types, so each
  module's table of records holds the ones in scope from the start, and the
  engine finds them there as it finds a declared record.
- A checked program names the instances that it needs at run time. Lowering
  checks the three declarations of each as a program of their own, a unit, and
  adds it to the linked program. A module's checked program keeps its units,
  so a module that is not checked again makes none of them again. The linker
  hands lowering the units of the modules it has linked, so a query that was
  checked before an edit of a body gets the unit of the module as it is now.
- A unit numbers its nodes from a range above the nodes of its module. The
  size of the range comes from the constructors and fields of the data type,
  so a type of any size has a unit.
- The engine looks a generated constructor or dictionary up through
  `Walker::find_declaration` in `compiler/knot-workbench/src/traversal/mod.rs`,
  which reads the unit after the programs of the modules.

Order to build it in:

1. Data families in the language, as a general mechanism. Built.
2. The family in the Prelude, the instances for built-in types, and their
   `Constriction` instances. Built.
3. The generated instance for an ADT or record, and its `Constriction`
   instance. Built.
4. The engine splits a `Sensitivity` request at a written-out value. Built.
5. The unravels of the Prelude's first-order functions take `Sensitivity`
   requests. Built: see "The Prelude's unravels" below.
6. The declared conversions of requests, and the engine's use of them at a
   first-order call. Built: see "Conversions of requests" below.
7. `exactly` and `anything`, and unravels that read no request with
   `materialize`. Built: see "Reading and building a request for any type"
   below.
8. `materialize` takes the current value, keeps each part of it that the
   request leaves open, and starts from `default` where there is no current
   value. Built: see "Materializing a request that leaves a part
   open" below.
9. The rest of the port, under "Still to do" below.

Limits of what is built:

- What a program pays, measured with `knot-bench --quick` on 2026-12-26
  (medians of three interleaved runs) against the build without the family:
  loading, checking and linking `example-drawing`, whose library modules
  declare 48 data types and which names no instance, take 6.4 ms and 1.4 ms
  in both builds. Each instance that a program names adds about 0.08 ms to
  linking: 1.5 ms with one, 1.7 ms with four, 3.7 ms with the 28 of `Types`.
  With the family alone, the first edit of a program was 0 to 8% slower
  than without it and a steady edit 0 to 5% (`small/lash`: 13% and 7%). A
  build that has the family and generates no instance at all showed the
  same figures, so they were not the cost of generating instances. A
  sampling profile gave the cause: each check of a module copied the
  Prelude's instance table three times and its scheme environment once, and
  built the Prelude's constructor and kind tables again, so a check cost
  more when the family made those tables larger. One check of the module of
  `small/lash` took 148 µs without the family and 167 µs with it. A check
  now reads the Prelude's tables in place (`InstanceTable::over`,
  `SchemeEnv::over`) and that check takes 93 µs; a check of a module with
  one binding went from 36 µs to 5 µs. Against the build without the
  family, the first edit of a program is now 13% faster to 2% slower and a
  steady edit 7% faster to 1% slower (`small/lash`: 6% and 1% faster).
- A module that is checked again makes the instances of all its data types
  again when a program needs them, also those of the types that did not
  change.
- An instance that a request to the engine is the first to need is lowered
  again for each query that names it, from the unit that the module keeps.
  `small/request` took 1.7 ms for the first request and 0.9 ms for a later
  one while the engine replaced the whole expression. The engine now
  unravels that request through four constructor applications to the
  definition of `radius`, with 38 queries where the replacement took 9, and
  `small/request` takes 3.2 ms for the first request and 1.7 ms for a later
  one (`knot-bench --quick`, medians of three interleaved runs).
- A generated instance has no `Eq` or `Show` instance, and no `alreadyFits`
  (§0).
- A tuple of four or more, and every type with a field of one, has no
  instance.
- **An unravel that adds or removes an entry of a `Map`.** A request for a value
  at a key that the map does not have is a snag, and so is one for another
  number of entries. Adding an entry needs a choice between the places that can
  hold it, such as the list of `Map.fromList`.
- **A renamed key that moves past another key.** The unravels pair entries by
  position. For `Map.fromList [("a", 1), ("b", 2)]`, the request
  `[("b", 2), ("z", 1)]` changes both pairs, although renaming `"a"` to `"z"`
  is enough. The engine refuses the edit where the two values are computed
  from each other. Pairing the entries whose key stays first would fix this.
- **Unravels for `sum` and `traverse` of a `Map`.** They have none, and a
  request for their result is refused. `foldr` and `foldrWithKey` have none
  either, but the engine follows a request through their code.
- **A `Map` written into source.** The engine has no source text for a new map,
  so an edit that adds a map to a list or a constructor fails, and `#splice`
  on a map is a snag. `Map.fromList` of the pairs would be the text.
- **An error message for a `Map` with values that have no `Sensitivity`**, such
  as a tuple of four. The engine reports a `RegistrationError` with the name of
  the missing instance.
- **`Keyed` for a type of the program.** The compiler reads the instances of
  library modules only. An instance for a type of the program would give it a
  request for its list of pairs, and the program would have to keep the laws
  of the class.

### A check of a pinned value only where the edit can change it (to investigate, not built)

An unravel cannot choose a new value for a pinned input. After the
edit the engine also checks that the value of the input fits the request for
exactly the old value:

| Value | Records the request | Checks it on the edited source |
| --- | --- | --- |
| a pinned argument | `retain_argument_pins` | `validate_obligations` |
| a source value that a pass decided | `pin_solutions` | `validate_obligations` |

The check is necessary because the engine can compute a pinned value from
source that is not pinned. With `base = 2`, a pin on `size = base * 2`, and
`out = size + base`, the request `out = 9` makes the unravel of `+` keep `size`
at 4 and request 5 for `base`. The edit `base = 5` makes `size` 10, so the
engine rejects the edit.

The idea is to skip the check where the edit changes nothing that the pinned
value depends on. This saves the evaluation of the value after the edit. An
undefined or infinite field of a pinned value would then fail only an edit that
reaches a dependency of the value. For a value that a pass decided, the engine
must also stop evaluating the whole value when it makes the pin:
`pin_solutions` checks that the value fits its own request before the engine
knows what the rest of the edit changes.

To find out:

- Does the engine have a dependency relation that never misses a dependency?
  The nearest are `pin_source_dependencies` (`traversal/source_pins.rs`) and
  `Probes::dependency_globals` (`traversal/probe/dependencies.rs`). The engine
  must check the value wherever the relation is unsure.
- How much time does the check take? Measure this before building anything.

The check has these limits, with or without the idea:

- The request `exactly value` compares every field, so a value that changed
  does not fit, and an unravel that computed with the old value stays right.
  The one exception is the sign of zero: `0.0` and `-0.0` are equal.
- The engine compares a value of a type with no `Sensitivity` instance with
  `==` of the type, where `0.0` and `-0.0` are equal too. A hand-written `Eq`
  instance that ignores a field lets that field change under the pin. If an
  unravel computed with the old value of the field, the check of the output
  rejects a wrong result.

### The Prelude's unravels

`Sensitivity` is the one request vocabulary (unravel-design.md §5). Each
function of the Prelude has one unravel, and no unravel of the Prelude takes
or returns a `Maybe` request. The section "Default unravelers" of
`Prelude.knot` holds them,
[default-unravelers.md](compiler/knot-workbench/default-unravelers.md) lists
the request types of each, and
`compiler/knot-workbench/tests/sensitivity_unravels.rs` and
`default_unravelers.rs` hold the cases.

| Unravels | Request that each takes | Requests that each returns |
| --- | --- | --- |
| `+`, `-`, `*`, `/`, `negate` at `Float`; `<>` at `String`; `not` | `Sensitivity` of the one type | `Sensitivity` of the same type for each input |
| `+`, `-`, `*`, `negate` at `Int` and `Integer`, which share one unravel each | `Sensitivity a` | `Sensitivity a` for each input |
| `fromIntegral`, `fromInteger`, `toInteger` | `Sensitivity` of the output type | `Sensitivity` of the input type |
| `id` | any `s` | `s` |
| `fst`, `snd`, `const` | any `s` | `s` for the value that the function returns, `Sensitivity b` for the other |
| `++` and `<>` at `List`, `reverse`, `filter`, `map`, `concatMap`, `zipWith` | `ListConstriction s` for any `s` | `ListConstriction` of `s`, of `MaybeRequest s`, or of the request that the callback's unravel returns |
| `take`, `drop` | `ListConstriction s` for any `s` | `Sensitivity Int` for the count, and the list request |
| `🧶cons`, which no function lists | `ListConstriction (Sensitivity a)` | `Sensitivity a` for the head, `ListConstriction (Sensitivity a)` for the tail |

- An unravel for one type matches the constructor of the request and builds
  its answer with the same constructor: `negate` and `fromInteger` at
  `Float`, and `not`.
- An unravel for every type reads and builds through the conversions with
  `Maybe a` ("Reading and building a request for any type" below).
  `unravelUnary` and `unravelBinary` do so for every scalar unravel that
  solves for an input, and `🧶fromIntegral` for every pair of types.
- `🧶fst`, `🧶snd`, `🧶const`, `🧶take`, `🧶drop` and `🧶cons` return the
  request that every value fits for an input that they leave alone. The
  three for a value of any type `b` build it with `anything`, so their
  signatures state `Sensitive b`. The unravel does not register for a type
  that has no `Sensitivity` instance, such as a tuple of four, and the message
  names the `Sensitive` instance. The value fits that request, so the engine visits nothing
  below it.
- No unravel reads a request with `materialize`.
- No unravel of the Prelude takes a `Maybe` request, so at a call of one of
  these functions the engine converts a `Maybe` request once through
  `ToSensitivity (Maybe a) a`, which costs two or three queries. The unravel
  returns `Sensitivity` requests for the inputs. For an unravel of a module
  that takes `Maybe T`, the engine converts the `Sensitivity T` request that
  an unravel of the Prelude returns through `FromSensitivity (Maybe T) T`.
- A program that needs the value that a request names for an input with no
  pin calls `materialize request (Just current)`, as `DrawingUnravel.knot`
  does for a new circle.

What stays a `Maybe` in the Prelude:

| Name | Use of `Maybe` | Decision that it waits for |
| --- | --- | --- |
| `instance Constriction (Maybe t) t` | the request type `Maybe t` itself | none: a program sends and takes `Maybe` requests in its own unravels (unravel-design.md §7) |

Limits, which come from one fact: `Sensitivity a` has no constructor while
`a` is a type variable.

- An unravel builds a request for a value of a type `a` only where `a` has a
  `Sensitive` instance, which every type with a `Sensitivity` instance has.
  A signature that is generic in `a` states `Sensitive a`. `reverse` and `drop` serve lists
  of every element type and ask nothing of some elements, so they answer
  with `NoRequest` for those and cannot answer with `Sensitivity (List a)`.
  The engine and the generic `🧶appendList` take the
  `ListConstriction (MaybeRequest (Sensitivity a))` that they give. For an
  unravel that takes only `Sensitivity (List a)`, a `ToSensitivity` instance
  of the Prelude converts it. The engine
  opens a `JustRequest` before it visits an element
  (`Walker::run_maybe_request`), so the element's own unravel takes the `Sensitivity a` inside.
- `🧶fromIntegral` has the contexts `FromSensitivity (Maybe b) b` and
  `Sensitive a`. `Ratio a` has both instances, so a call of `fromIntegral` that returns a `Ratio Int` takes a request of
  either type.
- A signature of a library module dropped a context such as
  `Constriction (Sensitivity a) a`, whose argument is not a type variable: the
  definition took the dictionary and a call from another module passed none.
  `constraint_args` in `compiler/knot-checker/src/sig.rs` now builds such an
  argument. `🧶cons` has such a context.

What one unravel for each function costs, measured on 2026-12-27 with
`knot-bench --quick --no-ghc` against the build in which each scalar function
had a second unravel for `Maybe` requests (five interleaved runs, medians,
load average between 1.8 and 5.8):

| Rows | Queries of a steady edit | Steady edit |
| --- | --- | --- |
| every `drawing/*` and `scale/*` row, `fair/literal` | the same | within the spread of the runs |
| `fair/map-element` | 242 to 232 | within the spread of the runs |
| `small/literal-float`, `small/text`, `small/snag-reroute` | 3 more (14 to 17, 14 to 17, 15 to 18) | 0.91 to 1.03 ms, 0.87 to 0.98 ms, 1.37 to 1.62 ms |
| `small/converging` | 83 to 96 | 3.45 to 3.94 ms |
| `small/map-element` | 44 to 43 | 2.37 to 2.36 ms |
| the other `small/*` rows | the same | within the spread of the runs |

- The rows with more queries send a `Maybe` request to a call of `+`, `*` or
  `<>` at the top of a definition, and the engine converts the request there.
  `small/converging` has four such calls over its passes.
- The rows with fewer queries have a callback. The companion of a callback
  returns `Sensitivity` requests, and the unravel of `+` in the body takes
  them with no conversion.
- The drawing rows reach the Prelude's scalar unravels through callbacks
  only, so no drawing row makes a conversion that it did not make before.
- The check of the libraries, which a process runs once, takes 10.56 ms where
  it took 9.94 ms, and a new editor 15.65 ms where it took 14.74 ms. The
  Prelude's ten instances for `Bool`, `Ordering`, `Maybe a`, `Either e a` and
  `Ratio a` and the contexts of the generic unravels are in that difference.

### The drawing library and the app

The unravels of `knotty-drawings/DrawingUnravel.knot` take `Sensitivity Node`
or `Sensitivity Container`, and return `Sensitivity` requests for their inputs.
The app sends `Sensitivity Types.Container` for an edit of the drawing, and
`Sensitivity Float` or `Sensitivity Int` for a whip.

| Declared in `knotty-drawings` | Why the generated types do not replace it |
| --- | --- |
| `ShapeAdditions`, which wraps a `ListConstriction (Sensitivity Node)` | its `materialize` builds a shape with the default style, and only from finite coordinates and a positive size. `fits` is that of the list request |
| `anyFill`, `openFill` and the same two for each record type | `anything` is `Any` for a record type, and a record update or a field access of `Any` stops with a run-time error |
| `FromSensitivity (Maybe T) T` for `Color`, `Paint`, `FillRule`, `LineCap`, `LineJoin`, `TextAnchor`, `DominantBaseline`, `TransformOp`, `PathCommand`, `ViewBox` | the compiler generates no such instance. `merge` and `🧶hsl` read the value that a request names with it, and the engine calls it where an unravel of a drawing takes `Maybe T` |

- `merge` returns `Nothing` for two requests that are not open where one of
  them fixes only a part of the value. The combination of two `Sensitivity`
  requests in the note below would accept such a pair.
- The library registers no unravel for a constructor of `Types.knot`. The engine
  splits a `Sensitivity Node` at a node that is written with its constructors.
- An unravel of a drawing that takes `ListConstriction (Maybe T)`, such as one
  for a function that returns the list of `set_transform`, fails with `no
  compatible unravel annotation`: the engine converts the request of a value
  and not the requests inside a `ListConstriction`. Such an unravel takes
  `ListConstriction (Sensitivity T)`.
- A drawing that declares its own `FromSensitivity (Maybe T) T` for a type in
  the table is refused with `DuplicateInstance`.
- `Node` has no `Eq` instance. A request `Maybe Node` of a program is
  unsupported, and the message names the instance. The engine's own requests
  for a node need none ("Requests for exactly one value" above).

Measured with `knot-bench --quick --no-ghc` on 2026-12-28 against the build in
which the library declared its own request types (medians of five interleaved
runs, on a machine with a one-minute load average between 1.3 and 3.7):

| Measure | Hand-written request types | `Sensitivity` |
| --- | --- | --- |
| `example-drawing`, link | 1.59 ms | 5.07 ms |
| `makers-fair`, link | 1.43 ms | 4.75 ms |
| `drawing/literal-float`, a steady edit | 8.01 ms, 78 queries | 7.93 ms, 70 queries |
| `drawing/colour`, a steady edit | 6.40 ms, 82 queries | 6.08 ms, 74 queries |
| `fair/map-element`, a steady edit | 14.53 ms, 217 queries | 11.99 ms, 203 queries |
| `scale/mapped-drag@200`, a steady edit | 5.72 ms, 91 queries | 5.02 ms, 79 queries |

- `Types.knot` has 27 generated units that the library names. The first link of
  a load checks and lowers them, and a fresh load of a drawing takes about 3.4
  to 4.5 ms longer. Most of that is type checking, whose result later links
  reuse: a source edit that reuses the libraries takes about 0.5 ms longer.
- The mapped rows are faster because `Probes::dependency_globals` walks no
  library code. With that walk, the build with `Sensitivity` took 16.98 ms for
  `fair/map-element`.

### Reading and building a request for any type

The class `Sensitive` of the Prelude builds a `Sensitivity` request for a
value of any type:

```knot
class Sensitive a where
  anything :: Sensitivity a
  exactly :: a -> Sensitivity a
```

| Name | Type | Returns |
| --- | --- | --- |
| `exactly` | `Sensitive a => a -> Sensitivity a` | the request that only this value fits |
| `anything` | `Sensitive a => Sensitivity a` | the request that every value fits |
| `sensitivityOf` | `Sensitive a => Maybe a -> Sensitivity a` | `exactly` for a `Just`, `anything` for `Nothing` |
| `sensitivityWanted` | `FromSensitivity (Maybe a) a => Sensitivity a -> Maybe (Maybe a)` | `fromSensitivity` at the request type `Maybe a` |

Every type with a `Sensitivity` instance has a `Sensitive` instance:

| Type | Who declares the instance | `anything` | `exactly` |
| --- | --- | --- | --- |
| `Int`, `Integer`, `Float`, `String`, `()` | `Prelude.knot` | `Sensitivity.Float Nothing` | `Sensitivity.Float (Just v)` |
| `List a` | `Prelude.knot` | `Sensitivity.List AnyRemainder` | the request `exactly` of each element, then `ExactEnd` |
| `(a, b)`, `(a, b, c)` | `Prelude.knot` | `Sensitivity.Tuple2.Any` | `Sensitivity.Tuple2.Tuple2 (exactly x) (exactly y)` |
| a data type `T` of a module `M` or of the Prelude | the compiler | `Sensitivity.M.T.Any` | `Sensitivity.M.T.C (exactly x) (exactly y)` for the value `C x y` |

- The generated instance is the third declaration of the unit of the type
  (`compiler/knot-canonical/src/derived.rs`), so a program that calls neither
  method makes no unit for them. The context of the instance holds `Sensitive
  a` for each type parameter that a field mentions.
- `RequestScope::sensitive_instance` (`compiler/knot-checker/src/request.rs`)
  returns the instance to the checker, which reads the instance table first.
- A module that declares an instance of `Sensitive` gets the error
  `ReservedInstance` (case 63).
- `exactly` or `anything` at a data type whose own declaration rules the
  `Sensitivity` instance out is the error `NoDerivedInstance`, which gives the
  reason down to the field that no instance can hold. At a tuple of four
  elements or more it is `NoInstance` (case 62).
- A generic signature whose function calls `exactly` or `anything` at `a`
  states `Sensitive a`. The context `ToSensitivity (Maybe a) a` does not give
  it (case 83).
- A number literal under `exactly` takes its default type: `pick_default`
  (`compiler/knot-checker/src/solve.rs`) counts `Sensitive` as a standard
  class (case 64). The `Constriction` instance of a tuple has `Sensitive` of
  each element in its context, so without this rule `fits
  Sensitivity.Tuple2.Any (1, 2)` would be ambiguous.
- The laws are `fits (exactly v) v`, `fits (exactly v) w` is `False` for a `w`
  that differs from `v`, and `fits anything v`. Case 84 checks them for each
  kind of type.

### The conversions between `Maybe T` and `Sensitivity T`

One instance of the Prelude converts a `Maybe T` request for every type `T`
with a `Sensitivity` instance:

```knot
instance Sensitive a => ToSensitivity (Maybe a) a where
  toSensitivity wanted = Just (sensitivityOf wanted)
```

The other direction, `FromSensitivity (Maybe T) T`, has one instance for each
type:

| Type | Who declares the instance | Context |
| --- | --- | --- |
| `Int`, `Integer`, `Float`, `String`, `()`, `Bool`, `Ordering` | `Prelude.knot` | none |
| `List a`, `Maybe a`, `Either e a`, `Ratio a`, `(a, b)`, `(a, b, c)` | `Prelude.knot` | the same class at each parameter |
| a data type of a module | the module, where it wants the instance | what the module writes |

| Request | `fromSensitivity` |
| --- | --- |
| a scalar request `Sensitivity.Float wanted` | `Just wanted` |
| `Sensitivity.List AnyRemainder` | `Just Nothing` |
| a list request of exact elements that ends with `ExactEnd` | `Just (Just values)` |
| any other list request | `Nothing` |
| `Sensitivity.Tuple2.Any` | `Just Nothing` |
| a tuple request whose every part converts to `Just (Just x)` | `Just (Just v)`, with `v` the tuple of those values |
| a tuple request whose every part converts to `Just Nothing` | `Just Nothing`: the request accepts every value, as `Any` does |
| any other tuple request | `Nothing` |

A module writes the instance of a data type with the constructors of the
generated `Sensitivity` instance (cases 73 and 74):

```knot
instance FromSensitivity (Maybe Shape) Shape where
  fromSensitivity request = case request of
    Sensitivity.Main.Shape.Any -> Just Nothing
    Sensitivity.Main.Shape.Circle x r -> case (sensitivityWanted x, sensitivityWanted r) of
      (Just (Just a), Just (Just b)) -> Just (Just (Circle a b))
      _ -> Nothing
```

`laws` in `corpus/sensitivity` cases 73 to 75 checks for a value of each kind
of type that `fromSensitivity (exactly v) == Just (Just v)` and
`fromSensitivity anything == Just Nothing`. A request that fixes one part and
leaves another open converts to `Nothing`, which is a snag at a call.

How the compiler treats the two classes:

- The checker resolves an instance of either class from the instance table,
  as it resolves an instance of any class with two parameters. A unit of a
  data type holds no conversion (`compiler/knot-canonical/src/derived.rs`,
  `compiler/knot-checker/src/request.rs`).
- `build_instance_table` reports two instances that overlap as
  `DuplicateInstance`:

  | Instance that a module declares | Result |
  | --- | --- |
  | `ToSensitivity (Maybe Shape) Shape`, `ToSensitivity s Shape`, `ToSensitivity (Maybe Int) Int` | overlaps the Prelude's `ToSensitivity (Maybe a) a` (case 78) |
  | `FromSensitivity (Maybe Int) Int`, `FromSensitivity (Maybe a) a` | overlaps the Prelude's instance for `Int` (case 78) |
  | `ToSensitivity NodeConstriction Node`, `ToSensitivity (Maybe Dot) Shape` | accepted (case 79) |
  | `FromSensitivity Radius Shape`, `FromSensitivity (Maybe Shape) Shape` | accepted (cases 50 and 73) |
- `select_converted` tries the instances in the order of the table: the
  Prelude's, then those of the imported modules, then the module's own, each
  in the order of its declarations (case 79, and
  `a_maybe_conversion_takes_its_turn_in_declaration_order`).

The `Constriction` instance of a tuple takes the `Constriction` and the
`Sensitive` instance of each element in its context:

```knot
instance (Constriction (Sensitivity a) a, Constriction (Sensitivity b) b, Sensitive a, Sensitive b)
    => Constriction (Sensitivity (a, b)) (a, b)
```

`Sensitivity.Tuple2.Any` holds no request for an element. `materialize` of it
returns the current value, and where there is none, it calls `materialize
anything Nothing` for each element, which returns the default of the element's
type (cases 71 and 77).

Every type that can be an element has both instances, so a use at a known
type finds them. A signature with a type variable states them:

| The signature reads a request for | It states |
| --- | --- |
| `(a, Int)`, or a data type that holds `a` in a tuple, such as `data Segment a = Segment (a, a)` | `Constriction (Sensitivity a) a` and `Sensitive a` |
| `List a`, `Maybe a`, or a data type that holds `a` in no tuple | `Constriction (Sensitivity a) a` |

The first row also holds for the context of a `Constriction` instance that a
module declares, and for a function that calls itself at a type with one more
tuple around `a`.

The generated `Constriction` instance of `Segment a` has `Sensitive a` in its
context for the same reason (`sensitive_params` in
`compiler/knot-canonical/src/derived.rs`, cases 76 and 83).

Where the engine writes a request for a part of the type `T`:

| Site | Request that the engine writes |
| --- | --- |
| an open request for a part: a sibling of a projected part, a part of a callback's input that the body does not project, the input of a body that answers no request (`Walker::sensitivity_requests`) | the constructor of the open request: `Sensitivity.M.T.Any`, `Sensitivity.Float Nothing`, `Sensitivity.List AnyRemainder`, `Sensitivity.Tuple2.Any` |
| a list pattern `x : rest` on the input of a callback whose companion returns `Sensitivity a` (`request_setter`, `list_request`) | `Sensitivity.List (Prepend request AnyRemainder)` for `x`, and the open request of the element before the request for `rest` |
| a request of a type other than `Sensitivity`, such as `Just v`, for the input of a callback or a part of it, in a companion that returns `Sensitivity a` (`requested_input`) | `toSensitivity request` where the two types have a `ToSensitivity` instance, and `exactly` of the value that `materialize` returns for the part otherwise |
| two requests for one part of a callback's input | `exactly` of a value that fits both |
| a request of another type than `Sensitivity` or `Maybe` for a projection of a computed value (`as_sensitivity`, from `lift_projection` and `computed_projection`) | `toSensitivity request` where the two types have a `ToSensitivity` instance; otherwise the request for exactly the whole value with the value that `materialize` returns at the part |
| a pinned input, a decided source value, a `Maybe` request for a projection of a computed value (`exact_request`) | `exactly value`, or `value` for a type with no `Sensitivity` instance |
| the type of the request that the companion of an inferred callback returns, as for `map`, `concatMap` and `zipWith` (`default_callback_requests`) | `Sensitivity a` |
| a call whose unravel takes `Sensitivity T`, with a `Maybe T` request (`select_converted`) | `toSensitivity request` |
| a call whose unravel takes `Maybe T`, with a `Sensitivity T` request (`select_converted`) | `fromSensitivity request`; for a data type with no `FromSensitivity (Maybe T) T` instance the edit is unsupported, and the message names the instance (`CallPlan::unselected`) |

`projection_updates::converts` resolves the instance for a request type that a
program declares: it checks a probe for the two types and calls the checker's
`converts_to_sensitivity`
(`compiler/knot-checker/src/annotation/unravel.rs`), which returns true if
`ToSensitivity` resolves for the two closed types. The probe declares one
value of the type of the pair and calls no conversion. It counts as one query
of the edit, and the query cache holds it after the first edit.

`compiler/knot-workbench/tests/sensitivity_maybe_conversions.rs` holds the
engine's cases of the conversions, `tests/open_request_parts.rs` the cases of
a callback, and `tests/sensitivity.rs` the cases of the unit.

What a program pays, measured with `knot-bench --quick --no-ghc` on
2026-12-28 against the build in which the Prelude and `Types.knot` declared a
`ToSensitivity (Maybe T) T` instance for each type and no class `Sensitive`
(medians of five interleaved runs, on a machine with a one-minute load
average between 1.4 and 11.4):

| Measure | An instance for each type | `Sensitive` |
| --- | --- | --- |
| The one check of the libraries in a process | 9.94 ms | 9.27 ms |
| A new `SourceEditor` | 14.65 ms | 13.74 ms |
| `example-drawing`, link | 1.61 ms | 1.43 ms |
| `example-drawing+requests-1`, link | 1.61 ms | 1.56 ms |
| `example-drawing+requests-4`, link | 1.83 ms | 1.83 ms |
| `example-drawing+requests-all`, link | 4.42 ms | 4.93 ms |

- `example-drawing+requests-all` names the 28 types of `Types`. Each unit has
  a third declaration, which adds about 0.02 ms for each type.
- `fair/map-element` makes 217 queries where it made 227: the engine checks no
  probe for `ToSensitivity (Maybe part) part`. Every other edit makes the same
  number of queries.
- A steady edit of `small/converging`, `small/literal-float`,
  `small/map-element`, `small/snag-reroute` or `small/text` takes 22 to 179
  fewer steps: `exactly` builds the request itself, where it called
  `toSensitivity` of a `Just`. `fair/map-element` and `scale/mapped-drag` take
  52 more: `toSensitivity` of a `Maybe Float` calls `sensitivityOf`, where it
  wrapped the request in one constructor.
- The time of each edit is within the spread of the runs.

The companion of every callback returns `Sensitivity a` and checks a
candidate before it returns. Measured with `knot-bench --quick --no-ghc` on
2026-12-27 (load
average between 2.6 and 5.6) against the build in which the companion of a
callback over a type with no conversion returned `Maybe a`, and a companion
that returned `Sensitivity a` ran no check:

| Edit | Queries | Steps | First edit | Steady edit |
| --- | --- | --- | --- | --- |
| `small/map-element` | 43 to 44 | 10745 to 11733 | 5.02 ms to 5.79 ms | 2.30 ms to 2.41 ms |
| `scale/mapped-drag@50` | 96 to 94 | 29389 to 24538 | 14.6 ms to 15.1 ms | 6.01 ms to 6.02 ms |
| `scale/mapped-drag@800` | 96 to 94 | 29389 to 24538 | 21.2 ms to 21.9 ms | 12.9 ms to 13.0 ms |
| `fair/map-element` | 256 to 242 | 40337 to 39426 | 54.3 ms to 57.1 ms | 17.0 ms to 17.2 ms |

- `small/map-element` maps over `Float`, whose companion returned
  `Sensitivity Float` in both builds. The 988 more steps are the checks: the
  call of `materialize`, the call of the callback for the candidate, and the
  check of each node.
- `scale/mapped-drag` and `fair/map-element` map over records of the drawing
  library. The bodies of their callbacks have no whole value of the input to
  ask for.

Two faults of the checker stopped signatures with these contexts, and both
are fixed:

- `resolve` (`compiler/knot-checker/src/interface/instance.rs`) found one
  given for the types of an obligation and looked for the class there. A
  signature with `FromSensitivity s a` and `ToSensitivity s a`
  has two givens for the same types, and a use of the second class found the
  first and reported `NoInstance`. `resolve` now reads every given for the
  types.
- `improve_pending` (`compiler/knot-checker/src/solve.rs`) compared the two
  types of `Constriction (Sensitivity x) y` by their printed text. An unsolved
  variable and a variable of the signature both print as `a`, so
  `fits anything value` in generic code never learned `x` and was ambiguous.
  It now compares the types with `predicate::same`.

What this costs, measured on 2026-12-27 against the build without it:

- A `Sensitivity` request at `fromIntegral` selects its unravel directly: an
  edit through `fromIntegral n` makes 15 queries for a request of either
  vocabulary, where a `Sensitivity` request made 17 with the conversion.
  Every other scalar function makes the queries it made, and gives the same
  edit, for both vocabularies at `Int`, `Integer` and `Float`.
- The Prelude has 48 unravels where it had 51: the eight copies for `Int` and
  `Integer` are four, and `fromIntegral` has one more. Its source is 48 lines
  longer, with the four functions above and their comments.
- `knot-bench --quick --no-ghc`, seven interleaved runs of each build on a
  machine that ran other work, so the figures are the smallest of the seven;
  the medians moved by up to 15% between builds in both directions. The one
  check of the libraries in a process takes 9.0 ms where it took 8.4 ms, and
  a new `SourceEditor` 13.2 ms where it took 12.9 ms. Loading and checking
  `example-drawing` take 6.3 ms in both builds, and linking it 1.50 ms where
  it took 1.46 ms. The query and step counters of every edit are the same in
  both builds. A steady edit takes 7.8 ms where it took 7.9 ms in
  `drawing/colour`, 13.4 ms where it took 13.1 ms in `drawing/lash`, 0.86 ms
  where it took 0.87 ms in `small/text`, 2.15 ms where it took 2.22 ms in
  `small/lash`, and 1.78 ms in both in `small/request`. The first edit of
  each is within 2% of the other build, except `small/text`, which is 5%
  faster.

`Constriction` has two methods. `fits request value` returns `True` if the
value meets the request. `materialize request current` returns a value that
fits the request, and takes the current value: `Just` of the value at the
place that the caller writes to, or `Nothing` where that place has no value.

| `current` | `materialize request current` |
| --- | --- |
| `Just value`, and `value` fits | `Just value` |
| `Just value`, and `value` does not fit | `value` changed only where the request requires a change |
| `Nothing` | a value built from the request, and from `default` where the instance uses it |

What each instance returns for a current value that does not fit, and for no
current value:

| Instance | `Just value` that does not fit | `Nothing` |
| --- | --- | --- |
| the class default, which an instance that defines `fits` alone takes | `Nothing` | `Nothing` |
| `Constriction t t` | `Just` of the request | `Just` of the request |
| `Constriction (Maybe t) t` | `Just` of the value that the request holds | the request: `Nothing` for the request `Nothing` |
| `Constriction (List t) t` | `Just` of the first alternative, `Nothing` for no alternative | the same |
| a scalar `Sensitivity` request | `Just` of the value that the request holds | `Just` of that value, or `Just default` for a request that holds none |
| `Sensitivity.Tuple2.Tuple2`, `Sensitivity.Tuple3.Tuple3`, and a tuple of requests | the tuple of `materialize` of each request with `Just` of the element | the tuple of `materialize` of each request with `Nothing` |
| `Sensitivity.Tuple2.Any`, `Sensitivity.Tuple3.Any` | every tuple fits | the tuple of `materialize anything Nothing` for each element |
| `Sensitivity.M.T.C r1 .. rn`, and the value has the constructor `C` | `C` of `materialize` of each field's request with `Just` of the field | does not apply |
| `Sensitivity.M.T.C r1 .. rn`, and the value has another constructor or there is none | `C` of `materialize` of each field's request with `Just` of the field of `default`, where `M` gives `T` a `Default` instance with no context and `default` has the constructor `C`, and with `Nothing` otherwise | the same |
| `Sensitivity.M.T.Any` | every value fits | `Just default` where `M` gives `T` a `Default` instance with no context, `Nothing` otherwise |
| `ListConstriction`, and `Sensitivity.List` that holds one | each element that the list has goes to the request of its place as `Just`, each element past the end of the list is built with `Nothing`, `ExactEnd` drops the rest and `AnyRemainder` keeps it | `[]` for `AnyRemainder` and `ExactEnd`, each element of `Prepend` built with `Nothing` |
| `MaybeRequest` | `materialize` of the request that `JustRequest` holds | the same; `Nothing` for `NoRequest` |
| an instance between two records that defines no method (spec §10.7) | the record of `materialize` of each field's request with `Just` of the field | the record of `materialize` of each field's request with `Just` of the field of `default` where the `Constriction` instance resolves a `Default` instance of the value record, and with `Nothing` otherwise |

Each result for a tuple, a constructor, a list or a record is `Nothing` where
`materialize` returns `Nothing` for a part. A part that the request leaves
open keeps its current value, also where its type has no `Default` instance.

The class default returns `current` where the current value fits and
`Nothing` otherwise, so it builds no value and returns none that does not fit.
An instance whose `materialize` builds a whole value calls
`fittingOr request current built`, which returns `current` where the current
value fits and `built` otherwise.

Code that calls `materialize`, checked on 2026-12-27:

| Where | `current` that it passes | Why |
| --- | --- | --- |
| the policy of `Walker::candidate_policy` (`compiler/knot-workbench/src/traversal/candidates.rs`) | `Just` of the value that the input feeds. For a new element of a list, `Just default` where `Default` resolves for the element type and `Nothing` where it does not (`Walker::growth_policy`, `traversal/growth.rs`) | every caller writes over an expression of the program, which has a value; a new element of a list has none |
| a generated companion that returns `Sensitivity a`, before it returns its request (`traversal/body/mod.rs`, `traversal/body/multi.rs`) | `Just` of the callback's input | the companion checks the value that the input takes for the request |
| a generated companion that returns `Sensitivity a`, where two nodes of the body ask for the same part (`projection_updates::compile_request`) | `Just` of the part for the earlier request, then `Just` of that result for the later request | the part has a value |
| `🧶concatMap` (`Prelude.knot`) | `Just` of the element | the unravel makes the candidate of an element that the list has |
| `ListConstriction` (`Prelude.knot`) | `Just` of each element that the list has, `Nothing` for each element past its end | a new element has no current value. The engine uses this instance for a list only where no element type under the list has a `default` that the instance misses |
| the generated instance of a data type (`compiler/knot-canonical/src/derived.rs`), the instance between two records and the instance of a tuple of requests (`compiler/knot-core/src/generate.rs`), and the `Sensitivity` instance of a tuple (`Prelude.knot`) | `Just` of each part of a current value of the same shape, `Nothing` for each part where there is no current value or it has another constructor. The instance of a data type and the instance between two records pass `Just` of each part of `default` in place of `Nothing` where the type has a `Default` instance and `default` has the constructor of the request | a new value is `default` with the request applied to it |

The callers of `CANDIDATE_POLICY`:

| Caller | The current value |
| --- | --- |
| `choose_candidate` (`traversal/candidates.rs`), from `splice_inner` and `materialize_recipe` | the value of the expression that the engine replaces: a literal, a constructor, a call whose unravel returns `Splice`, the empty end `[]` of a list that grows |
| `lift_projection` (`traversal/projection_updates.rs`), for a request with no `Sensitivity` request to send | the projected part of the computed value |
| `requested_input` and `projected_input` (`traversal/body/lenses.rs`), for a request that `toSensitivity` does not convert or in a companion that returns `Maybe a` | the part of the callback's input that the body projects, read from the input as the callback got it |
| `computed_projection` (`traversal/body/lenses.rs`), for a request with no `Sensitivity` request to send | the projected part of the value that the body computes |
| `returned_input` (`traversal/body/mod.rs`), in a companion that returns `Maybe a` | the callback's input |

A list that grows reaches `choose_candidate` at its end `[]` with the request
for the new elements. The engine chooses each new element as "The new elements
of a list", below, says.

No unravel reads the value that a request names with `materialize`:
`materialize request Nothing` returns the default of a type for the request
that every value fits. An unravel for one type reads that value with a
pattern, and `unravelUnary` and `unravelBinary` read it with
`sensitivityWanted`.

The engine sends a request with an open part on to the expression that
computes the value, and the constructor unravel at that expression splits the
request, so each open part stays open. The engine calls `materialize` at the
sites where it has no expression to send the request to and writes a value
over a current one.

What the engine does at each site with a request that the current value does
not fit:

| Site | Request | What the engine does |
| --- | --- | --- |
| a projection of a computed value, `(build shared).shape`, in source (`lift_projection`) or in a callback body (`computed_projection`) | a `Sensitivity` request that does not name one whole value, or one of a type other than `Maybe` with a `ToSensitivity` instance, and the type of the computed value has a `Sensitivity` instance | sends the computation the `Sensitivity` request that holds the request at the projected part and the open request of its type at every other part |
| the same | any other, such as `Just value` | sends the computation the request for exactly its current value with the value that `materialize` returns at the projected part |
| the input of a callback, or a part of it that the body projects, in a companion that returns `Sensitivity a` (`body::Answer::Request`) | a `Sensitivity` request, or one with a `ToSensitivity` instance for the type of the part, such as `Maybe Float` | the companion puts the converted request into the request for the input at that part (`requested_input`) |
| the same | any other | the companion puts `exactly` of the value that `materialize` returns for the part into the request for the input at that part |

| the input of a callback whose contract names `Maybe a` (`body::Answer::Value`) | any | the companion returns `Just` of the input with the value that `materialize` returns at that part |
| an expression that the engine replaces with a value: a literal, a constructor of another variant, a call whose unravel returns `Splice` (`choose_candidate`) | any | writes the value that `materialize` returns |
| `🧶concatMap` | the request that the callback's companion returns for an element | calls `materialize` for the candidate element, and compares the length of the callback's result for it with the current length |

Each call of `materialize` in this table passes `Just` of the current value,
or of `default` for a new element of a list (`Walker::candidate_policy`,
above).

The request that a body returns for its input when its companion returns
`Sensitivity a`:

| Body | Request for the input |
| --- | --- |
| `\x -> x` | the request for the result |
| `\x -> x.shape` | `Sensitivity.M.Made.Made request open` for `Made { shape, n }`, with `open` the open request of the type of `n` |
| `\(a, _) -> a` | `Sensitivity.Tuple2.Tuple2 request open` |
| `\(x : _) -> x` | `Sensitivity.List (Prepend request AnyRemainder)` |
| `\x -> (x.n, x.shape)` | `Sensitivity.M.Made.Made shapeRequest nRequest` |
| `\x -> (build x).shape` | the request that the unravel of `build x` returns for `x` when it takes the request for `Made` above |

Which request a generated companion returns for an argument of the type `a`:

| Callback | Companion returns |
| --- | --- |
| the contract of a `CallbackBody` or of a rule's `Unraveller` names `Sensitivity a` or `Maybe a` for each argument | what the contract names |
| the unravel leaves the request type open, as `🧶mapList`, `🧶concatMap`, `🧶zipWith` and `🧶growMap` do, and `a` has a `Sensitivity` instance | `Sensitivity a` (`default_callback_requests`) |
| the unravel leaves the request type open, and `a` has no `Sensitivity` instance, as a tuple of four has none | none: the unravel does not apply to the call, an edit through the call is unsupported, and the message names the type and the reason that it has no instance |

The engine gives no callback a companion that returns `Maybe a`. A program
gets one with a contract that names `Maybe a`.

A companion that returns `Sensitivity a` keeps one request for the input, and
the helper of each node of the body puts the request of the node into it
(`projection_updates::compile_request`):

| Request so far at the part | Type of the part | The helper |
| --- | --- | --- |
| the open request | any | puts the request of the node there |
| a request of an earlier node | any | calls `materialize` with the earlier request and `Just` of the part, then with the request of the node and `Just` of that result, and puts `exactly` of the second result there; it snags where that value does not fit both requests |
| the request so far names another constructor than the one that the body matches, or `ExactEnd` where the body matches `x : rest` | any | snags |

`\x -> (x.shape, x.shape)` with the requests `Circle 5 _ _` and `Circle _ _ 6`
returns `exactly (Circle 5 2 6)` for the part.

Before a companion that returns `Sensitivity a` returns its request, it
calls `materialize` with the request and `Just` of the input. The result is
the value that the input takes when the edit changes nothing else, and the
companion checks it as a companion that returns `Maybe a` checks its
candidate:

| Check | The companion snags where |
| --- | --- |
| `materialize` | it returns `Nothing` |
| each `if` and `case` of the body | the body takes another branch for the candidate than for the input |
| each node of the body | the value of the node for the candidate does not fit the request of the node |
| the callback | its result for the candidate does not fit the request for the result |
| the pin of the input | the pinned value does not fit the request |

`zipWith (\a b -> a + b) (map (\x -> if x > 0 then x else 100) vs) ws` with
`vs = [4]`, `ws = [3]` and the request for the sum `-5`: `🧶plusFloat` asks
the first input for `-8`, the companion of the callback of `map` snags
because `-8` takes the other branch, the engine pins the first input, and
`🧶plusFloat` asks `ws` for `-9`.

The candidate is the input with the request applied and nothing else
changed. In `map (\(a, b) -> if b > 0 then a else 100) [(shared, shared)]`
the request for `a` changes `shared`, which `b` reads, and the candidate
keeps the old `b`. The source walker holds the branches against the values
that the edit ends with: for a call that takes a lambda with an `if` or a
`case` as a callback, it keeps a guard that the call gives the same branch
trace before and after the edit (`Walker::retain_callback_branches`), and
the edit fails its validation where the guard breaks. The engine does not
then pin the input and ask another one, as it does for a snag.

- The companion of a callback of two or three arguments keeps one request
  for the tuple of the arguments, `Sensitivity (a, b)`, and returns the
  request that it holds for each argument, or the open request of the
  argument where it holds `Any`.
- A pattern `x : rest` of a list makes the companion return the list request
  that holds the request at the selected part.
- A call in a callback body converts its request once through a declared
  conversion, as a call in source does, and a list expression in a body takes
  a `Sensitivity (List a)` request. A call with a callback inside a callback
  body converts no request.
- `compiler/knot-workbench/tests/open_request_parts.rs` holds the cases.

A call whose unravel takes another request type than the one that reaches
it, in source or in a callback body:

| The program | The call |
| --- | --- |
| declares the conversion between the two types, and the conversion returns `Just` | converts the request and runs the unravel |
| declares the conversion, and the conversion returns `Nothing` | snags |
| declares no conversion | the edit is unsupported, and the message names the instance |

`(build shared).shape` with a request for a `Circle` of radius 6 with any
centre sends `build shared` a `Sensitivity Made` request. An unravel of
`build` that takes `Sensitivity Made` takes it. An unravel that takes `Maybe
Made` needs `FromSensitivity (Maybe Made) Made`, and that conversion returns
`Nothing` for a request with an open part.

The engine calls `materialize` with a current value at these sites:

| Site | A program that reaches it | Why the engine sends no request on |
| --- | --- | --- |
| `choose_candidate` (`traversal/candidates.rs`), from `splice_inner` (`traversal/mod.rs`) | `program = opaque shared`, where the unravel of `opaque` returns `Splice`, the value is `Circle 1 2 3` and the request is a `Circle` of radius 6 with any centre | the call is no constructor expression, and the engine writes a value over it: `Circle 1 2 6`. Over the value `Rect 1 2 3` the engine writes `Circle 0 0 6`. |
| `🧶concatMap` (`Prelude.knot`) | `concatMap (\s -> [s]) shapes` with the same request for an element | the unravel needs the candidate element to compare the lengths |
| a companion that returns `Sensitivity a`, before it returns | `map (\s -> s) shapes` with the same request for an element | the companion sends the request on, and runs its checks on the candidate |
| a companion whose contract names `Maybe a` | `invoke (\s -> s) shape` with a contract `Unraveller a b (Maybe a) s` | the contract takes an exact value of the input |

Still to do for these sites:

- A general way to combine two `Sensitivity` requests for one part. The
  companion combines them through an exact value, which needs the conversion
  from `Maybe` and closes every open part of the result.

### Materializing a request that leaves a part open

A new value is `default` with the request applied to it. For a type `T` whose
module gives it a `Default` instance with no context,
`materialize request Nothing` returns what `materialize request (Just default)`
returns. `materialize` fills an open part of any other value from the
`default` of the part's own type, and returns `Nothing` where that type has no
`Default` instance (unravel-design.md §5, "Materializing a request that leaves
a part open").

| Request | `materialize request Nothing` |
| --- | --- |
| `Sensitivity.Int Nothing`, and the same for `Integer`, `Float`, `String`, `()` | `Just default`: `0`, `0`, `0.0`, `""`, `()` |
| `Sensitivity.List AnyRemainder` | `Just []` |
| a list, a tuple | part by part |
| `Sensitivity.M.T.Any`, and `M` gives `T` a `Default` instance with no context | `Just default` |
| `Sensitivity.M.T.Any` otherwise | `Nothing` |
| `Sensitivity.Tuple2.Any`, `Sensitivity.Tuple3.Any` | the tuple of `materialize anything Nothing` for each element |
| `Sensitivity.M.T.C r1 .. rn`, `M` gives `T` a `Default` instance with no context, and `default` has the constructor `C` | `C` of `materialize` of each field's request with `Just` of the field of `default` |
| `Sensitivity.M.T.C r1 .. rn` otherwise | `C` of `materialize` of each field's request with `Nothing` |

The result for a constructor is `Nothing` where one field gives `Nothing`. A
current value of another constructor than `C` gives the same result as no
current value. The generated code matches on `default` directly and does not
call `materialize` again for the same request, so it also ends where neither
the current value nor `default` has the constructor `C`.

- The five scalar instances of `Prelude.knot` call `materializeScalar`, which
  returns the first of these that exists: the value that the request holds,
  the current value, `default`.
- The generator decides `Any` (`class_instance` in
  `compiler/knot-canonical/src/derived.rs`, from `RequestType::default`). No
  Knot expression asks whether an instance exists. `defaulted`
  (`compiler/knot-canonical/src/resolve/decl.rs`) reads the declarations of
  the module that declares `T`: an `instance Default (T a ..)` with no
  context and type variables as arguments counts, and so does
  `deriving (Default)` on a type with no parameters. An instance with a
  context does not count, and neither does `deriving (Default)` on a type
  with parameters, whose instance has the context of its fields. An instance
  that another module declares for `T` does not count: that module does not
  generate the instance of `T`.
- Of the data types of the Prelude, `Bool` (`False`) and `Maybe a`
  (`Nothing`) have such an instance. `Either`, `Ordering` and the others
  have none.
- `Requests` compares `default` with the rest of a type, and the unit of a
  type belongs to the checked program of the module that declares it. An
  edit that adds or removes the `Default` instance changes that module's
  source, the module is checked again, and its new program makes the unit
  again. The unit that matches on `default` has more nodes, and `unit_nodes`
  (`compiler/knot-checker/src/request.rs`) gives it a larger range.
- `Constriction (Maybe t) t`, `MaybeRequest` and `ListConstriction` take
  no `default`: `materialize Nothing Nothing` at `Maybe t` is `Nothing`.
- `corpus/sensitivity` cases 65 to 68 and 71, and
  `compiler/knot-workbench/tests/materialize_default.rs` hold the cases: the
  table above, the law that every materialized value fits its request, a
  splice, the growth of a list, also by a tuple of open requests, and
  that an open request reaches no unravel. Case 82 holds the values that
  start from the `default` of their own type. Case 80 and
  `compiler/knot-workbench/tests/open_request_parts.rs` hold the cases with a
  current value, for each kind of instance.

What this costs, measured on 2026-12-27 with `knot-bench --quick --no-ghc`
against the build without it (seven interleaved runs, the smallest of each,
as above): the one check of the libraries takes 9.0 ms and a new
`SourceEditor` 13.1 ms, as before. Loading, checking and linking
`example-drawing` take 6.3 ms and 1.5 ms in both builds. The query counters
of every edit are the same; `small/request` takes 3376 steps where it took
3365. A steady edit is within 3% of the other build in `drawing/colour`
(7.8 ms), `drawing/lash` (13.0 ms), `small/text` (0.87 ms), `small/lash`
(2.08 ms) and `small/request` (1.73 ms), and the first edit of each within
5%.

What changes for an edit:

- A request for another constructor with an open field replaces the
  expression where it was a snag: with `shape = Circle 1 2 3`, the request
  for a `Rect` with 1, 2 and any third field gives
  `shape = (Rect (1.0) (2.0) (0.0))`.
- A request that is longer than a list adds an element whose request leaves
  a part open, with the part of the `default` element there ("The new elements
  of a list", below).
- A request that the value of an expression already fits ends the unravel at
  that expression as before, so the request that every value fits changes
  nothing and reaches no unravel.

### The new elements of a list

Where a request is longer than a list, the engine chooses each new element
with `Walker::growth_policy` (`compiler/knot-workbench/src/traversal/growth.rs`):

| Element type | New element |
| --- | --- |
| `Default` resolves for it | `materialize request (Just default)`, or `materialize request Nothing` where the first gives no value that fits the request |
| `Default` does not resolve for it | `materialize request Nothing` |

- The engine resolves `Default` at the concrete element type, with the
  instances of the Prelude, the entry module and every module that the entry
  module imports, directly or through another module. The checker reads the
  same instances for the entry module and refuses a program with two for one
  type, so the engine never chooses between two.
- The engine finds an instance in another module than the type, an instance
  with a context (`Default a => Default (Box a)`), and the instance of a tuple.
  The generated `materialize` finds none of the first two.
- The request for a new element can have any type: `Sensitivity a`, `Maybe a`,
  or one that a module declares. `Prepend Nothing ExactEnd` of the type
  `ListConstriction (Maybe a)` adds `default` to an empty list.
- The rule holds for a list below the value that the engine chooses where the
  engine knows the parts of each request above the list:

  | Request above the list | Part |
  | --- | --- |
  | `ListConstriction s`, `Sensitivity (List a)` | each element |
  | `MaybeRequest s` | the value, where it holds a request |
  | `Sensitivity` of a tuple, a tuple of requests | each element |
  | `Sensitivity` of a data type | each field, where the current value has the constructor that the request names |

- The rule does not hold in these places. The engine calls `materialize` there,
  which finds the instances of the generated code only, and reports nothing
  where another instance would give another value:
  - a field of another constructor than the current one;
  - a list under a request type that a module declares, also under a record of
    requests;
  - a part beyond the limit on the size of the types (`MAX_WORK`).
- The engine reads the parts of the types nearest first, up to a total size of
  200 for one edit. The size of a value type and its request type is the number
  of type constructors in the two and of the parts. The first types that the
  edit reaches get at most half of the 200, the next ones half of what is left,
  and so on. The engine reads two types once for each edit, so every use of them
  in the edit has the same result.

  | Types, read first in the edit | The engine reads |
  | --- | --- |
  | linked record types `data R0 = R0 Float R1` | the first 20 |
  | lists nested up to 7 deep | every level |
  | lists nested 14 deep | the first 3 levels |

  The checker takes about 0.03 ms for a unit of this size. An edit with the
  function took at most 4 ms longer than one with `materialize` alone, for every
  type measured: lists nested 14 deep, 60 linked record types of 11 fields, and
  types that contain themselves at a larger type.
- The engine makes no function for a type that reaches no list, and none in a
  companion where no node asks for a list with an open element: every request is
  a `Maybe`, or the value of its node reaches no list (`Compiler::grows`). For
  other edits the engine does not know whether a list grows before it evaluates
  the request, and makes the function.
- The rule holds at each place where the engine calls `materialize` over a
  current value: a splice, a projected part, and the candidate that a
  generated companion checks.
- `🧶growMap` runs the companion of its callback on `default` for a new element
  and returns the companion's request. The engine applies the request to the
  same `default`.
- `🧶growMap` returns the companion's request for an element that the list has as
  well, with its open parts. An unravel below it that takes only `Maybe Dot`
  gets no whole value, whether the list grows or not:

  | Program | Result of an edit of `d.x` |
  | --- | --- |
  | `growMap (\d -> d.x) (map make ns)`, `growMap (\d -> d.x) [make k]`, where the unravel of `make` takes `Maybe Dot` | a snag where the program declares `FromSensitivity (Maybe Dot) Dot` and the conversion returns `Nothing` for an open part; an unsupported edit that names the missing instance where it declares none |
  | `growMap (\d -> d.x) (f ds)`, where the unravel of `f` takes `ListConstriction (Maybe Dot)` | an unsupported edit: no unravel of the call takes the request |

  An unravel that takes `Sensitivity Dot` takes these requests.
- `materialize request (Just default)` evaluates `default` as far as its
  constructor where a `Sensitivity` request names a constructor, also where the
  request gives every field. A `default` that is an error or loops then fails
  the edit with a runtime error. The engine evaluates a field of `default` only
  where the request leaves a part of that field open. A request `Just value` of
  the type `Maybe a` evaluates no part of `default`.
- `compiler/knot-workbench/tests/list_growth.rs` holds the cases.

#### A shorter request for a list inside an element

`growMap` snags where a request leaves out elements of a list inside an existing
element, such as `Prepend ExactEnd ExactEnd` for `growMap (\l -> l) [[1.0,
2.0]]`, and so does `map`. The cause is `unravelListCons`, the unravel of `head :
tail`: it returns `Snag` for `ExactEnd`. `🧶growMap` returned whole values before
it returned the companion's request, and the engine wrote those over the literal.

`Splice` in place of that `Snag` makes a literal shorten at any depth, and also
changes edits that the engine solves today by a snag and another input:

| Program | With `Snag` | With `Splice` |
| --- | --- | --- |
| `upto xs n = take n xs`, whose companion asks `n` once `xs` is pinned; one element of `upto [1.0 + 1, 2.0, 3.0] n` | `n = (1)` | the literal loses its other elements |
| `(upto ys n, ys)`, one element of the first and any three of the second | `n = (1)` | fails validation: the second use of `ys` changes |
| a `#splice` function `two q = [q, q + 1]`, one element of its result | replaces the call | rewrites the body of `two` |

In a random batch of programs with such companions and `#splice` functions,
134 of 921 solved programs gave another edit and 41 failed.

Two faults stand in the way as well:

- `[]` in place of a literal with no type annotation fails with `Check("edit
  changes inferred type")`.
- A cons with its tail in parentheses, `1.0 : (2.0 : [])`, fails with
  `EditDomainViolation`. `Just [1.0]` of the type `Maybe (List Float)` fails the
  same way there without the `Splice`.

A `[]` that the engine cannot write would have to be a snag, so that another
input can solve the request.

### Conversions of requests

The Prelude declares `ToSensitivity s t` and `FromSensitivity s t`
(unravel-design.md §5, "Conversions"), in the section "Conversions of
requests" of `Prelude.knot`, with these instances, each in both classes:

| Request type `s` | Value type `t` |
| --- | --- |
| `ListConstriction (Sensitivity a)` | `List a` |
| `(Sensitivity a, Sensitivity b)` | `(a, b)` |
| `(Sensitivity a, Sensitivity b, Sensitivity c)` | `(a, b, c)` |
| `Maybe t` | `Int`, `Integer`, `Float`, `String`, `()`, `List a`, `(a, b)`, `(a, b, c)` (the section above) |

A module declares instances for its own request types. `corpus/sensitivity`
cases 49 to 55, 69 and 70 hold the classes and instances, and
`compiler/knot-workbench/tests/sensitivity_conversions.rs` holds the engine's
cases.

A tuple has two request types that hold the same requests. A program writes
`Sensitivity.Tuple2.Tuple2 x y` of the type `Sensitivity (a, b)`, or the tuple
`(x, y)` of the type `(Sensitivity a, Sensitivity b)`. The compiler resolves
`Constriction (sA, sB) (a, b)` for every tuple of request types of the arity
of the value, element by element
(`resolve_relation`, `knot-checker/src/interface/instance.rs`), so the tuple
of requests needed no new `Constriction` instance. The same values fit both
requests, and `materialize` returns the same value for both.

The `Sensitivity` request for a tuple has a second constructor,
`Sensitivity.Tuple2.Any` (`Sensitivity.Tuple3.Any` for a triple), as the
request that the compiler generates for a data type has. A constructor of a
tuple's request has the tuple's size before its name; a generated name has a
module, a type and a constructor after `Sensitivity`, so a type of a module
named `Tuple2` shares no name with it (`corpus/sensitivity` case 72). What
each function does with `Any` and with the request that holds an open request
for each element, which accept the same tuples (case 71):

| | `Sensitivity.Tuple2.Any` | `Sensitivity.Tuple2.Tuple2` of two open requests |
| --- | --- | --- |
| `fits` | `True` for every pair | `True` for every pair |
| `materialize` with `Nothing` | The pair of the defaults of the elements, where each has one | The same |
| `materialize` with `Just` of a current pair | `Just` the current pair | `Just` the current pair |
| `fromSensitivity` to the tuple of requests | `Nothing`, a snag at the call | `Just` the tuple of the two open requests |
| `fromSensitivity` to `Maybe (a, b)` | `Just Nothing` | `Just Nothing` |
| The engine, at any expression | Ends the unravel with no edit: the value fits | Ends the unravel with no edit: the value fits |

`toSensitivity` returns a `Sensitivity.Tuple2.Tuple2` for every tuple of
requests and never `Any`. The engine writes `Any` as the open request of a
tuple part that it sends no request to (`Walker::sensitivity_requests`), and
builds `Tuple2` where a callback body projects an element.

What takes each request:

| Where the request arrives | `Sensitivity (a, b)` | `(Sensitivity a, Sensitivity b)` | another tuple of requests, such as `(Maybe a, Maybe b)` |
| --- | --- | --- | --- |
| A tuple literal | The engine sends each element its request. | The engine sends each element its request. | The engine sends each element its request. |
| A call whose unravel takes `Sensitivity (a, b)` | The unravel takes it. | The engine converts it through `ToSensitivity`. | No unravel takes it, and no instance converts it. |
| A call whose unravel takes `(Sensitivity a, Sensitivity b)` | The engine converts it through `FromSensitivity`. | The unravel takes it. | No unravel takes it. |
| A call whose unravel takes `s` for every `s` (`id`, and `fst`, `snd` and `const` for the element that they return) | The unravel takes it. | The unravel takes it. | The unravel takes it. |

The same holds for a triple. The request for a field of the type `(a, b)` in
a generated `Sensitivity` instance is a `Sensitivity (a, b)`, and the request
for an element of a `Sensitivity (List (a, b))` likewise. The tuple of
requests arrives where a program sends it for an output, where an unravel
returns it, and as the element of a `ListConstriction (Sensitivity a,
Sensitivity b)`. The Prelude's unravels with a tuple among their types are
`🧶fst`, `🧶snd` and `🧶const`. `🧶fst` returns `(s, Sensitivity b)` for its pair
and `🧶snd` returns `(Sensitivity a, s)`: a tuple literal takes each. `zip`, `unzip`, `zip3`,
`splitAt`, `span`, `break`, `lookup`, `curry` and `uncurry` have no unravel.

- **Selection.** `Walker::call` (`traversal/mod.rs`) first selects an unravel
  that takes the type of the request (`CallPlan::try_select`). When none does,
  `CallPlan::convert` (`traversal/call_frame.rs`) asks the checker's
  `select_converted` (`compiler/knot-checker/src/annotation/unravel.rs`). A
  request of the type `Sensitivity t` goes through the `FromSensitivity`
  instances whose second argument matches `t`; any other request goes through
  the `ToSensitivity` instances whose first argument matches its type. The
  first instance whose converted type an unravel takes is used, and the
  unravels are tried in annotation order for each instance. The checker reads
  the instance table and solves variables of the unravels only: type inference
  is unchanged and makes no conversion.
- **Order of the instances.** `InstanceTable::relations_in_order`
  (`knot-checker/src/interface/instance.rs`) lists the Prelude's instances
  first, then those of the imported modules, module by module, then the
  module's own, each in the order of its declarations. The order decides only
  where a call has unravels for two request types that both convert from the
  request and none for the request itself. The Prelude's `Maybe T` instance
  then comes before every instance that a module declares for `T`. The
  `Maybe T` instance that a module declares for its data type `T` takes its
  turn among the module's instances, in the order of the declarations.
- **A call with a callback** converts its request the same way.
  `Walker::infer_companions` (`traversal/higher_order.rs`) calls the
  checker's `select_converted_with_companions` when no unravel takes the
  request with the companions of the callbacks, and `higher_order_call`
  converts the request and runs the call again with the converted request.
  `map (\n -> n * 2) xs` with a `Sensitivity (List Int)` request converts it
  to a `ListConstriction (Sensitivity Int)` and runs `🧶mapList`. The same
  holds for `concatMap`, `zipWith`, `filter` and `growMap`
  (`tests/sensitivity_conversions.rs`).
- **The conversion** is one query: `Walker::convert_request`
  (`traversal/conversions.rs`) calls `Prelude.fromSensitivity` or
  `Prelude.toSensitivity` at the result type that the checker chose. The
  engine makes one conversion at a call, and no chain of them.
- **Both requests are obligations.** `walk_expansion` records the request, and
  `convert_request` records the converted request for the same value. The
  candidate is validated against both, so an instance that widens a request
  fails validation.
- **A conversion that answers `Nothing` is a snag** at the call, so a pin, a
  `#splice` definition or a lash may still answer the request. The constant
  `conversions::UNANSWERED` holds this choice; `Unanswered::Fail` makes it a
  failure of the edit.
- `RequestAdapter` and `SourceEditor::with_request_adapters` are removed. A
  declared conversion does what they did.

Limits:

- A call with a callback inside a callback body converts no request
  (`body/higher_order.rs`). A call with no callback inside a callback body
  converts its request (`body/mod.rs`).
- A constructor with a rule registered through
  `SourceEditor::with_constructor_rules` converts no request.
- An instance is passed over when the matched argument does not fix every
  type variable of its other argument.
- No instance converts `ListConstriction (MaybeRequest (Sensitivity a))`,
  which `reverse`, `drop` and `filter` answer with.
- No instance converts a tuple with an element that is not a `Sensitivity`
  request. A module cannot declare one: the compiler refuses a tuple as an
  argument of an instance head (`corpus/sensitivity` case 70), and the
  Prelude's instances are the only ones for tuples.

What the conversions cost, measured on 2026-12-27 against the build without
them:

- A request that an unravel takes directly makes the same queries as before:
  every counter of `knot-bench --quick --no-ghc` is the same in both builds.
- A converted call makes three more queries than a call whose unravel takes
  the request: the conversion, and the checks of the converted request. A
  steady edit through `lift r`, whose unravel takes `Maybe Float`, takes
  1.14 ms for a `Maybe Float` request and 1.24 ms for a `Sensitivity Float`
  request (17 queries where the other makes 14). `xs ++ [a + 1]` takes
  2.04 ms for a `ListConstriction (Sensitivity Float)` request and 2.24 ms
  for a `Sensitivity (List Float)` request (37 queries where the other makes
  34; the wrapper unravel that the conversion replaces made 36).
- Each edit links its queries 0.03 to 0.07 ms slower (`query_link`), whether
  or not it converts a request: the Prelude declares two more classes and
  twelve more instances. Medians of three interleaved runs: a steady edit
  takes 0.83 ms where it took 0.78 ms in `small/text`, 1.23 ms where it took
  1.16 ms in `small/list-growth`, 2.05 ms where it took 2.00 ms in
  `small/lash` and 1.64 ms where it took 1.62 ms in `small/request`.
  `drawing/colour` (7.5 ms) and `drawing/lash` (12.5 ms) are within 1% of the
  other build. A build with the two list instances alone showed about half
  of the rise in `query_link`.
- Loading and checking `example-drawing` take 6.0 ms where they took 6.1 ms,
  and linking it 1.4 ms in both builds, the one check of the libraries 8.0 ms where it took 8.1 ms,
  and a new `SourceEditor` 11.6 ms where it took 11.7 ms.

Still to do:

- Granular pins (§0, the P0 candidate).
- Decide what `reverse` and `drop` do, from the limits above.
- The name is not settled. unravel-design.md has a TODO to rename it; "tension"
  and "taut" are held in reserve for this in the style guide.

### To consider: `anything` and `exactly` for every request type (not built)

`Sensitive a` gives `anything` and `exactly` for `Sensitivity a` alone. An
unravel that takes any request type `s`, such as `🧶reverse`, `🧶drop` and
`🧶filter`, has no request of the type `s` for an element that the request
does not mention. These three return requests of the type `MaybeRequest s`, which adds
`NoRequest` to `s`, and the engine unwraps it
(`compiler/knot-workbench/src/traversal/maybe_requests.rs`). With an
`anything` for every request type, these three unravels can return requests of
the type `s` itself. `MaybeRequest` stays: an unravel can use it with a request
type that has no `anything`.

Two designs to consider. They can be combined.

**Move both methods to `Constriction`:**

```knot
class Constriction s t where
  fits :: s -> t -> Bool
  materialize :: s -> Maybe t -> Maybe t
  anything :: s
  exactly :: t -> s
```

- The type of `anything` does not mention `t`, so a use does not determine the
  instance. GHC accepts such a method with `AllowAmbiguousTypes`, and a use
  names the types with `TypeApplications`: `anything @s @t`. Knot has type
  arguments (language-spec-notes.md §6.4), and the Prelude can declare such a
  method, as it does for `combine`. The body of a generic function names the
  type variables of its signature with `forall`.
- Without type arguments, a method can take a value of the type `t` to
  determine the instance: `open :: t -> s`.
- Some request types lack one of the two requests:

  | Request type | `anything` | `exactly v` |
  | --- | --- | --- |
  | `Sensitivity a` | yes | yes |
  | `Maybe a` | `Nothing` | `Just v` |
  | `ListConstriction s` | `AnyRemainder` | where `s` has it |
  | a plain value | none | `v` |
  | "at least `n`" | none | none |

  The methods then need a default, or a result in `Maybe`.

**Split `Sensitive` into two classes, `Open` and `Exactly`:**

```knot
class Open s where
  anything :: s
class Exactly s t where
  exactly :: t -> s
```

- A request type has an instance of each class that it can support, and a
  signature states the one that it uses.
- `Open` has one parameter, so `anything` is not ambiguous.
- A program's own request type needs an `Open` instance before a list of such
  requests can pass through `🧶reverse`, `🧶drop` or `🧶filter`.
- `instance Open (Sensitivity a)` crashed the compiler in a prototype. Find the
  cause first: the argument of the class is an application of a data family.

A prototype of a class `Open s a` with the method `open :: a -> s` replaced
`MaybeRequest` in these three unravels. It gave the same edits as `main`
for 1000 random list programs with four request types, where the program's own
request type declared an instance. It removed about 75 lines from the engine.
Three designs without such a method lost or changed edits:

| Design | Result |
| --- | --- |
| the three unravels take `Sensitivity` requests only | a conversion turns "at least `n`" into "exactly `n`" |
| the three unravels return `exactly` of the current value for an element that the request does not mention | the unravel keeps these elements at their values, and the engine changes another source value |
| `MaybeRequest` becomes a type that the engine does not know | 543 of 895 edits differ and 164 are lost |

### NOTE: a combination of two `Sensitivity` requests that keeps open parts open (not built)

The companion of a callback combines the requests of the nodes of the body
that are the same part of the input through a value
(`Compiler::requested_input` and `Compiler::combined` in
`compiler/knot-workbench/src/traversal/body/lenses.rs`). It collects every
request for the part in the order of the nodes. When it has the request of
every node, it starts at the current value of the part and calls
`materialize request (Just value)` with each request in turn. Where the
final value fits every collected request, the request for the part is
`exactly` of that value. The companion snags where a `materialize` returns
`Nothing` and where the final value does not fit one of the requests. A part
with the request of one node keeps that request as it is.

`exactly` closes every part of the value, so the request for the part names a
value for an element that every node left open.

`combine` (unravel-design.md §1) would replace the
combination through a value and keep such an element open. The companion would
snag where `combine` returns `Nothing`. `combine` exists, and the companion
does not call it yet.


## 3. Callbacks

### Supplied arguments and captures stay fixed

In `map (f x) ys`, the callback's rule can return requests for elements of
`ys`, but not for the already supplied `x`. An edit that needs `x` to change
fails. The same holds for a value a lambda captures from outside: it is pinned.

This is the main thing the Bézier demo runs into
(`06-06-the-bezier-shapes`; `06-02-captures-stay-pinned` shows it alone). The
current way around it is a whip on the shared value (§5), or a wrapper function
with its own rule (`06-04-wrapper-with-a-rule`).

"Unravelling into the callbacks of higher-order functions" below is the design that lets a request on
`f x` reach `x`. These questions stay open after it:

- (V2, to consider) Editing the callback's own code is the same idea: a
  request on the function value, unravelled into the lambda's source. In
  `map (\x -> circle x 80 18) xs`, moving one circle in `y` can only be done by
  changing the `80`, which is a request on the callback, not on any element
  (`04-01-one-element`). It is not a splice: nothing is replaced per element,
  and the change applies to every element, so the other elements' requests
  must still fit. Until then literals inside a callback stay fixed. The
  generated unravel returns requests for the inputs of the callback, so it also
  needs a way to return an edit of the body.
- Generated bodies for a partial application need a concrete source body
  today ("generated callback partial application needs a concrete source
  body").

### Unravelling into the callbacks of higher-order functions (designed, not built)

The engine treats an argument that a callback was supplied with as an input of
the callback, and sends a request to it. A value that a lambda captures stays
pinned.

| Callback | Value | Can an edit change the value? |
| --- | --- | --- |
| `map (f x) ys`, where `f` is a named function | `x` | Yes. The request has the type that the unravel of `f` returns for that argument. |
| `map (\y -> y + k) ys` | `k` | No. |
| `map f ys` | none | |

To let an edit change `k`, the author lifts the lambda to a named function
that takes `k` as an argument, e.g. `map (add k) ys`. The language needs no
annotation for this: the signature of the unravel of `add` already declares a
request for every argument.

#### Example

`draw_window` draws one window as a group, and draws the panes of the window
with a second `map`:

```knot
facade_windows = map draw_window windows

draw_window w = group
    ( [rect w.x w.y 40 50]
        <> map (draw_pane w) (enumFromTo 0 (w.panes - 1))
    )

🧶draw_pane :: (Feed Opening, Feed Int) -> Sensitivity Node
           -> Unravelled (Sensitivity Opening, Sensitivity Int)
```

A drag of the window by 10 asks every shape of the group to move:

| Shape | Request for `w` |
| --- | --- |
| The frame `rect w.x w.y 40 50` | `x = 115` |
| Each pane, through `🧶draw_pane` | `x = 115` |

The engine joins these requests with `combine` and sends `x = 115` to the
argument of `draw_window`. The outer `map` sends that request to the entry of
the window in `windows`. Today the engine refuses this edit with "nested
callback captures its enclosing editable input".

#### The request for a function input

The request for a function input of a higher-order function is the request for
the supplied arguments of the callback. `Unraveller` gains the type parameter
`sC` for that request, and the unravel of the callback returns it beside the
request for the argument:

```knot
data Unraveller a b sIn sOut sC = Unraveller
  { forward :: a -> b
  , unravel :: a -> sOut -> Unravelled (sC, sIn)
  }
```

| Callback | `sC` |
| --- | --- |
| A named function with no supplied argument, or a lambda | `()` |
| `f x` | The request type of `x` in the unravel of `f` |
| `f x y` | The pair of the request types of `x` and `y` |

The unravel of a higher-order function returns one `sC` as the request for its
function input. It joins the `sC` of every call of the callback with `combine`
and returns `Snag` when two of them do not combine. In `🧶map`:

```knot
Prepend r more -> do
    (c, a)     <- f.unravel x r
    (cs, rest) <- walk xs more
    both       <- orSnag (combine c cs)
    pure (both, Prepend a rest)
```

The rule does not depend on lists. Every higher-order function that calls its
callback, e.g. a fold or a function that builds a list from an index, joins
one `sC` per call in the same way.

The engine sends the `sC` request to the expressions that the source supplies
to the callback, as it sends a request to any other input. A supplied
expression that reads the argument of an enclosing callback sends its request
to that argument, where the request joins the other requests of the body.

#### A supplied argument that several calls share

Several calls of one callback share its supplied arguments, in `map` and in a
chain such as `twice (add k) x`. This is the case of one input with several
uses that the engine already solves for source: it joins the requests, changes
one value, evaluates the program again and checks every request
([shared-input solving](compiler/knot-workbench/shared-input-solving.md)).
Supplied arguments need no rule of their own.

#### Open questions

- Every higher-order unravel in the Prelude changes its signature to return
  `sC`.
- An expression such as `if b then f x else g y` chooses between callbacks
  whose `sC` types differ. `Unraveller` has one `sC`.
- A lambda cannot declare a capture as an input. If lifting the lambda to a
  named function is too heavy in practice, a marker on the lambda is the
  alternative.
- A lambda that captures the argument of an enclosing callback is refused
  today. This design can keep the refusal or pin the capture.

### Requests that converge inside a callback body (not built)

The unravel that the engine generates for a callback walks the body once. It
does not solve in passes, and a `Snag` or a `Splice` from an unravel in the
body makes the generated unravel return `Snag`. The same expression can
therefore succeed in source and fail in a callback:

| Program | Request | Result |
| --- | --- | --- |
| `(a + b, a)` with `a = 1` and `b = 2` | `(10, 3)` | `a = 3`, `b = 7` |
| `map (\(a, b) -> (a + b, a)) [(1, 2)]` | `(10, 3)` for the element | fails; `(3, 7)` fits |

To build: the generated unravel solves requests that converge on one input in
the same passes as source. A `Splice` in the body stays a `Snag`, because every
element shares the body and no single place can hold the new value.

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
| `Map` | `05-05-map-insert`, `05-06-map-delete`, `05-07-map-retarget` | No unravel adds or removes an entry. Insert and delete share the list gaps in §6. Nothing chooses between editing a value and editing the key that reads it. |
| `enumFromTo` and other ranges | `04-15-generated-list`, `06-06-the-bezier-shapes` | A rule could change the ends, never one element in the middle. |
| `take` and `drop` changing their count | | Asking for a longer or shorter result could change the count. Today it is a snag. |

## 5. Whips

`#whip` is implemented in the drawing application, not in the engine. The
engine parses the annotation and hands it over; the application evaluates the
becket (the handle of the whip), places it and turns a gesture into a request on
the annotated expression.

Working today: the `IntSlider` and `ScaleHandle` beckets; `Fancy` with an
`IntSlider`; `OnNode` and `OnNodes` anchors; a live preview for every whip
through the same preview session as other edits.

Decided but not exercised: several whips on one expression are allowed.

Open:

- **An engine-level contract.** Expose evaluated anchor references and an
  evaluation identity, so an application can resolve repeated or absent output
  occurrences and reject or refresh stale handles. Define evaluation
  dependencies before execution; do not introduce output cycles. With two
  beckets written, it is time to decide what is general and what is the
  drawing library's own.
- **Types for annotation values.** Do this soon. The checker does not type the
  value of an annotation (language-spec-notes.md §15.5). A fancy whip needs it:
  the types of the whipping function, the becket and the annotated
  expression must agree.
- **Fancy whips for more beckets.** The drawing application takes `Fancy` with
  an `IntSlider` only. It finds the current value by trying every value of the
  slider, which a `Float` becket such as `ScaleHandle` cannot do. The whipping
  function must be a name: the application does not take an application such as
  `object_center_dragger "x"`.
- **Relative constrictions.** A request cannot express a change relative to the
  current value, such as "1.5 times as wide". A `ScaleHandle` therefore
  requests one absolute value. To scale several objects together, a program
  binds the handle to one scale variable and multiplies by it in the code, as
  `shapeScale` in the example drawing does.

  To explore: give `fits` the original value, as `materialize` has it.

  ```knot
  class Constriction s t where
    fits :: s -> t -> Maybe t -> Bool
    materialize :: s -> Maybe t -> Maybe t
  ```

  `fits request value original` returns true if `value` fits `request` for a
  value that was `original` before the edit. `original` is `Nothing` where no
  value existed, e.g. for a new element of a list. An absolute request ignores
  `original`. A value `v` that `materialize request original` returns fits:
  `fits request v original` is true.

  Open questions:
  - **Which value is the original.** The engine edits and evaluates again
    several times for one request (unravel-design.md §3). The original must
    stay the value from before the first edit, for `fits` and `materialize`
    alike. Otherwise the engine applies a relative request twice.
  - **When the current value fits.** An unravel stops where the current value
    fits the request. The original value does not fit "1.5 times as wide", so
    the engine must pass the value and the original separately everywhere.
  - **How a relative request unravels.** Making `x + 3` 1.5 times as large does
    not make `x` 1.5 times as large. Each unravel needs the original output to
    return a request for its input. The alternative is to convert a relative
    request to an absolute one before the unravel starts, where the original is
    known. `fits` then stays as it is.
  - **What `combine` returns** for a relative and an absolute request for one
    part. `combine` does not take the original.
- **Locating a name that a callback captures.** A whip on `k` in
  `map (\x -> x + k) xs` locates nothing, because the engine does not unravel
  through a callback to a name that the callback captures.
- **Locating through a nested callback.** The engine does not unravel from a
  callback inside a callback to the argument of the outer one, e.g. `p` in
  `map (\p -> map (\n -> n + p) ns) ps`. The located request leaves `p` open.
- **Return `anything`, not a constructor with every field open.** Several
  unravels break the open request law (unravel-design.md §2):
  - `🧶set_fill` takes the paint out of a request for a fill and returns a
    `Fill` with every field open, not `Sensitivity.Types.Fill.Any`. The other
    unravels of `DrawingUnravel.knot` that go through `ofFill`, `ofStroke` or
    `ofFont` build their requests in the same way.
  - `toSensitivity` of a tuple of requests returns `Sensitivity.Tuple2.Tuple2`
    for two open requests, not `Sensitivity.Tuple2.Any`.

  A whip locating unravel from `exactly` an object does not meet the first
  case, because that request leaves no field of the fill open. It treats a
  tuple of open requests as open. A request that an application starts from
  instead can meet the first case.

  Check the unravels that the engine generates too. The engine does not rewrite
  these requests, so each unravel needs the fix. Add a test that the request
  for the untouched part is `Any`.
- **Non-proportional scale handles.** `ScaleHandle` asks for a new value by
  proportion, which is only right when size is proportional to the bound
  value. Anything else needs a numeric solve.
- **More beckets.** A colour picker (`09-06-a-colour-whip`) and a point
  handle bound to two numbers (`09-05-a-position-handle`).
- **Whips on local values.** `#whip` attaches to top-level bindings only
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
- **`#stock(value)`** (V2, to consider). An annotation on a function that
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
`SimpleListConstriction` calls the conversion above itself: the engine
converts a request only through a declared `FromSensitivity` or
`ToSensitivity` instance (§2, "Conversions of requests"). Both conversions
narrow or keep the request.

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

- **One unravel per list function.** Each list function had one `#unravel`,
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
