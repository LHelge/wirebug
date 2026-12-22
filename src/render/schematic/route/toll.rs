//! What each step of the visibility graph costs beyond its length: the
//! wires it crosses, the lines it should keep off.
//!
//! A search asks for the price of nearly every step, and a view whose wires
//! must be parted ([`super::mend`]) is searched many times over. So the
//! prices are marked on the graph from what charges them, each wire along
//! its own few nodes, rather than worked out step by step against every
//! wire.

use indexmap::IndexMap;

use super::BEND_PENALTY;
use super::geometry::{Dir, Rect};
use super::visibility::Ovg;
use crate::render::geometry::Point;

/// Cost of crossing one wire. Kept below a bend so bend count still
/// dominates, but far above ordinary length so crossings break equal-bend
/// ties before path length does.
const CROSSING_PENALTY: i64 = BEND_PENALTY / 10;
/// Cost of one step along a soft guide line.
const GUIDE_PENALTY: i64 = BEND_PENALTY / 10;
/// Cost of one step through a pin annotation's lane. Two wires that cross
/// both stay readable and a text under one does not, so it is worth more
/// than a crossing; but not a bend.
const PIN_LANE_PENALTY: i64 = BEND_PENALTY / 5;
/// Cost of one step along a wire that must be kept off: worth several
/// bends, so it is left at the first line that offers a way.
const SHUNNED_PENALTY: i64 = 4 * BEND_PENALTY;

/// The price of every step of one graph, by the node it leaves and its
/// direction. None forbids a step.
#[derive(Clone)]
pub(super) struct Tolls(Vec<[i64; 4]>);

impl Tolls {
    /// What the drawing itself charges on `ovg`: running along the lines of
    /// `guides`, and passing through `pin_lanes`.
    pub(super) fn new(ovg: &Ovg, guides: &[Vec<Point>], pin_lanes: &[Rect]) -> Self {
        let mut tolls = Self(vec![[0; 4]; ovg.node_count()]);
        for guide in guides {
            tolls.charge_along(ovg, guide, GUIDE_PENALTY);
        }
        for lane in pin_lanes {
            for (from, to, dir) in ovg.steps_through(lane) {
                tolls.charge(from, to, dir, PIN_LANE_PENALTY);
            }
        }
        tolls
    }

    /// Charge for meeting any of `wires`, the corners of the routed wires
    /// of one net: for each step that arrives on one from off it, whether
    /// it then goes straight over, turns along it or meets it at a corner.
    /// Nudging parts wires that run together, and then they mostly cross
    /// where the one joins or leaves the other. Wires of one net that share
    /// a line are one line to cross, so a step pays once for the net.
    fn cross<'w>(
        &mut self,
        ovg: &Ovg,
        wires: impl IntoIterator<Item = &'w Vec<Point>>,
        marks: &mut Marks,
    ) {
        for run in wires.into_iter().flat_map(|wire| wire.windows(2)) {
            for node in ovg.nodes_on(run[0], run[1]) {
                marks.meet(node);
            }
            for (from, to, dir) in ovg.steps_along(run[0], run[1]) {
                marks.along[from][dir as usize] = true;
                marks.along[to][dir.opposite() as usize] = true;
                marks.meet(from);
                marks.meet(to);
            }
        }
        for node in marks.met.drain(..) {
            let along = std::mem::take(&mut marks.along[node]);
            marks.is_met[node] = false;
            for &(neighbour, dir) in ovg.neighbours(node) {
                if !along[dir as usize] {
                    self.0[neighbour][dir.opposite() as usize] += CROSSING_PENALTY;
                }
            }
        }
    }

    /// Charge as [`Self::cross`] does for every net but `own`: crossing a
    /// wire of its own net costs a wire nothing, it is a joint either way.
    /// `nets` names the net of each of `wires`.
    pub(super) fn cross_others(
        &mut self,
        ovg: &Ovg,
        wires: &[Vec<Point>],
        nets: &[usize],
        own: usize,
    ) {
        let mut by_net: IndexMap<usize, Vec<&Vec<Point>>> = IndexMap::new();
        for (wire, &net) in wires.iter().zip(nets).filter(|&(_, &net)| net != own) {
            by_net.entry(net).or_default().push(wire);
        }
        let mut marks = Marks::new(ovg);
        for wires in by_net.into_values() {
            self.cross(ovg, wires, &mut marks);
        }
    }

    /// Charge for running along any part of `wire`.
    pub(super) fn shun(&mut self, ovg: &Ovg, wire: &[Point]) {
        self.charge_along(ovg, wire, SHUNNED_PENALTY);
    }

    /// The price of the step out of `node` in direction `dir`.
    pub(super) fn of(&self, node: usize, dir: Dir) -> i64 {
        self.0[node][dir as usize]
    }

    fn charge_along(&mut self, ovg: &Ovg, line: &[Point], price: i64) {
        for run in line.windows(2) {
            for (from, to, dir) in ovg.steps_along(run[0], run[1]) {
                self.charge(from, to, dir, price);
            }
        }
    }

    /// Charge for a step both ways.
    fn charge(&mut self, from: usize, to: usize, dir: Dir, price: i64) {
        self.0[from][dir as usize] += price;
        self.0[to][dir.opposite() as usize] += price;
    }
}

/// Which nodes one net's wires meet and which steps out of them they lie
/// along, while [`Tolls::cross`] works out what the net charges.
struct Marks {
    along: Vec<[bool; 4]>,
    is_met: Vec<bool>,
    /// The nodes met, each once.
    met: Vec<usize>,
}

