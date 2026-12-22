//! End-to-end check of the `exclude_project` fixture: a harness view that
//! leaves out single cores of a cable, a loose wire and a whole cable that
//! run between connectors it includes, and a second view that draws them.
//!
//! Tests never target `examples/`: it is free to change.

use std::path::Path;

use wirebug::check_project;
use wirebug::render::{SvgMode, render_views};

/// The SVG of the fixture's view titled `title`. The fixture checks clean:
/// what one view excludes the other draws, so no conductor goes missing.
fn view(title: &str) -> String {
    let main = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exclude_project/main.wb");
    let report = check_project(Some(&main));
    assert!(
        report.problems.is_empty(),
        "fixture should check clean: {:?}",
        report.problems
    );
    let design = report.design.expect("a design");
    render_views(&design, SvgMode::Standalone)
        .into_iter()
        .map(|view| view.expect("view renders"))
        .find(|view| view.title == title)
        .unwrap_or_else(|| panic!("view {title:?}"))
        .svg
}

#[test]
fn excluded_conductors_are_not_drawn_and_the_rest_of_their_cable_is() {
    let svg = view("CAN harness");
    assert_eq!(svg.matches("CAN H · 0.5mm² · WH/BU").count(), 2);
    assert_eq!(svg.matches("CAN L · 0.5mm² · WH/RD").count(), 2);
    for gone in [
        "SAFE PWR ·",
        "INTERLOCK ·",
        "GROUND ·",
        "SUPPLY ·",
        "WAKE ·",
    ] {
        assert!(!svg.contains(gone), "{gone}");
    }
    // The pack loom and the CAN cable; the excluded supply has no box.
    assert_eq!(svg.matches("class=\"connector cable-box\"").count(), 2);
    assert!(!svg.contains("Pack supply"));
    assert!(svg.contains("5-core · 1.8 m · ×2 · shielded"));
}

#[test]
fn a_pin_with_no_conductor_left_is_not_in_its_pin_table() {
    let svg = view("CAN harness");
    for gone in [
        "SAFE PWR IN",
        "INTERLOCK IN",
        "PACK GND",
        "PACK B+",
        "PACK WAKE",
        "CTL B+",
        "CTL GND",
        "CTL WAKE",
    ] {
        assert!(!svg.contains(gone), "{gone}");
    }
}

#[test]
fn a_drain_to_an_excluded_pin_is_not_drawn_and_its_other_end_is() {
    // The screen lands on `front.gnd`, excluded, and on `rear.can_l`.
    let svg = view("CAN harness");
    assert!(svg.contains("PACK SCREEN"));
    // The row across the box, and one lead.
    assert_eq!(svg.matches("class=\"drain-wire\"").count(), 1 + 1);
}

#[test]
fn another_view_draws_what_the_first_leaves_out() {
    let svg = view("Service harness");
    for drawn in [
        "SAFE PWR ·",
        "INTERLOCK ·",
        "GROUND ·",
        "SUPPLY ·",
        "WAKE ·",
    ] {
        assert!(svg.contains(drawn), "{drawn}");
    }
    assert!(!svg.contains("CAN H"), "neither conductor nor pin");
}
