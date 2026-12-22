---
name: wirebug-dsl
description: "Use when writing, editing, reviewing or discussing wirebug files (.wb), a text language for electrical schematics and wiring harnesses, or when designing an electrical system or wiring loom as text in a wirebug project."
metadata:
  wirebug-version: "0.3.0"
---

# wirebug DSL

`.wb` files describe an electrical system: component types, the instances of them, the wires between those, and the views that draw it all. This page is enough for common edits. Write no syntax that neither it nor a reference shows; when something is awkward to express, ask rather than invent.

## Work loop

```sh
wirebug check --strict    # after every edit; warnings are fatal, and the help of each problem says the fix
wirebug fmt               # format in place
wirebug render            # draw every view to <root>/out (--png, --pdf, --embed)
```

Also `wirebug init [dir]` (scaffold) and `wirebug serve` (live preview). Commands find the project by walking up to `wirebug.toml`.

## References

Read the one that covers the task before writing anything this page does not show:

| Read | For |
|---|---|
| [references/projects.md](references/projects.md) | `wirebug.toml`, file layout, `use`, `fragment`, splitting a component with `extend` |
| [references/connectors.md](references/connectors.md) | component rules, part numbers, pins, `connector_type`, cavity layouts, `inline` plug pairs |
| [references/wiring.md](references/wiring.md) | wire colors, lengths and properties, rails, `cable`, `twisted`, `shield`, `splice` |
| [references/schematic-views.md](references/schematic-views.md) | rules all views share; box placement, `enclosure`, `text` |
| [references/harness-views.md](references/harness-views.md) | harness views, `exclude`, conductors in no view; pinout views |

## A whole project file

```wb
component Vehicle { // the root: the one component of main.wb
    ecu:  Ecu  "ECU"; // instance: name, type, label
    lamp: Lamp "Lamp";

    wire black 1 "GND" [ecu.gnd, lamp.gnd]; // color, mm², label, two or more ends
    cable feed "Lamp feed" { // conductors that run together
        length: 1.2; // metres; or 150mm, 80cm
        wire red        1   "LAMP"  [ecu.lamp_out, lamp.pwr];
        wire white/blue 0.5 "SENSE" [ecu.sense,    lamp.sense];
    }

    component Ecu {
        connector x1 "Deutsch DT04-4P" { // groups ports in a housing, gives pins
            pub port lamp_out "LAMP"  pin 1;
            pub port sense    "SENSE" pin 2;
            pub port gnd      "GND"   pins [3, 4];
        }
    }

    component Lamp {
        connector x1 "Lamp 3p" {
            pub port pwr   "PWR"   pin 1;
            pub port sense "SENSE" pin 2;
            pub port gnd   "GND"   pin 3;
        }
    }
}

view schematic "Overview" {
    include ecu at (0, 0) ports { // box centre in grid cells, y down
        east: lamp_out, sense, gnd; // ports by side, in order
    }
    include lamp at (20, 0) ports {
        west: pwr, sense, gnd;
    }
}

view harness "Lamp loom" {
    include ecu.x1  at (0, 0); // connectors, not instances
    include lamp.x1 at (30, 0);
}
```

## Rules to get right

- A statement ends with `;`. A `{ }` block ends at `}` with **no** `;`. Comments are `//` only.
- Types are CamelCase, everything else snake_case. A string is a label, never a reference.
- One type per file, brought in with `use Lamp from "components/lamp.wb";`. Only files reached from `main.wb` by `use` or `fragment` load.
- Only `pub` ports are reachable as `inst.port`, two parts at most: a connector is no namespace (`ecu.gnd`, never `ecu.x1.gnd`), and an inner port gets out only by a wire to a `pub` port of the component around it. A bare name in a wire is the component's own port or a splice.
- A wire with more than two ends is a rail that joins them all; a cable's wires have exactly two. A physical joint is a `splice`, a screen a `shield`: never a wire.
- Views never list wires. A schematic draws a wire when both its ports are listed, a harness when both its connectors are included. Put each port on the side facing what it wires to; keep two free steps in front of it and the row above each box free.
- Once a component has a harness view, one of its harness views must draw every conductor between its children's connectors.
- Ports: `_pos`/`_neg` power, `_p`/`_n` signal pairs, `_h`/`_l` differential. Keep labels short: `"HV+"`.
- Names are ASCII letters, digits and `_`, case-sensitive. Strings are one line with no escapes. Numbers are plain decimals (`-2`, `0.5`, not `.5`); only a length takes a unit, and a name touching digits reads as one: `cavity 1 at`, never `cavity 1at`.

**Reserved** words are never names (rename `wire` to `wire_1`):

`use` `component` `extend` `connector_type` `connector` `inline` `port` `pub` `pin` `pins` `wire` `cable` `twisted` `view`

**Contextual** words are keywords only where their statement starts, names elsewhere:

`from` `fragment` `shield` `splice` `for` `include` `exclude` `text` `at` `grid` `enclosure` `ports` `layout` `face` `cavity` `rows` `cols` `numbering` `size`
