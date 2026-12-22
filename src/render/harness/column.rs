//! Routing for a conductor whose two ends sit in one column of a harness
//! view, one above the other: a flexed curve between them would run behind
//! their own boxes, so it takes a [`Detour`] through a vertical lane beside
//! the column instead.
//!
//! This is no general router: a detour clears the boxes of its own column
//! (whatever shares the x extent of its two ends), and nothing else.

use super::bezier::{Cubic, FLEX, flex};
use super::{COLUMN_BEND, COLUMN_LEAD, COLUMN_PITCH, HEADER_HEIGHT};
use crate::render::geometry::{Bounds, Point, Side};

/// Slack for comparing computed positions.
const EPS: f64 = 1e-6;

/// One end of a detour: where it attaches, the edge it leaves by, and the
/// box it belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DetourEnd {
    pub(super) at: Point,
    pub(super) side: Side,
    pub(super) bounds: Bounds,
}

/// A path of horizontal and vertical stretches with rounded corners.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Detour {
    /// Both ends and every corner between them, in order.
    corners: Vec<Point>,
    /// The stretch a loose wire's annotation is written along.
    pub(super) run: Run,
}

/// The stretch of a [`Detour`] that carries the annotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Run {
    /// The lane beside the column, when both ends leave by one side.
    /// `clear` is the height midway between the two boxes' pin rows, where
    /// no other wire of theirs leads out across the lane.
    Lane {
        x: f64,
        top: f64,
        bottom: f64,
        clear: f64,
    },
    /// The crossing between two boxes, when the ends leave by opposite sides.
    Crossing { y: f64, left: f64, right: f64 },
}

impl Run {
    /// The length of text that fits along the run, short of its bends.
    pub(super) fn room(self) -> f64 {
        let length = match self {
            Self::Lane { top, bottom, .. } => bottom - top,
            Self::Crossing { left, right, .. } => right - left,
        };
        (length - 2.0 * COLUMN_BEND).max(0.0)
    }
}

impl Detour {
    /// The curves the path is drawn as: a flat cubic per straight stretch
    /// and a quarter turn per corner, each inside the corners' own extent.
    pub(super) fn curves(&self) -> Vec<Cubic> {
        let mut curves = Vec::new();
        let Some(&start) = self.corners.first() else {
            return curves;
        };
        let mut from = start;
        for corner in self.corners.windows(3) {
            let [before, at, after] = [corner[0], corner[1], corner[2]];
            let bend = COLUMN_BEND
                .min(before.distance(at) / 2.0)
                .min(at.distance(after) / 2.0);
            let (enter, leave) = (at.toward(before, bend), at.toward(after, bend));
            curves.push(flex(from, enter, FLEX));
            curves.push(Cubic {
                p0: enter,
                c1: at.toward(before, bend / 2.0),
                c2: at.toward(after, bend / 2.0),
                p3: leave,
            });
            from = leave;
        }
        if let Some(&end) = self.corners.last() {
            curves.push(flex(from, end, FLEX));
        }
        curves
    }

    /// Both ends and every corner: the path stays within their extent.
    pub(super) fn corners(&self) -> &[Point] {
        &self.corners
    }
}

/// Hands out the lanes beside a view's columns, so that no two detours
/// share one.
pub(super) struct ColumnRouter {
    /// Every box drawn: what a lane is kept beside.
    boxes: Vec<Bounds>,
    /// The vertical stretches handed out: x, top and bottom.
    lanes: Vec<(f64, f64, f64)>,
    /// The heights handed out between two boxes.
    crossings: Vec<f64>,
}

impl ColumnRouter {
    pub(super) fn new(boxes: Vec<Bounds>) -> Self {
        Self {
            boxes,
            lanes: Vec::new(),
            crossings: Vec::new(),
        }
    }

