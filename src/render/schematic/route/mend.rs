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
//! line more between every two ([`super::visibility::Ovg::refined`]). A
//! route that parts the two but lands on a third wire has that one moved
//! in turn. New routes are kept only if the whole drawing, nudged again,
//! has less left on one line, and no wire is much longer than it was before
//! any mending ([`MAX_STRETCH`]). A drawing with nothing to part is left as
//! it was. What is not parted is reported ([`Routed::shared`]).

use std::cell::Cell;

use super::astar::Search;
use super::toll::Tolls;
use super::{EPS, Graph, RawRoute, Routed, Router, SCALE};
use crate::render::geometry::Point;
use crate::render::schematic::layout::PlacedPort;

/// How many times one view's mending may route a wire again. It bounds the
/// time a view crowded past mending takes, on every edit in an editor; and
/// it is a count, not a clock, so the drawing is the same on every machine.
const MAX_REROUTES: usize = 200;
/// How many trials that part a pair at the cost of a third wire are
/// followed up, and how many of the pairs each newly put on one line.
const MAX_NEARLY: usize = 4;
const MAX_PUSHED: usize = 2;
/// How many times its length before mending a wire may grow to, and how
/// many grid steps more. A way to part two wires inside the gap they share
/// hardly ever doubles one; the way round a box mostly makes it several
/// times as long, where a step or two more between the boxes would have
/// done, so there the overlap is left and reported instead. The steps, one
/// port pitch, are for the shortest wires: moving out of another's way takes
/// one of six steps to fourteen without going round anything.
const MAX_STRETCH: f64 = 2.0;
const STRETCH_STEPS: f64 = 2.0;

pub(super) struct Mend<'a> {
    router: &'a Router,
    pairs: &'a [(&'a PlacedPort, &'a PlacedPort)],
    /// The net of each of `pairs`.
    nets: &'a [usize],
    gap: f64,
    /// How long each wire may be drawn, by its length before any mending,
    /// so mends that follow each other cannot add up to more.
    longest: Vec<f64>,
    /// How many wires were routed again so far, up to [`MAX_REROUTES`].
    reroutes: Cell<usize>,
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

/// What the trials for one pair have come to.
struct Found {
    /// What the drawing they start from costs.
    before: (usize, i64, usize),
    /// The routes tried.
    seen: Vec<Vec<Vec<usize>>>,
    /// A drawing with the pair parted and less on one line in all.
    parted: Option<Drawing>,
    /// The one with the least on one line of those that do not part it.
    less: Option<Drawing>,
    /// Those that part it, but put a wire on another for it.
    nearly: Vec<Drawing>,
}

impl Found {
    fn new(before: (usize, i64, usize)) -> Self {
        Self {
            before,
            seen: Vec::new(),
            parted: None,
            less: None,
            nearly: Vec::new(),
        }
    }
}

/// How long a wire is.
fn length(wire: &[Point]) -> f64 {
    wire.windows(2)
        .map(|run| (run[0].x - run[1].x).abs() + (run[0].y - run[1].y).abs())
        .sum()
}

/// How plain a set of wires is: their corners and their length.
fn plainness(wires: &[Vec<Point>]) -> (usize, i64) {
    let corners = wires.iter().map(Vec::len).sum();
    let length: f64 = wires.iter().map(|wire| length(wire)).sum();
    (corners, (length * SCALE).round() as i64)
}

impl<'a> Mend<'a> {
    /// To mend `wires`, as nudged, one for each of `pairs`.
    pub(super) fn new(
        router: &'a Router,
        pairs: &'a [(&'a PlacedPort, &'a PlacedPort)],
        nets: &'a [usize],
        gap: f64,
        wires: &[Vec<Point>],
    ) -> Self {
        let allowance = STRETCH_STEPS * router.clearance;
        Self {
            router,
            pairs,
            nets,
            gap,
            longest: wires
                .iter()
                .map(|wire| MAX_STRETCH * length(wire) + allowance)
                .collect(),
            reroutes: Cell::new(0),
        }
    }

