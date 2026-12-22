//! Component/port placement: walking a design's view once to produce
//! positioned boxes and ports in SVG world coordinates.
//!
//! The DSL view authors each include's ports explicitly: which side a port
//! sits on, and in what order (the `ports { }` block). A box shows exactly
//! the ports listed for it — that list is both the layout and the scope.
//! A wire segment is drawn only when both its ends are placed ports; a
//! listed port whose wire reaches an end the view leaves out records that
//! end ([`PlacedPort::off_view`]) for its off-view reference.

use std::collections::HashMap;

use indexmap::IndexMap;

use super::off_view::{FarEnd, OffView, Undrawn};
use super::pin::{PinAnnotation, PinOrientation};
use super::{
    CHAR_WIDTH, COMPONENT_TITLE_GAP, DEFAULT_GRID, LABEL_INSET, MIN_HEIGHT, MIN_PORT_PITCH,
    MIN_WIDTH, PIN_CANVAS_PAD, SVG_MARGIN, TEXT_BOX_HEIGHT, TEXT_BOX_MIN_WIDTH, TEXT_BOX_PAD_X,
};
use crate::dsl::ir::{
    Design, Instance, InstanceName, JointEnd, JointNet, Port, PortName, View, WireColor, WireEnd,
};
use crate::error::ViewResult;
use crate::render::GridFault;
use crate::render::geometry::{Bounds, Point, Side};
use crate::render::text::Font;

/// A port's identity within a view: a port on an included child instance, or
/// one of the subject's own ports drawn on the enclosure boundary.
#[derive(Clone, PartialEq, Eq, Hash)]
enum PortKey {
    Child {
        instance: InstanceName,
        port: PortName,
    },
    Enclosure(PortName),
}

impl PortKey {
    /// The included instance the port belongs to; `None` on the enclosure.
    fn owner(&self) -> Option<&InstanceName> {
        match self {
            PortKey::Child { instance, .. } => Some(instance),
            PortKey::Enclosure(_) => None,
        }
    }
}

/// A resolved include: its world centre, the child instance it places, and
/// the authored port placements (side + order) to lay out for it.
type BoxEntry<'a> = (Point, &'a Instance, &'a [(PortName, Side)]);

/// The view's grid: one step in world units. Coordinates (component
/// centres) given in grid units reach world space by multiplying. Ports
/// sit two steps apart, centred on each side, and a box is always an even
/// number of steps — so its centre, and every port, lands on a grid line
/// for any port count.
#[derive(Clone, Copy)]
pub(super) struct Grid(f64);

impl Grid {
    pub(super) fn new(step: f64) -> Self {
        Self(step)
    }

    /// The grid `view` asks for (`DEFAULT_GRID` when it names none),
    /// validated: ports sit two steps apart, so that pitch must clear a
    /// port label or adjacent labels would overlap.
    pub(super) fn of_view(view: &View) -> Result<Self, GridFault> {
        let step = GridFault::positive_step(view, DEFAULT_GRID)?;
        let minimum = MIN_PORT_PITCH / 2.0;
        if step < minimum {
            return Err(GridFault::TooFine {
                grid: step,
                minimum,
            });
        }
        Ok(Self::new(step))
    }

    /// One grid step in world units — also the router's clearance.
    pub(super) fn step(self) -> f64 {
        self.0
    }

    fn to_world(self, units: f64) -> f64 {
        units * self.0
    }

    /// Round a world-space length up to an even number of grid steps, so
    /// half the box is still a whole step and centring keeps every port
    /// on a grid line.
    fn snap_box(self, v: f64) -> f64 {
        let quantum = 2.0 * self.0;
        (v / quantum).ceil() * quantum
    }

    /// Side margin (edge-to-first-port): two grid steps — a full port
    /// pitch, so ports sit at least their own spacing in from the corner.
    fn margin(self) -> f64 {
        2.0 * self.0
    }

    /// Spacing between consecutive ports on a side: two grid steps. The
    /// grid is validated so this pitch is at least `MIN_PORT_PITCH`, so
    /// adjacent port labels never collide. Parallel wires in a nudged
    /// channel are spread by this same pitch (see [`SchematicRenderer`]).
    pub(super) fn pitch(self) -> f64 {
        2.0 * self.0
    }

    /// The row a box's title is drawn in: the strip above `boxed`, whole
    /// grid steps high, that holds a title `title` wide. It is as wide as
    /// the box or, for a title that overhangs it, wider by the same whole
    /// number of steps on each side, so its edges stay on grid lines. The
    /// row is part of the box's footprint: no other box may stand in it,
    /// and wires keep clear of it as they do of the box.
    fn title_row(self, boxed: Bounds, title: f64) -> Bounds {
        let height = self.snap(COMPONENT_TITLE_GAP + TITLE_ASCENT);
        let overhang = self.snap(((title - boxed.width) / 2.0).max(0.0));
        Bounds {
            origin: Point::new(boxed.origin.x - overhang, boxed.origin.y - height),
            width: boxed.width + 2.0 * overhang,
            height,
        }
    }

    /// Round a world-space length up to a whole number of grid steps.
    fn snap(self, v: f64) -> f64 {
        (v / self.0).ceil() * self.0
    }

    /// How far the enclosure box stands off the wrapped child boxes — four
    /// steps (an even count, so the edges stay grid-aligned and routing has
    /// room between the children and the boundary).
    fn enclosure_inset(self) -> f64 {
        4.0 * self.0
    }
}

/// Geometry for a single component box and all its placed ports, in
/// world (SVG) coordinates.
pub(super) struct PlacedComponent {
    pub(super) origin: Point,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) label: String,
    /// The row above the box that its title is drawn in
    /// ([`Grid::title_row`]).
    pub(super) title_row: Bounds,
    pub(super) ports: Vec<PlacedPort>,
    /// Port name → index into `ports`. Port names are unique per
    /// component in the DSL, so the name alone keys a port.
    port_index: HashMap<PortName, usize>,
}

impl PlacedComponent {
    /// The component's drawn box.
    pub(super) fn bounds(&self) -> Bounds {
        Bounds {
            origin: self.origin,
            width: self.width,
            height: self.height,
        }
    }

    /// What the component takes up in the view: its box grown upward by
    /// its title row and, when the title overhangs the box, the row itself.
    /// Another include's footprint may touch but not overlap it, and wires
    /// are routed round it.
    pub(super) fn footprint(&self) -> impl Iterator<Item = Bounds> + use<> {
        let row = self.title_row;
        let titled = Bounds {
            origin: Point::new(self.origin.x, row.origin.y),
            width: self.width,
            height: self.height + row.height,
        };
        std::iter::once(titled).chain((row.width > self.width).then_some(row))
    }

    /// Move each north-side pin annotation that would meet the title out
    /// along its stub, past the title.
    fn clear_pins_of_title(&mut self) {
        // The flat estimate falls short of a short title of wide letters.
        let (flat, measured) = (self.title_extent(), self.title_bound());
        let title = if flat.width > measured.width {
            flat
        } else {
            measured
        };
        for port in self.ports.iter_mut().filter(|p| p.side == Side::North) {
            if let Some(pin) = &mut port.pin {
                pin.clear_title(port.pos, &title);
            }
        }
    }

    /// The area the title above the box covers (bold 13px, centred), its
    /// width estimated at [`TITLE_CHAR_WIDTH`] per character.
    pub(super) fn title_extent(&self) -> Bounds {
        self.title_area(self.label.chars().count() as f64 * TITLE_CHAR_WIDTH)
    }

    /// The same area measured with the shared estimator, which bounds the
    /// bundled font's widths: what another text must keep clear of.
    pub(super) fn title_bound(&self) -> Bounds {
        self.title_area(TITLE_FONT.width(&self.label))
    }

    /// The area a title `width` long covers, centred above the box.
    fn title_area(&self, width: f64) -> Bounds {
        Bounds {
            origin: Point::new(
                self.origin.x + (self.width - width) / 2.0,
                self.origin.y - COMPONENT_TITLE_GAP - TITLE_ASCENT,
            ),
            width,
            height: TITLE_ASCENT + TITLE_DESCENT,
        }
    }
}

/// The title's estimated advance per character, and how far its glyphs
/// reach above and below its baseline: bold 13px sans-serif.
const TITLE_CHAR_WIDTH: f64 = 8.5;
const TITLE_FONT: Font = Font::bold(13.0);
const TITLE_ASCENT: f64 = 12.0;
const TITLE_DESCENT: f64 = 3.0;

/// A port label's font (the `.port-label` rule).
const LABEL_FONT_SIZE: f64 = 11.0;
const LABEL_FONT: Font = Font::regular(LABEL_FONT_SIZE);
/// The least room between two port labels inside one box. A box is made
/// as wide as that takes ([`SidePorts::label_spread`]).
const LABEL_GAP: f64 = 6.0;

pub(super) struct PlacedPort {
    pub(super) port: PortName,
    pub(super) side: Side,
    pub(super) pos: Point,
    /// The pin number(s) drawn outside the box, `None` for a port with no
    /// pins.
    pub(super) pin: Option<PinAnnotation>,
    pub(super) label: String,
    /// True for an enclosure port: it sits on the boundary facing *inward*,
    /// so its wire leaves toward the schematic interior, not outward.
    pub(super) inverted: bool,
    /// The ends its wires reach that the view does not draw, when it has
    /// any: what its off-view reference names.
    pub(super) off_view: Option<Undrawn>,
    /// How far its wire runs under its own box's title before the routing
    /// stub starts: the height of the title row for a port on a box's north
    /// side, nothing for any other.
    pub(super) lead: f64,
}

impl PlacedPort {
    /// The side the port's texts are laid out for: its own, or the
    /// opposite one for an inverted enclosure port, which faces the
    /// interior and so labels like a normal port on the opposite side.
    pub(super) fn label_side(&self) -> Side {
        if self.inverted {
            self.side.opposite()
        } else {
            self.side
        }
    }

