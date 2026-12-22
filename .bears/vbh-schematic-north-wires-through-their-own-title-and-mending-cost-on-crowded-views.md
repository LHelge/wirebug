---
id: vbh
title: "Schematic: north wires through their own title, and mending cost on crowded views"
status: open
priority: P3
created: "2026-12-22T16:56:45.654022347Z"
updated: "2026-12-22T16:56:45.654022347Z"
tags:
  - render
  - schematic
---

## Summary
Left by dag.c2 (schematic router).
1. The wire of a north port under a component's title still runs through that title, for example VCM in the example's Charging control view and Fuse Box in Cooling system. dag.c2 decided to leave titles as they are; `ARCHITECTURE.md` gives the reason.
2. `check` on very crowded large views takes 0.1-0.2 s, because each mending trial nudges the whole drawing again. Re-nudging only what the moved wire touches would cut it.
3. On grids finer than 15, a code on a short wire annotated at both ends still sits under the annotations.

## Acceptance Criteria
- [ ] A north port's wire no longer makes its component's title hard to read, or the decision to leave it is confirmed
- [ ] Points 2 and 3 are fixed or explicitly left

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).