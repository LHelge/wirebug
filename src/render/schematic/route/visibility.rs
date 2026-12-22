//! Orthogonal visibility graph — Wybrow, Marriott & Stuckey §4 (full
//! citation and link in the [`super`] module docs).
//!
//! Nodes sit at the intersections of the "interesting" x and y
//! coordinates — obstacle corners and port stubs — minus any point
//! strictly inside an obstacle. Edges join grid-adjacent nodes whose
//! connecting segment does not cross an obstacle interior.
//!
//! Adjacent-only stepping is sufficient *because every obstacle edge
//! coordinate is already a grid line*: a segment spanning an obstacle's
//! interior is exactly one between two adjacent columns/rows, so gating
//! adjacent edges on [`Rect::blocks_segment`] is enough to forbid it.

use std::ops::Range;

use super::geometry::{Dir, Rect};
use crate::render::geometry::Point;

const EPS: f64 = 1e-6;

/// The orthogonal visibility graph for one diagram.
pub(super) struct Ovg {
    nodes: Vec<Point>,
    /// Per-node outgoing edges as `(neighbour, direction of travel)`.
    adj: Vec<Vec<(usize, Dir)>>,
    xs: Vec<f64>,
    ys: Vec<f64>,
    /// Node id per grid cell, x-major (`i * ys.len() + j`); `None`
    /// where the cell lies inside an obstacle.
    cells: Vec<Option<usize>>,
}

impl Ovg {
    /// Build the graph from inflated obstacle rectangles and the extra
    /// interesting points (port connection points and their stubs).
    pub(super) fn build(obstacles: &[Rect], extra: &[Point]) -> Self {
        let mut xs: Vec<f64> = Vec::new();
        let mut ys: Vec<f64> = Vec::new();
        for r in obstacles {
            xs.push(r.x);
            xs.push(r.x + r.w);
            ys.push(r.y);
            ys.push(r.y + r.h);
        }
        for p in extra {
            xs.push(p.x);
            ys.push(p.y);
        }
        Self::on_lines(sorted_unique(xs), sorted_unique(ys), obstacles)
    }

    /// The graph on the lines `xs` and `ys` (sorted, unique), which hold
    /// every edge of `obstacles`.
    fn on_lines(xs: Vec<f64>, ys: Vec<f64>, obstacles: &[Rect]) -> Self {
        let mut nodes = Vec::new();
        let mut cells = Vec::with_capacity(xs.len() * ys.len());
        for &x in &xs {
            for &y in &ys {
                let p = Point::new(x, y);
                if obstacles.iter().any(|r| r.contains_point(p)) {
                    cells.push(None);
                } else {
                    cells.push(Some(nodes.len()));
                    nodes.push(p);
                }
            }
        }
        let cell = |i: usize, j: usize| {
            (i < xs.len() && j < ys.len())
                .then(|| cells[i * ys.len() + j])
                .flatten()
        };

        let mut adj = vec![Vec::new(); nodes.len()];
        for i in 0..xs.len() {
            for j in 0..ys.len() {
                let Some(id) = cell(i, j) else { continue };
                // East / South neighbours; the reverse edge is added when the
                // neighbour is the active node, so iterate forward only.
                if let Some(east) = cell(i + 1, j) {
                    let seg = (nodes[id], nodes[east]);
                    if !obstacles.iter().any(|r| r.blocks_segment(seg.0, seg.1)) {
                        adj[id].push((east, Dir::East));
                        adj[east].push((id, Dir::West));
                    }
                }
                if let Some(south) = cell(i, j + 1) {
                    let seg = (nodes[id], nodes[south]);
                    if !obstacles.iter().any(|r| r.blocks_segment(seg.0, seg.1)) {
                        adj[id].push((south, Dir::South));
                        adj[south].push((id, Dir::North));
                    }
                }
            }
        }
        // A* settles equal-cost routes by the order it is handed
        // successors, so that order is fixed by geometry alone: every
        // node lists its neighbours in `Dir` order.
        for neighbours in &mut adj {
            neighbours.sort_by_key(|&(_, dir)| dir);
        }

        Self {
            nodes,
            adj,
            xs,
            ys,
            cells,
        }
    }

    /// The same graph with a line more, a whole number of `step`s from
    /// both neighbours, midway between every two lines at least two steps
    /// apart: room for a wire to pass between two port rows.
    pub(super) fn refined(&self, obstacles: &[Rect], step: f64) -> Self {
        let halved = |lines: &[f64]| -> Vec<f64> {
            let between = lines.windows(2).filter_map(|w| {
                let steps = ((w[1] - w[0]) / step / 2.0 + EPS).floor();
                (steps >= 1.0).then_some(w[0] + steps * step)
            });
            sorted_unique(lines.iter().copied().chain(between).collect())
        };
        Self::on_lines(halved(&self.xs), halved(&self.ys), obstacles)
    }