    /// The area the port's name covers: inside its box, or, for an
    /// inverted enclosure port, outside the boundary.
    pub(super) fn label_extent(&self) -> Bounds {
        Self::label_area(self.label_side(), self.pos, &self.label)
    }

    /// The area the name `label` covers beside a port at `pos` that labels
    /// as one on `side` does: 11px text starting `LABEL_INSET` in from the
    /// port, level on a west or east side and turned to run inward on a
    /// north or south one. Measured with the shared estimator, which
    /// bounds the bundled font's widths.
    fn label_area(side: Side, pos: Point, label: &str) -> Bounds {
        let length = LABEL_FONT.width(label);
        let half = LABEL_FONT_SIZE / 2.0;
        let Point { x, y } = pos;
        let (origin, width, height) = match side {
            Side::West => (Point::new(x + LABEL_INSET, y - half), length, 2.0 * half),
            Side::East => (
                Point::new(x - LABEL_INSET - length, y - half),
                length,
                2.0 * half,
            ),
            Side::North => (Point::new(x - half, y + LABEL_INSET), 2.0 * half, length),
            Side::South => (
                Point::new(x - half, y - LABEL_INSET - length),
                2.0 * half,
                length,
            ),
        };
        Bounds {
            origin,
            width,
            height,
        }
    }

    /// The area the pin annotation covers, if the port has one.
    pub(super) fn pin_extent(&self) -> Option<Bounds> {
        let pin = self.pin.as_ref()?;
        Some(pin.extent(self.label_side(), self.pos))
    }

    /// The pin annotation's area measured with the shared estimator
    /// ([`PinAnnotation::bound`]), if the port has one.
    pub(super) fn pin_bound(&self) -> Option<Bounds> {
        let pin = self.pin.as_ref()?;
        Some(pin.bound(self.label_side(), self.pos))
    }

    /// The lane the pin annotation needs clear of wires, on a grid of
    /// `step`, if the port has one ([`PinAnnotation::lane`]).
    pub(super) fn pin_lane(&self, step: f64) -> Option<Bounds> {
        let pin = self.pin.as_ref()?;
        Some(pin.lane(self.label_side(), self.pos, step))
    }

    /// The tip of the port's routing stub: `step` out the way its wire
    /// leaves it (inward for an inverted enclosure port), past its box's
    /// title row on a north side.
    pub(super) fn stub(&self, step: f64) -> Point {
        let Point { x, y } = self.pos;
        let step = step + self.lead;
        match self.label_side() {
            Side::West => Point::new(x - step, y),
            Side::East => Point::new(x + step, y),
            Side::North => Point::new(x, y - step),
            Side::South => Point::new(x, y + step),
        }
    }
}

pub(super) struct PlacedText {
    /// The deprecated named form's name, drawn as `data-text`.
    pub(super) name: Option<String>,
    pub(super) origin: Point,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) label: String,
}

impl PlacedText {
    /// The text box's drawn rectangle.
    pub(super) fn bounds(&self) -> Bounds {
        Bounds {
            origin: self.origin,
            width: self.width,
            height: self.height,
        }
    }
}

/// Everything the renderer needs after walking the design's view once:
/// the placed boxes plus the wire segments to route between their ports.
pub(super) struct Placement {
    pub(super) components: IndexMap<InstanceName, PlacedComponent>,
    pub(super) texts: Vec<PlacedText>,
    /// The subject's boundary box with its inverted ports, when the view
    /// authors an `enclosure { }` block. Drawn and routed to, but never an
    /// obstacle (it's a container, not a component).
    enclosure: Option<PlacedComponent>,
    /// Chain-decomposed wire segments, both ends resolving to a placed
    /// port (see [`Placement::compute`]).
    connections: Vec<Segment>,
}

/// One chain-decomposed wire segment, keyed by its placed-port endpoints
/// and carrying the authored color of the wire it came from.
struct Segment {
    a: PortKey,
    b: PortKey,
    color: WireColor,
}

/// A segment resolved for routing and drawing: both placed ports plus the
/// wire's authored color (shown as a code annotation on the drawn wire).
pub(super) struct Connection<'a> {
    pub(super) a: &'a PlacedPort,
    pub(super) b: &'a PlacedPort,
    pub(super) color: &'a WireColor,
    /// The included instance each end (`a`, `b`) belongs to; `None` for a
    /// port on the enclosure.
    pub(super) owners: [Option<&'a InstanceName>; 2],
}

impl Connection<'_> {
    /// The segment's two ends as the design names them: `instance.port`,
    /// or the subject's own `port` for one on the enclosure.
    pub(super) fn ends(&self) -> [WireEnd; 2] {
        let end = |owner: Option<&InstanceName>, port: &PlacedPort| match owner {
            Some(instance) => WireEnd::Child {
                instance: instance.clone(),
                port: port.port.clone(),
            },
            None => WireEnd::Own(port.port.clone()),
        };
        [end(self.owners[0], self.a), end(self.owners[1], self.b)]
    }

    /// `connections` grouped into the electrical nets they draw: two
    /// connections are in one net when they share a placed port, directly
    /// or through other members — the segments of a multi-endpoint wire, a
    /// splice net's segments, two wires crimped into one port. Each net
    /// lists its members' indices in source order, and the nets come in the
    /// order of their first member.
    pub(super) fn nets(connections: &[Self]) -> Vec<Vec<usize>> {
        // Union-find over connection indices, joined through the first
        // connection seen at each port. The map is only looked up, never
        // iterated, so its order cannot leak into the result.
        fn root(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }
        let mut parent: Vec<usize> = (0..connections.len()).collect();
        let mut first_at: HashMap<WireEnd, usize> = HashMap::new();
        for (i, connection) in connections.iter().enumerate() {
            for end in connection.ends() {
                let other = *first_at.entry(end).or_insert(i);
                let (a, b) = (root(&mut parent, i), root(&mut parent, other));
                parent[a.max(b)] = a.min(b);
            }
        }
        let mut net_of_root: Vec<Option<usize>> = vec![None; connections.len()];
        let mut nets: Vec<Vec<usize>> = Vec::new();
        for i in 0..connections.len() {
            let r = root(&mut parent, i);
            match net_of_root[r] {
                Some(net) => nets[net].push(i),
                None => {
                    net_of_root[r] = Some(nets.len());
                    nets.push(vec![i]);
                }
            }
        }
        nets
    }

    /// The index in [`Self::nets`] of each connection's net.
    pub(super) fn net_ids(connections: &[Self]) -> Vec<usize> {
        let mut ids = vec![0; connections.len()];
        for (net, members) in Self::nets(connections).into_iter().enumerate() {
            for member in members {
                ids[member] = net;
            }
        }
        ids
    }
}

pub(super) struct ViewBox {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

/// The four sides of one box, each holding its ports in render order.
#[derive(Default)]
struct SidePorts<'a> {
    west: Vec<(&'a PortName, &'a Port)>,
    east: Vec<(&'a PortName, &'a Port)>,
    north: Vec<(&'a PortName, &'a Port)>,
    south: Vec<(&'a PortName, &'a Port)>,
}

impl<'a> SidePorts<'a> {
    fn push(&mut self, side: Side, entry: (&'a PortName, &'a Port)) {
        match side {
            Side::West => self.west.push(entry),
            Side::East => self.east.push(entry),
            Side::North => self.north.push(entry),
            Side::South => self.south.push(entry),
        }
    }

    fn sides(&self) -> [(Side, &Vec<(&'a PortName, &'a Port)>); 4] {
        [
            (Side::West, &self.west),
            (Side::East, &self.east),
            (Side::North, &self.north),
            (Side::South, &self.south),
        ]
    }

    /// The size (width, height) in world units of the box that holds these
    /// ports and their labels on `grid`. The title has no say: boxes
    /// listing the same ports are the same size whatever they are called,
    /// and a title longer than its box overhangs it ([`Grid::title_row`]).
    ///
    /// Both dimensions are rounded up to an even number of steps (so the
    /// box centres on the grid), and margins and port pitch are the values
    /// [`port_position`] places ports at, so the box always contains its
    /// ports. The height holds the busier of the west and east sides and
    /// the turned north and south labels end to end; the width holds the
    /// busier of the north and south sides, at least `MIN_WIDTH`, and is
    /// then as much wider as keeps the labels apart.
    fn box_size(&self, grid: Grid) -> (f64, f64) {
        let (margin, pitch) = (grid.margin(), grid.pitch());

        // Span a side needs for `n` ports: nothing when empty, otherwise the
        // pitch between ports plus a margin at each end.
        let side_extent = |n: usize| match n {
            0 => 0.0,
            _ => (n - 1) as f64 * pitch + 2.0 * margin,
        };

        // North/south labels are drawn vertically (rotated 90°), each
        // reaching in only from the edge it sits on. The box must fit both
        // without them colliding, plus a margin of clearance between them.
        let top_label_h = vertical_label_extent(&self.north);
        let bot_label_h = vertical_label_extent(&self.south);
        let vertical_label_h = top_label_h + bot_label_h + margin;

        // No fixed height floor — the box need only fit its ports and any
        // north/south labels, but always at least one port with its margins.
        let height = grid.snap_box(
            side_extent(self.west.len())
                .max(side_extent(self.east.len()))
                .max(vertical_label_h)
                .max(2.0 * margin),
        );

        let width = MIN_WIDTH
            .max(side_extent(self.north.len()))
            .max(side_extent(self.south.len()));
        let width = width + self.label_spread(width, height, pitch);

        (grid.snap_box(width), height)
    }

