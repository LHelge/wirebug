# Wires, cables, shields and splices

## Wires

```text
wire <color>[/<tracer>] <gauge> ["<label>"] [<end>, <end>, …];
wire <color>[/<tracer>] <gauge> ["<label>"] [<end>, <end>, …] { <key>: <value>; … }
```

```wb component
wire orange 50 "HV+" [pack.hv_pos, inv.dc_pos, conv.hv_pos];   // rail: all ends joined
wire green/yellow 2.5 "PE" [charger.pe, chassis];              // `chassis`: own port
wire red 0.5 "12V" [fuses.ecu, ecu.b_pos] {
    length: 150mm;
    type:   "FLRY-B";
    part:   "FLRY-B-0.5-RD";
}
```

- Color: IEC 60757 `black` `brown` `red` `orange` `yellow` `green` `blue` `violet` `grey` `white` `pink` `turquoise` `gold` `silver` (`purple`, `gray` mean `violet`, `grey`). Others still draw but warn (`unknown_wire_color`). Two-tone: base `/` tracer, `green/yellow`.
- Gauge: mm², positive, no unit (`invalid_gauge`). Label: optional signal name, shown in harness drawings.
- Ends: two or more (`wire_arity`), each once per wire (`duplicate_endpoint`): `inst.port` (a `pub` port, or an inline's port), or a bare name (an own port, or a splice). Two wires on one port: a double crimp.
- More than two ends is a shared rail (bus, ground, parallel coils on one enable): every end is joined and the branch point is left to the build. A physical joint is a `splice`; there is no other junction element.
- Body, in place of `;`: `length`, `type: "<string>";`, `part: "<string>";`, each optional and once. Other keys `unknown_cable_property`, repeats `duplicate_cable_property`, wrong kind `cable_property_type`. On a rail `length` is the whole rail's.
- Wire-through: a component's own wire from a `pub` port on no connector (`wire orange 50 [hv_pos, pack.hv_pos];`) and the one wire outside that ends on the port are one conductor. `wirebug export` lists and counts it once, with color, gauge, length, `type` and `part` from the outermost wire: set them there, and repeat the same color and gauge inside (the wire list's `differences` shows any that differ). Two wires on the port on one side, a cable inside, or a wire straight through a component with a `part` (a fuse holder), are not joined.
- Length: positive (`invalid_length`); bare is metres; units `m`, `cm`, `mm` written directly after the number (`150mm`; `2 m` is a syntax error; others `unknown_length_unit`).

## Cables

```wb component
cable can2 "CAN2" {
    type:   "Shielded twisted pair";
    length: 1.6;

    wire red 1.5 "12V" [ecu.pwr, rear.pwr] { length: 180cm; }
    twisted {
        wire white/blue 0.5 "CAN H" [rear.can_h, vcm.can_h];
        wire white/red  0.5 "CAN L" [rear.can_l, vcm.can_l];
        shield [vcm.shield_gnd];
    }
    shield "SHLD" [vcm.shield_gnd, rear.shield_gnd];
}
```

- `cable <name> ["<label>"] { … }`, a component member: conductors that run together; harness views draw it as a box titled with the label (default: the name). Names unique per component, `extend` parts included (`duplicate_cable_name`).
- Body, in any order: `type: "<string>";`, `length: <length>;` (only these two keys; `part` is per wire), conductors, `twisted` pairs, at most one `shield`.
- A conductor is a `wire` with exactly two ends (`cable_wire_arity`); a rail stays a loose wire. A conductor's own `length` overrides the cable's. No conductor: `empty_cable` (warning). Cable wires are ordinary connections, drawn in schematics too.
- `twisted { <wire> <wire> [<shield>] }`: exactly two wires, else a syntax error.
- `shield ["<label>"] [<end>, …];` lists the pins its drain is terminated on: one (the usual) or two; `shield ["<label>"];` lands on no pin (cut back, or bonded at a gland: say which in a comment). More than two `shield_arity`; `[]` is a syntax error. It is no conductor: no color or gauge, not counted as a wire. At most one per cable body and per pair (`duplicate_shield`). A drain may share a pin with a wire, never a splice (`shield_on_splice`). Never model a screen as a `wire`.

## Splices

```wb component
splice sp_gnd "Ground splice" {
    part:        "D-436-36";
    description: "Solder sleeve";
}
splice sp_butt;

wire black 1   "GND" [ecu.gnd,  sp_gnd];
wire black 0.5 "GND" [lamp.gnd, sp_gnd];
wire black 2.5 "GND" [sp_gnd, bat.neg];
```

- `splice <name> ["<label>"];`, or with a body of `part` and `description` (strings, once each) for the `;`, is a component member: a crimp or solder joint. Use it when legs differ in color, gauge or length, or the joint is a part.
- Wires end on it by bare name. The name must differ from every port, instance, inline, connector, cable and splice of the component (`duplicate_splice_name`); every `extend` part sees it.
- Every conductor ending on a splice is joined, splice-to-splice wires included.
- A wire to a splice has exactly two ends (`splice_wire_arity`). Fewer than two conductors: `splice_joins_nothing` (warning); two is a butt splice. A bare end that is neither port nor splice: `unknown_port`.
