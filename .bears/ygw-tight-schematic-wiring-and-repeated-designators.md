---
id: ygw
title: Tight schematic wiring and repeated designators
type: epic
status: done
priority: P2
created: "2026-12-22T18:40:30.086525486Z"
updated: "2026-12-22T19:20:14.301180269Z"
tags:
  - render
  - dsl
---

## Summary
The remaining P2 tasks of the backlog and 7ba, done as one run: a schematic wire led a very long way round a box without a warning, an off-view stub that kinks beside its straight neighbours, and connector and cable designators repeated across `extend` fragments that `check` lets pass.

## Acceptance Criteria
- [ ] Every sub-task's acceptance criteria are met, or what is left is filed as a task
- [ ] `check`'s layout lints and `render` agree, and output stays deterministic
- [ ] `ARCHITECTURE.md`, `docs/` and the skill (`skill/`) match the behaviour