    /// How much wider than `width` a box `height` high must be to hold its
    /// port labels with [`LABEL_GAP`] between any two of them; nothing
    /// when it does already.
    ///
    /// A level label must end inside the box, [`LABEL_INSET`] short of the
    /// far edge. Beyond that, only labels that would meet count. Two
    /// labels more than the gap apart up and down (a west label on a row
    /// that a turned label stops short of) pass each other at any width.
    /// The others are level with each other and must be the gap apart
    /// sideways: a west and an east label move apart by what the box
    /// widens, a west or east label and a turned one by half of it, the
    /// north and south ports staying centred. Turned labels keep clear of
    /// each other through the height and the port pitch.
    fn label_spread(&self, width: f64, height: f64, pitch: f64) -> f64 {
        let origin = Point::new(-width / 2.0, -height / 2.0);
        let areas = |side: Side, refs: &[(&PortName, &Port)]| -> Vec<Bounds> {
            refs.iter()
                .enumerate()
                .map(|(k, (_, port))| {
                    let pos = port_position(origin, width, height, side, k, refs.len(), pitch);
                    PlacedPort::label_area(side, pos, &port.label)
                })
                .collect()
        };
        let (west, east) = (areas(Side::West, &self.west), areas(Side::East, &self.east));
        let mut turned = areas(Side::North, &self.north);
        turned.extend(areas(Side::South, &self.south));

        let level = |a: &Bounds, b: &Bounds| {
            a.origin.y < b.origin.y + b.height + LABEL_GAP
                && b.origin.y < a.origin.y + a.height + LABEL_GAP
        };
        // How far `left` and `right` are short of the gap between them.
        let short =
            |left: &Bounds, right: &Bounds| left.origin.x + left.width + LABEL_GAP - right.origin.x;

        let facing = west.iter().flat_map(|w| {
            east.iter()
                .filter(move |e| level(w, e))
                .map(move |e| short(w, e))
        });
        let west_of_turned = west.iter().flat_map(|w| {
            turned
                .iter()
                .filter(move |t| level(w, t))
                .map(move |t| 2.0 * short(w, t))
        });
        let east_of_turned = east.iter().flat_map(|e| {
            turned
                .iter()
                .filter(move |t| level(e, t))
                .map(move |t| 2.0 * short(t, e))
        });
        // A level label with nothing beside it still ends inside the box,
        // as far from the far edge as it starts from its own.
        let held = west
            .iter()
            .chain(&east)
            .map(|label| label.width + 2.0 * LABEL_INSET - width);
        facing
            .chain(west_of_turned)
            .chain(east_of_turned)
            .chain(held)
            .fold(0.0, f64::max)
    }
}

impl Placement {
    /// Walk `view` over `design`: resolve included child instances, read
    /// each one's authored port placements (side + order), decompose the
    /// subject's wires into segments between listed ports, then place boxes
    /// and ports on the grid.
    pub(super) fn compute(
        design: &Design,
        subject: &Instance,
        view: &crate::dsl::ir::View,
        grid: Grid,
    ) -> ViewResult<Self> {
        // Resolve each include to its child instance, world centre, and
        // authored port placements, preserving include order.
        let mut boxes: IndexMap<InstanceName, BoxEntry> = IndexMap::new();
        for inc in &view.includes {
            let Some(child_path) = subject.children.get(&inc.instance) else {
                continue;
            };
            let Some(child) = design.get(child_path) else {
                continue;
            };
            let centre = Point::new(grid.to_world(inc.x), grid.to_world(inc.y));
            boxes.insert(inc.instance.clone(), (centre, child, inc.ports.as_slice()));
        }

        // A port is shown iff the view lists it; that listing also fixes its
        // side. Build the lookup from the authored placements of every
        // resolved box, plus the subject's own ports placed on the enclosure.
        let mut side_of: HashMap<PortKey, Side> = HashMap::new();
        for (name, (_, _, ports)) in &boxes {
            for (port, side) in ports.iter() {
                side_of.insert(
                    PortKey::Child {
                        instance: name.clone(),
                        port: port.clone(),
                    },
                    *side,
                );
            }
        }
        for ep in &view.enclosure {
            side_of.insert(PortKey::Enclosure(ep.port.clone()), ep.side);
        }

        // Chain-decompose the subject's wires into segments whose ends both
        // resolve to a placed port — a listed port on an included box, or a
        // subject-own port listed in the enclosure. Ends on excluded
        // instances, unlisted ports, and own ports without an enclosure
        // placement drop silently.
        let mut connections: Vec<Segment> = Vec::new();
        for wire in &subject.wires {
            for segment in wire.segments() {
                let [from, to] = segment.ends;
                let (Some(a), Some(b)) = (endpoint_key(from), endpoint_key(to)) else {
                    continue;
                };
                if side_of.contains_key(&a) && side_of.contains_key(&b) {
                    connections.push(Segment {
                        a,
                        b,
                        color: wire.color.clone(),
                    });
                }
            }
        }

        // A joint (a splice, or a port of an inline connector) has no box
        // in a schematic, so it is drawn as what it is electrically: one
        // net joining the far ends of the runs landing on it (through any
        // joint-to-joint links), chained like a multi-endpoint rail between
        // the ends the view places, in wire order, each port once. A
        // segment takes the color of the conductor that brings its second
        // end in.
        let joint_nets = design.joint_nets(subject);
        for net in &joint_nets {
            let mut placed: Vec<(PortKey, &WireColor)> = Vec::new();
            for end in &net.ends {
                let Some(key) = endpoint_key(end.end) else {
                    continue;
                };
                if side_of.contains_key(&key) && !placed.iter().any(|(k, _)| k == &key) {
                    placed.push((key, &end.wire.color));
                }
            }
            for pair in placed.windows(2) {
                connections.push(Segment {
                    a: pair[0].0.clone(),
                    b: pair[1].0.clone(),
                    color: pair[1].1.clone(),
                });
            }
        }

        let pitch = grid.pitch();
        let mut components = IndexMap::new();

        for (name, (centre, inst, ports)) in &boxes {
            // Place ports onto their authored sides, in authored order.
            let mut side_ports = SidePorts::default();
            for (port_name, side) in ports.iter() {
                if let Some(port) = inst.ports.get(port_name) {
                    side_ports.push(*side, (port_name, port));
                }
            }

            let label = inst
                .label
                .clone()
                .unwrap_or_else(|| inst.type_name.to_string());
            let (width, height) = side_ports.box_size(grid);
            let origin = Point::new(centre.x - width / 2.0, centre.y - height / 2.0);
            let boxed = Bounds {
                origin,
                width,
                height,
            };
            let title_row = grid.title_row(boxed, TITLE_FONT.width(&label));

            let mut ports = Vec::new();
            let mut port_index = HashMap::new();
            for (side, refs) in side_ports.sides() {
                let n = refs.len();
                let pins: Vec<_> = refs
                    .iter()
                    .map(|(_, port)| PinAnnotation::text(inst, port))
                    .collect();
                // A lone port has no neighbour for its text to reach.
                let spacing = if n > 1 { pitch } else { f64::INFINITY };
                let orientation = PinAnnotation::orientation(
                    side,
                    pins.iter().flatten().map(String::as_str),
                    spacing,
                );
                for (k, ((port_name, port), pin)) in refs.iter().zip(pins).enumerate() {
                    let pos = port_position(origin, width, height, side, k, n, pitch);
                    port_index.insert((*port_name).clone(), ports.len());
                    ports.push(PlacedPort {
                        port: (*port_name).clone(),
                        side,
                        pos,
                        pin: pin.map(|text| PinAnnotation::new(text, orientation, spacing)),
                        label: port.label.clone(),
                        inverted: false,
                        off_view: None,
                        lead: match side {
                            Side::North => title_row.height,
                            Side::West | Side::East | Side::South => 0.0,
                        },
                    });
                }
            }

            let mut component = PlacedComponent {
                origin,
                width,
                height,
                label,
                title_row,
                ports,
                port_index,
            };
            component.clear_pins_of_title();
            components.insert(name.clone(), component);
        }

        let texts = view
            .texts
            .iter()
            .map(|text| {
                let width = (text.label.chars().count() as f64 * CHAR_WIDTH + 2.0 * TEXT_BOX_PAD_X)
                    .max(TEXT_BOX_MIN_WIDTH);
                let height = TEXT_BOX_HEIGHT;
                let centre = Point::new(grid.to_world(text.x), grid.to_world(text.y));
                PlacedText {
                    name: text.name.clone(),
                    origin: Point::new(centre.x - width / 2.0, centre.y - height / 2.0),
                    width,
                    height,
                    label: text.label.clone(),
                }
            })
            .collect();

        let enclosure = Self::place_enclosure(subject, view, &components, grid);

        let mut placement = Self {
            components,
            texts,
            enclosure,
            connections,
        };
        for (key, undrawn) in placement.undrawn(subject, &joint_nets) {
            if let Some(port) = placement.endpoint_mut(&key) {
                port.off_view = Some(undrawn);
            }
        }
        Ok(placement)
    }