    /// `wires`, nudged from `raws`, with every pair parted that a reroute
    /// can part without a long way round.
    pub(super) fn run(&self, raws: Vec<RawRoute>, wires: Vec<Vec<Point>>) -> Routed {
        let shared = self.shared(&wires);
        let mut drawing = Drawing {
            raws,
            wires,
            shared,
        };
        if !drawing.shared.pairs.is_empty()
            && let Some((graph, raws)) = self.refined(&drawing.raws)
        {
            drawing.raws = raws;
            // Every success leaves strictly less on one line. A pair that no
            // trial parted waits until all others were tried, and gets
            // another go only if one of them has moved out of its way since.
            // Wires listed near each other, mostly neighbours, have the
            // least room and go first, while the lines between them are
            // free.
            let nearest = |shared: &Shared, held: &[(usize, usize)]| {
                let untried = shared.pairs.iter().filter(|pair| !held.contains(pair));
                untried.min_by_key(|&(a, b)| b - a).copied()
            };
            let mut held: Vec<(usize, usize)> = Vec::new();
            let mut moved = false;
            while self.reroutes.get() < MAX_REROUTES {
                let mut next = nearest(&drawing.shared, &held);
                if next.is_none() && moved {
                    held.clear();
                    moved = false;
                    next = nearest(&drawing.shared, &held);
                }
                let Some(pair) = next else { break };
                match self.parted(&graph, &drawing, pair) {
                    Some(better) => {
                        drawing = better;
                        moved = true;
                    }
                    None => held.push(pair),
                }
            }
        }
        Routed {
            wires: drawing.wires,
            shared: drawing.shared.pairs,
        }
    }

    /// The router's graph refined, and `raws` as routes on it.
    fn refined(&self, raws: &[RawRoute]) -> Option<(Graph, Vec<RawRoute>)> {
        let coarse = &self.router.graph.ovg;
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
        let tolls = Tolls::new(&ovg, &self.router.soft_avoid, &self.router.pin_lanes);
        Some((Graph { ovg, tolls }, raws))
    }

    /// A drawing that leaves less on one line than `drawing`, by rerouting
    /// one wire of the pair, or, where that does not part it, then the other
    /// round it too. The plainest routes are nudged first, and the first
    /// that parts the pair is taken. Where all that part it put a wire on a
    /// third one, that one is moved in turn, once.
    fn parted(&self, graph: &Graph, drawing: &Drawing, pair: (usize, usize)) -> Option<Drawing> {
        let mut found = Found::new(drawing.shared.cost());
        let once = self.moved_once(graph, &drawing.raws, pair);
        let single = once.iter().map(|(_, raws)| raws.clone()).collect();
        self.weigh(graph, single, pair, &mut found);
        if found.parted.is_none() {
            let both = self.moved_both(graph, &drawing.raws, pair, &once);
            self.weigh(graph, both, pair, &mut found);
        }
        for near in std::mem::take(&mut found.nearly) {
            let pushed = near
                .shared
                .pairs
                .iter()
                .filter(|pushed| !drawing.shared.pairs.contains(pushed))
                .take(MAX_PUSHED);
            for &third in pushed {
                if found.parted.is_some() {
                    break;
                }
                let aside = self.moved_once(graph, &near.raws, third);
                let aside = aside.into_iter().map(|(_, raws)| raws).collect();
                self.weigh(graph, aside, pair, &mut found);
            }
        }
        found.parted.or(found.less)
    }

