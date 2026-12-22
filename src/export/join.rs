//! Joining the wires that are one physical conductor: a component passes a
//! port through its boundary with a wire of its own, and that wire
//! continues the one the enclosing component declares to the port. The IR
//! holds both, as the source does; the build tables list one conductor.

use indexmap::IndexMap;

use super::wires::{Conductor, Contact, Declaration, End, PortEnd, RowLength};
use crate::dsl::ir::{InstancePath, PortName, Wire};

/// Every declared wire segment of a design, linked end to end where a
/// boundary wire continues another.
///
/// Two segments are linked at a port on no connector when exactly one ends
/// on it from inside its component and exactly one from outside, no screen's
/// drain lands there, and the inner one is a loose wire. Anything else is
/// left as declared: with more ends at the port the source does not say
/// which continues which, and a cable's conductor is bought with its cable,
/// so it is never the continuation of another wire.
///
/// A wire straight through a component, from one such port to another,
/// would link two wires the enclosing components each declare in their own
/// right. It does so only when they are alike ([`Joints::alike`]) and the
/// conductor would not go straight through a part there, that component or
/// one around it: a wire is cut at a part (a fuse holder), and ends on it
/// at either side. Else it is linked to neither, since it could
/// continue either.
pub(super) struct Joints<'d> {
    /// In source order: an instance's before those of the instances in it.
    segments: Vec<Declaration<'d>>,
    /// What each end of each segment is linked to.
    links: Vec<[Option<Link<'d>>; 2]>,
}

/// One end of one segment: its index, and which of its two ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Site {
    segment: usize,
    end: usize,
}

impl Site {
    /// The segment's other end.
    fn across(self) -> Self {
        Self {
            end: 1 - self.end,
            ..self
        }
    }
}

/// Which side of its component's boundary a segment ends on a port from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// The component's own wire: the continuation.
    Inside,
    /// A wire of the component it is placed in.
    Outside,
}

/// A segment end's join: the end it is joined to, the port they meet at,
/// and the side this end reaches the port from.
#[derive(Debug, Clone, Copy)]
struct Link<'d> {
    to: Site,
    port: PortEnd<'d>,
    side: Side,
}

/// Segments linked end to end, each as the end it is entered by.
struct Route {
    sites: Vec<Site>,
    /// Whether the last is linked to the first: a loop.
    closed: bool,
}

/// What ends on one connectorless port.
#[derive(Default)]
struct Meeting {
    inside: Vec<Site>,
    outside: Vec<Site>,
    drains: usize,
}

impl<'d> End<'d> {
    /// The connectorless port the end lands on, and the side it reaches it
    /// from: where a conductor may continue. `None` for a real termination,
    /// a splice or an unresolved end.
    fn passage(&self) -> Option<(PortEnd<'d>, Side)> {
        let (port, side) = match self {
            Self::Boundary(port) => (*port, Side::Inside),
            Self::Port(port) => (*port, Side::Outside),
            Self::Splice(_) | Self::Unresolved(_) => return None,
        };
        (port.contact() == Contact::Connectorless).then_some((port, side))
    }
}

