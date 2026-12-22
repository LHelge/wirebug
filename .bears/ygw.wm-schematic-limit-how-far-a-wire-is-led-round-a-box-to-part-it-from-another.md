---
id: ygw.wm
title: "Schematic: limit how far a wire is led round a box to part it from another"
status: done
priority: P2
created: "2026-12-22T17:20:22.030900962Z"
updated: "2026-12-22T19:06:13.696930074Z"
tags:
  - render
  - schematic
  - check
attempts: 1
---

## Summary
Found in the last review of dag.c2. `src/render/schematic/route/mend.rs` accepts any reroute that parts two wires on one line, however long. Two swapped wires between facing boxes 3 grid steps apart used to be 7 steps long with an `overlapping_wires` warning. Now one is led all the way round its box with no warning: 39 steps for a box with 2 ports on the side, 79 for 12, 191 for 40. The drawing is correct, but the user no longer gets the hint that one more grid step between the boxes would give a wire of 6 steps.

Related: in 18 of 1479 generated views, a wire more than doubled in length for no fewer crossings (cause not traced).

## Acceptance Criteria
- [ ] A reroute much longer than the original route is refused and the `overlapping_wires` warning kept (for example past some multiple of the original length; not tried)
- [ ] The cases dag.c2 fixed stay fixed, and `docs/views.md` says what happens in a tight gap
- [ ] The related long routes are traced, and fixed or explicitly left

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).