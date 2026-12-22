# Harness and pinout views

What every view shares (title, subject, grid, overlap) is in [schematic-views.md](schematic-views.md).

## Harness

```wb view
include ecu.x1          at (0, 0);
include bms.x2          at (30, 0);
include sp_gnd          at (15, 10);
include ic_pedal.female at (30, 12);
```

- A target is `<instance>.<connector>` (`unknown_connector`), `<inline>.male` or `<inline>.female` (a declared half, `undeclared_inline_half`; one half per inline per view), or a bare splice, drawn as a dot. No `ports` block (`wrong_include_form`) or sides: a pin table shows only pins with a conductor in the view, facing its cables.
- A conductor is drawn when both its ends land on included connectors or splices; a cable's run through its box. Ends on connectorless or own ports are not drawn: put such a port in a `connector`.
- `exclude <cable>;` (`unknown_cable`) leaves out a whole cable, `exclude <instance>.<port>;` all that ends on that pin; harness only (`unsupported_view_exclude`), each once (`duplicate_view_exclude`). Leaves nothing out: `unused_exclude` (warning).
- Once a component has a harness view, every conductor between its children's connectors, or to its splices, must be drawn in one of them (`undrawn_conductor`, warning). A rail counts per segment (`[a, b, c]` is `a–b`, `b–c`); an inline counts when either half is included.

## Pinout

```wb view
include hv      at (0, 0);
include control at (14, 22);
```

- A target is a connector of the subject itself (`include control`, not `include inv.control`); no `ports` block. It draws the connector type's layout, seen from the harness side, above a crimp table of each pin's port and conductors. Keep cavity labels short.