    /// The path from `from` to `to`, each left by its own side: through one
    /// lane when the sides agree, else through a lane each side and across
    /// the column between the upper box and the next one below it.
    pub(super) fn route(&mut self, from: DetourEnd, to: DetourEnd) -> Detour {
        let column = self.column(&from.bounds, &to.bounds);
        let (upper, lower) = if from.at.y <= to.at.y {
            (from, to)
        } else {
            (to, from)
        };
        if from.side == to.side {
            let x = self.take_lane(&column, from.side, upper.at.y, lower.at.y);
            let rows_end = upper.bounds.bottom();
            let rows_start = (lower.bounds.origin.y + HEADER_HEIGHT).min(lower.at.y);
            return Detour {
                corners: vec![
                    from.at,
                    Point::new(x, from.at.y),
                    Point::new(x, to.at.y),
                    to.at,
                ],
                run: Run::Lane {
                    x,
                    top: upper.at.y,
                    bottom: lower.at.y,
                    clear: (rows_end + rows_start) / 2.0,
                },
            };
        }
        let y = self.take_crossing(&column, &upper, &lower);
        let mut lane =
            |end: &DetourEnd| self.take_lane(&column, end.side, end.at.y.min(y), end.at.y.max(y));
        let (from_x, to_x) = (lane(&from), lane(&to));
        Detour {
            corners: vec![
                from.at,
                Point::new(from_x, from.at.y),
                Point::new(from_x, y),
                Point::new(to_x, y),
                Point::new(to_x, to.at.y),
                to.at,
            ],
            run: Run::Crossing {
                y,
                left: from_x.min(to_x),
                right: from_x.max(to_x),
            },
        }
    }

    /// The boxes in the column of `a` and `b`, those two included.
    fn column(&self, a: &Bounds, b: &Bounds) -> Vec<Bounds> {
        let left = a.origin.x.min(b.origin.x);
        let right = a.right().max(b.right());
        self.boxes
            .iter()
            .filter(|other| other.origin.x < right && left < other.right())
            .chain([a, b])
            .copied()
            .collect()
    }

    /// The x of a free lane on `side` of the column's boxes between heights
    /// `top` and `bottom`: the nearest no other detour runs in there.
    fn take_lane(&mut self, column: &[Bounds], side: Side, top: f64, bottom: f64) -> f64 {
        let beside = column
            .iter()
            .filter(|b| b.origin.y <= bottom && top <= b.bottom());
        let (edge, outward) = match side {
            Side::West => (
                beside.map(|b| b.origin.x).fold(f64::INFINITY, f64::min),
                -1.0,
            ),
            _ => (
                beside.map(Bounds::right).fold(f64::NEG_INFINITY, f64::max),
                1.0,
            ),
        };
        let mut x = edge + outward * COLUMN_LEAD;
        while let Some(&(taken, ..)) = self.lanes.iter().find(|&&(lane, lane_top, lane_bottom)| {
            (lane - x).abs() < COLUMN_PITCH - EPS && lane_top <= bottom && top <= lane_bottom
        }) {
            x = taken + outward * COLUMN_PITCH;
        }
        self.lanes.push((x, top, bottom));
        x
    }

    /// The height to cross the column at: in the gap under `upper`'s box,
    /// as near its middle as leaves other crossings clear.
    fn take_crossing(&mut self, column: &[Bounds], upper: &DetourEnd, lower: &DetourEnd) -> f64 {
        let top = upper.bounds.bottom();
        let bottom = column
            .iter()
            .map(|b| b.origin.y)
            .filter(|&y| y >= top - EPS)
            .fold(f64::INFINITY, f64::min);
        // Boxes that overlap have no gap: `check` reports the overlap.
        let middle = if bottom.is_finite() {
            (top + bottom) / 2.0
        } else {
            (upper.at.y + lower.at.y) / 2.0
        };
        let y = (0..=self.crossings.len())
            .map(|k| COLUMN_PITCH * k as f64)
            .flat_map(|offset| [middle + offset, middle - offset])
            .filter(|&y| y > top && y < bottom)
            .find(|y| {
                self.crossings
                    .iter()
                    .all(|taken| (taken - y).abs() >= COLUMN_PITCH - EPS)
            })
            .unwrap_or(middle);
        self.crossings.push(y);
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f64, y: f64, width: f64, height: f64) -> Bounds {
        Bounds {
            origin: Point::new(x, y),
            width,
            height,
        }
    }

