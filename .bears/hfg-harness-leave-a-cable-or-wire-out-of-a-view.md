---
id: hfg
title: "Harness: leave a cable or wire out of a view"
status: done
priority: P3
created: "2026-12-22T15:28:08.364447351Z"
updated: "2026-12-22T15:46:02.776088152Z"
tags:
  - dsl
  - render
  - harness
attempts: 1
---

## Summary
A harness view draws every conductor whose two ends land on what it includes, and there is no way to leave one out. A view of one bus then also carries whatever else runs between the same connectors. In aphid-ev the view "CAN harness" (`wiring/looms/`) also draws the ground, safe power and interlock of the five-core cable between the packs, and the EV signal lead between the inverter and the charger. Found in aphid-ev (`6duk.vk`).

## To decide
- The form: a list of what to leave out, or a list of the only cables and wires to draw
- Whether it names whole cables and loose wires only, or single conductors of a cable as well. "CAN harness" needs the second to draw just the CAN pair of the five-core cable

## Acceptance Criteria
- [ ] A harness view can leave out a conductor that runs between two connectors it includes
- [ ] A pin that then carries no conductor in the view is not in its pin table
- [ ] A conductor left out of one view still gets `undrawn_conductor` unless another harness view of the component draws it
- [ ] A name that matches nothing in the view is a diagnostic
- [ ] `docs/views.md`, the agent skill, `fmt`, the LSP and the TextMate grammar know the new form

## Testing
- Unit tests beside the code; end-to-end coverage via `tests/fixtures/` (never `examples/`).
- `cargo fmt && cargo clippy -- -D warnings && cargo test` pass.