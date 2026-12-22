//! Parting wires that nudging leaves on top of each other.
//!
//! [`super::nudge`] moves the runs of a route that no port holds in place.
//! Two wires can still share a line: a port's own row or column, along
//! which one of them runs to its port and the other away from its own, as
//! the two wires of a crossover between facing boxes do. With a single
//! turn each they share one row or the other wherever they turn, so one of
//! them has to bend twice more, between the rows.
//!
//! So when the nudged drawing leaves two nets on one line, one wire of the
//! pair at a time is routed again, shunning the other, on a graph with a
//! line more between every two ([`Ovg::refined`]). A new route is kept only
//! if the whole drawing, nudged again, has less left on one line. A
//! drawing with nothing to part is left as it was. What no reroute parts
//! is reported ([`Routed::shared`]): there is no room for it.

use super::astar::collinear_overlap;
use super::visibility::Ovg;
use super::{EPS, RawRoute, Routed, Router, SCALE};
use crate::render::geometry::Point;
use crate::render::schematic::layout::PlacedPort;

pub(super) struct Mend<'a> {
    router: &'a Router,
    pairs: &'a [(&'a PlacedPort, &'a PlacedPort)],
    /// The net of each of `pairs`.
    nets: &'a [usize],
    gap: f64,
}

/// Where a set of nudged wires reads as joined and is not: the pairs of
/// wires of different nets (lower index first) that run on one line for a
/// stretch or of which one turns on the other, with the length of all such
/// stretches and the number of such corners.
struct Shared {
    pairs: Vec<(usize, usize)>,
    length: i64,
    touches: usize,
}

impl Shared {
    /// How bad it is, for comparing.
    fn cost(&self) -> (usize, i64, usize) {
        (self.pairs.len(), self.length, self.touches)
    }
}

/// Every wire routed and nudged, and what that leaves on one line.
struct Drawing {
    raws: Vec<RawRoute>,
    wires: Vec<Vec<Point>>,
    shared: Shared,
}

impl Drawing {
    /// How little is left on one line, then how plain the wires
    /// are: their bends and their length.
    fn cost(&self) -> ((usize, i64, usize), usize, i64) {
        let bends = self.wires.iter().map(Vec::len).sum();
        let length: f64 = self
            .wires
            .iter()
            .flat_map(|wire| wire.windows(2))
            .map(|run| (run[0].x - run[1].x).abs() + (run[0].y - run[1].y).abs())
            .sum();
        let length = (length * SCALE).round() as i64;
        (self.shared.cost(), bends, length)
    }
}

impl<'a> Mend<'a> {
    pub(super) fn new(
        router: &'a Router,
        pairs: &'a [(&'a PlacedPort, &'a PlacedPort)],
        nets: &'a [usize],
        gap: f64,
    ) -> Self {
        Self {
            router,
            pairs,
            nets,
            gap,
        }
    }

    /// `wires`, nudged from `raws`, with every pair parted that a reroute
    /// can part.
    pub(super) fn run(&self, raws: Vec<RawRoute>, wires: Vec<Vec<Point>>) -> Routed {
        let shared = self.shared(&wires);
        let mut drawing = Drawing {
            raws,
            wires,
            shared,
        };
        if !drawing.shared.pairs.is_empty()
            && let Some((ovg, raws)) = self.refined(&drawing.raws)
        {
            drawing.raws = raws;
            // Every round leaves strictly less on one line, so this ends.
            while let Some(better) = self.parted(&ovg, &drawing.raws, &drawing.shared) {
                drawing = better;
            }
        }
        Routed {
            wires: drawing.wires,
            shared: drawing.shared.pairs,
        }
    }

    /// The router's graph refined, and `raws` as routes on it.
    fn refined(&self, raws: &[RawRoute]) -> Option<(Ovg, Vec<RawRoute>)> {
        let coarse = &self.router.ovg;
        let ovg = coarse.refined(&self.router.obstacles, self.router.clearance);
        let raws = raws
            .iter()
            .map(|raw| {
                let corners: Vec<Point> = raw.nodes.iter().map(|&n| coarse.position(n)).collect();
                Some(RawRoute {
                    nodes: ovg.trace(&corners)?,
                    ..raw.clone()
                })
            })
            .collect::<Option<_>>()?;
        Some((ovg, raws))
    }

    /// The best drawing, if any leaves less on one line than `shared`,
    /// that rerouting one wire of a pair in it gives, or then the other
    /// round it too, for the first pair that has one. Of those that leave
    /// as little, the one with the fewest bends and then the shortest
    /// wires; then the later wire moves.
    fn parted(&self, ovg: &Ovg, raws: &[RawRoute], shared: &Shared) -> Option<Drawing> {
        shared.pairs.iter().find_map(|&(a, b)| {
            [(b, a), (a, b)]
                .into_iter()
                .flat_map(|(moved, partner)| self.trials(ovg, raws, moved, partner))
                .map(|raws| self.drawn(ovg, raws))
                .filter(|drawing| drawing.shared.cost() < shared.cost())
                .min_by_key(Drawing::cost)
        })
    }

