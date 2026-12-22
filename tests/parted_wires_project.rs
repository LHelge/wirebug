//! End-to-end check of the `parted_wires_project` fixture: in a drawn
//! schematic no wire hides another net's, runs through a pin annotation, or
//! wears its code under one. The areas texts cover are estimated here from
//! the drawn attributes, apart from the renderer's own measuring.

use std::path::Path;

use wirebug::check_project;
use wirebug::render::{SvgMode, render_views};

fn view(title: &str) -> String {
    let main =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parted_wires_project/main.wb");
    let report = check_project(Some(&main));
    assert!(
        report.problems.is_empty(),
        "fixture should check clean: {:?}",
        report.problems
    );
    render_views(&report.design.expect("a design"), SvgMode::Standalone)
        .into_iter()
        .map(|view| view.expect("view renders"))
        .find(|view| view.title == title)
        .unwrap_or_else(|| panic!("view {title:?}"))
        .svg
}

fn attr<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    element
        .split(&format!(" {name}=\""))
        .nth(1)
        .and_then(|rest| rest.split('"').next())
}

type Point = (f64, f64);

/// Left, top, right, bottom.
type Area = (f64, f64, f64, f64);

fn overlap(a: Area, b: Area) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

/// The drawn wires: their stroke, which names their net in this fixture,
/// and their points.
fn wires(svg: &str) -> Vec<(String, Vec<Point>)> {
    svg.lines()
        .filter(|line| attr(line, "class") == Some("wire"))
        .map(|line| {
            let points = attr(line, "points")
                .expect("points")
                .split(' ')
                .map(|p| {
                    let (x, y) = p.split_once(',').expect("x,y");
                    (x.parse().expect("x"), y.parse().expect("y"))
                })
                .collect();
            (attr(line, "stroke").expect("a stroke").to_string(), points)
        })
        .collect()
}

/// Each run of a wire, as wide as its casing.
fn runs(points: &[Point]) -> Vec<Area> {
    points
        .windows(2)
        .map(|w| {
            let ((ax, ay), (bx, by)) = (w[0], w[1]);
            (
                ax.min(bx) - 2.0,
                ay.min(by) - 2.0,
                ax.max(bx) + 2.0,
                ay.max(by) + 2.0,
            )
        })
        .collect()
}

/// Each `class` text with the area its letters cover: `advance` a
/// character along, `half` either side of its centre line when turned or
/// centred, and `up` above its baseline otherwise.
fn texts(svg: &str, class: &str, advance: f64, half: f64, up: f64) -> Vec<(String, Area)> {
    let lines: Vec<&str> = svg.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| attr(line, "class") == Some(class))
        .map(|(i, line)| {
            let text = lines[i + 1].to_string();
            let at = |name| {
                attr(line, name)
                    .and_then(|v| v.parse::<f64>().ok())
                    .expect(name)
            };
            let (x, y) = (at("x"), at("y"));
            let length = text.chars().count() as f64 * advance;
            let (from, to) = match attr(line, "text-anchor") {
                Some("start") => (0.0, length),
                Some("end") => (-length, 0.0),
                _ => (-length / 2.0, length / 2.0),
            };
            let (above, below) = match attr(line, "dominant-baseline") {
                Some("central") => (-half, half),
                _ => (-up, 0.0),
            };
            let turned = attr(line, "transform").map(|t| t.starts_with("rotate(-90"));
            let area = match turned {
                None => (x + from, y + above, x + to, y + below),
                Some(true) => (x + above, y - to, x + below, y - from),
                Some(false) => (x - below, y + from, x - above, y + to),
            };
            (text, area)
        })
        .collect()
}

fn pin_annotations(svg: &str) -> Vec<(String, Area)> {
    texts(svg, "port-pin", 5.5, 4.5, 7.5)
}

#[test]
fn wires_that_swap_rows_never_run_on_or_turn_on_each_other() {
    for title in ["Swapped rows", "Facing"] {
        let wires = wires(&view(title));
        let [(first_net, first), (second_net, second)] = wires.as_slice() else {
            panic!("{title}: two wires, got {wires:?}");
        };
        assert_ne!(first_net, second_net);
        // Two wires may only meet where a level run and an upright one
        // cross, both going on past the crossing.
        for a in first.windows(2) {
            for b in second.windows(2) {
                let upright = |w: &[Point]| w[0].0 == w[1].0;
                let span = |w: &[Point], f: fn(&Point) -> f64| {
                    (f(&w[0]).min(f(&w[1])), f(&w[0]).max(f(&w[1])))
                };
                let (ax, ay) = (span(a, |p| p.0), span(a, |p| p.1));
                let (bx, by) = (span(b, |p| p.0), span(b, |p| p.1));
                let meet = ax.0 <= bx.1 && bx.0 <= ax.1 && ay.0 <= by.1 && by.0 <= ay.1;
                if !meet {
                    continue;
                }
                assert_ne!(upright(a), upright(b), "{title}: {a:?} on {b:?}");
                let ((level_x, level_y), (up_x, up_y)) = if upright(a) {
                    ((bx, by), (ax, ay))
                } else {
                    ((ax, ay), (bx, by))
                };
                assert!(
                    level_x.0 < up_x.0
                        && up_x.0 < level_x.1
                        && up_y.0 < level_y.0
                        && level_y.0 < up_y.1,
                    "{title}: {a:?} turns on {b:?}"
                );
            }
        }
    }
}

#[test]
fn no_wire_runs_through_a_pin_annotation() {
    let svg = view("Under the packs");
    let annotations = pin_annotations(&svg);
    assert_eq!(annotations.len(), 7, "{annotations:?}");
    for (net, points) in wires(&svg) {
        for run in runs(&points) {
            for (text, area) in &annotations {
                assert!(!overlap(run, *area), "{net} runs through {text}: {run:?}");
            }
        }
    }
}

#[test]
fn a_code_on_a_short_wire_annotated_at_both_ends_sits_clear_between_them() {
    let svg = view("Short stubs");
    let annotations = pin_annotations(&svg);
    // Three wires, each with a text either side of it.
    assert_eq!(annotations.len(), 6, "{annotations:?}");
    let codes = texts(&svg, "wire-code", 5.5, 4.5, 0.0);
    assert_eq!(
        codes.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>(),
        ["RD", "BK", "WH/BU"]
    );
    for (code, area) in &codes {
        for (text, pin) in &annotations {
            assert!(
                !overlap(*area, *pin),
                "{code} lies on {text}: {area:?} {pin:?}"
            );
        }
    }
    // They do run beside it: the case has no room along the wire.
    let (_, black) = &codes[1];
    let beside = annotations
        .iter()
        .filter(|(_, pin)| pin.1 < black.3 && black.1 < pin.3)
        .count();
    assert!(beside >= 2, "{beside} texts beside the code");
}
