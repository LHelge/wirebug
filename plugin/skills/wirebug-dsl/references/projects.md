# Projects, files and `extend`

A project is a directory with a `wirebug.toml` and the entry file `main.wb`, which defines exactly one top-level component, the design root (`no_root`).

```toml
[project]
name    = "my-project"   # required
version = "0.1.0"        # required; optional: description, authors = [..], license, revision, date
```

No other key. Drawings are stamped with name, version, revision and date; `revision` defaults to the git commit.

A file is loaded only when a `use` or `fragment` names it, starting from `main.wb`. Directories are for humans: hierarchy comes only from `use`, `fragment` and nesting. A file holds, in any order: `use`, `fragment`, `component`, `extend`, `connector_type`, `view`.

Conventional layout for a larger project:

```text
main.wb          # root component + overview view
systems/*.wb     # extend file per logical system: its instances, its signals' wires, its schematic views
looms/*.wb       # extend file per physical bundle: its multi-system cables and harness views
components/**    # one type per file; shared connector types in components/connectors.wb
```

Declare each instance in one file (its system's); a cross-system wire goes with the system owning the signal; a multi-system cable in its loom; a view beside the component it documents.

```wb
use Inverter from "components/inverter.wb";
fragment "systems/traction.wb";
```

- `use <Name> from "<path>";` loads the file (path relative to this file) and imports one top-level component or connector type. Nested definitions cannot be imported. `use_not_found` (no file), `unresolved_import` (no such name), `unused_import` (warning).
- `fragment "<path>";` loads a file without importing a name: its top-level `extend`s merge into the same-named component in scope here, its views render. To place a component it defines, `use` it. `unused_fragment` (warning) when the line adds nothing, its help says why; `duplicate_fragment` when one file names the same file twice.
- A file loads once however often it is named; cycles are fine.

## `extend`

```wb
// main.wb
use Battery from "components/battery.wb";
fragment "systems/traction.wb";

component Vehicle {
    pack: Battery "Battery";
}
```

```wb
// systems/traction.wb
use Inverter from "../components/inverter.wb";

extend Vehicle {
    inv: Inverter "Inverter";
    wire orange 50 "HV+" [pack.hv_pos, inv.dc_pos];   // `pack` is declared in main.wb
}
```

- The parts merge into one flat namespace: any part's wires and views use names from every part.
- Top level only (`nested_extend`). The component must be in scope where the file is pulled in (`orphan_fragment`, its help names the `use` to add): a file of only `fragment` lines pulling in further `extend` files needs `use Vehicle from "../main.wb";` (or an `extend` of its own).
- Each part `use`s the types it places. Part data is set once across all parts.
- `use Vehicle from "systems/traction.wb";`, naming the extended component, is an older spelling of `fragment`; it still works, but write `fragment`.