    /// Nudge `trials`, plainest first, until one parts `pair` and leaves
    /// less on one line than there was. One that draws any wire too long is
    /// passed over, and the next may still do.
    fn weigh(
        &self,
        graph: &Graph,
        trials: Vec<Vec<RawRoute>>,
        pair: (usize, usize),
        found: &mut Found,
    ) {
        let mut ranked: Vec<((usize, i64), Vec<RawRoute>)> = Vec::new();
        for raws in trials {
            let nodes: Vec<Vec<usize>> = raws.iter().map(|raw| raw.nodes.clone()).collect();
            if !found.seen.contains(&nodes) {
                found.seen.push(nodes);
                let wires: Vec<_> = raws.iter().map(|raw| raw.corners(&graph.ovg)).collect();
                ranked.push((plainness(&wires), raws));
            }
        }
        // Stable, so of two as plain the later wire is the one to move.
        ranked.sort_by_key(|&(plainness, _)| plainness);
        for (_, raws) in ranked {
            let trial = self.drawn(graph, raws);
            if self.stretches(&trial.wires) {
                continue;
            }
            let parts = !trial.shared.pairs.contains(&pair);
            if trial.shared.cost() < found.before {
                if parts {
                    found.parted = Some(trial);
                    return;
                }
                let less = found.less.as_ref();
                if less.is_none_or(|less| trial.shared.cost() < less.shared.cost()) {
                    found.less = Some(trial);
                }
            } else if parts {
                found.nearly.push(trial);
                found.nearly.sort_by_key(|near| near.shared.cost());
                found.nearly.truncate(MAX_NEARLY);
            }
        }
    }

    /// Ways to reroute one wire of the pair, each with the wire moved: the
    /// later one first, off either half of its partner, all of it, or every
    /// other net.
    fn moved_once(
        &self,
        graph: &Graph,
        raws: &[RawRoute],
        (a, b): (usize, usize),
    ) -> Vec<(usize, Vec<RawRoute>)> {
        let mut trials = Vec::new();
        for (moved, partner) in [(b, a), (a, b)] {
            let wire = raws[partner].corners(&graph.ovg);
            let [head, tail] = halves(&wire);
            let others = (0..raws.len())
                .filter(|&i| self.nets[i] != self.nets[moved])
                .map(|i| raws[i].corners(&graph.ovg))
                .collect();
            trials.extend(
                [head, tail, vec![wire], others]
                    .iter()
                    .filter_map(|shunned| self.rerouted(graph, raws, moved, shunned))
                    .map(|raws| (moved, raws)),
            );
        }
        trials
    }

    /// Ways to reroute both wires of the pair: each of `once` with the
    /// other wire then routed off the one moved; and either wire routed off
    /// its partner once that has left its own column free, so there is room
    /// on both sides of it.
    fn moved_both(
        &self,
        graph: &Graph,
        raws: &[RawRoute],
        (a, b): (usize, usize),
        once: &[(usize, Vec<RawRoute>)],
    ) -> Vec<Vec<RawRoute>> {
        let off = |raws: &[RawRoute], wire: usize, other: usize| {
            self.rerouted(graph, raws, wire, &[raws[other].corners(&graph.ovg)])
        };
        let followed = once.iter().filter_map(|(moved, raws)| {
            let partner = if *moved == a { b } else { a };
            off(raws, partner, *moved)
        });
        let aside = [(b, a), (a, b)].into_iter().filter_map(|(moved, partner)| {
            let wire = raws[partner].corners(&graph.ovg);
            let inner = vec![wire[1..wire.len() - 1].to_vec()];
            let aside = self.rerouted(graph, raws, partner, &inner)?;
            off(&aside, moved, partner)
        });
        followed.chain(aside).collect()
    }

    /// Whether any of `wires` is drawn longer than it may be.
    fn stretches(&self, wires: &[Vec<Point>]) -> bool {
        let mut limits = wires.iter().zip(&self.longest);
        limits.any(|(wire, &longest)| length(wire) > longest + EPS)
    }