impl Marks {
    fn new(ovg: &Ovg) -> Self {
        Self {
            along: vec![[false; 4]; ovg.node_count()],
            is_met: vec![false; ovg.node_count()],
            met: Vec::new(),
        }
    }

    fn meet(&mut self, node: usize) {
        if !std::mem::replace(&mut self.is_met[node], true) {
            self.met.push(node);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A graph on the lines x, y = 0, 10, 20, 30, 40 with nothing in it.
    fn grid() -> Ovg {
        let diagonal: Vec<Point> = (0..5)
            .map(|i| Point::new(f64::from(i) * 10.0, f64::from(i) * 10.0))
            .collect();
        Ovg::build(&[], &diagonal)
    }

    /// The price of going straight from `a` to `b`.
    fn price(ovg: &Ovg, tolls: &Tolls, a: (f64, f64), b: (f64, f64)) -> i64 {
        let ends = [a, b].map(|(x, y)| Point::new(x, y));
        let dir = Dir::between(ends[0], ends[1]);
        let nodes = ovg.trace(&ends).expect("a line");
        nodes[..nodes.len() - 1]
            .iter()
            .map(|&node| tolls.of(node, dir))
            .sum()
    }

    /// Tolls on `ovg` for the wires of nets 1 and 2, as net 0 pays them.
    fn crossing(ovg: &Ovg, wires: &[(usize, Vec<(f64, f64)>)]) -> Tolls {
        let (nets, wires): (Vec<usize>, Vec<Vec<Point>>) = wires
            .iter()
            .map(|(net, wire)| (*net, wire.iter().map(|&(x, y)| Point::new(x, y)).collect()))
            .unzip();
        let mut tolls = Tolls::new(ovg, &[], &[]);
        tolls.cross_others(ovg, &wires, &nets, 0);
        tolls
    }

    #[test]
    fn a_route_pays_once_for_each_wire_it_goes_over() {
        let ovg = grid();
        let tolls = crossing(&ovg, &[(1, vec![(20.0, 0.0), (20.0, 40.0)])]);
        for (from, to) in [(0.0, 40.0), (40.0, 0.0), (10.0, 20.0)] {
            assert_eq!(
                price(&ovg, &tolls, (from, 20.0), (to, 20.0)),
                CROSSING_PENALTY
            );
        }
        // Not for leaving it, nor again for every step along it.
        assert_eq!(price(&ovg, &tolls, (20.0, 20.0), (40.0, 20.0)), 0);
        assert_eq!(price(&ovg, &tolls, (20.0, 0.0), (20.0, 40.0)), 0);
    }

    #[test]
    fn a_route_pays_for_a_wire_it_meets_at_a_corner_or_joins() {
        let ovg = grid();
        let wire = vec![(0.0, 20.0), (20.0, 20.0), (20.0, 40.0)];
        let tolls = crossing(&ovg, &[(1, wire)]);
        // Over its corner, either way, and onto it from its line's far end.
        for (from, to) in [
            ((20.0, 0.0), (20.0, 20.0)),
            ((40.0, 20.0), (20.0, 20.0)),
            ((40.0, 20.0), (0.0, 20.0)),
        ] {
            assert_eq!(price(&ovg, &tolls, from, to), CROSSING_PENALTY);
        }
    }

    #[test]
    fn wires_of_one_net_on_one_line_are_one_line_to_cross() {
        let ovg = grid();
        let long = vec![(20.0, 0.0), (20.0, 40.0)];
        let short = vec![(20.0, 10.0), (20.0, 30.0)];
        let over = |second: usize| {
            let tolls = crossing(&ovg, &[(1, long.clone()), (second, short.clone())]);
            price(&ovg, &tolls, (0.0, 20.0), (40.0, 20.0))
        };
        assert_eq!(over(1), CROSSING_PENALTY);
        assert_eq!(over(2), 2 * CROSSING_PENALTY);
        // A wire of the route's own net is a joint and costs nothing.
        assert_eq!(over(0), CROSSING_PENALTY);
    }

    #[test]
    fn a_shunned_wire_charges_every_step_along_it_even_in_part() {
        let ovg = grid();
        let mut tolls = Tolls::new(&ovg, &[], &[]);
        // It ends halfway between two lines.
        let wire = [(20.0, 0.0), (20.0, 25.0)].map(|(x, y)| Point::new(x, y));
        tolls.shun(&ovg, &wire);
        assert_eq!(
            price(&ovg, &tolls, (20.0, 40.0), (20.0, 0.0)),
            3 * SHUNNED_PENALTY
        );
        assert_eq!(price(&ovg, &tolls, (0.0, 20.0), (40.0, 20.0)), 0);
        assert_eq!(price(&ovg, &tolls, (10.0, 0.0), (10.0, 40.0)), 0);
    }

    #[test]
    fn a_pin_lane_charges_the_steps_through_it_and_not_along_its_edge() {
        let ovg = grid();
        let tolls = Tolls::new(&ovg, &[], &[Rect::new(10.0, 0.0, 20.0, 30.0)]);
        // Two steps of the line y = 20 lie in it.
        assert_eq!(
            price(&ovg, &tolls, (0.0, 20.0), (40.0, 20.0)),
            2 * PIN_LANE_PENALTY
        );
        assert_eq!(price(&ovg, &tolls, (0.0, 30.0), (40.0, 30.0)), 0);
        assert_eq!(price(&ovg, &tolls, (10.0, 40.0), (10.0, 0.0)), 0);
    }
}