    /// Ways to part the wires `moved` and `partner`: `moved` routed again
    /// off either half of its partner, all of it, or every other net, and
    /// each of those with the partner then routed again off `moved`; and
    /// `moved` routed again off a partner that first left its own column
    /// free, so there is room on both sides of it.
    fn trials(
        &self,
        ovg: &Ovg,
        raws: &[RawRoute],
        moved: usize,
        partner: usize,
    ) -> Vec<Vec<RawRoute>> {
        let wire = raws[partner].points(ovg);
        let [head, tail] = halves(&wire);
        let others = (0..raws.len())
            .filter(|&i| self.nets[i] != self.nets[moved])
            .map(|i| raws[i].points(ovg))
            .collect();
        let inner = vec![wire[1..wire.len() - 1].to_vec()];
        let off = |raws: &[RawRoute], wire: usize, other: usize| {
            self.rerouted(ovg, raws, wire, &[raws[other].points(ovg)])
        };
        let mut trials = Vec::new();
        for shunned in [head, tail, vec![wire], others] {
            if let Some(once) = self.rerouted(ovg, raws, moved, &shunned) {
                let twice = off(&once, partner, moved);
                trials.push(once);
                trials.extend(twice);
            }
        }
        trials.extend(
            self.rerouted(ovg, raws, partner, &inner)
                .and_then(|aside| off(&aside, moved, partner)),
        );
        trials
    }

    /// `raws` with the wire `moved` routed again, off `shunned`.
    fn rerouted(
        &self,
        ovg: &Ovg,
        raws: &[RawRoute],
        moved: usize,
        shunned: &[Vec<Point>],
    ) -> Option<Vec<RawRoute>> {
        let crossing: Vec<Vec<Point>> = raws
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != moved)
            .map(|(_, raw)| raw.points(ovg))
            .collect();
        let (a, b) = self.pairs[moved];
        let avoid = self.router.avoiding(&crossing, shunned);
        let mut raws = raws.to_vec();
        raws[moved] = self.router.route_one_avoiding(ovg, a, b, &avoid)?;
        Some(raws)
    }

    /// `raws`, routed on `ovg`, nudged apart.
    fn drawn(&self, ovg: &Ovg, raws: Vec<RawRoute>) -> Drawing {
        let wires = self.router.nudged(ovg, &raws, self.gap);
        let shared = self.shared(&wires);
        Drawing {
            raws,
            wires,
            shared,
        }
    }

    /// What `wires` leave on one line.
    fn shared(&self, wires: &[Vec<Point>]) -> Shared {
        let mut pairs = Vec::new();
        let mut length = 0.0;
        let mut touches = 0;
        for (i, first) in wires.iter().enumerate() {
            for (j, second) in wires.iter().enumerate().skip(i + 1) {
                if self.nets[i] == self.nets[j] {
                    continue;
                }
                let together: f64 = first
                    .windows(2)
                    .flat_map(|a| second.windows(2).map(move |b| (a, b)))
                    .filter(|(a, b)| collinear_overlap(a[0], a[1], b[0], b[1]))
                    .map(|(a, b)| overlap_length(a, b))
                    .sum();
                let corners = turns_on(first, second) + turns_on(second, first);
                if together > 0.0 || corners > 0 {
                    touches += corners;
                    pairs.push((i, j));
                    length += together;
                }
            }
        }
        Shared {
            length: (length * SCALE).round() as i64,
            pairs,
            touches,
        }
    }
}

/// The two ways to shun `wire` but for half of what lies between its first
/// and last runs. A wire crossing it over must turn onto its column at one
/// end or the other, which is no fault if it leaves again halfway: nudging
/// parts the two there.
fn halves(wire: &[Point]) -> [Vec<Vec<Point>>; 2] {
    let wire = super::collapse_collinear(wire.to_vec());
    let n = wire.len();
    if n < 4 {
        return [vec![wire.clone()], vec![wire]];
    }
    let inner = &wire[1..n - 1];
    let run = |a: Point, b: Point| (a.x - b.x).abs() + (a.y - b.y).abs();
    let mut left = inner.windows(2).map(|w| run(w[0], w[1])).sum::<f64>() / 2.0;
    let mut cut = 0;
    while cut + 2 < inner.len() && run(inner[cut], inner[cut + 1]) < left {
        left -= run(inner[cut], inner[cut + 1]);
        cut += 1;
    }
    let (from, to) = (inner[cut], inner[cut + 1]);
    let t = left / run(from, to);
    let middle = Point::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
    let head = wire[..cut + 2].iter().copied().chain([middle]).collect();
    let tail = [middle]
        .into_iter()
        .chain(wire[cut + 2..].iter().copied())
        .collect();
    [
        vec![head, wire[n - 2..].to_vec()],
        vec![wire[..2].to_vec(), tail],
    ]
}

