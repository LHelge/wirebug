//! End-to-end check of the `long_labels_project` fixture: a harness view
//! whose title, description line, pin labels and cable type are each too
//! long for a box sized at a flat 7 px a character. Each box is sized from
//! the bundled font's widths, so it holds its text as PNG and PDF draw it,
//! in DejaVu Sans.
//!
//! Tests never target `examples/` — that is the real, freely-changing
//! vehicle project.

use std::path::Path;

use wirebug::check_project;
use wirebug::dsl::ir::Design;
use wirebug::render::{SvgMode, render_views};

/// Inner padding either side of a harness table's text.
const PAD: f64 = 10.0;
/// The narrowest a harness table's pin-number column is drawn.
const PIN_COLUMN: f64 = 28.0;

fn design() -> Design {
    let main =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/long_labels_project/main.wb");
    let report = check_project(Some(&main));
    assert!(
        report.problems.is_empty(),
        "fixture should check clean: {:?}",
        report.problems
    );
    report.design.expect("a design")
}

fn view_svg(title: &str) -> String {
    render_views(&design(), SvgMode::Standalone)
        .into_iter()
        .map(|view| view.expect("view renders"))
        .find(|view| view.title == title)
        .unwrap_or_else(|| panic!("view {title:?}"))
        .svg
}

fn harness_svg() -> String {
    view_svg("Rear lighting")
}

/// The numeric value of attribute `name` on the last `<text>` before `end`.
fn text_attribute(svg: &str, end: usize, name: &str) -> f64 {
    let element = svg[..end].rfind("<text").expect("a text element");
    svg[element..end]
        .split(&format!(" {name}=\""))
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| panic!("a numeric {name}"))
}

/// The width of the box (a connector's table or a cable's box) that draws
/// `text`: the first `<rect>` of the innermost `connector` group before it.
fn box_width_around(svg: &str, text: &str) -> f64 {
    let at = svg
        .find(&format!(">\n{text}\n</text>"))
        .unwrap_or_else(|| panic!("{text:?} is drawn"));
    let group = svg[..at]
        .rfind("<g class=\"connector")
        .expect("a connector group");
    let rect = &svg[group..at];
    let width = rect
        .split("width=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the box's width");
    width.parse().expect("a number")
}

#[test]
fn a_long_bold_title_fits_its_table() {
    let svg = harness_svg();
    // "High-mount stop lamp assembly" in DejaVu Sans Bold at 13 px.
    let drawn = 237.19;
    let width = box_width_around(&svg, "High-mount stop lamp assembly");
    assert!(width >= drawn + 2.0 * PAD, "{width}");
}

#[test]
fn a_long_description_line_fits_its_table() {
    let svg = harness_svg();
    // In DejaVu Sans at 10 px.
    let drawn = 219.10;
    let width = box_width_around(&svg, "x1 · Body controller, rear lighting connector");
    assert!(width >= drawn + 2.0 * PAD, "{width}");
}

#[test]
fn a_long_pin_label_fits_beside_its_pin_number() {
    let svg = harness_svg();
    // In DejaVu Sans at 11 px.
    let drawn = 160.36;
    let width = box_width_around(&svg, "STOP LAMP SUPPLY POSITIVE");
    assert!(width >= PIN_COLUMN + drawn + 2.0 * PAD, "{width}");
}

#[test]
fn a_long_cable_type_fits_its_cable_box() {
    let svg = harness_svg();
    // In DejaVu Sans at 10 px.
    let drawn = 330.46;
    let width = box_width_around(
        &svg,
        "Shielded twisted pair, halogen-free, 105 °C · 2.5 m · ×2 · shielded",
    );
    assert!(width >= drawn + 2.0 * PAD, "{width}");
}

/// Regression: the canvas was sized without the loose wires' labels, so one
/// near the edge of the view and wider than the margin was cut off.
#[test]
fn a_long_loose_wire_label_at_the_edge_stays_on_the_canvas() {
    let svg = view_svg("Side markers");
    let label =
        "SIDE MARKER LAMP COMMON GROUND RETURN TO THE REAR CROSS MEMBER LEFT OF THE TOW BAR";
    let at = svg.find(label).expect("the label is drawn whole");
    let centre = text_attribute(&svg, at, "x");
    // In DejaVu Sans at 9 px a capital is at least 5 px wide on average.
    let half = label.len() as f64 * 5.0 / 2.0;
    let viewbox: Vec<f64> = svg
        .split("viewBox=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a viewBox")
        .split_whitespace()
        .map(|n| n.parse().expect("a number"))
        .collect();
    let (left, right) = (viewbox[0], viewbox[0] + viewbox[2]);
    assert!(left <= centre - half, "{left} {centre} {half}");
    assert!(right >= centre + half, "{right} {centre} {half}");
}