    /// The ids of the nodes a route through `corners` (collinear or not,
    /// each a node) passes, in order. `None` when it leaves the graph.
    pub(super) fn trace(&self, corners: &[Point]) -> Option<Vec<usize>> {
        let mut at = self.node_at(*corners.first()?)?;
        let mut nodes = vec![at];
        for &corner in &corners[1..] {
            let to = self.node_at(corner)?;
            let dir = Dir::between(self.position(at), corner);
            while at != to {
                at = self.step(at, dir)?;
                nodes.push(at);
            }
        }
        Some(nodes)
    }

    /// The nodes strictly inside the run from `a` to `b`, both on grid
    /// lines or between two.
    pub(super) fn nodes_between(&self, a: Point, b: Point) -> impl Iterator<Item = usize> + '_ {
        let inside = |lines: &[f64], from: f64, to: f64| {
            let (low, high) = (from.min(to), from.max(to));
            lines.partition_point(|&v| v < low + EPS)..lines.partition_point(|&v| v < high - EPS)
        };
        let on = |lines: &[f64], v: f64| {
            lines.partition_point(|&l| l < v - EPS)..lines.partition_point(|&l| l < v + EPS)
        };
        let (columns, rows) = if Dir::between(a, b).is_level() {
            (inside(&self.xs, a.x, b.x), on(&self.ys, a.y))
        } else {
            (on(&self.xs, a.x), inside(&self.ys, a.y, b.y))
        };
        self.block(columns, rows)
    }

    /// The steps, each one way as `(from, to, direction)`, that any part of
    /// the run from `a` to `b` lies along.
    pub(super) fn steps_along(
        &self,
        a: Point,
        b: Point,
    ) -> impl Iterator<Item = (usize, usize, Dir)> + '_ {
        // Every such step starts on the run or at the last line before it.
        let from = |lines: &[f64], from: f64, to: f64| {
            let (low, high) = (from.min(to), from.max(to));
            let first = lines.partition_point(|&v| v < low + EPS).saturating_sub(1);
            first..lines.partition_point(|&v| v < high - EPS)
        };
        let on = |lines: &[f64], v: f64| {
            lines.partition_point(|&l| l < v - EPS)..lines.partition_point(|&l| l < v + EPS)
        };
        let level = Dir::between(a, b).is_level();
        let (columns, rows, dir) = if level {
            (from(&self.xs, a.x, b.x), on(&self.ys, a.y), Dir::East)
        } else {
            (on(&self.xs, a.x), from(&self.ys, a.y, b.y), Dir::South)
        };
        let (low, high) = if level {
            (a.x.min(b.x), a.x.max(b.x))
        } else {
            (a.y.min(b.y), a.y.max(b.y))
        };
        let along = move |p: Point| if level { p.x } else { p.y };
        self.block(columns, rows).filter_map(move |node| {
            let to = self.step(node, dir)?;
            let (start, end) = (along(self.nodes[node]), along(self.nodes[to]));
            (end.min(high) - start.max(low) > EPS).then_some((node, to, dir))
        })
    }

    /// The steps, each one way, that run through the inside of `area`.
    pub(super) fn steps_through<'a>(
        &'a self,
        area: &'a Rect,
    ) -> impl Iterator<Item = (usize, usize, Dir)> + 'a {
        let near = |lines: &[f64], from: f64, to: f64| {
            let first = lines.partition_point(|&v| v < from).saturating_sub(1);
            first..lines.partition_point(|&v| v < to)
        };
        let columns = near(&self.xs, area.x, area.x + area.w);
        let rows = near(&self.ys, area.y, area.y + area.h);
        self.block(columns, rows).flat_map(move |node| {
            [Dir::East, Dir::South].into_iter().filter_map(move |dir| {
                let to = self.step(node, dir)?;
                area.blocks_segment(self.nodes[node], self.nodes[to])
                    .then_some((node, to, dir))
            })
        })
    }

    /// The nodes on the given columns and rows.
    fn block(&self, columns: Range<usize>, rows: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        columns.flat_map(move |i| {
            rows.clone()
                .filter_map(move |j| self.cells[i * self.ys.len() + j])
        })
    }

    /// The node one step from `node` in direction `dir`.
    fn step(&self, node: usize, dir: Dir) -> Option<usize> {
        let to = self.adj[node].iter().find(|&&(_, d)| d == dir)?;
        Some(to.0)
    }

    pub(super) fn position(&self, id: usize) -> Point {
        self.nodes[id]
    }

    pub(super) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub(super) fn neighbours(&self, id: usize) -> &[(usize, Dir)] {
        &self.adj[id]
    }

    /// The node id at exactly this point, if one exists. Used to attach
    /// port stubs, whose coordinates are interesting points by
    /// construction.
    pub(super) fn node_at(&self, p: Point) -> Option<usize> {
        let i = self.xs.iter().position(|&v| (v - p.x).abs() < EPS)?;
        let j = self.ys.iter().position(|&v| (v - p.y).abs() < EPS)?;
        self.cells[i * self.ys.len() + j]
    }
}

