---
id: mwg
title: "BOM: mark a component that is bought complete"
status: open
priority: P3
created: "2026-12-22T17:24:59.534681836Z"
updated: "2026-12-22T17:24:59.534681836Z"
tags:
  - dsl
  - export
---

## Summary
Left open by dag.u6. The model has no marker for a component bought complete, so the BOM lists its internal wiring and parts even when it is bought as a unit, and a container with ports of its own is listed as an unspecified component. The limit is documented in README, `docs/components.md` and the skill. A marker is new `.wb` syntax, which dag.u6 ruled out.

## Acceptance Criteria
- [ ] Decide on a marker (its syntax and what it means for the wire list, pin tables and BOM), or confirm the documented limit
- [ ] If built: a component so marked is one BOM line and its inside is not listed

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).