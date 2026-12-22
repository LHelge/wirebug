---
id: 6uf
title: "Harness: a wire label can run past the edge of the drawing"
status: done
priority: P3
created: "2026-12-22T15:28:08.352675823Z"
updated: "2026-12-22T15:31:19.702036878Z"
tags:
  - render
  - harness
attempts: 1
---

## Summary
The canvas of a harness view is sized without the labels of its loose wires. `Layout::viewbox` in `src/render/harness/layout.rs` grows over the boxes, the cable strands, the wire ends and the lanes. The label of a wire with no lane is centred on the wire, so near the edge of the view it can be wider than the 48 px margin and is cut off. Found in aphid-ev (`6duk.vk`), where the labels fit in v0.2.3 only because the margin is just wide enough.

## Reproduce
In `tests/fixtures/basic_project/main.wb`, label the first wire "A LONG LABEL ON A RAIL", and include `pack.hv at (0, 0)` and `inv.hv at (0, 14)` in "Main Harness". The label is cut after "50m".

## Acceptance Criteria
- [ ] The canvas of a harness view contains the label of every loose wire, on all four sides
- [ ] A fixture-based test asserts it for a wire at the edge of the view

## Implementation Notes
- `annotation_bounds` on the loose wire already gives the box to grow over. It uses the text of `annotation()`, so a shortened label is measured as drawn
- Related: `ubt` moves the wires this shows on, but a long label on any wire near the edge has the same problem

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).
- `cargo fmt && cargo clippy -- -D warnings && cargo test` pass.