---
id: b7z
title: Warn when a wire through a component's boundary disagrees with the conductor it continues
status: open
priority: P3
created: "2026-12-22T17:24:59.560250779Z"
updated: "2026-12-22T17:24:59.560250779Z"
tags:
  - dsl
  - check
---

## Summary
Found while implementing dag.u6. When a boundary wire inside a component and the conductor it continues disagree in colour, gauge, type or part, only the exports show it (`differences` in the wire list, `differing` in the BOM). `check` says nothing. In `examples/`, the fan supply (`Vehicle.fuses.fan_12v`) is red 4 mm² inside the fuse box and 2.5 mm² outside.

## Acceptance Criteria
- [ ] Decide whether `check` warns when joined wires disagree, using the join rule in `src/export/join.rs` rather than a second one
- [ ] The disagreement in `examples/` is settled

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).