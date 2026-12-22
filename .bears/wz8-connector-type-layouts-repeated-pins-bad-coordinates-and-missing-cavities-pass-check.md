---
id: wz8
title: "`connector_type` layouts: repeated pins, bad coordinates and missing cavities pass check"
status: open
priority: P3
created: "2026-12-22T17:08:20.723087343Z"
updated: "2026-12-22T17:08:20.723087343Z"
tags:
  - dsl
  - check
---

## Summary
Found while implementing dag.ch. `check --strict` reports none of these mistakes in a `connector_type`:
- a pin listed by two `cavity` lines
- fractional or negative cavity coordinates, which the pinout renderer truncates or clamps (`as u32`)
- a port pin that the type's layout does not have

A key set twice also passes, with the later value winning; v4h covers that one.

## Acceptance Criteria
- [ ] Each of the three is a diagnostic at the value in question, or explicitly allowed and documented
- [ ] `docs/connectors.md` and the skill match

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).