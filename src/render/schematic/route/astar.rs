//! A\* over the orthogonal visibility graph — Wybrow, Marriott &
//! Stuckey §5 (full citation and link in the [`super`] module docs).
//!
//! The search state is `(node, direction-of-entry)` so that bends can be
//! counted: a step that changes direction costs [`BEND_PENALTY`] on top
//! of the segment length. Costs are fixed-point `i64` (world units ×
//! [`SCALE`]) so they are totally ordered without a float-ordering crate.
//!
//! The two connection points are modelled as synthetic nodes, each with
//! a single edge to its stub node on the obstacle-clearance boundary.
//! This forces the first segment out of the source and the last segment
//! into the target along the correct port normals.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::geometry::Dir;
use super::toll::Tolls;
use super::visibility::Ovg;
use super::{BEND_PENALTY, SCALE};
use crate::render::geometry::Point;

const EPS: f64 = 1e-6;

/// One end of a connection: its connection point, the stub node the route
/// passes, and the way it travels between the two (out of the source, into
/// the target).
#[derive(Clone, Copy)]
pub(super) struct End {
    pub(super) at: Point,
    pub(super) stub: usize,
    pub(super) dir: Dir,
}

/// A search of `ovg` for the cheapest route from `start` to `goal`, each
/// step paying its price in `tolls` on top of its length and bend.
pub(super) struct Search<'a> {
    pub(super) ovg: &'a Ovg,
    pub(super) tolls: &'a Tolls,
    pub(super) start: End,
    pub(super) goal: End,
    /// Keep to nodes that a route no longer than this can pass. A route
    /// found may still wind and be longer; but one that bends less by going
    /// far out does not hide a shorter one.
    pub(super) longest: Option<f64>,
}

impl Search<'_> {
    /// The synthetic nodes of the two connection points.
    fn port_a(&self) -> usize {
        self.ovg.node_count()
    }

    fn port_b(&self) -> usize {
        self.ovg.node_count() + 1
    }

    /// The cheapest route as graph nodes (`start.stub` … `goal.stub`), or
    /// `None` if the graph offers no route.
    ///
    /// The states, a node and the direction it is entered by, are numbered,
    /// so what the search knows of each is an array: a view whose wires
    /// must be parted is searched many times over. Of states equally
    /// promising the one farther along goes first, then the one found
    /// first, so successor order settles a tie.
    pub(super) fn run(&self) -> Option<Vec<usize>> {
        let state = |(id, dir): (usize, Dir)| 4 * id + dir as usize;
        let mut best = vec![i64::MAX; 4 * (self.port_b() + 1)];
        let mut from: Vec<Option<(usize, Dir)>> = vec![None; best.len()];
        let mut open = BinaryHeap::new();
        let mut found = 0_usize;
        let start = (self.port_a(), self.start.dir);
        best[state(start)] = 0;
        open.push((
            Reverse(self.heuristic(start.0, start.1)),
            0,
            Reverse(0),
            start,
        ));
        while let Some((_, cost, _, at)) = open.pop() {
            if at.0 == self.port_b() {
                let back = std::iter::successors(Some(at), |&s| from[state(s)]);
                let mut nodes: Vec<usize> = back
                    .map(|(id, _)| id)
                    .filter(|&id| id != self.port_a() && id != self.port_b())
                    .collect();
                nodes.reverse();
                return Some(nodes);
            }
            if cost > best[state(at)] {
                continue;
            }
            self.each_successor(at, |next, step| {
                if !self.in_reach(next.0) {
                    return;
                }
                let cost = cost + step;
                if cost < best[state(next)] {
                    best[state(next)] = cost;
                    from[state(next)] = Some(at);
                    found += 1;
                    let promise = cost + self.heuristic(next.0, next.1);
                    open.push((Reverse(promise), cost, Reverse(found), next));
                }
            });
        }
        None
    }

    /// Whether a route within [`Self::longest`] can pass `id`.
    fn in_reach(&self, id: usize) -> bool {
        let at = self.pos(id);
        self.longest.is_none_or(|longest| {
            let through = len_scaled(self.start.at, at) + len_scaled(at, self.goal.at);
            through <= (longest * SCALE).round() as i64
        })
    }

    /// What the route through `nodes` costs from stub to stub, and how much
    /// of that is tolls. The steps to the ports are the same for all.
    pub(super) fn cost(&self, nodes: &[usize]) -> (i64, i64) {
        let mut entry = self.start.dir;
        let (mut cost, mut tolls) = (0, 0);
        for step in nodes.windows(2) {
            let (from, to) = (self.ovg.position(step[0]), self.ovg.position(step[1]));
            let dir = Dir::between(from, to);
            let toll = self.tolls.of(step[0], dir);
            tolls += toll;
            cost += step_cost(from, to, entry, dir) + toll;
            entry = dir;
        }
        if entry != self.goal.dir {
            cost += BEND_PENALTY;
        }
        (cost, tolls)
    }

    fn pos(&self, id: usize) -> Point {
        if id == self.port_a() {
            self.start.at
        } else if id == self.port_b() {
            self.goal.at
        } else {
            self.ovg.position(id)
        }
    }

    /// Hand every step out of a state, and its cost, to `visit`.
    fn each_successor(&self, (id, dir): (usize, Dir), mut visit: impl FnMut((usize, Dir), i64)) {
        let from = self.pos(id);
        let step = |to: usize, along: Dir| step_cost(from, self.pos(to), dir, along);
        if id == self.port_a() {
            let (stub, along) = (self.start.stub, self.start.dir);
            visit((stub, along), step(stub, along));
            return;
        }
        for &(next, along) in self.ovg.neighbours(id) {
            visit((next, along), step(next, along) + self.tolls.of(id, along));
        }
        if id == self.goal.stub {
            let along = self.goal.dir;
            visit((self.port_b(), along), step(self.port_b(), along));
        }
    }

    fn heuristic(&self, id: usize, dir: Dir) -> i64 {
        let p = self.pos(id);
        let dx = self.goal.at.x - p.x;
        let dy = self.goal.at.y - p.y;
        len_scaled(p, self.goal.at) + BEND_PENALTY * min_bends(dx, dy, dir)
    }
}