    /// Every placed port whose wires reach ends the view does not place,
    /// with those ends, in wire order and then endpoint order.
    ///
    /// Along a wire, a placed port reaches the ends on either side of it up
    /// to the nearest placed one or joint: `[a, x, y, b]` with only `a` and
    /// `b` placed gives each of them `x` and `y`, since neither segment to
    /// them is drawn. A joint net (taken at its first wire in wire order)
    /// is drawn as a rail between the ports it places, so the ends it does
    /// not place are named once, beside the first port it places, as the
    /// joint that port's run lands on and the ends beyond it. A net placing
    /// one port and reaching nothing else still names its joint.
    fn undrawn(&self, subject: &Instance, nets: &[JointNet<'_>]) -> IndexMap<PortKey, Undrawn> {
        let placed = |end: &WireEnd| endpoint_key(end).filter(|key| self.endpoint(key).is_some());
        let is_joint = |end: &WireEnd| nets.iter().any(|net| net.joints.contains(&end));
        let unplaced = |end: &&WireEnd| !is_joint(end) && placed(end).is_none();
        let mut undrawn: IndexMap<PortKey, Undrawn> = IndexMap::new();
        let mut add = |key: PortKey, far: FarEnd, color: &WireColor| {
            let entry = undrawn.entry(key).or_insert_with(|| Undrawn {
                far: Vec::new(),
                color: color.clone(),
            });
            if !entry.far.contains(&far) {
                entry.far.push(far);
            }
        };
        let mut seen = vec![false; nets.len()];
        for wire in &subject.wires {
            for end in &wire.endpoints {
                let Some(n) = nets.iter().position(|net| net.joints.contains(&end)) else {
                    continue;
                };
                if std::mem::replace(&mut seen[n], true) {
                    continue;
                }
                let net = &nets[n];
                let mut ports: Vec<(PortKey, &JointEnd)> = Vec::new();
                let mut beyond: Vec<WireEnd> = Vec::new();
                for end in &net.ends {
                    match placed(end.end) {
                        Some(key) if !ports.iter().any(|(k, _)| k == &key) => {
                            ports.push((key, end))
                        }
                        Some(_) => {}
                        None if !beyond.contains(end.end) => beyond.push(end.end.clone()),
                        None => {}
                    }
                }
                let Some((key, first)) = ports.first() else {
                    continue;
                };
                if beyond.is_empty() && ports.len() > 1 {
                    continue;
                }
                let far = FarEnd::Joint {
                    joint: first.joint.clone(),
                    beyond,
                };
                add(key.clone(), far, &first.wire.color);
            }
            for (i, end) in wire.endpoints.iter().enumerate() {
                let Some(key) = placed(end) else {
                    continue;
                };
                let mut before: Vec<&WireEnd> = wire.endpoints[..i]
                    .iter()
                    .rev()
                    .take_while(unplaced)
                    .collect();
                before.reverse();
                let after = wire.endpoints[i + 1..].iter().take_while(unplaced);
                for far in before.into_iter().chain(after) {
                    add(
                        key.clone(),
                        FarEnd::of(far, &subject.type_name),
                        &wire.color,
                    );
                }
            }
        }
        undrawn
    }

    /// Wrap the placed child boxes in the subject's boundary, placing each
    /// authored subject port on the named edge at its free-axis coordinate.
    /// `None` when the view has no `enclosure { }` block. When there are no
    /// child boxes, the authored enclosure ports seed a small boundary by
    /// themselves so a boundary-only view still renders.
    fn place_enclosure(
        subject: &Instance,
        view: &crate::dsl::ir::View,
        components: &IndexMap<InstanceName, PlacedComponent>,
        grid: Grid,
    ) -> Option<PlacedComponent> {
        if !view.has_enclosure {
            return None;
        }

        // Bounding box of every child's footprint (its title row is part
        // of it, so a title never stands nearer the edge than a box does),
        // then folded to span each port's free-axis coordinate so the edge
        // always reaches its ports.
        let mut bounds: Option<(f64, f64, f64, f64)> = None;
        for part in components.values().flat_map(PlacedComponent::footprint) {
            grow_bounds(
                &mut bounds,
                part.origin,
                Point::new(part.origin.x + part.width, part.origin.y + part.height),
            );
        }
        let (mut min_x, mut min_y, mut max_x, mut max_y) = bounds.unwrap_or((0.0, 0.0, 0.0, 0.0));
        for ep in &view.enclosure {
            let world = grid.to_world(ep.coord);
            match ep.side {
                Side::West | Side::East => {
                    min_y = min_y.min(world);
                    max_y = max_y.max(world);
                }
                Side::North | Side::South => {
                    min_x = min_x.min(world);
                    max_x = max_x.max(world);
                }
            }
        }

        let inset = grid.enclosure_inset();
        let (left, top) = (min_x - inset, min_y - inset);
        let (right, bottom) = (max_x + inset, max_y + inset);
        let origin = Point::new(left, top);
        let (width, height) = (right - left, bottom - top);

        let pitch = grid.pitch();
        let mut ports = Vec::new();
        let mut port_index = HashMap::new();
        for ep in &view.enclosure {
            let Some(port) = subject.ports.get(&ep.port) else {
                continue;
            };
            let free = grid.to_world(ep.coord);
            let pos = match ep.side {
                Side::West => Point::new(left, free),
                Side::East => Point::new(right, free),
                Side::North => Point::new(free, top),
                Side::South => Point::new(free, bottom),
            };
            port_index.insert(ep.port.clone(), ports.len());
            ports.push(PlacedPort {
                port: ep.port.clone(),
                side: ep.side,
                pos,
                pin: PinAnnotation::text(subject, port)
                    .map(|text| PinAnnotation::new(text, PinOrientation::Horizontal, pitch)),
                label: port.label.clone(),
                inverted: true,
                off_view: None,
                lead: 0.0,
            });
        }
        // Authored coordinates space enclosure ports freely, so each edge's
        // annotations are oriented by its closest pair (none for a lone
        // port) rather than the pitch.
        for side in [Side::West, Side::East, Side::North, Side::South] {
            let on_side = |p: &&PlacedPort| p.side == side;
            let mut along: Vec<f64> = ports
                .iter()
                .filter(on_side)
                .map(|p| match side {
                    Side::West | Side::East => p.pos.y,
                    Side::North | Side::South => p.pos.x,
                })
                .collect();
            along.sort_by(f64::total_cmp);
            let spacing = along
                .windows(2)
                .map(|w| w[1] - w[0])
                .fold(f64::INFINITY, f64::min);
            let orientation = PinAnnotation::orientation(
                side,
                ports
                    .iter()
                    .filter(on_side)
                    .filter_map(|p| Some(p.pin.as_ref()?.text.as_str())),
                spacing,
            );
            for placed in ports.iter_mut().filter(|p| p.side == side) {
                if let Some(pin) = &mut placed.pin {
                    *pin = PinAnnotation::new(pin.text.clone(), orientation, spacing);
                }
            }
        }

        let label = subject
            .label
            .clone()
            .unwrap_or_else(|| subject.type_name.to_string());

        let boxed = Bounds {
            origin,
            width,
            height,
        };
        let title_row = grid.title_row(boxed, TITLE_FONT.width(&label));
        Some(PlacedComponent {
            origin,
            width,
            height,
            label,
            title_row,
            ports,
            port_index,
        })
    }

    fn endpoint(&self, key: &PortKey) -> Option<&PlacedPort> {
        let (comp, port) = match key {
            PortKey::Child { instance, port } => (self.components.get(instance)?, port),
            PortKey::Enclosure(port) => (self.enclosure.as_ref()?, port),
        };
        let idx = comp.port_index.get(port)?;
        comp.ports.get(*idx)
    }

    fn endpoint_mut(&mut self, key: &PortKey) -> Option<&mut PlacedPort> {
        let (comp, port) = match key {
            PortKey::Child { instance, port } => (self.components.get_mut(instance)?, port),
            PortKey::Enclosure(port) => (self.enclosure.as_mut()?, port),
        };
        let idx = *comp.port_index.get(port)?;
        comp.ports.get_mut(idx)
    }

    /// The wire segments to route, each resolved to its two placed ports
    /// with the wire's color carried along for annotation.
    pub(super) fn connections(&self) -> Vec<Connection<'_>> {
        self.connections
            .iter()
            .filter_map(|s| {
                Some(Connection {
                    a: self.endpoint(&s.a)?,
                    b: self.endpoint(&s.b)?,
                    color: &s.color,
                    owners: [s.a.owner(), s.b.owner()],
                })
            })
            .collect()
    }

    /// Whether a segment the router will route (one of
    /// [`Self::connections`]) ends on `instance`'s `port`.
    pub(super) fn is_wired(&self, instance: &InstanceName, port: &PortName) -> bool {
        let is_this = |end: &PortKey| match end {
            PortKey::Child {
                instance: i,
                port: p,
            } => i == instance && p == port,
            PortKey::Enclosure(_) => false,
        };
        self.connections.iter().any(|s| {
            (is_this(&s.a) || is_this(&s.b))
                && self.endpoint(&s.a).is_some()
                && self.endpoint(&s.b).is_some()
        })
    }

