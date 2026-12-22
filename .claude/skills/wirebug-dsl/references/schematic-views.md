# Views in general, and schematic views

```text
view <schematic|harness|pinout> "<title>" [for <Component>] { … }
```

- Top level; other kinds `unknown_view_kind`. Titles unique per project (`duplicate_view_title`, warning). Body, in any order: at most one `grid: <n>;` and one `enclosure { }` (`duplicate_view_item`), any number of `include`s, `exclude`s and `text`s.
- The **subject** is the component the view documents; every include resolves against it. Without `for` it is the file's single top-level component (in an `extend` file, the extended one); with none or several, `for` is required (`view_subject`). `for` names a top-level component defined or `use`d in the file (`undefined_type`; a connector type `view_subject_not_component`). The subject must be placed in the design (`uninstantiated_view_subject`).
- `grid:` is drawing units per cell, positive (`invalid_grid`), at least 7.5 in a schematic (`grid_too_fine`). Every position counts grid cells (negative is fine), never pixels.
- Includes may touch, not overlap (`overlapping_includes`), each target once (`duplicate_view_include`). At most 8192 units per side (`view_too_large`): split it.
- Views never list wires: they draw those between what they show.

## Schematic

```wb view
grid: 20;

enclosure {
    hv_pos at (west, 4);
    sense  at (2, north);
}

include pack at (2, 5) ports {
    east: hv_pos, hv_neg;
}
include inv at (20, 2) ports {
    west:  dc_pos, dc_neg;
    south: enable;
}
include conv at (20, 18);

text "120 Ω termination" at (8, 4);
```

- `include <instance> at (x, y) [ports { <side>: <port>, …; … }]` centres the box on the point; `;` only without `ports`. Instances only (an inline or splice is `wrong_include_form`).
- Sides `north` `east` `south` `west` (`unknown_port_side`). Order: top to bottom on west and east, left to right on north and south; repeated side lines join. Only `pub` ports, once per include (`duplicate_view_port`).
- The listing is the scope: unlisted ports are hidden (no `ports` block draws a bare box), and a wire is drawn only between listed ports or enclosure ports. A listed port wired to something not shown gets a stub naming the far end (`→ vcm.can_h`, `→ sp_gnd (lamp.gnd, +1 more)`). No splice or inline is drawn; the ports they join show connected.
- Sides are authored, never guessed: put a port on the side facing what it wires to, and align boxes so wires run straight. Ports sit two grid steps apart; a wired port needs two clear steps before the box it faces (`include_too_close`); a walled-in wire is `unroutable_wire`. Two wires that swap places between facing boxes need four steps, more wires more, else they share a line (`overlapping_wires`): widen the gap or list both sides in the same order. Leave a box's title row free. Pins show beside ports, `x1:2` with several connectors: keep designators short.
- `enclosure { <port> at (<x>, <y>); … }` draws the subject as a dashed box around the includes, with its own `pub` ports on the edge (`unknown_port`, `private_port`, each once `duplicate_view_port`). One coordinate is a side (`west`/`east` as x, `north`/`south` as y), the other a grid position along that edge (`enclosure_anchor`). An own port it does not place gets a `→ <port> (leaves <Subject>)` stub; `enclosure { }` draws the box alone.
- `text "<label>" at (x, y);` is a boxed note centred on the point; schematic only (`unsupported_view_text`), not overlap-checked. The old `text <name> at (x, y) "<label>";` warns (`deprecated_text_syntax`; a repeated name `duplicate_view_text`): write the label first.