    /// The end on `side` of `bounds`, `down` below its top edge.
    fn end(bounds: Bounds, side: Side, down: f64) -> DetourEnd {
        let x = match side {
            Side::West => bounds.origin.x,
            _ => bounds.right(),
        };
        DetourEnd {
            at: Point::new(x, bounds.origin.y + down),
            side,
            bounds,
        }
    }

    fn assert_clears(detour: &Detour, boxes: &[Bounds]) {
        for curve in detour.curves() {
            for i in 0..=32 {
                let p = curve.point_at(f64::from(i) / 32.0);
                for b in boxes {
                    let inside = p.x > b.origin.x + EPS
                        && p.x < b.right() - EPS
                        && p.y > b.origin.y + EPS
                        && p.y < b.bottom() - EPS;
                    assert!(!inside, "{p:?} is inside {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_lane_runs_beside_the_widest_box_between_its_ends() {
        let a = bounds(0.0, 0.0, 100.0, 60.0);
        let wide = bounds(-50.0, 100.0, 220.0, 60.0);
        let b = bounds(10.0, 200.0, 100.0, 60.0);
        for side in [Side::West, Side::East] {
            let mut router = ColumnRouter::new(vec![a, wide, b]);
            let detour = router.route(end(a, side, 50.0), end(b, side, 50.0));
            assert_clears(&detour, &[a, wide, b]);
            let Run::Lane { x, .. } = detour.run else {
                panic!("one lane: {detour:?}");
            };
            let expected = match side {
                Side::West => wide.origin.x - COLUMN_LEAD,
                _ => wide.right() + COLUMN_LEAD,
            };
            assert_eq!(x, expected);
        }
    }

    #[test]
    fn the_path_is_unbroken_from_end_to_end() {
        let (a, b) = (
            bounds(0.0, 0.0, 100.0, 60.0),
            bounds(0.0, 160.0, 100.0, 60.0),
        );
        for (from, to) in [(Side::East, Side::East), (Side::East, Side::West)] {
            let (from, to) = (end(a, from, 50.0), end(b, to, 50.0));
            let curves = ColumnRouter::new(vec![a, b]).route(from, to).curves();
            assert_eq!(curves[0].p0, from.at);
            assert_eq!(curves[curves.len() - 1].p3, to.at);
            for pair in curves.windows(2) {
                assert_eq!(pair[0].p3, pair[1].p0);
            }
        }
    }

    #[test]
    fn ends_on_opposite_sides_cross_between_the_boxes() {
        let a = bounds(0.0, 0.0, 100.0, 60.0);
        let between = bounds(0.0, 100.0, 100.0, 60.0);
        let b = bounds(0.0, 200.0, 100.0, 60.0);
        let boxes = [a, between, b];
        let mut router = ColumnRouter::new(boxes.to_vec());
        let mut heights = Vec::new();
        for down in [45.0, 55.0] {
            let detour = router.route(end(a, Side::East, down), end(b, Side::West, down));
            assert_clears(&detour, &boxes);
            let Run::Crossing { y, .. } = detour.run else {
                panic!("a crossing: {detour:?}");
            };
            assert!(y > 60.0 && y < 100.0, "in the gap under the upper box");
            heights.push(y);
        }
        assert_ne!(heights[0], heights[1], "a height each");
    }

    #[test]
    fn detours_past_the_same_boxes_run_in_lanes_of_their_own() {
        let (a, b, c) = (
            bounds(0.0, 0.0, 100.0, 60.0),
            bounds(0.0, 160.0, 100.0, 60.0),
            bounds(0.0, 320.0, 100.0, 60.0),
        );
        let mut router = ColumnRouter::new(vec![a, b, c]);
        let mut lane = |from, to| match router.route(from, to).run {
            Run::Lane { x, .. } => x,
            run => panic!("a lane: {run:?}"),
        };
        let first = lane(end(a, Side::East, 45.0), end(b, Side::East, 45.0));
        let second = lane(end(a, Side::East, 55.0), end(b, Side::East, 55.0));
        let below = lane(end(b, Side::East, 58.0), end(c, Side::East, 45.0));
        assert_eq!(second - first, COLUMN_PITCH);
        assert_eq!(below, first, "a lane is free again below its lower end");
    }
}
