---
id: ygw.7g
title: Connector and cable designators repeated across extend fragments are not reported
status: done
priority: P2
created: "2026-12-22T17:02:42.322826597Z"
updated: "2026-12-22T18:44:03.281870365Z"
tags:
  - dsl
  - check
attempts: 1
---

## Summary
Found while implementing dag.tx. A connector or cable designator repeated across two `extend` fragments is not reported: a project with `connector j` and `cable w` in both the root component and an `extend` of it passes `check`. `duplicate_connector_name` and `duplicate_cable_name` are only checked within one definition body (`src/dsl/resolve/register.rs`), although their help says designators are unique within a component.

## Acceptance Criteria
- [ ] A designator repeated across fragments of one component is reported, with the first declaration shown in its own file (`Resolver::duplicate` in `src/dsl/resolve/mod.rs` does this for instances and ports)
- [ ] It is decided whether this is an error at once or a warning first, since projects that pass `check` today would start to fail

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).