<!-- 🤖🤖🤖🤖🤖🤖 -->
# Local Knot modules

The CLI and `knot-workbench::modules::ModuleGraph` load and check a local import
graph. Each module keeps its own typed AST, nominal identities, revision and source
locations. Dependency bodies are linked into one lazy executable program.

## Files and commands

`import Geometry.Mesh` resolves to `Geometry/Mesh.knot` beneath a module root.
By default the root is the entry file's directory. Use repeatable
`--module-root DIR` options for explicit roots; when present, these replace the
default. Multiple distinct files matching an import are an error, regardless of
root order. Canonical paths deduplicate symlinks/repeated roots. The dependency's
module header must match the requested name. The entry file is explicitly chosen
and may have any filename.

```sh
knot check app/Main.knot --module-root src
knot run app/Main.knot --module-root src
knot eval app/Main.knot result --module-root src
knot inspect app/Main.knot result 'show value' --module-root src
```

All five commands (`check`, `core`, `run`, `eval`, `inspect`) use the loader.
For the repository drawing:

```sh
./knotty-drawings/run.sh example-drawing.knot
```

There is no concatenation step. `Types.knot` and `KnottyDrawings.knot` use their
module names as filenames.

## Names an import brings in

| Import | Unqualified names | Qualified names |
| --- | --- | --- |
| `import X` | every export | `X.name` |
| `import X as Y` | every export | `Y.name` |
| `import qualified X as Y` | none | `Y.name` |
| `import X (a, T(..))` | `a`, `T`, its constructors and fields | the same names, as `X.name` |
| `import X (T(C, f))` | `T`, its constructor `C` and field `f` | the same names, as `X.name` |
| `import X (f)`, `f` a field | field `f` of every type, and a value `f` if there is one | the same names, as `X.name` |
| `import X hiding (a)` | every export but `a` | the same names, as `X.name` |

- A list limits the qualified names too. To use `Map` unqualified and everything
  else as `Map.name`, write both `import Map (Map)` and `import qualified Map`.
- Several imports may share a qualifier. A qualified name that two modules
  provide under one qualifier is ambiguous.
- A field is in scope if any import brings it in, `qualified` or not. Using one
  that is not is a `FieldNotImported` error, or `FieldNotExported` if its module
  does not export it. Both name the type and the module.
- An unqualified name that two imports provide, or an import and the implicit
  Prelude, is an `AmbiguousImport` error where the name is used, not at the
  import. This covers values, types and constructors.
- A module's own top-level definition shadows an imported or Prelude name.
- `import Prelude (names)` or `import Prelude hiding (names)` replaces the
  implicit import of the Prelude. `Prelude.name` works with or without it.

## Interfaces and instances

Module export lists name locally defined values and types. `T` hides its
constructors and fields; `T(..)` exports them all; `T(C, f)` exports those named.
A field name outside a `T(...)` item is an error in an export list, but not in an
import or `hiding` list. The imports that an
`EntryExtension` adds bring in no fields. Imported aliases expand to their checked
bodies, preserving any private nominal types inside. Private helpers stay
linkable but cannot be named by consumers. An invalid or duplicate entry in an
export, import or `hiding` list is rejected even when unused. Re-exporting imported names is not supported yet.

Checked interfaces carry generalized schemes, constructor arities, fully resolved
kinds, expanded aliases, operator fixities and instance contexts. Every consumer
gets fresh type variables; raw arena indices never identify a type across modules.
The interface currently owns an in-memory type arena; it is not a disk format.

Instances are visible through transitive imports, including `qualified` ones. Each dependency contributes its own instances once, including in
diamonds. Conflicting instances are errors across the complete reachable graph;
loading order does not select an implementation. A sibling module's instances do
not affect checking unless imported. Builtin and registered host module names are
reserved. Registered native types and host calls work through user modules.

The checked linker rejects duplicate globals, unresolved globals and inconsistent
host signatures. Runtime demand traces retain the original dependency file and
source span. Effects still require explicitly running an IO action.

## Rust embedding

1. Call `ModuleGraph::load(entry, roots, host_declarations)`, or
   `load_with_source` to replace the entry text without writing a temporary file.
   `modules` is ordered dependencies first, with the entry last. Retain each
   module's source and revision for diagnostics/Tangle.
2. Optionally call `graph.prepare_query(module_name, exact_span, expression)`.
   Replace that module's typed program with the returned program and use its
   diagnostic source for that revision. Queries check against the same imported
   interfaces and still cannot change the original bindings' types/constraints.
3. Obtain bundled library core via `Libraries::load`, then pass it and the graph's
   typed programs to `knot_core::link::link`. Pass the same host declarations used
   during checking.
4. Create a Twine session (`Session::with_hosts` for native extensions) and demand
   the desired roots. Prepared inspector queries remain lazy and bounded.

A prepared query still requires a new session; this is not live query attachment.

## Boundaries and next work

Cyclic module imports, package/network resolution, re-exports, incremental
compilation and disk serialization of user interfaces are deferred. Recursive
bindings within a module work. Module files are all loaded/checked before execution;
language laziness does not imply lazy filesystem loading.

User modules are rebuilt on every load. Only bundled-library core has a compilation
cache. Revision identities and opt-in dependency tracking are
implemented separately. Next are closed-result/native-snapshot reuse across edits,
then lazy structures and closures. Runtime reuse does not require a module
compilation cache.
