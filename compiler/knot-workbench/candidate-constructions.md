<!-- 🤖🤖🤖🤖🤖🤖 -->
# Creation boundaries

`Constriction.materialize` supplies candidate values at engine-supported creation
and replacement boundaries. The engine passes it `Just` of the current value at
the boundary. Lists materialize their missing suffix with no current value;
products need a candidate for every new field. Unspecified fields with no
current value and no default fail.

The engine reconstructs source from the value. Source templates and `#materialize`
registrations are removed. Preserving factory-call expressions and wrapping existing
source are deferred. See factory policies for ordinary
Knot helpers that construct candidates.
