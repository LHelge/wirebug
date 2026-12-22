//! Routing for a conductor whose two ends sit in one column of a harness
//! view, one above the other: a flexed curve between them would run behind
//! their own boxes, so it takes a [`Detour`] through a vertical lane beside
//! the column instead.
//!
//! This is no general router: it tries one lane past both ends, then a lane
//! each and one crossing between them. Either way the path runs behind no
//! box of the view; only where the boxes leave no such way does it fall back
//! to a lane that crosses some.

use super::bezier::{Cubic, FLEX, flex};
use super::layout::{LABEL_ASCENT, LABEL_DESCENT, WIRE_HALF_WIDTH};
use super::{COLUMN_BEND, COLUMN_LEAD, COLUMN_PITCH, HEADER_HEIGHT};
use crate::render::geometry::{Bounds, Point, Side};

/// Slack for comparing computed positions.
const EPS: f64 = 1e-6;
/// How near each other, or a box, detours run where there is no room for
/// [`COLUMN_PITCH`]: their strokes still read apart.
const TIGHT_PITCH: f64 = 6.0;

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
    /// The level stretches handed out between two lanes: y, left and right.
    crossings: Vec<(f64, f64, f64)>,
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
    /// lane when the sides agree and both ends can reach it, else through a
    /// lane each and across between boxes.
    pub(super) fn route(&mut self, from: DetourEnd, to: DetourEnd) -> Detour {
        let one_lane = (from.side == to.side)
            .then(|| self.free_lane(&[from, to], from.at.y, to.at.y))
            .flatten();
        if let Some(x) = one_lane {
            return self.through_lane(from, to, x);
        }
        if let Some((from_x, y, to_x)) = self.free_crossing(&from, &to) {
            return self.across(from, to, [from_x, to_x], y);
        }
        // Boxes in each other's way: keep the ends visible at least.
        if from.side == to.side {
            let x = self.outer_lane(&from, &to, from.side);
            self.through_lane(from, to, x)
        } else {
            let lanes = [&from, &to].map(|end| self.outer_lane(&from, &to, end.side));
            let middle = (from.at.y + to.at.y) / 2.0;
            let y = self
                .heights_about(middle, TIGHT_PITCH)
                .find(|&y| self.crossing_free(y, lanes, TIGHT_PITCH))
                .unwrap_or(middle);
            self.across(from, to, lanes, y)
        }
    }

    /// The path through one lane at `x`, which it takes.
    fn through_lane(&mut self, from: DetourEnd, to: DetourEnd, x: f64) -> Detour {
        let (upper, lower) = if from.at.y <= to.at.y {
            (from, to)
        } else {
            (to, from)
        };
        self.lanes.push((x, upper.at.y, lower.at.y));
        let rows_end = upper.bounds.bottom();
        let rows_start = (lower.bounds.origin.y + HEADER_HEIGHT).min(lower.at.y);
        Detour {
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
        }
    }

    /// The path through a lane for each end and across between them at
    /// height `y`, all of which it takes.
    fn across(
        &mut self,
        from: DetourEnd,
        to: DetourEnd,
        [from_x, to_x]: [f64; 2],
        y: f64,
    ) -> Detour {
        for (end, x) in [(from, from_x), (to, to_x)] {
            self.lanes.push((x, end.at.y.min(y), end.at.y.max(y)));
        }
        self.crossings.push((y, from_x.min(to_x), from_x.max(to_x)));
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

    /// The nearest free x for a lane between the heights `a` and `b` that
    /// every one of `ends`, all leaving by one side, reaches straight from
    /// its box; `None` when a box is in the way of all of them.
    fn free_lane(&self, ends: &[DetourEnd], a: f64, b: f64) -> Option<f64> {
        let (top, bottom) = (a.min(b), a.max(b));
        let outward = outward(ends.first()?.side);
        // Measured outward from here on, so that both sides search alike.
        let extent = |b: &Bounds| {
            let (left, right) = (outward * b.origin.x, outward * b.right());
            (left.min(right), left.max(right))
        };
        let mut beside: Vec<(f64, f64)> = self
            .boxes
            .iter()
            .filter(|b| b.origin.y < bottom - EPS && top < b.bottom() - EPS)
            .map(extent)
            .collect();
        beside.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut edge = ends
            .iter()
            .map(|end| extent(&end.bounds).1)
            .fold(f64::NEG_INFINITY, f64::max);
        let reached = |x: f64| {
            ends.iter()
                .all(|end| self.level_clear(end.at.y, end.at.x, x, Some(&end.bounds)))
        };
        // The gaps between the boxes, from the ends outward.
        for (near, far) in beside.into_iter().chain([(f64::INFINITY, f64::INFINITY)]) {
            if let Some(x) = self.free_between(edge, near, outward, top, bottom) {
                // A lane further out only has more in the way to it.
                return reached(x).then_some(x);
            }
            edge = edge.max(far);
        }
        None
    }

    /// The first free x in the gap from `edge` to `near` (both measured
    /// `outward`) for a lane from `top` to `bottom`: at the usual distances
    /// while they fit, else packed tight.
    fn free_between(
        &self,
        edge: f64,
        near: f64,
        outward: f64,
        top: f64,
        bottom: f64,
    ) -> Option<f64> {
        [(COLUMN_LEAD, COLUMN_PITCH), (TIGHT_PITCH, TIGHT_PITCH)]
            .into_iter()
            .find_map(|(lead, pitch)| {
                // Each lane taken rules out at most two of these positions.
                (0..=2 * self.lanes.len())
                    .map(|k| edge + lead + pitch * k as f64)
                    .take_while(|x| *x <= near - TIGHT_PITCH + EPS)
                    .map(|x| outward * x)
                    .find(|&x| self.lane_free(x, top, bottom, pitch))
            })
    }

    /// Whether a lane at `x` from `top` to `bottom` keeps `pitch` from
    /// every lane taken beside it.
    fn lane_free(&self, x: f64, top: f64, bottom: f64, pitch: f64) -> bool {
        self.lanes.iter().all(|&(lane, lane_top, lane_bottom)| {
            (lane - x).abs() >= pitch - EPS || lane_top > bottom || top > lane_bottom
        })
    }

    /// Whether a crossing at height `y` between two lanes keeps `pitch`
    /// from every crossing taken above or below it.
    fn crossing_free(&self, y: f64, [a, b]: [f64; 2], pitch: f64) -> bool {
        self.crossings.iter().all(|&(taken, left, right)| {
            (taken - y).abs() >= pitch - EPS || left > a.max(b) || a.min(b) > right
        })
    }

    /// Heights to try for a crossing, `pitch` apart, from `middle` outward:
    /// enough of them that the crossings taken cannot rule out all.
    fn heights_about(&self, middle: f64, pitch: f64) -> impl Iterator<Item = f64> + use<> {
        (0..=2 * self.crossings.len())
            .map(move |k| pitch * k as f64)
            .flat_map(move |offset| [middle + offset, middle - offset])
    }

    /// A lane for each end and a height to cross between them at, the
    /// uppermost gap that has room at the usual distance from other
    /// crossings, or else packed tight: `(from's x, y, to's x)`.
    fn free_crossing(&self, from: &DetourEnd, to: &DetourEnd) -> Option<(f64, f64, f64)> {
        let (top, bottom) = (from.at.y.min(to.at.y), from.at.y.max(to.at.y));
        let mut edges: Vec<f64> = self
            .boxes
            .iter()
            .flat_map(|b| [b.origin.y, b.bottom()])
            .filter(|&y| y > top && y < bottom)
            .collect();
        edges.sort_by(f64::total_cmp);
        // Between the two, just far enough apart to read each annotation.
        let label_pitch = LABEL_ASCENT + LABEL_DESCENT;
        [COLUMN_PITCH, label_pitch, TIGHT_PITCH]
            .into_iter()
            .find_map(|pitch| {
                edges
                    .windows(2)
                    .flat_map(|gap| {
                        let (above, below) = (gap[0], gap[1]);
                        self.heights_about((above + below) / 2.0, pitch)
                            .filter(move |y| y - above >= TIGHT_PITCH && below - y >= TIGHT_PITCH)
                    })
                    .find_map(|y| {
                        let from_x = self.free_lane(&[*from], from.at.y, y)?;
                        let to_x = self.free_lane(&[*to], y, to.at.y)?;
                        (self.crossing_free(y, [from_x, to_x], pitch)
                            && self.level_clear(y, from_x, to_x, None))
                        .then_some((from_x, y, to_x))
                    })
            })
    }

    /// Whether a level stretch at height `y` between two x runs behind no
    /// box but `own`, the one it leads out of, nor along the edge of one.
    fn level_clear(&self, y: f64, a: f64, b: f64, own: Option<&Bounds>) -> bool {
        let (left, right) = (a.min(b), a.max(b));
        self.boxes
            .iter()
            .filter(|other| Some(*other) != own)
            .all(|b| {
                y <= b.origin.y - WIRE_HALF_WIDTH
                    || y >= b.bottom() + WIRE_HALF_WIDTH
                    || right <= b.origin.x + EPS
                    || left >= b.right() - EPS
            })
    }

    /// The nearest x beside both ends' own boxes on `side` that no other
    /// lane has taken, whatever boxes are there.
    fn outer_lane(&self, from: &DetourEnd, to: &DetourEnd, side: Side) -> f64 {
        let (a, b) = (&from.bounds, &to.bounds);
        let edge = match side {
            Side::West => a.origin.x.min(b.origin.x),
            _ => a.right().max(b.right()),
        };
        let (top, bottom) = (from.at.y.min(to.at.y), from.at.y.max(to.at.y));
        let nearest = edge + outward(side) * COLUMN_LEAD;
        (0..=2 * self.lanes.len())
            .map(|k| nearest + outward(side) * COLUMN_PITCH * k as f64)
            .find(|&x| self.lane_free(x, top, bottom, COLUMN_PITCH))
            .unwrap_or(nearest)
    }
}