    /// `raws` with the wire `moved` routed again, off `shunned`, and no
    /// farther out than its length allows.
    fn rerouted(
        &self,
        graph: &Graph,
        raws: &[RawRoute],
        moved: usize,
        shunned: &[Vec<Point>],
    ) -> Option<Vec<RawRoute>> {
        if self.reroutes.get() >= MAX_REROUTES {
            return None;
        }
        self.reroutes.set(self.reroutes.get() + 1);
        let mut tolls = graph.tolls.clone();
        let wires: Vec<Vec<Point>> = raws.iter().map(|raw| raw.corners(&graph.ovg)).collect();
        tolls.cross_others(&graph.ovg, &wires, self.nets, self.nets[moved]);
        for wire in shunned {
            tolls.shun(&graph.ovg, wire);
        }
        let search = Search {
            longest: Some(self.longest[moved]),
            ..self.router.search(&graph.ovg, &tolls, self.pairs[moved])?
        };
        let nodes = search.run()?;
        let mut raws = raws.to_vec();
        raws[moved].nodes = nodes;
        Some(raws)
    }

    /// `raws`, routed on `graph`, nudged apart.
    fn drawn(&self, graph: &Graph, raws: Vec<RawRoute>) -> Drawing {
        let wires = self.router.nudged(&graph.ovg, &raws, self.gap);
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
    let n = wire.len();
    if n < 4 {
        return [vec![wire.to_vec()], vec![wire.to_vec()]];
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

/// Whether two runs lie on one line and share a stretch of it.
pub(super) fn collinear_overlap(a: Point, b: Point, c: Point, d: Point) -> bool {
    let ab_horizontal = (a.y - b.y).abs() < EPS;
    let cd_horizontal = (c.y - d.y).abs() < EPS;
    if ab_horizontal != cd_horizontal {
        return false;
    }

    if ab_horizontal {
        if (a.y - c.y).abs() >= EPS {
            return false;
        }
        intervals_overlap(a.x, b.x, c.x, d.x)
    } else {
        if (a.x - c.x).abs() >= EPS {
            return false;
        }
        intervals_overlap(a.y, b.y, c.y, d.y)
    }
}

fn intervals_overlap(a0: f64, a1: f64, b0: f64, b1: f64) -> bool {
    let (a_lo, a_hi) = (a0.min(a1), a0.max(a1));
    let (b_lo, b_hi) = (b0.min(b1), b0.max(b1));
    a_hi.min(b_hi) - a_lo.max(b_lo) > EPS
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
    use crate::render::schematic::layout::{Connection, Grid, Placement};
    use crate::render::schematic::route::geometry::Rect;
    use crate::render::schematic::route::visibility::Ovg;
    use crate::render::schematic::tests::{design_from, view_of};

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

    /// Wires between a box ending at x = 0 and one starting `gap` steps
    /// right of it, in reverse order on rows a port pitch apart.
    fn reversed(gap: f64, wires: u8) -> (Router, Vec<(PlacedPort, PlacedPort)>) {
        reversed_and_lowered(gap, wires, 0.0)
    }

    /// The same with the right-hand box `drop` steps lower.
    fn reversed_and_lowered(
        gap: f64,
        wires: u8,
        drop: f64,
    ) -> (Router, Vec<(PlacedPort, PlacedPort)>) {
        let drop = drop * STEP;
        let far = gap * STEP;
        let row = |i: u8| 2.0 * STEP * f64::from(i);
        let ports: Vec<_> = (0..wires)
            .map(|i| {
                (
                    port(Side::East, 0.0, row(i)),
                    port(Side::West, far, drop + row(wires - 1 - i)),
                )
            })
            .collect();
        let height = row(wires - 1) + 6.0 * STEP;
        let obstacles = vec![
            Rect::new(-100.0, -3.0 * STEP, 100.0 + STEP, height),
            Rect::new(far - STEP, drop - 3.0 * STEP, 100.0 + STEP, height),
        ];
        let extra: Vec<Point> = ports
            .iter()
            .flat_map(|(a, b)| [a.stub(STEP), b.stub(STEP)])
            .collect();
        let router = Router::new(
            Ovg::build(&obstacles, &extra),
            (vec![0, 1], obstacles),
            Vec::new(),
            Vec::new(),
            STEP,
        );
        (router, ports)
    }

    /// The routes of `pairs`, each found by itself, on the router's graph.
    fn alone(router: &Router, pairs: &[(&PlacedPort, &PlacedPort)]) -> Vec<RawRoute> {
        let Graph { ovg, tolls } = &router.graph;
        pairs
            .iter()
            .map(|&ends| {
                let search = router.search(ovg, tolls, ends).expect("stubs");
                RawRoute {
                    a: ends.0.pos,
                    b: ends.1.pos,
                    nodes: search.run().expect("a route"),
                }
            })
            .collect()
    }

    /// A wire's length in grid steps, before mending and after.
    type Lengths = (f64, f64);

    /// What mending makes of each wire, and the pairs left on one line.
    fn mended(
        router: &Router,
        ports: &[(PlacedPort, PlacedPort)],
    ) -> (Vec<Lengths>, Vec<(usize, usize)>) {
        let pairs: Vec<_> = ports.iter().map(|(a, b)| (a, b)).collect();
        let nets: Vec<usize> = (0..pairs.len()).collect();
        let raws = alone(router, &pairs);
        let gap = 2.0 * STEP;
        let before = router.nudged(&router.graph.ovg, &raws, gap);
        let routed = Mend::new(router, &pairs, &nets, gap, &before).run(raws, before.clone());
        let steps = |wire: &Vec<Point>| length(wire) / STEP;
        let lengths = before.iter().map(steps).zip(routed.wires.iter().map(steps));
        (lengths.collect(), routed.shared)
    }

    /// Two such wires, of `nets`, routed.
    fn swapped(gap: f64, nets: [usize; 2]) -> Routed {
        let (router, ports) = reversed(gap, 2);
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

    /// Parting one pair of a whole row in reverse order puts a wire on a
    /// third one, which has to move aside in turn.
    #[test]
    fn a_row_of_wires_in_reverse_order_is_parted_where_there_is_room() {
        for (wires, gap) in [(4, 10.0), (6, 16.0), (8, 20.0)] {
            let (router, ports) = reversed(gap, wires);
            let pairs: Vec<_> = ports.iter().map(|(a, b)| (a, b)).collect();
            let nets: Vec<usize> = (0..pairs.len()).collect();
            let routed = router.route_all(&pairs, &nets, 2.0 * STEP).expect("routes");
            assert!(routed.shared.is_empty(), "{wires}: {:?}", routed.shared);
        }
    }

    #[test]
    fn a_gap_crowded_past_mending_is_given_up_after_a_fixed_number_of_reroutes() {
        let (router, ports) = reversed(4.0, 16);
        let pairs: Vec<_> = ports.iter().map(|(a, b)| (a, b)).collect();
        let nets: Vec<usize> = (0..pairs.len()).collect();
        let raws = alone(&router, &pairs);
        let gap = 2.0 * STEP;
        let wires = router.nudged(&router.graph.ovg, &raws, gap);
        let mend = Mend::new(&router, &pairs, &nets, gap, &wires);
        let before = mend.shared(&wires).pairs.len();
        let left = mend.run(raws, wires).shared.len();
        assert_eq!(mend.reroutes.get(), MAX_REROUTES);
        assert!(0 < left && left < before, "{left} of {before}");
    }

    #[test]
    fn crossed_wires_with_no_room_to_part_are_named() {
        assert_eq!(swapped(2.0, [0, 1]).shared, [(0, 1)]);
    }

    /// One of the two could be led round a box, many times as long, where
    /// one step more between the boxes parts them inside the gap.
    #[test]
    fn a_wire_is_not_led_round_a_box_to_part_it_from_another() {
        let (router, ports) = reversed(3.0, 2);
        let (lengths, shared) = mended(&router, &ports);
        assert_eq!(shared, [(0, 1)]);
        // A jog that leaves less of them on one line is still taken.
        assert_eq!(lengths, [(5.0, 7.0), (5.0, 5.0)]);
        let (router, ports) = reversed(4.0, 2);
        assert_eq!(
            mended(&router, &ports),
            (vec![(6.0, 6.0), (6.0, 6.0)], vec![])
        );
    }

    /// The plainest ways to part some of these lead round a box, farther
    /// than a wire may go; ways with more bends stay in the gap.
    #[test]
    fn a_short_way_with_more_bends_is_found_where_the_plainest_is_too_long() {
        let (router, ports) = reversed_and_lowered(7.0, 8, 6.0);
        let (lengths, shared) = mended(&router, &ports);
        assert!(shared.is_empty(), "{shared:?}");
        for (before, after) in lengths {
            assert!(after <= before + 2.0 + EPS, "{before} to {after}");
        }
    }

    /// `b.p3`–`b.p5`, a loop of six steps beside its own box, makes room for
    /// `a.p6`–`b.p0`, which is then parted from `b.p1`–`a.p10`. It takes the
    /// whole allowance beyond twice its length.
    #[test]
    fn a_short_wire_may_grow_two_steps_past_twice_its_length_to_part_others() {
        let design = design_from(
            r#"
component sys {
    a: node;
    b: node;
    wire red 1 [b.p3, b.p5];
    wire blue 1 [b.p6, a.p5];
    wire green 1 [a.p6, b.p0];
    wire yellow 1 [a.p9, a.p0];
    wire orange 1 [b.p1, a.p10];
    component node {
        pub port p0 "P0";
        pub port p1 "P1";
        pub port p2 "P2";
        pub port p3 "P3";
        pub port p4 "P4";
        pub port p5 "P5";
        pub port p6 "P6";
        pub port p7 "P7";
        pub port p9 "P9";
        pub port p10 "P10";
    }
}
"#,
        );
        use Side::{East, North, South, West};
        let a = [
            ("p0", West),
            ("p2", West),
            ("p3", West),
            ("p5", East),
            ("p6", East),
            ("p9", South),
            ("p10", South),
        ];
        let b = [
            ("p0", West),
            ("p1", West),
            ("p3", East),
            ("p4", East),
            ("p5", East),
            ("p6", North),
            ("p7", North),
        ];
        let view = view_of("sys", &[("a", 0.0, 2.0, &a), ("b", 0.0, 16.0, &b)]);
        let grid = Grid::new(STEP);
        let subject = design.get(&design.root).expect("the root");
        let placement = Placement::compute(&design, subject, &view, grid).expect("places");
        let router = Router::build(&placement, STEP);
        let connections = placement.connections();
        let pairs: Vec<_> = connections.iter().map(|c| (c.a, c.b)).collect();
        let nets = Connection::net_ids(&connections);

        let routed = router
            .route_all(&pairs, &nets, grid.pitch())
            .expect("routes");
        assert!(routed.shared.is_empty(), "{:?}", routed.shared);
        assert_eq!(length(&routed.wires[0]) / STEP, 14.0);
    }

    #[test]
    fn mends_that_follow_each_other_never_stretch_a_wire_past_the_limit() {
        for wires in 2..=8 {
            for gap in [2.0, 3.0, 5.0, 8.0, 12.0] {
                for drop in [0.0, 1.0, 4.0] {
                    let (router, ports) = reversed_and_lowered(gap, wires, drop);
                    for (before, after) in mended(&router, &ports).0 {
                        assert!(
                            after <= MAX_STRETCH * before + STRETCH_STEPS + EPS,
                            "{wires} wires, {gap} apart, {drop} lower: {before} to {after}"
                        );
                    }
                }
            }
        }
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