    /// What wires are routed round: every part of every placed component's
    /// footprint ([`PlacedComponent::footprint`]), with the component's
    /// index in include order.
    pub(super) fn obstacles(&self) -> impl Iterator<Item = (usize, Bounds)> + '_ {
        self.components
            .values()
            .enumerate()
            .flat_map(|(owner, pc)| pc.footprint().map(move |part| (owner, part)))
    }

    /// The subject's boundary box, if the view authors an `enclosure { }`.
    pub(super) fn enclosure(&self) -> Option<&PlacedComponent> {
        self.enclosure.as_ref()
    }

    /// The subject boundary as routing geometry. The router treats this as a
    /// soft guide to avoid overlapping the dashed enclosure, not as an
    /// obstacle: wires may still attach to enclosure ports.
    pub(super) fn enclosure_bounds(&self) -> Option<Bounds> {
        self.enclosure.as_ref().map(PlacedComponent::bounds)
    }

    /// Every placed port the router must reach: child ports, then the
    /// enclosure's inverted ports. The enclosure is a routing endpoint set
    /// but not an obstacle, so it is absent from [`Self::obstacles`].
    pub(super) fn ports(&self) -> impl Iterator<Item = &PlacedPort> + '_ {
        self.components
            .values()
            .chain(self.enclosure.as_ref())
            .flat_map(|pc| pc.ports.iter())
    }

    /// The drawing's bounding box, padded for margins and an optional
    /// title. Encloses the component boxes, their titles (one longer than
    /// its box overhangs it) and every routed wire — wires can detour
    /// outside the boxes, so they must be measured too — and keeps every
    /// pin annotation and off-view reference inside it.
    pub(super) fn viewbox(
        &self,
        has_title: bool,
        wires: &[Vec<Point>],
        references: &[OffView],
    ) -> ViewBox {
        if self.components.is_empty() && self.texts.is_empty() && self.enclosure.is_none() {
            return ViewBox {
                x: 0.0,
                y: 0.0,
                width: MIN_WIDTH,
                height: MIN_HEIGHT,
            };
        }

        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;

        for pc in self.components.values().chain(self.enclosure.as_ref()) {
            min_x = min_x.min(pc.origin.x);
            min_y = min_y.min(pc.origin.y);
            max_x = max_x.max(pc.origin.x + pc.width);
            max_y = max_y.max(pc.origin.y + pc.height);
            // A title longer than its box overhangs it on both sides.
            let title = pc.title_bound();
            min_x = min_x.min(title.origin.x);
            max_x = max_x.max(title.origin.x + title.width);
        }
        for text in &self.texts {
            min_x = min_x.min(text.origin.x);
            min_y = min_y.min(text.origin.y);
            max_x = max_x.max(text.origin.x + text.width);
            max_y = max_y.max(text.origin.y + text.height);
        }

        for p in wires.iter().flatten() {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }

        // Enclosure port names sit *outside* the boundary, so they can reach
        // past the box bounds — measure them so the viewBox doesn't clip.
        if let Some(enc) = &self.enclosure {
            for port in &enc.ports {
                let reach = LABEL_INSET + port.label.chars().count() as f64 * CHAR_WIDTH;
                match port.side {
                    Side::West => min_x = min_x.min(port.pos.x - reach),
                    Side::East => max_x = max_x.max(port.pos.x + reach),
                    Side::North => min_y = min_y.min(port.pos.y - reach),
                    Side::South => max_y = max_y.max(port.pos.y + reach),
                }
            }
        }

        let pad = SVG_MARGIN;
        let title_pad = if has_title { 20.0 } else { 0.0 };
        let (mut left, mut top) = (min_x - pad, min_y - pad - title_pad);
        let (mut right, mut bottom) = (max_x + pad, max_y + pad);

        // A pin annotation outside a box can reach past everything measured
        // above (a long designator on an unwired port at the edge), and so
        // can an off-view reference. Each is kept `PIN_CANVAS_PAD` inside
        // the canvas, measured after the margin so a text the margin
        // already holds leaves the canvas as it was.
        let texts = self
            .ports()
            .filter_map(PlacedPort::pin_extent)
            .chain(references.iter().flat_map(OffView::extents));
        for extent in texts {
            left = left.min(extent.origin.x - PIN_CANVAS_PAD);
            top = top.min(extent.origin.y - PIN_CANVAS_PAD - title_pad);
            right = right.max(extent.origin.x + extent.width + PIN_CANVAS_PAD);
            bottom = bottom.max(extent.origin.y + extent.height + PIN_CANVAS_PAD);
        }

        ViewBox {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }
}

fn grow_bounds(bounds: &mut Option<(f64, f64, f64, f64)>, a: Point, b: Point) {
    match bounds {
        Some((min_x, min_y, max_x, max_y)) => {
            *min_x = (*min_x).min(a.x).min(b.x);
            *min_y = (*min_y).min(a.y).min(b.y);
            *max_x = (*max_x).max(a.x).max(b.x);
            *max_y = (*max_y).max(a.y).max(b.y);
        }
        None => {
            *bounds = Some((a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)));
        }
    }
}

/// A wire endpoint's port key: a child instance's port, or a subject-own port
/// on the enclosure boundary. Whether the key is actually drawn depends on it
/// being listed (present in `side_of`); see [`Placement::compute`]. A splice
/// has no port in a schematic (`None`), and an inline connector's port is
/// never listed: the runs to either draw as the net they join, between the
/// ports at their far ends.
fn endpoint_key(end: &WireEnd) -> Option<PortKey> {
    match end {
        WireEnd::Child { instance, port } => Some(PortKey::Child {
            instance: instance.clone(),
            port: port.clone(),
        }),
        WireEnd::Own(port) => Some(PortKey::Enclosure(port.clone())),
        WireEnd::Splice(_) => None,
    }
}

/// Vertical span (in user units) that a rotated label needs from the box
/// edge inward, given the longest port name on the side. Returns 0 when
/// the side has no ports.
fn vertical_label_extent(refs: &[(&PortName, &Port)]) -> f64 {
    let max_chars = refs
        .iter()
        .map(|(_, port)| port.label.chars().count())
        .max()
        .unwrap_or(0);
    if max_chars == 0 {
        0.0
    } else {
        LABEL_INSET + max_chars as f64 * CHAR_WIDTH
    }
}

