---
id: ygw.vq
title: "Schematic: an off-view stub kinks when its text just fails to fit on its line"
status: done
priority: P3
created: "2026-12-22T18:38:04.466958875Z"
updated: "2026-12-22T18:46:24.833367057Z"
tags:
  - render
  - schematic
attempts: 1
---

## Summary
In a schematic view, an off-view reference whose port has no drawn wire can get a stub with a small kink: 8 units out, 8.5 down, 3 along, then the text. It looks like a drawing error next to its straight neighbours. Found in aphid-ev on upgrading from v0.2.3 to v0.3.0, view "12V supply" (`wiring/systems/lv.wb`), port `main_fuses.sw`:

| | v0.2.3 | v0.3.0 |
| --- | --- | --- |
| Stub of `sw` | `560,160 593,160` | `560,160 568,160 568,168.5 571,168.5` |
| Text `→ sp_sw_feed (bs1.b_pos, +2 more)` starts at | x = 596 | x = 574 |
| Vertical of the wire `ev` → `ev_fuses.feed` | x = 820 | x = 800 |

The router now keeps that vertical one grid step farther from the pin annotation of `feed`, which is right. The text on the stub's line then no longer counts as clear of it, so the reference falls back to a lane beside the line.

## Cause
`Placement::off_views` in `src/render/schematic/off_view.rs` tries every lane for a text before it tries a shorter text. The beside lanes are meant for a port whose drawn wire runs on along the stub's line, but they are offered to every port. Here the leader only gains the 22 units by which its text starts nearer the port.

## Reproduce
Two boxes facing each other. The left one has an east port wired to the right one, and below it an east port with only undrawn wires and a long reference. Move the right box until the text on the stub's line just fails to clear the wire's vertical.

## To decide
For a port with no drawn wire of its own, one of:
- Prefer a shorter text on the line over a longer one beside it. This loses detail in the drawing; the tooltip still has the whole list.
- Start the text nearer the port on its line when that makes it fit. The pin annotation sits above the line, so check that it stays clear.

## Acceptance Criteria
- [ ] A reference of a port with no drawn wire has a straight stub whenever some text fits on its line
- [ ] A port that also has a drawn wire keeps its leader and text beside the line
- [ ] A fixture-based test covers a reference that just fails to fit on its line
- [ ] The module docs of `off_view.rs`, and `docs/views.md` if it describes the choice, say what is preferred

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).
- `cargo fmt && cargo clippy -- -D warnings && cargo test` pass.