fn sorted_unique(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < EPS);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_node_sits_inside_an_obstacle() {
        let obstacles = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let ovg = Ovg::build(&obstacles, &[]);
        // The four corners are the only interesting points; all lie on
        // the boundary, none strictly inside.
        for id in 0..ovg.nodes.len() {
            assert!(!obstacles[0].contains_point(ovg.position(id)));
        }
    }

    #[test]
    fn edge_across_obstacle_interior_is_absent() {
        // Two stubs left and right of a central box, sharing its mid-y.
        let obstacles = [Rect::new(40.0, 0.0, 40.0, 80.0)];
        let extra = [Point::new(0.0, 40.0), Point::new(120.0, 40.0)];
        let ovg = Ovg::build(&obstacles, &extra);

        let left = ovg.node_at(Point::new(0.0, 40.0)).expect("left node");
        // The left stub must not connect straight east through the box to
        // the box's far wall: its east neighbour (box west wall) shares
        // an edge segment, but no edge crosses the interior at y=40.
        let crosses_interior = (0..ovg.nodes.len()).any(|a| {
            ovg.neighbours(a)
                .iter()
                .any(|&(b, _)| obstacles[0].blocks_segment(ovg.position(a), ovg.position(b)))
        });
        assert!(!crosses_interior);
        // And the left stub does have at least one usable edge.
        assert!(!ovg.neighbours(left).is_empty());
    }

    #[test]
    fn every_node_lists_its_neighbours_in_direction_order() {
        // A plus of four arms around a free centre node gives it all four
        // neighbours; the boxes in the corners give other nodes fewer.
        let obstacles = [
            Rect::new(0.0, 0.0, 40.0, 40.0),
            Rect::new(80.0, 80.0, 40.0, 40.0),
        ];
        let extra = [Point::new(60.0, 60.0), Point::new(140.0, 20.0)];
        let ovg = Ovg::build(&obstacles, &extra);

        let centre = ovg.node_at(Point::new(60.0, 60.0)).expect("centre node");
        let dirs: Vec<Dir> = ovg.neighbours(centre).iter().map(|&(_, d)| d).collect();
        assert_eq!(dirs, [Dir::North, Dir::South, Dir::East, Dir::West]);
        for id in 0..ovg.node_count() {
            let dirs: Vec<Dir> = ovg.neighbours(id).iter().map(|&(_, d)| d).collect();
            assert!(dirs.is_sorted(), "node {id} lists {dirs:?}");
        }
    }

    #[test]
    fn a_refined_graph_has_a_line_between_two_port_rows_and_keeps_every_route() {
        let step = 10.0;
        let obstacles = [Rect::new(40.0, 0.0, 40.0, 80.0)];
        // Two rows, two steps apart, left of the box; one a step below.
        let rows = [
            Point::new(0.0, 20.0),
            Point::new(0.0, 40.0),
            Point::new(0.0, 50.0),
        ];
        let ovg = Ovg::build(&obstacles, &rows);
        let between = Point::new(0.0, 30.0);
        assert!(ovg.node_at(between).is_none());

        let refined = ovg.refined(&obstacles, step);
        assert!(refined.node_at(between).is_some());
        assert!(refined.node_at(Point::new(0.0, 45.0)).is_none());
        // A route's corners name the same path, through the added nodes.
        let corners = [rows[0], rows[1], Point::new(40.0, 40.0)];
        let path = refined.trace(&corners).expect("a path");
        assert!(path.contains(&refined.node_at(between).unwrap()));
        assert_eq!(refined.position(path[path.len() - 1]), corners[2]);
        // None runs through the box.
        assert!(
            refined
                .trace(&[corners[2], Point::new(80.0, 40.0)])
                .is_none()
        );
    }
}