/// Place port `k` of `n` on `side`, the ports centred about the box centre
/// and a `pitch` apart. With an even `n` the ports straddle the centreline
/// (±1 step, ±3 steps, …); with an odd `n` the middle one sits on it. The
/// box is an even number of steps, so `pitch` is two steps, and the centre
/// is grid-aligned, every port lands on a grid line.
fn port_position(
    origin: Point,
    w: f64,
    h: f64,
    side: Side,
    k: usize,
    n: usize,
    pitch: f64,
) -> Point {
    let offset = (k as f64 - (n as f64 - 1.0) / 2.0) * pitch;

    match side {
        Side::North => Point::new(origin.x + w / 2.0 + offset, origin.y),
        Side::South => Point::new(origin.x + w / 2.0 + offset, origin.y + h),
        Side::West => Point::new(origin.x, origin.y + h / 2.0 + offset),
        Side::East => Point::new(origin.x + w, origin.y + h / 2.0 + offset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::schematic::tests::{design_from, view_of};

    #[test]
    fn port_position_centres_ports_about_the_box() {
        let origin = Point::ORIGIN;
        let (h, pitch) = (200.0, 40.0);
        let mid = h / 2.0;

        let p0 = port_position(origin, 100.0, h, Side::West, 0, 2, pitch);
        let p1 = port_position(origin, 100.0, h, Side::West, 1, 2, pitch);
        assert_eq!(p0.x, 0.0);
        assert_eq!(p0.y, mid - pitch / 2.0);
        assert_eq!(p1.y, mid + pitch / 2.0);

        let q = port_position(origin, 100.0, h, Side::West, 1, 3, pitch);
        assert_eq!(q.y, mid);
    }

    #[test]
    fn ports_take_their_authored_side() {
        // Sides come straight from the view; the geometry just honours them.
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: blk;
    wire red 1 [a.p, b.p];
    component blk {
        pub port p "P";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("b", 10.0, 0.0, &[("p", Side::West)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();

        let a_port = &placement.components[&InstanceName::from("a")].ports[0];
        let b_port = &placement.components[&InstanceName::from("b")].ports[0];
        assert_eq!(a_port.side, Side::East);
        assert_eq!(b_port.side, Side::West);
    }

    #[test]
    fn chain_net_yields_consecutive_segments() {
        // A three-endpoint net decomposes into two segments (a-b, b-c).
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: blk;
    c: blk;
    wire red 1 [a.p, b.p, c.p];
    component blk {
        pub port p "P";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("b", 10.0, 0.0, &[("p", Side::East)]),
                ("c", 20.0, 0.0, &[("p", Side::West)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
        assert_eq!(placement.connections().len(), 2);
    }

    #[test]
    fn connections_sharing_a_port_form_one_net_in_source_order() {
        // `a`–`b`–`c` is one rail; `d`–`e` is a net of its own; `f`'s wire
        // is crimped into `c.p` beside the rail's end, joining the rail.
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: blk;
    c: blk;
    d: blk;
    e: blk;
    f: blk;
    wire red 1 [a.p, b.p, c.p];
    wire blue 1 [d.p, e.p];
    wire white 1 [f.p, c.p];
    component blk {
        pub port p "P";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("b", 10.0, 0.0, &[("p", Side::East)]),
                ("c", 20.0, 0.0, &[("p", Side::West)]),
                ("d", 0.0, 10.0, &[("p", Side::East)]),
                ("e", 20.0, 10.0, &[("p", Side::West)]),
                ("f", 0.0, 20.0, &[("p", Side::East)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
        let connections = placement.connections();
        assert_eq!(connections.len(), 4);
        assert_eq!(Connection::nets(&connections), [vec![0, 1, 3], vec![2]]);
    }

    /// `a`, `b`, `c` and `d` each run a conductor to splice `sp` or, for
    /// `d`, to the splice `far` that `sp` links to.
    fn spliced() -> Design {
        design_from(
            r#"
component sys {
    a: blk;
    b: blk;
    c: blk;
    d: blk;
    splice sp;
    splice far;
    wire black 1 [a.p, sp];
    wire brown 1 [sp, b.p];
    wire blue 1 [c.p, sp];
    wire red 1 [sp, far];
    wire green 1 [far, d.p];
    wire grey 1 [c.p, far];
    component blk {
        pub port p "P";
    }
}
"#,
        )
    }

    /// The connections a view including `includes` in a row, each showing
    /// its `p`, places: as `owner.port` pairs, with their color.
    fn connections_of(design: &Design, includes: &[&str]) -> Vec<String> {
        const SOUTH: &[(&str, Side)] = &[("p", Side::South)];
        let includes: Vec<_> = includes
            .iter()
            .enumerate()
            .map(|(k, name)| (*name, k as f64 * 10.0, 0.0, SOUTH))
            .collect();
        let view = view_of("sys", &includes);
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(design, subject, &view, Grid::new(20.0)).unwrap();
        placement
            .connections()
            .iter()
            .map(|c| {
                let [a, b] = c.ends();
                format!("{a}-{b} {}", c.color)
            })
            .collect()
    }

    #[test]
    fn a_splice_draws_as_one_net_between_the_ports_it_joins() {
        let design = spliced();
        // The far ends of every conductor of the net (through the link to
        // `far`), chained in wire order, each port once (`c.p` reaches the
        // net twice); a segment takes the color of the conductor bringing
        // its second end in.
        assert_eq!(
            connections_of(&design, &["a", "b", "c", "d"]),
            ["a.p-b.p brown", "b.p-c.p blue", "c.p-d.p green"]
        );
        // An end the view leaves out drops, and the chain closes over it.
        assert_eq!(connections_of(&design, &["a", "d"]), ["a.p-d.p green"]);
        assert!(connections_of(&design, &["a"]).is_empty());
    }

    /// Each placed port's undrawn far ends, as `owner.port: end, end`
    /// (`port` alone on the enclosure), with the stub's colour.
    fn undrawn_of(placement: &Placement) -> Vec<String> {
        let boxes = placement.components.iter().map(|(n, pc)| (Some(n), pc));
        boxes
            .chain(placement.enclosure().map(|pc| (None, pc)))
            .flat_map(|(owner, pc)| pc.ports.iter().map(move |port| (owner, port)))
            .filter_map(|(owner, port)| {
                let undrawn = port.off_view.as_ref()?;
                let far: Vec<String> = undrawn.far.iter().map(ToString::to_string).collect();
                let at = match owner {
                    Some(owner) => format!("{owner}.{}", port.port),
                    None => port.port.to_string(),
                };
                Some(format!("{at}: {} {}", far.join(", "), undrawn.color))
            })
            .collect()
    }

    #[test]
    fn a_placed_port_records_the_unplaced_ends_on_either_side_of_it() {
        // `a` and `c` are placed; along the rail, `a` reaches `x` and `y`
        // up to `c`, and `c` reaches back to the same two and on to `z`.
        let design = design_from(
            r#"
component sys {
    a: blk;
    c: blk;
    x: blk;
    y: blk;
    z: blk;
    wire red 1 [a.p, x.p, y.p, c.p, z.p];
    component blk {
        pub port p "P";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("c", 10.0, 0.0, &[("p", Side::West)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
        assert_eq!(
            undrawn_of(&placement),
            ["a.p: x.p, y.p red", "c.p: x.p, y.p, z.p red"]
        );
    }

    #[test]
    fn drawn_wires_and_unwired_ports_record_nothing() {
        // `a.p`–`b.p` is drawn; `b.spare` has no wire; `b.p`'s second
        // wire runs to `c`, which the view leaves out: only it is recorded,
        // in that wire's colour.
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: pad;
    c: blk;
    wire red 1 [a.p, b.p];
    wire blue 1 [b.p, c.p];
    component blk {
        pub port p "P";
    }
    component pad {
        pub port p "P";
        pub port spare "Spare";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("b", 10.0, 0.0, &[("p", Side::West), ("spare", Side::East)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
        assert_eq!(undrawn_of(&placement), ["b.p: c.p blue"]);
    }

    #[test]
    fn an_own_port_off_the_enclosure_is_where_the_wire_leaves_the_subject() {
        let design = design_from(
            r#"
component sys {
    a: blk;
    pub port out "OUT";
    wire red 1 [a.p, out];
    component blk {
        pub port p "P";
    }
}
"#,
        );
        let subject = design.get(&design.root).unwrap();
        let bare = view_of("sys", &[("a", 0.0, 0.0, &[("p", Side::East)])]);
        let placement = Placement::compute(&design, subject, &bare, Grid::new(20.0)).unwrap();
        assert_eq!(undrawn_of(&placement), ["a.p: out (leaves sys) red"]);

        // Placed on an enclosure, the wire is drawn and nothing is left.
        let mut enclosed = bare;
        enclosed.has_enclosure = true;
        enclosed.enclosure.push(crate::dsl::ir::EnclosurePort {
            port: PortName::from("out"),
            side: Side::East,
            coord: 0.0,
        });
        let placement = Placement::compute(&design, subject, &enclosed, Grid::new(20.0)).unwrap();
        assert!(undrawn_of(&placement).is_empty());
    }

    #[test]
    fn a_splice_net_names_its_splice_and_the_ends_beyond_it_once() {
        let design = spliced();
        let subject = design.get(&design.root).unwrap();
        let placed = |includes: &[&str]| {
            const SOUTH: &[(&str, Side)] = &[("p", Side::South)];
            let includes: Vec<_> = includes
                .iter()
                .enumerate()
                .map(|(k, name)| (*name, k as f64 * 10.0, 0.0, SOUTH))
                .collect();
            let view = view_of("sys", &includes);
            let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
            undrawn_of(&placement)
        };
        // The rail `a`–`b` is drawn; the net's other ends are named once,
        // beside its first placed port, after the splice `a`'s conductor
        // lands on, in that conductor's colour.
        assert_eq!(placed(&["a", "b"]), ["a.p: sp (c.p, d.p) black"]);
        assert_eq!(placed(&["b"]), ["b.p: sp (a.p, c.p, d.p) brown"]);
        assert!(placed(&["a", "b", "c", "d"]).is_empty());
    }

    /// `sw` and `ecu` each run a conductor to the inline `ic`, `lamp` one
    /// to the splice `sp` that `ic` is also wired to.
    fn through_inline() -> Design {
        design_from(
            r#"
component sys {
    sw: blk;
    ecu: blk;
    lamp: blk;
    inline ic {
        port sig "SIG" pin 1;
    }
    splice sp;
    wire green 1 [sw.p, ic.sig];
    wire blue 1 [ic.sig, ecu.p];
    wire grey 1 [ic.sig, sp];
    wire red 1 [sp, lamp.p];
    component blk {
        pub port p "P";
    }
}
"#,
        )
    }

    #[test]
    fn an_inline_connector_draws_as_one_net_between_the_ports_it_joins() {
        let design = through_inline();
        // Straight through the inline, and on through the splice wired to
        // it, as one rail in wire order; a segment takes the color of the
        // conductor bringing its second end in.
        assert_eq!(
            connections_of(&design, &["sw", "ecu", "lamp"]),
            ["sw.p-ecu.p blue", "ecu.p-lamp.p red"]
        );
        assert_eq!(
            connections_of(&design, &["sw", "lamp"]),
            ["sw.p-lamp.p red"]
        );
        assert!(connections_of(&design, &["ecu"]).is_empty());
    }

    #[test]
    fn a_rail_passing_an_inline_port_draws_through_it() {
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: blk;
    c: blk;
    inline ic {
        port sig "SIG" pin 1;
    }
    wire red 1 [a.p, b.p, ic.sig, c.p];
    component blk {
        pub port p "P";
    }
}
"#,
        );
        // `a`–`b` is the rail's own first run; the two runs meeting on the
        // inline draw as `b`–`c`.
        assert_eq!(
            connections_of(&design, &["a", "b", "c"]),
            ["a.p-b.p red", "b.p-c.p red"]
        );
    }

    #[test]
    fn an_inline_net_names_its_port_and_the_ends_beyond_it_once() {
        let design = through_inline();
        let subject = design.get(&design.root).unwrap();
        let placed = |includes: &[&str]| {
            const SOUTH: &[(&str, Side)] = &[("p", Side::South)];
            let includes: Vec<_> = includes
                .iter()
                .enumerate()
                .map(|(k, name)| (*name, k as f64 * 10.0, 0.0, SOUTH))
                .collect();
            let view = view_of("sys", &includes);
            let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
            undrawn_of(&placement)
        };
        // Every end placed: the net is drawn whole and nothing is named.
        assert!(placed(&["sw", "ecu", "lamp"]).is_empty());
        // The ends the view leaves out are named once, beside the net's
        // first placed port, after the joint that port's conductor lands on.
        assert_eq!(placed(&["sw", "ecu"]), ["sw.p: ic.sig (lamp.p) green"]);
        assert_eq!(placed(&["lamp"]), ["lamp.p: sp (sw.p, ecu.p) red"]);
    }

    #[test]
    fn unlisted_port_is_hidden() {
        // `b.spare` isn't listed in the view, so it isn't placed.
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: pad;
    wire red 1 [a.p, b.p];
    component blk {
        pub port p "P";
    }
    component pad {
        pub port p "P";
        pub port spare "Spare";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("b", 10.0, 0.0, &[("p", Side::West)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
        let b = &placement.components[&InstanceName::from("b")];
        assert_eq!(b.ports.len(), 1);
        assert_eq!(b.ports[0].port, PortName::from("p"));
    }

    #[test]
    fn listed_unconnected_port_is_shown() {
        // `b.spare` is listed but never wired: it shows as a bare stub.
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: pad;
    wire red 1 [a.p, b.p];
    component blk {
        pub port p "P";
    }
    component pad {
        pub port p "P";
        pub port spare "Spare";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("b", 10.0, 0.0, &[("p", Side::West), ("spare", Side::East)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
        let b = &placement.components[&InstanceName::from("b")];
        assert_eq!(b.ports.len(), 2);
        assert!(b.ports.iter().any(|p| p.port == PortName::from("spare")));
        // The unconnected port draws no wire.
        assert_eq!(placement.connections().len(), 1);
    }

    #[test]
    fn enclosure_draws_a_subject_wire_and_places_ports_on_its_edge() {
        // The wire `[a.p, out]` ends on the subject's own port `out`; listing
        // `out` in the enclosure un-drops it and places it on the east edge.
        let design = design_from(
            r#"
component sys {
    a: blk;
    pub port out "OUT";
    wire red 1 [a.p, out];
    component blk {
        pub port p "P";
    }
}

view schematic "T" {
    grid: 10;
    enclosure {
        out at (east, 0);
    }
    include a at (0, 0) ports { west: p; }
}
"#,
        );
        let subject = design.get(&design.root).unwrap();
        let view = &design.views[0];
        let placement = Placement::compute(&design, subject, view, Grid::new(10.0)).unwrap();

        // The own end now resolves to a drawn connection.
        assert_eq!(placement.connections().len(), 1);

        // The enclosure wraps the child and sits `out` on its (inverted) east edge.
        let enc = placement.enclosure().expect("enclosure placed");
        let port = &enc.ports[0];
        assert_eq!(port.port, PortName::from("out"));
        assert!(port.inverted);
        assert_eq!(port.side, Side::East);
        assert_eq!(port.pos.x, enc.origin.x + enc.width);
    }

    #[test]
    fn no_enclosure_block_leaves_no_boundary() {
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: blk;
    wire red 1 [a.p, b.p];
    component blk {
        pub port p "P";
    }
}
"#,
        );
        let subject = design.get(&design.root).unwrap();
        let view = view_of(
            "sys",
            &[
                ("a", 0.0, 0.0, &[("p", Side::East)]),
                ("b", 10.0, 0.0, &[("p", Side::West)]),
            ],
        );
        let placement = Placement::compute(&design, subject, &view, Grid::new(20.0)).unwrap();
        assert!(placement.enclosure().is_none());
    }

    #[test]
    fn empty_enclosure_block_wraps_child_boxes() {
        let design = design_from(
            r#"
component sys {
    a: blk;
    component blk {
        pub port p "P";
    }
}

view schematic "T" {
    grid: 10;
    enclosure {
    }
    include a at (0, 0);
}
"#,
        );
        let subject = design.get(&design.root).unwrap();
        let view = &design.views[0];
        let placement = Placement::compute(&design, subject, view, Grid::new(10.0)).unwrap();

        let child = placement.components.get(&InstanceName::from("a")).unwrap();
        let enc = placement.enclosure().expect("enclosure placed");
        assert!(enc.ports.is_empty());
        assert!(enc.origin.x < child.origin.x);
        assert!(enc.origin.y < child.origin.y);
        assert!(enc.origin.x + enc.width > child.origin.x + child.width);
        assert!(enc.origin.y + enc.height > child.origin.y + child.height);
    }

    #[test]
    fn enclosure_without_child_boxes_still_draws_boundary_ports() {
        let design = design_from(
            r#"
component sys {
    pub port a "A";
    pub port b "B";
    wire red 1 [a, b];
}

view schematic "T" {
    grid: 10;
    enclosure {
        a at (west, 0);
        b at (east, 2);
    }
}
"#,
        );
        let subject = design.get(&design.root).unwrap();
        let view = &design.views[0];
        let placement = Placement::compute(&design, subject, view, Grid::new(10.0)).unwrap();

        let enc = placement.enclosure().expect("enclosure placed");
        assert_eq!(enc.ports.len(), 2);
        assert!(enc.width > 0.0);
        assert!(enc.height > 0.0);
        assert_eq!(placement.connections().len(), 1);

        let vb = placement.viewbox(false, &[], &[]);
        assert!(vb.width > MIN_WIDTH);
        assert!(vb.height > 0.0);
    }

    #[test]
    fn ports_land_on_grid_lines() {
        let design = design_from(
            r#"
component sys {
    a: blk;
    b: blk;
    wire red 1 [a.p1, b.p];
    wire red 1 [a.p2, b.p];
    wire red 1 [a.p3, b.p];
    component blk {
        pub port p1 "P1";
        pub port p2 "P2";
        pub port p3 "P3";
        pub port p "P";
    }
}
"#,
        );
        let view = view_of(
            "sys",
            &[
                (
                    "a",
                    0.0,
                    5.0,
                    &[("p1", Side::East), ("p2", Side::East), ("p3", Side::East)],
                ),
                ("b", 12.0, 5.0, &[("p", Side::West)]),
            ],
        );
        let subject = design.get(&design.root).unwrap();
        let placement = Placement::compute(&design, subject, &view, Grid::new(10.0)).unwrap();
        for port in placement.ports() {
            assert_eq!(port.pos.x % 10.0, 0.0, "x off-grid: {:?}", port.pos);
            assert_eq!(port.pos.y % 10.0, 0.0, "y off-grid: {:?}", port.pos);
        }
    }

    /// `sys`, wired to the outside through an HV and a signal connector
    /// that both have a pin 1, around `ecu`, which has two connectors with
    /// long designators, and `lamp`, which has one.
    fn two_connectors() -> Design {
        design_from(
            r#"
component sys {
    ecu: Ecu;
    lamp: Lamp;
    connector hv "HV 2p" {
        pub port hv_pos "HV+" pin 1;
    }
    connector sig "Signal 2p" {
        pub port wake "WAKE" pin 1;
    }
    wire red 1 [ecu.a, lamp.a];
    component Ecu {
        connector bms_signals "Signals 2p" {
            pub port a "A" pin 1;
            pub port b "B" pin 2;
        }
        connector power "Power 2p" {
            pub port c "C" pin 1;
        }
    }
    component Lamp {
        connector x1 "Lamp 2p" {
            pub port a "A" pin 1;
            pub port b "B" pin 2;
        }
    }
}

view schematic "T" {
    enclosure {
        hv_pos at (west, 0);
        wake at (0, south);
    }
    include ecu at (0, 0) ports { north: a, b; west: c; }
    include lamp at (14, 0) ports { south: a, b; }
}
"#,
        )
    }

    /// Each placed port's annotation as `port text turned`, box by box,
    /// then the enclosure's.
    fn pins_of(placement: &Placement) -> Vec<String> {
        placement
            .components
            .values()
            .chain(placement.enclosure())
            .flat_map(|pc| &pc.ports)
            .filter_map(|port| {
                let pin = port.pin.as_ref()?;
                let turned = pin.orientation == PinOrientation::Vertical;
                Some(format!("{} {} {turned}", port.port, pin.text))
            })
            .collect()
    }

    #[test]
    fn annotations_name_the_connector_on_boxes_and_the_enclosure_with_several() {
        let design = two_connectors();
        let subject = design.get(&design.root).unwrap();
        let view = &design.views[0];
        let placement = Placement::compute(&design, subject, view, Grid::new(15.0)).unwrap();
        assert_eq!(
            pins_of(&placement),
            [
                // A lone port's text has no neighbour to reach, and stays
                // level however long it is.
                "c power:1 false",
                "a bms_signals:1 true",
                "b bms_signals:2 true",
                "a 1 false",
                "b 2 false",
                "hv_pos hv:1 false",
                "wake sig:1 false",
            ]
        );
    }

    #[test]
    fn the_canvas_holds_a_long_annotation_and_leaves_a_short_one_to_the_margin() {
        let design = two_connectors();
        let subject = design.get(&design.root).unwrap();
        let mut view = view_of(
            "sys",
            &[("lamp", 0.0, 0.0, &[("a", Side::West), ("b", Side::East)])],
        );
        let grid = Grid::new(15.0);
        let short = Placement::compute(&design, subject, &view, grid).unwrap();
        let lamp = &short.components[&InstanceName::from("lamp")];
        let vb = short.viewbox(false, &[], &[]);
        assert_eq!(vb.x, lamp.origin.x - SVG_MARGIN);
        assert_eq!(vb.x + vb.width, lamp.origin.x + lamp.width + SVG_MARGIN);

        view.includes[0].instance = InstanceName::from("ecu");
        view.includes[0].ports = vec![(PortName::from("a"), Side::West)];
        let long = Placement::compute(&design, subject, &view, grid).unwrap();
        let vb = long.viewbox(false, &[], &[]);
        let ecu = &long.components[&InstanceName::from("ecu")];
        let west = ecu.ports[0].pin_extent().unwrap();
        // `bms_signals:1` reaches past the margin on the west; the east,
        // with no annotation, keeps the margin.
        assert_eq!(vb.x, west.origin.x - PIN_CANVAS_PAD);
        assert_eq!(vb.x + vb.width, ecu.origin.x + ecu.width + SVG_MARGIN);
    }

    #[test]
    fn a_single_connector_side_turns_when_a_bare_text_would_reach_the_next_port() {
        // The rule is the same on every component: `1,2,3` level would run
        // over the next port's stub at the default pitch, and so would a
        // two-digit pin on a grid of 10, so their sides turn; a side of
        // single digits stays level.
        let design = design_from(
            r#"
component sys {
    lamp: Lamp;
    component Lamp {
        connector x1 "Lamp 8p" {
            pub port a "A" pins [1, 2, 3];
            pub port b "B" pin 4;
            pub port c "C" pin 10;
            pub port d "D" pin 11;
            pub port e "E" pin 5;
            pub port f "F" pin 6;
        }
    }
}
"#,
        );
        let subject = design.get(&design.root).unwrap();
        let view = view_of(
            "sys",
            &[(
                "lamp",
                0.0,
                0.0,
                &[
                    ("a", Side::North),
                    ("b", Side::North),
                    ("c", Side::South),
                    ("d", Side::South),
                    ("e", Side::West),
                    ("f", Side::West),
                ],
            )],
        );
        let turned = |grid: f64| {
            let placement = Placement::compute(&design, subject, &view, Grid::new(grid)).unwrap();
            pins_of(&placement)
        };
        assert_eq!(
            turned(15.0),
            [
                "e 5 false",
                "f 6 false",
                "a 1,2,3 true",
                "b 4 true",
                "c 10 false",
                "d 11 false",
            ]
        );
        assert_eq!(
            turned(10.0),
            [
                "e 5 false",
                "f 6 false",
                "a 1,2,3 true",
                "b 4 true",
                "c 10 true",
                "d 11 true",
            ]
        );
    }

    #[test]
    fn north_pin_annotations_under_the_title_move_past_it_and_others_stay() {
        // The cell module's case: a box with several connectors whose
        // north pins sit under its centred title. The three under
        // "BmsSlave" move out past it; the fourth, right of the title,
        // keeps its place.
        let design = design_from(
            r#"
component sys {
    slave: BmsSlave;
    component BmsSlave {
        connector iso_up "ISO-SPI up 2p" {
            pub port a "A" pin 1;
            pub port b "B" pin 2;
        }
        connector iso_down "ISO-SPI down 2p" {
            pub port c "C" pin 1;
            pub port d "D" pin 2;
        }
    }
}
"#,
        );
        let subject = design.get(&design.root).unwrap();
        let view = view_of(
            "sys",
            &[(
                "slave",
                0.0,
                0.0,
                &[
                    ("a", Side::North),
                    ("b", Side::North),
                    ("c", Side::North),
                    ("d", Side::North),
                ],
            )],
        );
        let placement = Placement::compute(&design, subject, &view, Grid::new(15.0)).unwrap();
        let slave = &placement.components[&InstanceName::from("slave")];
        let title = slave.title_extent();
        let moved: Vec<bool> = slave
            .ports
            .iter()
            .map(|port| {
                let pin = port.pin.as_ref().unwrap();
                let extent = port.pin_extent().unwrap();
                assert!(!extent.overlaps(&title), "{}: {extent:?}", port.port);
                // Turned, reading down: the number ends at the anchor, the
                // end nearest the port.
                let at = pin.placement(Side::North, port.pos);
                assert_eq!((at.anchor, at.rotate), ("end", 90.0), "{}", port.port);
                assert_eq!(at.y, extent.origin.y + extent.height, "{}", port.port);
                let unmoved = PinAnnotation::new(pin.text.clone(), pin.orientation, 30.0)
                    .extent(Side::North, port.pos);
                extent != unmoved
            })
            .collect();
        assert_eq!(moved, [true, true, true, false]);
    }

    #[test]
    fn a_pin_annotation_keeps_clear_of_a_short_title_of_wide_letters() {
        // "W" is wider than the flat estimate has a letter, and the turned
        // text of the middle port stands just beyond that estimate.
        let design = design_from(
            r#"
component sys {
    w: Winch "W";
    component Winch {
        connector supply "Supply" {
            pub port a "A" pin 1;
            pub port b "B" pin 2;
        }
        connector control "Control" {
            pub port c "C" pin 1;
        }
    }
}
"#,
        );
        let ports = ["a", "b", "c"].map(|port| (port, Side::North));
        let winch = placed(&design, "w", &ports);
        let title = winch.title_bound();
        assert!(title.width > winch.title_extent().width);
        for port in &winch.ports {
            let extent = port.pin_extent().unwrap();
            assert!(!extent.overlaps(&title), "{}: {extent:?}", port.port);
        }
    }

    /// A relay drawn three times under titles of very different lengths,
    /// and a controller whose labels are far longer than its title.
    fn titled() -> Design {
        design_from(
            r#"
component sys {
    k1: Relay "K1";
    k2: Relay "Main contactor economiser relay";
    ecu: Ecu "ECU";
    component Relay {
        pub port coil  "COIL";
        pub port com   "COMMON";
        pub port no    "NORMALLY OPEN";
        pub port sense "SENSE";
    }
    component Ecu {
        pub port supply "IGNITION SWITCHED SUPPLY";
        pub port ground "CHASSIS GROUND RETURN";
        pub port can_h  "CAN HIGH";
        pub port can_l  "CAN LOW";
        pub port wake   "WAKE";
    }
}
"#,
        )
    }

    /// Place `ports` of `instance` alone in a view on the default grid.
    fn placed(design: &Design, instance: &str, ports: &[(&str, Side)]) -> PlacedComponent {
        let subject = design.get(&design.root).unwrap();
        let view = view_of("sys", &[(instance, 0.0, 0.0, ports)]);
        let mut placement =
            Placement::compute(design, subject, &view, Grid::new(DEFAULT_GRID)).unwrap();
        placement
            .components
            .swap_remove(&InstanceName::from(instance))
            .unwrap()
    }

    /// The room between two label areas: how far apart they are along the
    /// axis that separates them most.
    fn room(a: &Bounds, b: &Bounds) -> f64 {
        let across = (b.origin.x - a.origin.x - a.width).max(a.origin.x - b.origin.x - b.width);
        let along = (b.origin.y - a.origin.y - a.height).max(a.origin.y - b.origin.y - b.height);
        across.max(along)
    }

    /// The least room between any two port labels of `component`.
    fn least_room(component: &PlacedComponent) -> f64 {
        let labels: Vec<Bounds> = component
            .ports
            .iter()
            .map(PlacedPort::label_extent)
            .collect();
        labels
            .iter()
            .enumerate()
            .flat_map(|(i, a)| labels[i + 1..].iter().map(move |b| room(a, b)))
            .fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn boxes_listing_the_same_ports_are_the_same_size_whatever_their_titles() {
        let design = titled();
        let ports = [
            ("coil", Side::West),
            ("com", Side::East),
            ("sense", Side::South),
        ];
        let short = placed(&design, "k1", &ports);
        let long = placed(&design, "k2", &ports);
        assert_eq!((short.width, short.height), (long.width, long.height));
        assert_eq!(short.origin, long.origin);

        // The long title is wider than the box and overhangs it evenly, in
        // a row whole steps wider on each side; the short one's row is the
        // box's width.
        let title = long.title_bound();
        assert!(title.width > long.width, "{title:?}");
        assert_eq!(short.title_row.width, short.width);
        let overhang = long.origin.x - long.title_row.origin.x;
        assert!(overhang > 0.0);
        assert_eq!(overhang % DEFAULT_GRID, 0.0);
        assert_eq!(long.title_row.width, long.width + 2.0 * overhang);
        assert!(long.title_row.origin.x <= title.origin.x);
    }

    #[test]
    fn a_box_with_short_labels_keeps_the_minimum_width() {
        let design = titled();
        let relay = placed(&design, "k1", &[("coil", Side::West), ("com", Side::East)]);
        assert_eq!(relay.width, Grid::new(DEFAULT_GRID).snap_box(MIN_WIDTH));
    }

    #[test]
    fn facing_labels_widen_the_box_by_no_more_than_keeps_them_apart() {
        // On one row the two long names do not fit in the minimum width.
        let design = titled();
        let ecu = placed(
            &design,
            "ecu",
            &[("supply", Side::West), ("ground", Side::East)],
        );
        let quantum = 2.0 * DEFAULT_GRID;
        assert!(ecu.width > Grid::new(DEFAULT_GRID).snap_box(MIN_WIDTH));
        let between = least_room(&ecu);
        assert!(between >= LABEL_GAP, "{between}");
        // One size down (a west and an east label close in by all of it)
        // they would be nearer than the gap.
        assert!(between - quantum < LABEL_GAP, "{between}");
    }

    #[test]
    fn a_level_label_keeps_clear_of_a_turned_one_it_is_level_with() {
        // `NORMALLY OPEN` reaches the middle of a minimum-width box, where
        // `SENSE` runs up from the south side.
        let design = titled();
        let ports = [
            ("coil", Side::West),
            ("no", Side::East),
            ("sense", Side::South),
        ];
        let relay = placed(&design, "k1", &ports);
        let quantum = 2.0 * DEFAULT_GRID;
        assert!(relay.width > Grid::new(DEFAULT_GRID).snap_box(MIN_WIDTH));
        let between = least_room(&relay);
        assert!(between >= LABEL_GAP, "{between}");
        // The south port stays centred, so a size down brings the east
        // label half of it nearer.
        assert!(between - quantum / 2.0 < LABEL_GAP, "{between}");
    }

    #[test]
    fn labels_that_pass_each_other_do_not_widen_the_box() {
        // `CHASSIS GROUND RETURN` runs across the middle of the box on the
        // top row; `WAKE`, turned in the middle of the south side, stops
        // short of that row and is level only with the short `CAN LOW`.
        let design = titled();
        let ports = [
            ("ground", Side::West),
            ("can_h", Side::West),
            ("can_l", Side::West),
            ("wake", Side::South),
        ];
        let ecu = placed(&design, "ecu", &ports);
        assert_eq!(ecu.width, Grid::new(DEFAULT_GRID).snap_box(MIN_WIDTH));
        assert!(least_room(&ecu) >= LABEL_GAP);
        let label = |name: &str| ecu.ports[ecu.port_index[&PortName::from(name)]].label_extent();
        let (ground, wake) = (label("ground"), label("wake"));
        assert!(ground.origin.x + ground.width > wake.origin.x + wake.width);
        assert!(ground.origin.y + ground.height + LABEL_GAP <= wake.origin.y);
    }

    #[test]
    fn a_lone_label_longer_than_the_minimum_width_is_held_inside_the_box() {
        let design = titled();
        let ecu = placed(&design, "ecu", &[("supply", Side::West)]);
        let supply = ecu.ports[0].label_extent();
        assert!(supply.width + 2.0 * LABEL_INSET > MIN_WIDTH, "{supply:?}");
        let room = ecu.origin.x + ecu.width - (supply.origin.x + supply.width);
        assert!(room >= LABEL_INSET, "{room}");
        assert!(room - 2.0 * DEFAULT_GRID < LABEL_INSET, "{room}");
    }

    #[test]
    fn no_two_labels_of_a_box_with_ports_on_every_side_come_within_the_gap() {
        let design = titled();
        let ecu = placed(
            &design,
            "ecu",
            &[
                ("supply", Side::West),
                ("can_h", Side::West),
                ("ground", Side::East),
                ("can_l", Side::East),
                ("wake", Side::South),
            ],
        );
        let between = least_room(&ecu);
        assert!(between >= LABEL_GAP, "{between}");
        // Every port is still on the box's edge, the south one centred.
        let wake = &ecu.ports[ecu.port_index[&PortName::from("wake")]];
        assert_eq!(wake.pos.x, ecu.origin.x + ecu.width / 2.0);
        assert!(
            ecu.ports
                .iter()
                .all(|p| p.side != Side::East || p.pos.x == ecu.origin.x + ecu.width)
        );
    }

    #[test]
    fn the_canvas_holds_a_title_longer_than_its_box() {
        let design = titled();
        let subject = design.get(&design.root).unwrap();
        let view = view_of(
            "sys",
            &[
                ("k1", 0.0, 0.0, &[("coil", Side::West)]),
                ("k2", 0.0, 10.0, &[("coil", Side::West)]),
            ],
        );
        let placement =
            Placement::compute(&design, subject, &view, Grid::new(DEFAULT_GRID)).unwrap();
        let long = &placement.components[&InstanceName::from("k2")];
        let title = long.title_bound();
        let vb = placement.viewbox(false, &[], &[]);
        assert!(title.origin.x < long.origin.x);
        assert_eq!(vb.x, title.origin.x - SVG_MARGIN);
        assert_eq!(vb.x + vb.width, title.origin.x + title.width + SVG_MARGIN);
    }
}