/// The sign of x away from a box on `side` of it.
fn outward(side: Side) -> f64 {
    match side {
        Side::West => -1.0,
        _ => 1.0,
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
        let between = bounds(0.0, 110.0, 100.0, 50.0);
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
            assert!(y > 60.0 && y < 110.0, "in the gap under the upper box");
            heights.push(y);
        }
        assert_ne!(heights[0], heights[1], "a height each");
    }

    /// A gap too low for the usual distance between crossings still takes
    /// several, packed closer, before any runs behind a table.
    #[test]
    fn crossings_in_a_low_gap_stay_apart_and_inside_it() {
        let a = bounds(0.0, 0.0, 100.0, 80.0);
        let b = bounds(0.0, 114.0, 100.0, 80.0);
        let mut router = ColumnRouter::new(vec![a, b]);
        let mut heights: Vec<f64> = [45.0, 55.0, 65.0]
            .map(|down| {
                let detour = router.route(end(a, Side::West, down), end(b, Side::East, down));
                assert_clears(&detour, &[a, b]);
                match detour.run {
                    Run::Crossing { y, .. } => y,
                    run => panic!("a crossing: {run:?}"),
                }
            })
            .to_vec();
        heights.sort_by(f64::total_cmp);
        assert!(a.bottom() < heights[0] && heights[2] < b.origin.y);
        for pair in heights.windows(2) {
            assert!(pair[1] - pair[0] >= TIGHT_PITCH - EPS, "{heights:?}");
        }
    }

    /// Where the boxes leave no way at all, wires still do not lie on top
    /// of each other.
    #[test]
    fn detours_with_no_clear_way_keep_apart() {
        // Stacked with no gap between them.
        let a = bounds(0.0, 0.0, 100.0, 80.0);
        let b = bounds(0.0, 80.0, 100.0, 80.0);
        let mut router = ColumnRouter::new(vec![a, b]);
        for down in [45.0, 55.0] {
            let _ = router.route(end(a, Side::West, down), end(b, Side::East, down));
        }
        let [(first, ..), (second, ..)] = router.crossings[..] else {
            panic!("two crossings");
        };
        assert!((first - second).abs() >= TIGHT_PITCH - EPS);
        for side in [-1.0, 1.0] {
            let lanes: Vec<f64> = router
                .lanes
                .iter()
                .map(|lane| lane.0)
                .filter(|x| (x - 50.0) * side > 0.0)
                .collect();
            assert!(
                (lanes[0] - lanes[1]).abs() >= COLUMN_PITCH - EPS,
                "{lanes:?}"
            );
        }
    }

    /// A table beside an end, level with its pin, is not run behind: the
    /// lane goes down the gap between the two, then across under both.
    #[test]
    fn a_lead_blocked_by_a_neighbour_goes_down_the_gap_before_it() {
        let a = bounds(0.0, 0.0, 100.0, 60.0);
        let wide = bounds(40.0, 140.0, 220.0, 60.0);
        // Past the pin's height, and with its lower edge level with it.
        for (down, height) in [(45.0, 90.0), (55.0, 65.0)] {
            let neighbour = bounds(130.0, -10.0, 100.0, height);
            let boxes = [a, neighbour, wide];
            let mut router = ColumnRouter::new(boxes.to_vec());
            let detour = router.route(end(a, Side::East, down), end(wide, Side::East, down));
            assert_clears(&detour, &boxes);
            let Run::Crossing { y, left, .. } = detour.run else {
                panic!("a crossing: {detour:?}");
            };
            assert!(left > a.right() && left < neighbour.origin.x, "in the gap");
            assert!(y > neighbour.bottom() && y < wide.origin.y);
        }
    }

    /// In a gap too narrow for the usual distances, lanes pack closer.
    #[test]
    fn lanes_in_a_narrow_gap_stay_apart_and_inside_it() {
        let (a, b) = (
            bounds(0.0, 0.0, 100.0, 60.0),
            bounds(0.0, 160.0, 100.0, 60.0),
        );
        let tall = bounds(118.0, 0.0, 100.0, 220.0);
        let boxes = [a, b, tall];
        let mut router = ColumnRouter::new(boxes.to_vec());
        let lanes = [45.0, 55.0].map(|down| {
            let detour = router.route(end(a, Side::East, down), end(b, Side::East, down));
            assert_clears(&detour, &boxes);
            match detour.run {
                Run::Lane { x, .. } => x,
                run => panic!("one lane: {run:?}"),
            }
        });
        assert!(lanes[1] - lanes[0] >= TIGHT_PITCH);
        assert!(lanes[0] > 100.0 && lanes[1] < 118.0);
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
