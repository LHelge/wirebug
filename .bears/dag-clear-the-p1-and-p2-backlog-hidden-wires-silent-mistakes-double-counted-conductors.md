---
id: dag
title: "Clear the P1 and P2 backlog: hidden wires, silent mistakes, double-counted conductors"
type: epic
status: open
priority: P1
created: "2026-12-22T15:51:52.549467615Z"
updated: "2026-12-22T15:51:52.549467615Z"
tags:
  - render
  - dsl
  - export
---

## Summary
The remaining P1 and P2 tasks of the backlog, done as one run: wires, titles, annotations and codes that hide each other in schematics; harness conductors hidden behind their own boxes; `connector_type` mistakes accepted silently; duplicate-declaration labels that may point into the wrong file; and boundary wires counted twice by the exports.

The branch also carries the work that preceded the epic: `exclude` in harness views, the harness canvas sized for wire labels, and the split agent skill.

## Acceptance Criteria
- [ ] Every sub-task's acceptance criteria are met, or what is left is filed as a task
- [ ] `check`'s layout lints and `render` agree, and output stays deterministic
- [ ] `ARCHITECTURE.md`, `docs/` and the skill (`skill/`) match the behaviour