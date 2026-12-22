---
id: jwb
title: "Harness: cable boxes over connector tables, drain leads and crowded gaps"
status: open
priority: P3
created: "2026-12-22T16:56:45.642509872Z"
updated: "2026-12-22T16:56:45.642509872Z"
tags:
  - render
  - harness
---

## Summary
Found while implementing and reviewing dag.4e (conductors within one harness column).
1. A cable box can overlap a connector table: it is centred on the spine at its strands' mean height and kept clear only of other boxes and lanes on the spine. `check` does not report it, since cable boxes are not includes.
2. A shield's drain lead is still one direct curve, so in a single-column view with a shielded cable it can probably run behind a table (read from the code, not reproduced).
3. With four or more wires crossing one gap of about 34 to 43 units, the fourth still runs behind the lower table although there is room (`free_crossing` in `src/render/harness/column.rs`; a middle pitch of twice `TIGHT_PITCH` may do, not tried).
4. Detours avoid boxes, not other wires or labels: at the tightest packing labels overlap, and a crossing can run over another lane's label.

## Acceptance Criteria
- [ ] A cable box never covers a connector table, or `check` reports it
- [ ] The drain lead case is reproduced and fixed, or disproved
- [ ] Points 3 and 4 are fixed or explicitly left

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).