/// How many of `wire`'s corners lie on `other`.
fn turns_on(wire: &[Point], other: &[Point]) -> usize {
    let within = |v: f64, a: f64, b: f64| v > a.min(b) - EPS && v < a.max(b) + EPS;
    let on = |p: &Point, run: &[Point]| {
        within(p.x, run[0].x, run[1].x) && within(p.y, run[0].y, run[1].y)
    };
    let corners = wire.get(1..wire.len() - 1).unwrap_or_default();
    corners
        .iter()
        .filter(|corner| other.windows(2).any(|run| on(corner, run)))
        .count()
}

/// How far two runs on one line overlap.
fn overlap_length(a: &[Point], b: &[Point]) -> f64 {
    let along = |p: Point| p.x + p.y;
    let span = |run: &[Point]| {
        let (s, t) = (along(run[0]), along(run[1]));
        (s.min(t), s.max(t))
    };
    let ((a0, a1), (b0, b1)) = (span(a), span(b));
    a1.min(b1) - a0.max(b0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::ir::PortName;
    use crate::render::geometry::Side;
    use crate::render::schematic::route::geometry::Rect;

    const STEP: f64 = 15.0;

    fn port(side: Side, x: f64, y: f64) -> PlacedPort {
        PlacedPort {
            port: PortName::from("p"),
            side,
            pos: Point::new(x, y),
            pin: None,
            label: "P".to_string(),
            inverted: false,
            off_view: None,
            lead: 0.0,
        }
    }

    /// Two wires between a box ending at x = 0 and one starting `gap`
    /// steps right of it, swapping two rows a port pitch apart, as wires of
    /// `nets`.
    fn swapped(gap: f64, nets: [usize; 2]) -> Routed {
        let far = gap * STEP;
        let ports = [
            (port(Side::East, 0.0, 0.0), port(Side::West, far, 30.0)),
            (port(Side::East, 0.0, 30.0), port(Side::West, far, 0.0)),
        ];
        let obstacles = vec![
            Rect::new(-100.0, -45.0, 100.0 + STEP, 120.0),
            Rect::new(far - STEP, -45.0, 100.0 + STEP, 120.0),
        ];
        let extra: Vec<Point> = ports
            .iter()
            .flat_map(|(a, b)| [a.stub(STEP), b.stub(STEP)])
            .collect();
        let router = Router {
            ovg: Ovg::build(&obstacles, &extra),
            obstacles,
            owners: vec![0, 1],
            soft_avoid: Vec::new(),
            pin_lanes: Vec::new(),
            clearance: STEP,
        };
        let pairs: Vec<_> = ports.iter().map(|(a, b)| (a, b)).collect();
        router.route_all(&pairs, &nets, 2.0 * STEP).expect("routes")
    }

    /// Whether two of `wires` run on one line or turn on one another.
    fn joined(wires: &[Vec<Point>]) -> bool {
        let runs =
            |wire: &[Point]| -> Vec<[Point; 2]> { wire.windows(2).map(|w| [w[0], w[1]]).collect() };
        let (first, second) = (&wires[0], &wires[1]);
        turns_on(first, second) + turns_on(second, first) > 0
            || runs(first).iter().any(|a| {
                runs(second)
                    .iter()
                    .any(|b| collinear_overlap(a[0], a[1], b[0], b[1]))
            })
    }

    #[test]
    fn crossed_wires_of_two_nets_are_parted() {
        for gap in [4.0, 6.0, 12.0] {
            let routed = swapped(gap, [0, 1]);
            assert!(routed.shared.is_empty(), "{gap}: {:?}", routed.shared);
            assert!(!joined(&routed.wires), "{gap}: {:?}", routed.wires);
        }
    }

    #[test]
    fn crossed_wires_with_no_room_to_part_are_named() {
        assert_eq!(swapped(3.0, [0, 1]).shared, [(0, 1)]);
    }

    #[test]
    fn crossed_wires_of_one_net_are_left_as_they_are() {
        let routed = swapped(12.0, [0, 0]);
        assert!(routed.shared.is_empty());
        assert!(joined(&routed.wires), "a joint: {:?}", routed.wires);
        let bends: Vec<usize> = routed.wires.iter().map(|w| w.len() - 2).collect();
        assert_eq!(bends, [2, 2]);
    }

    #[test]
    fn the_halves_of_a_wire_meet_in_the_middle_of_its_inner_runs() {
        let wire =
            [(0.0, 0.0), (10.0, 0.0), (10.0, 40.0), (30.0, 40.0)].map(|(x, y)| Point::new(x, y));
        let middle = Point::new(10.0, 20.0);
        assert_eq!(
            halves(&wire),
            [
                vec![vec![wire[0], wire[1], middle], vec![wire[2], wire[3]]],
                vec![vec![wire[0], wire[1]], vec![middle, wire[2], wire[3]]],
            ]
        );
    }
}