/// The cost of a step in itself: its length, and its bend.
fn step_cost(from: Point, to: Point, entry: Dir, step: Dir) -> i64 {
    let bend = if step == entry { 0 } else { BEND_PENALTY };
    len_scaled(from, to) + bend
}

fn len_scaled(a: Point, b: Point) -> i64 {
    (((a.x - b.x).abs() + (a.y - b.y).abs()) * SCALE).round() as i64
}

/// A lower bound on the bends still needed to reach the goal from a node
/// heading `dir`, in free space (admissible — obstacles and the final
/// heading can only add bends). See paper Fig. 2(b).
fn min_bends(dx: f64, dy: f64, dir: Dir) -> i64 {
    let need_x = if dx > EPS {
        Some(Dir::East)
    } else if dx < -EPS {
        Some(Dir::West)
    } else {
        None
    };
    let need_y = if dy > EPS {
        Some(Dir::South)
    } else if dy < -EPS {
        Some(Dir::North)
    } else {
        None
    };

    match (need_x, need_y) {
        (None, None) => 0,
        (Some(n), None) | (None, Some(n)) => {
            if dir == n {
                0
            } else if dir == n.opposite() {
                2
            } else {
                1
            }
        }
        (Some(nx), Some(ny)) => {
            if dir == nx || dir == ny {
                1
            } else {
                2
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::collapse_collinear;
    use super::super::geometry::Rect;
    use super::super::mend::collinear_overlap;
    use super::*;

    /// The cheapest route's nodes between two ends, each its connection
    /// point, the way it is travelled and its stub node.
    fn search(
        ovg: &Ovg,
        tolls: &Tolls,
        start: (Point, Dir, usize),
        goal: (Point, Dir, usize),
    ) -> Vec<usize> {
        let end = |(at, dir, stub)| End { at, stub, dir };
        Search {
            ovg,
            tolls,
            start: end(start),
            goal: end(goal),
            longest: None,
        }
        .run()
        .expect("route")
    }

    /// Resolve a route to its collapsed polyline, the way the router does
    /// for rendering — prepend/append the port points, map nodes to
    /// positions, merge collinear runs.
    fn route_points(
        ovg: &Ovg,
        a: Point,
        da: Dir,
        sa: usize,
        b: Point,
        db: Dir,
        sb: usize,
    ) -> Vec<Point> {
        let nodes = search(ovg, &Tolls::new(ovg, &[], &[]), (a, da, sa), (b, db, sb));
        let mut pts = vec![a];
        pts.extend(nodes.iter().map(|&n| ovg.position(n)));
        pts.push(b);
        collapse_collinear(pts)
    }

    fn segment_hits(rect: &Rect, path: &[Point]) -> bool {
        path.windows(2).any(|w| rect.blocks_segment(w[0], w[1]))
    }

    #[test]
    fn clear_line_of_sight_routes_straight() {
        let a = Point::new(100.0, 50.0);
        let a_stub = Point::new(116.0, 50.0);
        let b = Point::new(300.0, 50.0);
        let b_stub = Point::new(284.0, 50.0);
        let ovg = Ovg::build(&[], &[a, a_stub, b, b_stub]);
        let sa = ovg.node_at(a_stub).unwrap();
        let sb = ovg.node_at(b_stub).unwrap();

        // a faces East (outward), b faces West (outward) -> enters East.
        let path = route_points(&ovg, a, Dir::East, sa, b, Dir::East, sb);
        assert_eq!(path, vec![a, b]);
    }

    #[test]
    fn obstacle_between_ports_forces_detour() {
        let box_rect = Rect::new(150.0, 0.0, 100.0, 100.0);
        let a = Point::new(100.0, 50.0);
        let a_stub = Point::new(116.0, 50.0);
        let b = Point::new(300.0, 50.0);
        let b_stub = Point::new(284.0, 50.0);
        let ovg = Ovg::build(&[box_rect], &[a, a_stub, b, b_stub]);
        let sa = ovg.node_at(a_stub).unwrap();
        let sb = ovg.node_at(b_stub).unwrap();

        let path = route_points(&ovg, a, Dir::East, sa, b, Dir::East, sb);

        assert!(path.len() > 2, "detour should bend: {path:?}");
        assert!(
            !segment_hits(&box_rect, &path),
            "route crosses box: {path:?}"
        );
        assert_eq!(*path.first().unwrap(), a);
        assert_eq!(*path.last().unwrap(), b);
    }

    #[test]
    fn route_leaves_and_enters_along_port_normals() {
        let box_rect = Rect::new(150.0, 0.0, 100.0, 100.0);
        let a = Point::new(100.0, 50.0);
        let a_stub = Point::new(116.0, 50.0);
        let b = Point::new(300.0, 50.0);
        let b_stub = Point::new(284.0, 50.0);
        let ovg = Ovg::build(&[box_rect], &[a, a_stub, b, b_stub]);
        let sa = ovg.node_at(a_stub).unwrap();
        let sb = ovg.node_at(b_stub).unwrap();

        let path = route_points(&ovg, a, Dir::East, sa, b, Dir::East, sb);
        // First step leaves `a` heading East (away from the box).
        assert!(path[1].x > a.x && (path[1].y - a.y).abs() < EPS);
        // Last step arrives at `b` from the West (heading East, inward).
        let penult = path[path.len() - 2];
        assert!(penult.x < b.x && (penult.y - b.y).abs() < EPS);
    }

    #[test]
    fn crossing_penalty_breaks_equal_bend_ties() {
        let a = Point::new(0.0, 0.0);
        let a_stub = Point::new(10.0, 0.0);
        let b = Point::new(100.0, 100.0);
        let b_stub = Point::new(90.0, 100.0);
        let avoid = vec![Point::new(0.0, 50.0), Point::new(20.0, 50.0)];
        let extra = [
            a,
            a_stub,
            b,
            b_stub,
            Point::new(10.0, 50.0),
            Point::new(90.0, 50.0),
        ];
        let ovg = Ovg::build(&[] as &[Rect], &extra);
        let sa = ovg.node_at(a_stub).unwrap();
        let sb = ovg.node_at(b_stub).unwrap();

        let mut tolls = Tolls::new(&ovg, &[], &[]);
        tolls.cross_others(&ovg, &[avoid], &[1], 0);
        let nodes = search(&ovg, &tolls, (a, Dir::East, sa), (b, Dir::East, sb));
        let mut path = vec![a];
        path.extend(nodes.iter().map(|&n| ovg.position(n)));
        path.push(b);
        let path = collapse_collinear(path);

        assert!(
            !path
                .windows(2)
                .any(|w| (w[0].x - 10.0).abs() < EPS && (w[1].x - 10.0).abs() < EPS),
            "route still crosses avoided segment: {path:?}"
        );
        assert!(
            path.iter().any(|p| (p.x - 90.0).abs() < EPS),
            "expected route to use the non-crossing dogleg: {path:?}"
        );
    }

    #[test]
    fn soft_overlap_penalty_breaks_equal_bend_ties() {
        let a = Point::new(0.0, 0.0);
        let a_stub = Point::new(10.0, 0.0);
        let b = Point::new(100.0, 100.0);
        let b_stub = Point::new(90.0, 100.0);
        let soft_avoid = vec![vec![Point::new(10.0, 0.0), Point::new(10.0, 100.0)]];
        let extra = [
            a,
            a_stub,
            b,
            b_stub,
            Point::new(10.0, 100.0),
            Point::new(90.0, 0.0),
        ];
        let ovg = Ovg::build(&[] as &[Rect], &extra);
        let sa = ovg.node_at(a_stub).unwrap();
        let sb = ovg.node_at(b_stub).unwrap();

        let tolls = Tolls::new(&ovg, &soft_avoid, &[]);
        let nodes = search(&ovg, &tolls, (a, Dir::East, sa), (b, Dir::East, sb));
        let mut path = vec![a];
        path.extend(nodes.iter().map(|&n| ovg.position(n)));
        path.push(b);
        let path = collapse_collinear(path);

        assert!(
            !path.windows(2).any(|w| collinear_overlap(
                w[0],
                w[1],
                soft_avoid[0][0],
                soft_avoid[0][1]
            )),
            "route still overlaps soft avoid line: {path:?}"
        );
        assert!(
            path.iter().any(|p| (p.x - 90.0).abs() < EPS),
            "expected route to use the non-overlapping dogleg: {path:?}"
        );
    }
}
