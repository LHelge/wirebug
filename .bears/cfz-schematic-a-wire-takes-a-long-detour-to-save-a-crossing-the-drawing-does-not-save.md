---
id: cfz
title: "Schematic: a wire takes a long detour to save a crossing the drawing does not save"
status: open
priority: P3
created: "2026-12-22T19:06:48.999989063Z"
updated: "2026-12-22T19:06:48.999989063Z"
tags:
  - render
  - schematic
---

## Summary
Found while implementing ygw.wm (first seen in the last review of dag.c2). In a few schematic views a wire is led more than twice its shortest way without the drawing having fewer crossings: 19 wires in 3978 generated views, with mending off.

## Cause
The crossing toll in the router (`Tolls::cross`). A crossing is priced above any length, so one toll fewer buys any detour with as many bends. The toll also counts meetings on the routes before nudging, which can differ from the crossings finally drawn. With the toll at zero, 18 of the 19 return to their old length. Mending and pin annotation lanes play no part.

## Reproduce
The blue wire is 42 steps with 3 crossings in the view; without the toll it is 20 steps with 2.

```
component Sys {
  a: Ta;
  b: Tb;
  wire red 1 [b.p6, b.p1];
  wire blue 1 [b.p7, a.p7];
  wire green 1 [a.p4, b.p8];
  component Ta { pub port p4 "P4"; pub port p7 "P7"; }
  component Tb { pub port p1 "P1"; pub port p6 "P6"; pub port p7 "P7"; pub port p8 "P8"; }
}
view schematic "V" for Sys {
  grid: 20;
  include a at (1, 0) ports { east: p4; north: p7; }
  include b at (11, 0) ports { east: p1; south: p6, p7, p8; }
}
```

## To decide
A finite price changes views that need no mending. Measured on the generated views: 60000 (40 steps at grid 15) shortened 5 of the 19, with 4 more crossings in 18728 and 0.3% less wire in total; 30000 (20 steps) shortened 9, with 93 more crossings. Counting the crossings as drawn was not tried.

## Acceptance Criteria
- [ ] The view above draws the blue wire without the detour, or it is decided that the toll stays as it is and why
- [ ] The views in `tests/fixtures/tied_routes_project` keep the routes their tests ask for
- [ ] `ARCHITECTURE.md` (Connector routing) says how a crossing is priced against length

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).