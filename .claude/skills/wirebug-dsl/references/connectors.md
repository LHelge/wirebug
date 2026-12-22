# Components, connectors, layouts and inlines

## Components and part data

```wb
component BatteryPack {
    part:         "BP-96S";
    manufacturer: "Acme";
    description:  "96S traction pack";
    rating:       "400 V";

    component Stack {               // nested: only BatteryPack can place it
        pub port pos "+";
        pub port neg "-";
    }

    stack: Stack "Cell stack";

    pub port hv_pos "HV+";
    pub port hv_neg "HV-";
    port test "TEST";               // private

    wire orange 50 [hv_pos, stack.pos];
    wire orange 50 [hv_neg, stack.neg];
}
```

- A component is a type: `pub` ports are its interface, instances and wires its implementation. `duplicate_type`; a component placing itself is `containment_cycle`.
- `<name>: <Type> ["<label>"];` places an instance. The type is defined in this file, `use`d, or nested in the enclosing component (`undefined_type`). The label (default: the name) shows in drawings. Names unique per component (`duplicate_instance`).
- `[pub] port <name> "<label>" [pin N | pins [N, …]];` — the name is for wires and views, the label for drawings. Port names are unique across the component, connectors included (`duplicate_port`). Only `pub` ports are reachable from outside as `inst.port` (`private_port`); the component's own wires reach its ports by bare name.
- Visibility does not pass through levels: expose an inner port by wiring a `pub` port through (`hv_pos` above).
- Part data: `part`, `manufacturer`, `description`, `rating`, as `key: "string";` lines anywhere among the members. Each optional and set once (`duplicate_cable_property`), always a string (`cable_property_type`), no other key (`unknown_cable_property`). It belongs to the type; the bill of materials lists it, and what is inside the component too (a unit bought complete cannot be marked), no view draws it. Put part numbers here, not in labels or comments. A type after the colon makes an instance: `part: Fuse;` places a `Fuse` named `part`.

## Connectors

A connector groups the ports in one housing and gives their pins. It is not a namespace (its ports are still `inst.port`); pins never change connectivity.

```wb
connector_type Dt06_6s "Deutsch DT06-6S" {
    part: "DT06-6S";
    layout grid { rows: 2; cols: 3; numbering: odd_even; }
}

component Ecu {
    connector x1 "Deutsch DT04-4P" {
        pub port b_pos "B+"  pin 1;
        pub port gnd   "GND" pins [2, 3];   // ganged for current
        port spare     "SPARE";             // pin not known yet
    }

    connector x2: Dt06_6s {
        pub port can_h "CAN H" pin 1;
        pub port can_l "CAN L" pin 2;
    }
}
```

- `connector <name> ["<description>"] { <port>* }` describes the housing in place; `connector <name>: <Type> { <port>* }` uses a connector type in scope (`undefined_connector_type`). The name is the **designator**, required and unique per component, `extend` parts included (`duplicate_connector_name`); views include it as `inst.x1`. The body holds only ports, `pub` and private mixed.
- Pins are positive integers (`invalid_pin`); a pin belongs to one port per connector (`duplicate_connector_pin`). A pin on a port outside any connector warns (`bare_port_pin`).
- `connector_type <Name> "<description>" { … }` is top level and `use`-importable; the description is required. Its body: `key: value;` lines (string or number; `part` is shown on drawings and the BOM, any other key is a free-form note, unchecked and shown nowhere, so mind the spelling of `part`) and at most one layout (`duplicate_connector_layout`). Without a layout a pinout view draws the table only.
- Layouts are seen **from the harness side** (wire entry): mirror a mating-face datasheet drawing.
- `layout grid { rows: N; cols: N; [numbering: <mode>;] }`, in this order. Modes: `row_major` (default: left to right, row by row), `odd_even` (column first: on 2×N odd pins on one row, even on the other), `clockwise` (on 2×N the upper row left to right, the lower mirrored), `counter_clockwise` (on 2×N the upper row mirrored, the lower left to right); any other is `unknown_grid_numbering`.
- `layout face { cavity <pin> at (x, y) [size large]; … }`, one or more cavities, for any other shape. Slot coordinates, `x` right, `y` down; `size large` fills 2×2 slots and is the only size (`unknown_cavity_size`); the drawing starts at the first occupied slot.

```wb
connector_type InverterControl "Inverter control 6p" {
    layout face {
        cavity 1 at (0, 0) size large;
        cavity 2 at (2, 0) size large;
        cavity 3 at (4, 0);
        cavity 4 at (4, 1);
    }
}
```

## Inline connectors

```wb component
inline ic_pedal "Pedal branch" {
    male:   Dt04_3p;
    female: Dt06_3s;
    port apps1 "APPS1" pin 1;
    port gnd   "GND"   pin 3;
}
```

- `inline <name> ["<label>"] { … }`, a component member: a mated plug and receptacle where one loom hands over to another. One port set, two halves: pin N mates with pin N.
- `male: <Type>;` and `female: <Type>;` name each half's connector type; each optional, once (`duplicate_inline_half`), no other key (`unknown_inline_property`); halves and ports in any order.
- Ports take no `pub` (`inline_pub_port` warns): they are reachable anywhere in the component.
- It shares the instance namespace (`duplicate_instance`): wires end on `ic_pedal.apps1`. Both looms' conductors end on the same ports; that is the continuity.
- A harness view includes one half, the one built onto its loom (`include ic_pedal.female`); never both halves in one view, never in a schematic.
