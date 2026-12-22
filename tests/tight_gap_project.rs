//! End-to-end check of the `tight_gap_project` fixture: where two wires that
//! swap places have no room to part, neither is led round a box, and
//! `check` says so.

use std::path::Path;

use wirebug::check_project;
use wirebug::render::{SvgMode, render_views};

const GRID: f64 = 20.0;

/// The length of each wire drawn in `svg`, in grid steps.
fn lengths(svg: &str) -> Vec<f64> {
    svg.lines()
        .filter(|line| line.contains(" class=\"wire\""))
        .map(|line| {
            let points: Vec<(f64, f64)> = line
                .split(" points=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .expect("points")
                .split(' ')
                .map(|p| {
                    let (x, y) = p.split_once(',').expect("x,y");
                    (x.parse().expect("x"), y.parse().expect("y"))
                })
                .collect();
            let runs = points.windows(2);
            runs.map(|w| (w[0].0 - w[1].0).abs() + (w[0].1 - w[1].1).abs())
                .sum::<f64>()
                / GRID
        })
        .collect()
}

#[test]
fn wires_that_swap_places_in_a_tight_gap_stay_short_and_are_reported() {
    let main =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tight_gap_project/main.wb");
    let report = check_project(Some(&main));
    let [problem] = report.problems.as_slice() else {
        panic!("one problem: {:?}", report.problems);
    };
    assert_eq!(
        problem.to_string(),
        "the wires `left.tx`–`right.rx` and `left.rx`–`right.tx` cannot be told apart in view \"Three Steps\""
    );

    let design = report.design.expect("a warning leaves the design");
    for view in render_views(&design, SvgMode::Standalone) {
        let view = view.expect("view renders");
        let lengths = lengths(&view.svg);
        assert_eq!(lengths.len(), 2, "{}", view.title);
        // Round a box it would be some forty steps.
        assert!(
            lengths.iter().all(|&length| length <= 7.0),
            "{}: {lengths:?}",
            view.title
        );
    }
}
