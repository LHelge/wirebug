//! End-to-end check of the `same_column_project` fixture: conductors
//! between connectors placed one above the other in a harness view. The
//! layout's own tests check every view's geometry; this one reads the paths
//! and tables back from the SVG.

use std::path::Path;

use wirebug::check_project;
use wirebug::render::{SvgMode, render_views};

/// The value of attribute `name` on the SVG `element`.
fn attr<'e>(element: &'e str, name: &str) -> &'e str {
    element
        .split(&format!(" {name}=\""))
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no {name} on {element}"))
}

/// Points along the path data `d` (absolute `M` and `C` commands only), at
/// most a sixty-fourth of a curve apart.
fn points(d: &str) -> Vec<(f64, f64)> {
    let numbers: Vec<f64> = d
        .split(|c: char| c.is_whitespace() || c == ',' || c == 'M' || c == 'C')
        .filter(|n| !n.is_empty())
        .map(|n| n.parse().expect("a number"))
        .collect();
    let corners: Vec<(f64, f64)> = numbers.chunks(2).map(|p| (p[0], p[1])).collect();
    let mut points = vec![corners[0]];
    for i in (0..corners.len() - 1).step_by(3) {
        let [a, b, c, d] = [corners[i], corners[i + 1], corners[i + 2], corners[i + 3]];
        points.extend((1..=64).map(|step| {
            let t = f64::from(step) / 64.0;
            let u = 1.0 - t;
            let mix = |a: f64, b: f64, c: f64, d: f64| {
                u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
            };
            (mix(a.0, b.0, c.0, d.0), mix(a.1, b.1, c.1, d.1))
        }));
    }
    points
}

#[test]
fn a_wire_within_a_column_is_drawn_clear_of_both_tables() {
    let main =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/same_column_project/main.wb");
    let report = check_project(Some(&main));
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    let design = report.design.expect("a design");
    let mut wires = 0;
    for view in render_views(&design, SvgMode::Standalone) {
        let view = view.expect("view renders");
        let tables: Vec<[f64; 4]> = view
            .svg
            .split("<g class=\"connector\">")
            .skip(1)
            .map(|group| {
                let rect = group
                    .lines()
                    .find(|l| l.starts_with("<rect"))
                    .expect("rect");
                let value = |name| attr(rect, name).parse::<f64>().expect("a number");
                let (x, y) = (value("x"), value("y"));
                [x, y, x + value("width"), y + value("height")]
            })
            .collect();
        assert!(tables.len() >= 2);
        for group in view.svg.split("<g class=\"cable\">").skip(1) {
            let group = group.split("</g>").next().expect("the wire's group");
            let path = group
                .lines()
                .find(|l| l.starts_with("<path"))
                .expect("path");
            for (x, y) in points(attr(path, "d")) {
                for [left, top, right, bottom] in &tables {
                    let inside =
                        x > left + 1e-6 && x < right - 1e-6 && y > top + 1e-6 && y < bottom - 1e-6;
                    assert!(!inside, "{}: ({x}, {y}) is behind a table", view.title);
                }
            }
            wires += 1;
        }
    }
    assert_eq!(wires, 12, "every loose wire of the three views");
}