impl<'d> Joints<'d> {
    /// Link `segments`, a design's every wire segment in source order;
    /// `drains` are the ends its cable screens' drains land on.
    pub(super) fn new<'e>(
        segments: Vec<Declaration<'d>>,
        drains: impl IntoIterator<Item = &'e End<'d>>,
    ) -> Self
    where
        'd: 'e,
    {
        let mut meetings: IndexMap<(&InstancePath, &PortName), (PortEnd<'d>, Meeting)> =
            IndexMap::new();
        let mut meet = |port: PortEnd<'d>, record: &dyn Fn(&mut Meeting)| {
            let key = (&port.instance.path, &port.port.name);
            let (_, meeting) = meetings.entry(key).or_insert((port, Meeting::default()));
            record(meeting);
        };
        for (segment, declaration) in segments.iter().enumerate() {
            for (end, landed) in declaration.ends.iter().enumerate() {
                let site = Site { segment, end };
                match landed.passage() {
                    Some((port, Side::Inside)) => meet(port, &|m| m.inside.push(site)),
                    Some((port, Side::Outside)) => meet(port, &|m| m.outside.push(site)),
                    None => {}
                }
            }
        }
        for (port, _) in drains.into_iter().filter_map(End::passage) {
            meet(port, &|m| m.drains += 1);
        }

        let mut joints = Self {
            links: vec![[None; 2]; segments.len()],
            segments,
        };
        for (port, meeting) in meetings.into_values() {
            if let ([inside], [outside], 0) =
                (&meeting.inside[..], &meeting.outside[..], meeting.drains)
                && joints.segments[inside.segment].cable.is_none()
            {
                joints.link(*inside, *outside, port);
            }
        }
        joints.part_separate_runs();
        joints.part_loops();
        joints
    }

    fn at(&self, site: Site) -> Option<Link<'d>> {
        self.links[site.segment][site.end]
    }

    fn link(&mut self, inside: Site, outside: Site, port: PortEnd<'d>) {
        self.links[inside.segment][inside.end] = Some(Link {
            to: outside,
            port,
            side: Side::Inside,
        });
        self.links[outside.segment][outside.end] = Some(Link {
            to: inside,
            port,
            side: Side::Outside,
        });
    }

    /// Undo both of a segment's joins.
    fn part(&mut self, segment: usize) {
        for end in 0..2 {
            if let Some(link) = self.links[segment][end].take() {
                self.links[link.to.segment][link.to.end] = None;
            }
        }
    }

    /// Whether the segment continues another: it ends on its own
    /// component's port and is joined there. A segment that does not is a
    /// run, a conductor declared in its own right.
    fn is_continuation(&self, segment: usize) -> bool {
        self.links[segment]
            .iter()
            .flatten()
            .any(|link| link.side == Side::Inside)
    }

    /// Part each wire that goes straight through its component from the
    /// runs at its two ends, unless those are alike and the conductor goes
    /// straight through no component with a part number there.
    fn part_separate_runs(&mut self) {
        let unlike = (0..self.segments.len()).filter(|&segment| {
            let runs = [0, 1].map(|end| self.run_from(Site { segment, end }));
            matches!(runs, [Some(a), Some(b)] if !self.alike(a, b))
        });
        let in_parts = self.routes().into_iter().flat_map(|r| self.in_parts(&r));
        // Both are judged on the links as they are before any is undone.
        let separate: Vec<usize> = unlike.chain(in_parts).collect();
        for segment in separate {
            self.part(segment);
        }
    }

    /// The run that `site`, joined from inside its component, continues:
    /// followed outwards, so into one enclosing component after another.
    /// `None` when `site` is not joined from inside.
    fn run_from(&self, site: Site) -> Option<usize> {
        let mut link = self.at(site).filter(|link| link.side == Side::Inside)?;
        while let Some(next) = self
            .at(link.to.across())
            .filter(|next| next.side == Side::Inside)
        {
            link = next;
        }
        Some(link.to.segment)
    }

    /// The segments of `route` that go straight through a component while
    /// the route goes straight through a numbered one: it enters that one
    /// and later leaves it, by one such segment or by several in series. A
    /// route that only leaves a part, only enters it, or leaves it and comes
    /// back in ends inside it instead.
    fn in_parts(&self, route: &Route) -> Vec<usize> {
        // Once round is enough for a loop too: it starts at its first
        // segment in source order, which its outermost component declares,
        // so every component inside that is entered before it is left.
        let sites = &route.sites;
        let mut found = Vec::new();
        // The place of the first segment inside each component entered and
        // not left: components nest, so the last entered is left first.
        let mut entered = Vec::new();
        for (i, site) in sites.iter().enumerate() {
            let Some(link) = self.at(site.across()) else {
                continue;
            };
            match link.side {
                Side::Outside => entered.push(i + 1),
                Side::Inside => {
                    if let Some(first) = entered.pop()
                        && link.port.instance.part.number.is_some()
                    {
                        let inside = sites[first..=i].iter().map(|site| site.segment);
                        found.extend(inside.filter(|&segment| self.goes_straight_through(segment)));
                    }
                }
            }
        }
        found
    }

    /// Whether the segment is joined from inside its component at both ends.
    fn goes_straight_through(&self, segment: usize) -> bool {
        self.links[segment]
            .iter()
            .all(|link| link.is_some_and(|link| link.side == Side::Inside))
    }

    /// Whether two runs can be one piece of wire: both loose, two-ended
    /// (a rail's length is not one segment's), and of one colour, gauge,
    /// `type` and `part`.
    fn alike(&self, a: usize, b: usize) -> bool {
        let [a, b] = [a, b].map(|run| &self.segments[run]);
        let loose = |run: &Declaration<'_>| run.cable.is_none() && run.wire.endpoints.len() == 2;
        loose(a)
            && loose(b)
            && a.wire.color == b.wire.color
            && a.wire.gauge == b.wire.gauge
            && a.wire.r#type == b.wire.r#type
            && a.wire.part == b.wire.part
    }

    /// Part the segments joined into a loop: it has no end to list, so its
    /// wires stay as declared.
    fn part_loops(&mut self) {
        for route in self.routes().into_iter().filter(|route| route.closed) {
            for site in route.sites {
                self.part(site.segment);
            }
        }
    }

    /// Every maximal run of linked segments, each segment in exactly one.
    fn routes(&self) -> Vec<Route> {
        let mut reached = vec![false; self.segments.len()];
        let mut routes = Vec::new();
        for closed in [false, true] {
            for segment in 0..self.segments.len() {
                // What no free end leads to is a loop.
                let start = if closed {
                    Some(Site { segment, end: 0 })
                } else {
                    self.free_end(segment)
                };
                let Some(start) = start.filter(|_| !reached[segment]) else {
                    continue;
                };
                let sites = self.path(start);
                for site in &sites {
                    reached[site.segment] = true;
                }
                routes.push(Route { sites, closed });
            }
        }
        routes
    }

    /// An end of `segment` that is joined to nothing.
    fn free_end(&self, segment: usize) -> Option<Site> {
        [0, 1]
            .map(|end| Site { segment, end })
            .into_iter()
            .find(|&site| self.at(site).is_none())
    }

    /// The segments from `start` to the free end that way, or back to
    /// `start` in a loop, each as the end it is entered by.
    fn path(&self, start: Site) -> Vec<Site> {
        let mut path = vec![start];
        let mut site = start;
        while let Some(link) = self.at(site.across())
            && link.to != start
        {
            site = link.to;
            path.push(site);
        }
        path
    }

    /// The conductors, each with the length it stands for: one entry per
    /// segment, in order, `None` for a segment that is part of a conductor
    /// listed at an earlier one. That first segment is one of the
    /// outermost component's, and governs the conductor.
    pub(super) fn conductors(self) -> Vec<Option<(Conductor<'d>, RowLength)>> {
        let lengths = self.own_lengths();
        (0..self.segments.len())
            .map(|segment| {
                let path = self.path(self.start_of(segment));
                let first = path.iter().map(|site| site.segment).min();
                (first == Some(segment)).then(|| self.conductor(segment, &path, &lengths))
            })
            .collect()
    }

    /// Where the path through `segment` starts, in the direction `segment`
    /// is written in. There is such an end: [`Joints::part_loops`] leaves
    /// no loop.
    fn start_of(&self, segment: usize) -> Site {
        let mut site = Site { segment, end: 0 };
        while let Some(link) = self.at(site) {
            site = link.to.across();
        }
        site
    }

    /// The conductor of `path`, governed by `governing`, one of its
    /// segments.
    fn conductor(
        &self,
        governing: usize,
        path: &[Site],
        lengths: &[RowLength],
    ) -> (Conductor<'d>, RowLength) {
        let wire = &self.segments[governing];
        let declarations: Vec<Declaration<'d>> = path
            .iter()
            .map(|site| Declaration {
                continuation: self.is_continuation(site.segment),
                length: lengths[site.segment],
                ..self.segments[site.segment]
            })
            .collect();
        let length = RowLength::of_runs(
            declarations
                .iter()
                .filter(|declaration| !declaration.continuation)
                .map(|run| run.length),
        );
        let landed = |site: Site| self.segments[site.segment].ends[site.end];
        let ends = match path {
            [first, .., last] => [landed(*first), landed(last.across())],
            _ => wire.ends,
        };
        let conductor = Conductor {
            wire: wire.wire,
            segment: wire.segment,
            ends,
            declarations,
            through: path
                .iter()
                .filter_map(|site| self.at(site.across()))
                .map(|link| link.port)
                .collect(),
        };
        (conductor, length)
    }

    /// Each segment's length, a rail's counted on the first of its segments
    /// that is a run: one that continues another wire has no row to count
    /// the rail on.
    fn own_lengths(&self) -> Vec<RowLength> {
        let mut counted: Option<&Wire> = None;
        self.segments
            .iter()
            .enumerate()
            .map(|(segment, declaration)| match declaration.length {
                RowLength::Rail { total, .. } => {
                    let first = !self.is_continuation(segment)
                        && !counted.is_some_and(|wire| std::ptr::eq(wire, declaration.wire));
                    if first {
                        counted = Some(declaration.wire);
                    }
                    RowLength::Rail { total, first }
                }
                length => length,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::dsl::ir::{Design, InstanceName, PortName, WireEnd};
    use crate::export::records::tests::design as checked;
    use crate::export::{DeclaredValue, End, Row, RowKind, RowLength, WireList};

    const LIB: &str = r#"
component Dev {
    connector x1 { pub port a "A" pin 1; pub port b "B" pin 2; pub port s "S" pin 3; }
}

component Pod {
    pub port feed "FEED";
    dev: Dev;
    wire red 1 [feed, dev.a];
}

component Crate {
    pub port feed "FEED";
    pod: Pod;
    wire red 1 [feed, pod.feed];
}

component Pass {
    pub port p "P";
    pub port q "Q";
    wire red 1 [p, q];
}
"#;

    fn design(main: &str) -> Design {
        design_with("", main)
    }

    /// A design of `main`, whose one component is the root, with `types`
    /// beside those of [`LIB`].
    fn design_with(types: &str, main: &str) -> Design {
        let lib = format!("{LIB}{types}");
        let uses: String = lib
            .split("component ")
            .skip(1)
            .filter_map(|body| body.split_whitespace().next())
            .map(|name| format!("use {name} from \"lib.wb\";\n"))
            .collect();
        checked(&lib, &format!("{uses}{main}"))
    }

    /// Each conductor as `owner: from -> to`, with the ports it is joined
    /// through, and the length it adds to a total. Checks what holds for
    /// every list: each declared segment is in exactly one row.
    fn rows(design: &Design) -> Vec<String> {
        let list = WireList::from(design);
        let mut listed: Vec<(*const _, usize)> = list
            .conductors()
            .flat_map(|(_, c)| &c.declarations)
            .map(|d| (std::ptr::from_ref(d.wire), d.segment.index))
            .collect();
        let mut declared: Vec<(*const _, usize)> = design
            .instances
            .values()
            .flat_map(|owner| &owner.wires)
            .flat_map(|wire| {
                wire.segments()
                    .map(move |s| (std::ptr::from_ref(wire), s.index))
            })
            .collect();
        listed.sort_unstable();
        declared.sort_unstable();
        assert_eq!(listed, declared, "each declared segment is in one row");
        list.conductors().map(|(row, _)| line(row)).collect()
    }

    fn line(row: &Row<'_>) -> String {
        let RowKind::Conductor(conductor) = &row.kind else {
            panic!("a conductor");
        };
        let [from, to] = &conductor.ends;
        let mut line = format!("{}: {from} -> {to}", row.owner.path);
        for at in &conductor.through {
            line += &format!(" via {}.{}", at.instance.path, at.port.name);
        }
        if let Some(length) = row.length.copper() {
            line += &format!(" {}m", length.metres());
        }
        line
    }

    /// What the joined wires declare otherwise, as `owner value`.
    fn differences(design: &Design) -> Vec<String> {
        WireList::from(design)
            .rows()
            .iter()
            .flat_map(Row::differences)
            .map(|d| {
                let value = match d.value {
                    DeclaredValue::Label(v) => format!("label {v}"),
                    DeclaredValue::Color(v) => format!("color {v}"),
                    DeclaredValue::Gauge(v) => format!("gauge {v}"),
                    DeclaredValue::Type(v) => format!("type {v}"),
                    DeclaredValue::Part(v) => format!("part {v}"),
                    DeclaredValue::Length(v) => format!("length {}", v.metres()),
                    DeclaredValue::RailLength(v) => format!("rail {}", v.metres()),
                };
                format!("{} {value}", d.owner.path)
            })
            .collect()
    }

    #[test]
    fn a_boundary_wire_and_the_one_it_continues_are_one_row_at_every_level() {
        let design = design(
            "component Car { dev: Dev; crate_: Crate; two: Crate;\n\
             wire red 1 [crate_.feed, dev.a] { length: 3m; }\n\
             wire red 1 [dev.b, two.feed]; }\n",
        );
        // In the outer wire's place and direction, once per placement.
        assert_eq!(
            rows(&design),
            [
                "Car: Car.crate_.pod.dev.a -> Car.dev.a via Car.crate_.pod.feed via Car.crate_.feed 3m",
                "Car: Car.dev.b -> Car.two.pod.dev.a via Car.two.feed via Car.two.pod.feed",
            ]
        );
        assert!(differences(&design).is_empty());
    }

    #[test]
    fn a_wire_straight_through_a_component_joins_the_runs_on_either_side() {
        let main = |second: &str| {
            design(&format!(
                "component Car {{ a: Dev; b: Dev; pass: Pass;\n\
                 wire red 1 [a.a, pass.p] {{ length: 3m; }}\n\
                 wire red 1 [b.a, pass.q]{second} }}\n"
            ))
        };
        let joined = "Car: Car.a.a -> Car.b.a via Car.pass.p via Car.pass.q";
        // Neither run is the whole conductor: it is as long as both, and
        // of no known length when one has none.
        let both = main(" { length: 2m; }");
        assert_eq!(rows(&both), [format!("{joined} 5m")]);
        assert!(differences(&both).is_empty());
        let one = main(";");
        assert_eq!(rows(&one), [joined]);
        assert_eq!(differences(&one), ["Car length 3"]);
    }

    #[test]
    fn a_wire_straight_through_between_unlike_runs_is_joined_to_neither() {
        for second in [
            "wire blue 1 [pass.q, pod.feed];",
            "wire red 2.5 [pass.q, pod.feed];",
            "wire red 1 [pass.q, pod.feed] { part: \"W-1\"; }",
            "wire red 1 [pass.q, pod.feed] { type: \"FLRY-B\"; }",
            "cable k { wire red 1 [pass.q, pod.feed]; }",
        ] {
            let design = design(&format!(
                "component Car {{ a: Dev; pass: Pass; pod: Pod;\n\
                 wire red 1 [a.a, pass.p]; {second} }}\n"
            ));
            assert_eq!(
                rows(&design),
                [
                    "Car: Car.a.a -> Car.pass.p",
                    // Its other end still goes on into the pod.
                    "Car: Car.pass.q -> Car.pod.dev.a via Car.pod.feed",
                    "Car.pass: Car.pass.p -> Car.pass.q",
                ],
                "{second}"
            );
        }
        // A rail's length is not one segment's, so it is unlike any wire.
        let rail = design(
            "component Car { a: Dev; pass: Pass;\n\
             wire red 1 [a.a, pass.p]; wire red 1 [pass.q, a.b, a.s]; }\n",
        );
        assert_eq!(rows(&rail).len(), 4);
    }

    #[test]
    fn a_wire_straight_through_a_part_is_joined_to_neither_side() {
        let fuse = |part: &str| {
            design_with(
                &format!(
                    "component Fuse {{ {part} pub port in \"IN\"; pub port out \"OUT\";\n\
                     wire red 1 [in, out]; }}"
                ),
                "component Car { a: Dev; b: Dev; fuse: Fuse;\n\
                 wire red 1 [a.a, fuse.in] { length: 1m; }\n\
                 wire red 1 [fuse.out, b.a] { length: 2m; } }\n",
            )
        };
        // The builder cuts a wire to each side of the fuse.
        assert_eq!(
            rows(&fuse("part: \"F-10\";")),
            [
                "Car: Car.a.a -> Car.fuse.in 1m",
                "Car: Car.fuse.out -> Car.b.a 2m",
                "Car.fuse: Car.fuse.in -> Car.fuse.out",
            ]
        );
        // Without a part number, other part data or none, it is a way through.
        for unnumbered in ["", "description: \"Grommet\";"] {
            assert_eq!(
                rows(&fuse(unnumbered)),
                ["Car: Car.a.a -> Car.b.a via Car.fuse.in via Car.fuse.out 3m"],
                "{unnumbered}"
            );
        }
    }

    #[test]
    fn a_part_around_the_wire_straight_through_ends_the_conductor_too() {
        let design = design_with(
            "component Unit { part: \"U-1\"; pub port in \"IN\"; pub port out \"OUT\"; pass: Pass;\n\
             wire red 1 [in, pass.p]; wire red 1 [pass.q, out]; }",
            "component Car { a: Dev; b: Dev; unit: Unit;\n\
             wire red 1 [a.a, unit.in]; wire red 1 [unit.out, b.a]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.a.a -> Car.unit.pass.p via Car.unit.in",
                "Car: Car.unit.pass.q -> Car.b.a via Car.unit.out",
                "Car.unit.pass: Car.unit.pass.p -> Car.unit.pass.q",
            ]
        );
    }

    #[test]
    fn several_wires_straight_through_in_series_do_not_lead_through_a_part() {
        let unit = |part: &str, inside: &str| {
            design_with(
                &format!(
                    "component Unit {{ {part} pub port in \"IN\"; pub port out \"OUT\"; {inside} }}"
                ),
                "component Car { d: Dev; e: Dev; u: Unit;\n\
                 wire red 1 [d.a, u.in] { length: 1m; }\n\
                 wire red 1 [u.out, e.a] { length: 2m; } }\n",
            )
        };
        let part = "part: \"U-1\";";
        let two = "a: Pass; b: Pass; wire red 1 [in, a.p];\n\
                   wire red 1 [a.q, b.p] { length: 1m; } wire red 1 [b.q, out];";
        assert_eq!(
            rows(&unit(part, two)),
            [
                "Car: Car.d.a -> Car.u.a.p via Car.u.in 1m",
                "Car: Car.u.b.q -> Car.e.a via Car.u.out 2m",
                "Car.u: Car.u.a.q -> Car.u.b.p 1m",
                "Car.u.a: Car.u.a.p -> Car.u.a.q",
                "Car.u.b: Car.u.b.p -> Car.u.b.q",
            ]
        );
        let three = "a: Pass; b: Pass; c: Pass; wire red 1 [in, a.p];\n\
                     wire red 1 [a.q, b.p]; wire red 1 [b.q, c.p]; wire red 1 [c.q, out];";
        assert_eq!(
            rows(&unit(part, three)),
            [
                "Car: Car.d.a -> Car.u.a.p via Car.u.in 1m",
                "Car: Car.u.c.q -> Car.e.a via Car.u.out 2m",
                "Car.u: Car.u.a.q -> Car.u.b.p",
                "Car.u: Car.u.b.q -> Car.u.c.p",
                "Car.u.a: Car.u.a.p -> Car.u.a.q",
                "Car.u.b: Car.u.b.p -> Car.u.b.q",
                "Car.u.c: Car.u.c.p -> Car.u.c.q",
            ]
        );
        // The same way through a loom with no part number is one conductor.
        assert_eq!(
            rows(&unit("", two)),
            [
                "Car: Car.d.a -> Car.e.a via Car.u.in via Car.u.a.p via Car.u.a.q \
                 via Car.u.b.p via Car.u.b.q via Car.u.out 4m"
            ]
        );
    }

    #[test]
    fn a_conductor_that_leaves_a_part_and_comes_back_in_is_one() {
        // From one pin inside the unit to another, by a bulkhead outside.
        let design = design_with(
            "component Unit { part: \"U-1\"; pub port out \"OUT\"; pub port back \"BACK\"; dev: Dev;\n\
             wire red 1 [dev.a, out]; wire red 1 [back, dev.b]; }",
            "component Car { u: Unit; pass: Pass;\n\
             wire red 1 [u.out, pass.p]; wire red 1 [pass.q, u.back]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.u.dev.a -> Car.u.dev.b via Car.u.out via Car.pass.p \
                 via Car.pass.q via Car.u.back"
            ]
        );
    }

    #[test]
    fn a_wire_that_ends_inside_a_part_is_joined_into_it() {
        // Not straight through: the conductor goes in and ends on a pin.
        let design = design_with(
            "component Unit { part: \"U-1\"; pub port in \"IN\"; dev: Dev; wire red 1 [in, dev.a]; }",
            "component Car { a: Dev; unit: Unit; wire red 1 [a.a, unit.in]; }\n",
        );
        assert_eq!(
            rows(&design),
            ["Car: Car.a.a -> Car.unit.dev.a via Car.unit.in"]
        );
    }

    #[test]
    fn several_wires_at_a_boundary_port_are_not_joined() {
        // Two outside, then two inside.
        let outside = design(
            "component Car { a: Dev; b: Dev; pod: Pod;\n\
             wire red 1 [a.a, pod.feed]; wire red 1 [b.a, pod.feed]; }\n",
        );
        assert_eq!(
            rows(&outside),
            [
                "Car: Car.a.a -> Car.pod.feed",
                "Car: Car.b.a -> Car.pod.feed",
                "Car.pod: Car.pod.feed -> Car.pod.dev.a",
            ]
        );
        let inside = design_with(
            "component Fork { pub port feed \"FEED\"; dev: Dev;\n\
             wire red 1 [feed, dev.a]; wire red 1 [feed, dev.b]; }",
            "component Car { a: Dev; fork: Fork; wire red 1 [a.a, fork.feed]; }\n",
        );
        assert_eq!(
            rows(&inside),
            [
                "Car: Car.a.a -> Car.fork.feed",
                "Car.fork: Car.fork.feed -> Car.fork.dev.a",
                "Car.fork: Car.fork.feed -> Car.fork.dev.b",
            ]
        );
    }

    #[test]
    fn a_rail_is_joined_at_its_ends_and_not_where_it_passes_a_port() {
        let design = design(
            "component Car { a: Dev; b: Dev; first: Pod; mid: Pod; last: Pod;\n\
             wire red 1 [first.feed, a.a, b.a, last.feed] { length: 4m; }\n\
             wire red 1 [a.b, mid.feed, b.b]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.first.dev.a -> Car.a.a via Car.first.feed 4m",
                "Car: Car.a.a -> Car.b.a",
                "Car: Car.b.a -> Car.last.dev.a via Car.last.feed",
                // Two of the rail's segments meet the pod's wire.
                "Car: Car.a.b -> Car.mid.feed",
                "Car: Car.mid.feed -> Car.b.b",
                "Car.mid: Car.mid.feed -> Car.mid.dev.a",
            ]
        );
    }

    #[test]
    fn a_rail_whose_first_segment_continues_a_wire_counts_its_length_on_the_next() {
        let design = design_with(
            "component Bus { pub port feed \"FEED\"; a: Dev; b: Dev;\n\
             wire red 1 [feed, a.a, b.a] { length: 4m; } }",
            "component Car { dev: Dev; bus: Bus; wire red 1 [dev.a, bus.feed] { length: 1m; } }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.dev.a -> Car.bus.a.a via Car.bus.feed 1m",
                "Car.bus: Car.bus.a.a -> Car.bus.b.a 4m",
            ]
        );
        assert_eq!(differences(&design), ["Car.bus rail 4"]);
    }

    #[test]
    fn a_loose_boundary_wire_continues_a_cables_conductor_but_never_the_reverse() {
        let design = design_with(
            "component Box { pub port feed \"FEED\"; dev: Dev;\n\
             cable inner { wire red 1 [feed, dev.a]; } }",
            "component Car { dev: Dev; pod: Pod; box: Box; crate_: Box;\n\
             cable outer { length: 2m; wire red 1 [dev.a, pod.feed]; wire red 1 [dev.b, box.feed]; }\n\
             wire red 1 [dev.s, crate_.feed]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.dev.a -> Car.pod.dev.a via Car.pod.feed 2m",
                // Two cables, each bought with its own conductors.
                "Car: Car.dev.b -> Car.box.feed 2m",
                "Car: Car.dev.s -> Car.crate_.feed",
                "Car.box: Car.box.feed -> Car.box.dev.a",
                "Car.crate_: Car.crate_.feed -> Car.crate_.dev.a",
            ]
        );
        let list = WireList::from(&design);
        let cable = list.rows()[0].cable.map(|cable| cable.name.as_str());
        assert_eq!(cable, Some("outer"));
    }

    #[test]
    fn a_screens_drain_is_not_joined_and_makes_a_port_ambiguous() {
        let design = design(
            "component Car { dev: Dev; pod: Pod; other: Pod;\n\
             cable k { wire red 1 [dev.a, pod.feed]; shield [pod.feed]; }\n\
             cable l { wire red 1 [dev.a, dev.b]; shield [other.feed]; } }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.dev.a -> Car.pod.feed",
                "Car: Car.dev.a -> Car.dev.b",
                "Car.pod: Car.pod.feed -> Car.pod.dev.a",
                "Car.other: Car.other.feed -> Car.other.dev.a",
            ]
        );
    }

    #[test]
    fn a_port_nothing_outside_is_wired_to_keeps_its_conductor() {
        // The root's own port has no outside at all.
        let design = design(
            "component Car { pub port out \"OUT\"; dev: Dev; pod: Pod;\n\
             wire red 1 [dev.a, out]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.dev.a -> Car.out",
                "Car.pod: Car.pod.feed -> Car.pod.dev.a",
            ]
        );
    }

    #[test]
    fn a_port_on_the_components_own_connector_is_a_termination() {
        let design = design_with(
            "component Loom { connector x9 { pub port in \"IN\" pin 1; } pub port feed \"FEED\";\n\
               dev: Dev; wire red 1 [in, dev.a]; wire red 1 [feed, in]; }",
            "component Car { dev: Dev; loom: Loom;\n\
             wire red 1 [dev.a, loom.in]; wire red 1 [dev.b, loom.feed]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.dev.a -> Car.loom.in",
                // Joined at `feed`, and ending on `x9` from the inside.
                "Car: Car.dev.b -> Car.loom.in via Car.loom.feed",
                "Car.loom: Car.loom.in -> Car.loom.dev.a",
            ]
        );
    }

    #[test]
    fn a_joined_conductor_may_end_on_a_splice_an_inline_or_an_unresolved_end() {
        let mut design = design_with(
            "component Hub { pub port f \"F\"; pub port g \"G\"; pub port h \"H\"; dev: Dev;\n\
               splice sp; inline ic { port s \"S\" pin 1; }\n\
               wire red 1 [f, sp]; wire red 1 [sp, dev.a];\n\
               wire red 1 [g, ic.s]; wire red 1 [ic.s, dev.b]; wire red 1 [h, dev.s]; }",
            "component Car { dev: Dev; hub: Hub; splice up;\n\
             wire red 1 [up, hub.f]; wire red 1 [up, dev.a];\n\
             wire red 1 [dev.b, hub.g]; wire red 1 [dev.s, hub.h]; }\n",
        );
        let hub = design
            .instances
            .values_mut()
            .find(|instance| instance.type_name.as_str() == "Hub")
            .expect("the hub");
        hub.wires[4].endpoints[1] = WireEnd::Child {
            instance: InstanceName::from("ghost"),
            port: PortName::from("s"),
        };
        assert_eq!(
            rows(&design)[..4],
            [
                "Car: Car.up -> Car.hub.sp via Car.hub.f",
                "Car: Car.up -> Car.dev.a",
                "Car: Car.dev.b -> Car.hub.ic.s via Car.hub.g",
                "Car: Car.dev.s -> ghost.s via Car.hub.h",
            ]
        );
    }

    #[test]
    fn wires_joined_into_a_loop_stay_as_declared() {
        let design = design(
            "component Car { one: Pass; two: Pass; three: Pass; dev: Dev;\n\
             wire red 1 [one.p, one.q];\n\
             wire red 1 [two.q, three.p] { length: 1m; }\n\
             wire red 1 [three.q, two.p] { length: 1m; }\n\
             wire red 1 [dev.a, dev.b]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.one.p -> Car.one.q",
                "Car: Car.two.q -> Car.three.p 1m",
                "Car: Car.three.q -> Car.two.p 1m",
                "Car: Car.dev.a -> Car.dev.b",
                "Car.one: Car.one.p -> Car.one.q",
                "Car.two: Car.two.p -> Car.two.q",
                "Car.three: Car.three.p -> Car.three.q",
            ]
        );
    }

    /// A part that two wires in series go straight through.
    const UNIT: &str = "component Unit { part: \"U-1\"; pub port in \"IN\"; pub port out \"OUT\"; a: Pass; b: Pass;\n\
         wire red 1 [in, a.p]; wire red 1 [a.q, b.p]; wire red 1 [b.q, out]; }";

    #[test]
    fn a_loop_through_two_parts_side_by_side_is_cut_inside_each() {
        let design = design_with(
            UNIT,
            "component Car { u: Unit; v: Unit;\n\
             wire red 1 [v.out, u.in]; wire red 1 [u.out, v.in]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.v.b.q -> Car.u.a.p via Car.v.out via Car.u.in",
                "Car: Car.u.b.q -> Car.v.a.p via Car.u.out via Car.v.in",
                "Car.u: Car.u.a.q -> Car.u.b.p",
                "Car.u.a: Car.u.a.p -> Car.u.a.q",
                "Car.u.b: Car.u.b.p -> Car.u.b.q",
                "Car.v: Car.v.a.q -> Car.v.b.p",
                "Car.v.a: Car.v.a.p -> Car.v.a.q",
                "Car.v.b: Car.v.b.p -> Car.v.b.q",
            ]
        );
    }

    #[test]
    fn a_loop_inside_a_nested_component_is_cut_at_the_part_in_it() {
        // The box is a part too, but the loop never leaves it.
        let design = design_with(
            &format!(
                "{UNIT}\ncomponent Box {{ part: \"B-1\"; u: Unit; wall: Pass;\n\
                 wire red 1 [u.out, wall.p]; wire red 1 [wall.q, u.in]; }}"
            ),
            "component Car { box: Box; dev: Dev; wire red 1 [dev.a, dev.b]; }\n",
        );
        assert_eq!(
            rows(&design),
            [
                "Car: Car.dev.a -> Car.dev.b",
                "Car.box: Car.box.u.b.q -> Car.box.u.a.p via Car.box.u.out \
                 via Car.box.wall.p via Car.box.wall.q via Car.box.u.in",
                "Car.box.u: Car.box.u.a.q -> Car.box.u.b.p",
                "Car.box.u.a: Car.box.u.a.p -> Car.box.u.a.q",
                "Car.box.u.b: Car.box.u.b.p -> Car.box.u.b.q",
            ]
        );
    }

    #[test]
    fn a_loop_through_a_part_is_cut_inside_it_and_joined_outside() {
        // Whichever way round the car's wires are declared: the walk starts
        // at the first and runs in its direction.
        for (outside, joined) in [
            (
                "wire red 1 [u.out, wall.p]; wire red 1 [wall.q, u.in];",
                "Car: Car.u.b.q -> Car.u.a.p via Car.u.out via Car.wall.p via Car.wall.q via Car.u.in",
            ),
            (
                "wire red 1 [u.in, wall.q]; wire red 1 [wall.p, u.out];",
                "Car: Car.u.a.p -> Car.u.b.q via Car.u.in via Car.wall.q via Car.wall.p via Car.u.out",
            ),
        ] {
            let design = design_with(
                UNIT,
                &format!("component Car {{ u: Unit; wall: Pass; {outside} }}\n"),
            );
            assert_eq!(
                rows(&design),
                [
                    joined,
                    "Car.u: Car.u.a.q -> Car.u.b.p",
                    "Car.u.a: Car.u.a.p -> Car.u.a.q",
                    "Car.u.b: Car.u.b.p -> Car.u.b.q",
                ]
            );
        }
    }

    #[test]
    fn the_outermost_wire_governs_and_what_the_others_declare_is_kept_as_differences() {
        let design = design_with(
            "component Loom { pub port feed \"FEED\"; dev: Dev;\n\
             wire orange 4 \"IN\" [feed, dev.a] { length: 50cm; type: \"FLRY-B\"; part: \"W-4\"; } }",
            "component Car { dev: Dev; loom: Loom; same: Pod;\n\
             wire red 2.5 \"FAN\" [dev.a, loom.feed];\n\
             wire red 1 \"LAMP\" [dev.b, same.feed] { length: 2m; part: \"W-1\"; } }\n",
        );
        let list = WireList::from(&design);
        let row = &list.rows()[0];
        let RowKind::Conductor(conductor) = &row.kind else {
            panic!("a conductor");
        };
        assert_eq!(conductor.wire.label.as_deref(), Some("FAN"));
        assert_eq!(conductor.wire.color.code(), "RD");
        assert_eq!(conductor.wire.gauge, 2.5);
        assert_eq!(conductor.wire.part, None);
        // The inside's 50 cm is not the conductor's length.
        assert_eq!(row.length, RowLength::Unset);
        assert!(matches!(conductor.ends[1], End::Port(_)));
        // The second conductor's continuation leaves things out, which is
        // no difference.
        assert_eq!(
            differences(&design),
            [
                "Car.loom label IN",
                "Car.loom color orange",
                "Car.loom gauge 4",
                "Car.loom type FLRY-B",
                "Car.loom part W-4",
                "Car.loom length 0.5",
            ]
        );
    }
}
