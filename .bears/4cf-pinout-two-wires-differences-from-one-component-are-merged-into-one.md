---
id: 4cf
title: "Pinout: two wires' differences from one component are merged into one"
status: open
priority: P3
created: "2026-12-22T17:36:35.552968541Z"
updated: "2026-12-22T17:36:35.552968541Z"
tags:
  - render
  - export
---

## Summary
Found in review of dag.u6. In a pinout, a colour difference and a gauge difference declared by two different wires of the same component are shown as one: a `Unit` with `wire orange 1 [in, a.p]` and `wire red 4 [a.q, out]` around a pass-through prints `1mm² (OG 4mm² in Unit)`, which nobody declared, instead of `OG in Unit, 4mm² in Unit`. See `Otherwise::all` in `src/render/pinout/rows.rs`; `Difference` does not say which wire a value came from.

## Acceptance Criteria
- [ ] A pinout entry never combines the values of two wires into one

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).