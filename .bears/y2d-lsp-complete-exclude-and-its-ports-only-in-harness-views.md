---
id: y2d
title: "LSP: complete `exclude` and its ports only in harness views"
status: open
priority: P3
created: "2026-12-22T17:45:14.996330308Z"
updated: "2026-12-22T17:45:14.996330308Z"
tags:
  - lsp
---

## Summary
Found while documenting the LSP for epic dag. Completion after `exclude <name>.` offers ports in every kind of view, while `exclude` is only valid in harness views, and completion of the name itself is already limited to them. The `exclude` keyword is offered in every kind of view too. See `src/lsp/complete.rs`.

## Acceptance Criteria
- [ ] `exclude` and its targets are completed only where the line is valid, consistently
- [ ] The LSP section of `ARCHITECTURE.md` matches

## Testing
- Unit tests beside the code (never against `examples/`).