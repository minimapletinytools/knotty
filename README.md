<!-- 🤖🤖🤖🤖🤖🤖 -->
Knot Tangle and Twine are works in progress. The spec and reference implementations are still being built out. This repo serves docs and demo of the development. Stay tuned.

# Knot

Knot is a programming language designed for programmatic CAD applications. Designs are represented as knot programs running in an application specific runtime. 

Knot is essentially a generous subset of Haskell with record syntax from Elm and annotations. 

Knot omits many of haskell's advanced type featurese but keeps typeclasses. 

Knot's novel addition is its *unravel* system:

Unravels are composeable pullbacks annotated on knot functions allowing a program to "unravel" target output values into source changes. 

All knot builtins come with their own unravels which can compose to an unravel for any function. However such unravels are usually not solveable. Instead, agentically authored program-specific unravels allow customizing how outputs unravel into source code on a per program basis. Together with *whips* which bind output objects with unravel entry points, you both author the porgram and the UI to unravel and modify the program together!!

The knot language is describe in language-spec-notes.md but it is essentially as described above. The unravel system is described in unravel-design.md and is the more interesting document.

## Current State

The unravel system as described in unravel-design.md is still in R&D. The implementation is likely buggy and the definitions may not be well defined in all edge cases.

The Knot language is largely settled and is essentially a subset of Haskell with a few syntax changes. The syntax details may still change but the overall structure is settled.
t
# Tangle 

Knot programs can be alternatively be visualized in Tangle, the node graph representation of knot.

Tangle provides an injective reverse mapping to the knot source code thus edits can be made in the Tangle node graph UI while ultimately still represented as knot program. 

Most knot language features can be represented in Tangle. Some features are omitted by design as they aren't useful to visualize or modify in Knot.

Tangle is intended as a high level visualization of the underlying program. Programs are likely to be agentically written and such a visualization is helpful for both programmers and non programmers alike.

## Current State

Tangle provides node graph representations for all knot syntax it intends to support. The exact representations are still in progresss and expected to change a lot. Editting tangle graphs directly is not supported yet.


# Twine 

Twine is the runtime engine for knot programs. Applications host the twine engine and inject their own types and functions so that knot programs can generate output for the application.

Twine must also host the unravel engine to generate source edits and efficiently revaluate changes in realtime. Towards this end, Twine is carefully optimized with source tracking, JIT compliation, and caching for partial reevaluation in order to enable this. 

Application specific knot programs can declare *whips* which declare a UI object that binding an unravel entry point to the objects created by the program.

## Current State

Twine is vibed and working with a handful of operations giving sub 30ms for typical scene edits in the knotty-drawings demo app. Further optimizations around JIT compilation and incremental re-evaluations have not been implemented.