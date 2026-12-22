//! The wire list: every physical conductor of a design, one row each, plus
//! one row per cable screen, in source order.

use std::fmt;

use super::join::Joints;
use crate::dsl::ir::{
    CableMeta, CableName, ConnectorName, Design, InlineMeta, Instance, Length, Pin, Port, Screened,
    Shield, ShieldTermination, Splice, Wire, WireColor, WireEnd, WireSegment,
};

/// A design's wire list (cut list): one [`Row`] per physical conductor —
/// each segment of each wire, a multi-endpoint rail chain-decomposed by
/// [`Wire::segments`] exactly as the drawings decompose it — and one per
/// cable screen ([`RowKind::Shield`]).
///
/// A component's own wire to one of its ports on no connector continues
/// the wire the enclosing component declares to that port: the two are one
/// conductor and one row, listed where the outermost of them is declared,
/// with that wire's data ([`Conductor::declarations`]). What is not
/// certainly one conductor is not joined, and ends on the port
/// ([`End::Boundary`]).
///
/// Rows cover every instance, the root and each nested one, and carry the
/// instance that declares them ([`Row::owner`]). Rows are per placement: a
/// component type placed twice yields its rows twice, each with its own
/// owner path. Order is stable and follows the source: instances in IR
/// order, then within an instance its wires in declaration order (each
/// wire's segments in endpoint order), then the screens of its cables in
/// cable order (each cable's overall screen before its pairs').
#[derive(Debug, Clone)]
#[must_use]
pub struct WireList<'d> {
    rows: Vec<Row<'d>>,
}

impl<'d> From<&'d Design> for WireList<'d> {
    fn from(design: &'d Design) -> Self {
        let owners: Vec<OwnRows<'d>> = design
            .instances
            .values()
            .map(|owner| OwnRows::of(design, owner))
            .collect();
        let joints = Joints::new(
            owners
                .iter()
                .flat_map(|own| own.segments.iter().copied())
                .collect(),
            owners
                .iter()
                .flat_map(|own| own.screens.iter().flat_map(Row::ends)),
        );
        let mut conductors = joints.conductors().into_iter();
        let mut rows = Vec::new();
        for own in owners {
            rows.extend(
                conductors
                    .by_ref()
                    .take(own.segments.len())
                    .zip(own.segments)
                    .filter_map(|(conductor, declared)| {
                        let (conductor, length) = conductor?;
                        Some(Row {
                            owner: declared.owner,
                            cable: declared.cable,
                            length,
                            kind: RowKind::Conductor(conductor),
                        })
                    }),
            );
            rows.extend(own.screens);
        }
        Self { rows }
    }
}

/// What one instance's body declares: its wires' segments, in declaration
/// order, and the rows of its cables' screens.
struct OwnRows<'d> {
    segments: Vec<Declaration<'d>>,
    screens: Vec<Row<'d>>,
}

impl<'d> OwnRows<'d> {
    fn of(design: &'d Design, owner: &'d Instance) -> Self {
        let segments = owner.wires.iter().flat_map(|wire| {
            let cable = wire.cable.as_ref().and_then(|name| Cable::of(owner, name));
            let length = owner.effective_length(wire);
            wire.segments().map(move |segment| Declaration {
                owner,
                cable,
                wire,
                segment,
                ends: segment.ends.map(|end| End::of(design, owner, end)),
                length: RowLength::of(wire, length, &segment),
                continuation: false,
            })
        });
        let screens = owner.cables.iter().flat_map(|(name, meta)| {
            meta.shields().map(move |(screened, shield)| Row {
                owner,
                cable: Some(Cable { name, meta }),
                length: meta.length.map_or(RowLength::Unset, RowLength::Own),
                kind: RowKind::Shield(ShieldRun {
                    screened,
                    shield,
                    drain: Drain::of(design, owner, &shield.termination),
                }),
            })
        });
        Self {
            segments: segments.collect(),
            screens: screens.collect(),
        }
    }
}

impl<'d> WireList<'d> {
    /// Every row, in list order.
    pub fn rows(&self) -> &[Row<'d>] {
        &self.rows
    }

    /// The conductor rows, in list order, each with its conductor.
    pub fn conductors(&self) -> impl Iterator<Item = (&Row<'d>, &Conductor<'d>)> {
        self.rows.iter().filter_map(|row| match &row.kind {
            RowKind::Conductor(conductor) => Some((row, conductor)),
            RowKind::Shield(_) => None,
        })
    }

    /// The screen rows, in list order, each with its screen.
    pub fn shields(&self) -> impl Iterator<Item = (&Row<'d>, &ShieldRun<'d>)> {
        self.rows.iter().filter_map(|row| match &row.kind {
            RowKind::Shield(shield) => Some((row, shield)),
            RowKind::Conductor(_) => None,
        })
    }

    /// The copper the list's conductors add up to, each rail's length
    /// counted once ([`RowLength::copper`]), and how many conductors have
    /// no length to add. Screens are not copper to cut: a screen comes
    /// with its cable.
    pub fn copper(&self) -> Copper {
        self.conductors().map(|(row, _)| row.length).collect()
    }
}

/// What a set of rows' lengths add up to: a [`WireList`]'s conductors
/// ([`WireList::copper`]), or the conductors or cables of one line of a
/// [`Bom`](super::Bom).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Copper {
    /// The summed length of every row that has one, each rail once; `None`
    /// when none has.
    pub length: Option<Length>,
    /// The rows with no length ([`RowLength::Unset`]), so missing from
    /// `length`: each segment of a rail without one counts.
    pub unmeasured: usize,
}

/// The total of rows' lengths, each counted as [`RowLength::copper`] says,
/// so a rail counts once; an unset length is counted as unmeasured.
impl FromIterator<RowLength> for Copper {
    fn from_iter<I: IntoIterator<Item = RowLength>>(lengths: I) -> Self {
        lengths
            .into_iter()
            .fold(Self::default(), |total, length| match length {
                RowLength::Unset => Self {
                    unmeasured: total.unmeasured + 1,
                    ..total
                },
                length => Self {
                    length: match (total.length, length.copper()) {
                        (Some(sum), Some(more)) => Some(sum + more),
                        (sum, more) => sum.or(more),
                    },
                    ..total
                },
            })
    }
}

impl<'a, 'd> IntoIterator for &'a WireList<'d> {
    type Item = &'a Row<'d>;
    type IntoIter = std::slice::Iter<'a, Row<'d>>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter()
    }
}

/// One line of the wire list: a conductor or a screen, with what the two
/// share.
#[derive(Debug, Clone)]
pub struct Row<'d> {
    /// The instance whose component body declares the conductor or screen:
    /// for a conductor joined from several wires, the one whose wire
    /// governs it ([`Conductor::wire`]). `Conductor::segment` names its ends
    /// relative to it, and each [`End`] knows the full path of what it
    /// lands on.
    pub owner: &'d Instance,
    /// The cable the row runs in; `None` for a loose wire.
    pub cable: Option<Cable<'d>>,
    /// The length the row stands for: its own, or its share of a rail's.
    pub length: RowLength,
    /// A conductor or a screen, with what is particular to it.
    pub kind: RowKind<'d>,
}

impl<'d> Row<'d> {
    /// Where the row lands: a conductor's two ends, or the pins a screen's
    /// drain is terminated on (none, one or two).
    pub fn ends(&self) -> &[End<'d>] {
        match &self.kind {
            RowKind::Conductor(conductor) => &conductor.ends,
            RowKind::Shield(shield) => shield.drain.ends(),
        }
    }

    /// What the wires joined into the row declare that the row does not
    /// say, in the conductor's order. A continuation that leaves its label,
    /// `type`, `part` or length out differs in nothing; one that sets what
    /// the governing wire leaves out does. Empty for a conductor of one
    /// wire, and for a screen.
    pub fn differences(&self) -> Vec<Difference<'d>> {
        let RowKind::Conductor(conductor) = &self.kind else {
            return Vec::new();
        };
        let governing = conductor.wire;
        let mut differences = Vec::new();
        for declared in &conductor.declarations {
            let wire = declared.wire;
            let text = |own: &'d Option<String>, governing: &Option<String>| {
                own.as_deref()
                    .filter(|own| governing.as_deref() != Some(*own))
            };
            // The runs' lengths are the row's, when it has one.
            let in_row = !declared.continuation && self.length != RowLength::Unset;
            let values = [
                text(&wire.label, &governing.label).map(DeclaredValue::Label),
                (wire.color != governing.color).then_some(DeclaredValue::Color(&wire.color)),
                (wire.gauge != governing.gauge).then_some(DeclaredValue::Gauge(wire.gauge)),
                text(&wire.r#type, &governing.r#type).map(DeclaredValue::Type),
                text(&wire.part, &governing.part).map(DeclaredValue::Part),
                match declared.length {
                    length if in_row || length == self.length => None,
                    RowLength::Unset => None,
                    RowLength::Own(length) => Some(DeclaredValue::Length(length)),
                    RowLength::Rail { total, .. } => Some(DeclaredValue::RailLength(total)),
                },
            ];
            differences.extend(values.into_iter().flatten().map(|value| Difference {
                owner: declared.owner,
                value,
            }));
        }
        differences
    }

    /// Whether the wires joined into the row disagree on what is bought:
    /// one declares another colour, gauge, `type`, `part` or length
    /// ([`Row::differences`]; a label is not bought).
    pub fn differs_in_purchase(&self) -> bool {
        self.differences()
            .iter()
            .any(|difference| !matches!(difference.value, DeclaredValue::Label(_)))
    }
}

/// Something one of the wires joined into a [`Row`] declares, and the row,
/// which takes its data from another of them, does not say.
#[derive(Debug, Clone, Copy)]
pub struct Difference<'d> {
    /// The instance whose body declares the wire.
    pub owner: &'d Instance,
    /// What it declares.
    pub value: DeclaredValue<'d>,
}

/// A value a wire declares.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DeclaredValue<'d> {
    /// Its label.
    Label(&'d str),
    /// Its colour.
    Color(&'d WireColor),
    /// Its cross-section, in mm².
    Gauge(f64),
    /// Its insulation type.
    Type(&'d str),
    /// Its part number.
    Part(&'d str),
    /// The length of a two-ended wire.
    Length(Length),
    /// The whole length of the rail the wire is a segment of.
    RailLength(Length),
}

/// The length a [`Row`] stands for. A `length` on a wire with more than two
/// ends is the length of the whole rail, not of each of its segments, so a
/// rail's segments share it rather than each carrying it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowLength {
    /// No length is set: neither the wire nor its cable has one.
    Unset,
    /// The row's own length: a two-ended conductor's (its own `length`,
    /// else its cable's, [`Instance::effective_length`]), or a screen's
    /// (its cable's).
    Own(Length),
    /// One segment of a rail, a wire with more than two ends: `total` is
    /// the whole rail's length, not this segment's. `first` marks the
    /// rail's first segment with a row of its own, the one row that counts
    /// the rail's copper.
    Rail { total: Length, first: bool },
}

impl RowLength {
    /// The length of `segment`, one of `wire`'s, when `length` is the one
    /// that applies to the wire. A cable conductor is always two-ended, so
    /// a cable's length never meets a rail.
    fn of(wire: &Wire, length: Option<Length>, segment: &WireSegment) -> Self {
        match length {
            None => Self::Unset,
            Some(total) if wire.endpoints.len() > 2 => Self::Rail {
                total,
                first: segment.index == 0,
            },
            Some(own) => Self::Own(own),
        }
    }

    /// The length of a conductor declared as `runs`: its one run's, or, for
    /// a conductor that goes straight through a component, the sum of the
    /// runs on either side, unset unless each has one. (A rail's segment is
    /// never one of several runs.)
    pub(super) fn of_runs(runs: impl IntoIterator<Item = Self>) -> Self {
        runs.into_iter()
            .reduce(|total, run| match (total, run) {
                (Self::Own(total), Self::Own(run)) => Self::Own(total + run),
                _ => Self::Unset,
            })
            .unwrap_or(Self::Unset)
    }

    /// The copper this row adds to a total: its own length; a rail's whole
    /// length on the rail's first segment and nothing on its others; nothing
    /// when unset. Summing this over rows counts each rail once.
    pub fn copper(self) -> Option<Length> {
        match self {
            Self::Own(length)
            | Self::Rail {
                total: length,
                first: true,
            } => Some(length),
            Self::Rail { first: false, .. } | Self::Unset => None,
        }
    }
}

/// The cable a row runs in: its designator and its metadata.
#[derive(Debug, Clone, Copy)]
pub struct Cable<'d> {
    /// The cable's designator.
    pub name: &'d CableName,
    /// Its label, `type`, length and screens.
    pub meta: &'d CableMeta,
}

impl<'d> Cable<'d> {
    /// `owner`'s cable `name`; `None` when it declares none of that name.
    fn of(owner: &'d Instance, name: &CableName) -> Option<Self> {
        owner
            .cables
            .get_key_value(name)
            .map(|(name, meta)| Self { name, meta })
    }
}

/// What a [`Row`] is: a conductor to cut, or a cable screen.
#[derive(Debug, Clone)]
pub enum RowKind<'d> {
    /// A conductor: one segment of a wire, with what continues it.
    Conductor(Conductor<'d>),
    /// A screen is not a conductor (no colour, no gauge), but it is cut
    /// with its cable and its drain lands on pins, so it has a row.
    Shield(ShieldRun<'d>),
}

/// One physical conductor: one segment of a wire, with the wires that
/// continue it through the boundaries of the components it passes. Its
/// colour (name and IEC 60757 code, [`WireColor`]), gauge, label, `type`,
/// `part` and twisted-pair number are its governing wire's fields.
#[derive(Debug, Clone)]
pub struct Conductor<'d> {
    /// The wire the conductor is a segment of. Two conductors in one
    /// cavity (a double crimp) are two wires, so two rows. Of the wires
    /// joined into one conductor it is the governing one: the outermost
    /// component's, the first in source order when that declares several.
    pub wire: &'d Wire,
    /// Which segment of `wire` it is, with its ends as the owner's body
    /// names them.
    pub segment: WireSegment<'d>,
    /// The conductor's two ends, resolved, in the order `wire` lists them.
    /// An end `wire` leaves on a port another wire continues from is where
    /// that one lands.
    pub ends: [End<'d>; 2],
    /// Every wire segment the conductor is declared as, from the first of
    /// `ends` to the second: one, unless boundary wires continue it.
    pub declarations: Vec<Declaration<'d>>,
    /// The ports the declarations meet at, in the same order: each one's
    /// instance is the component whose boundary the conductor passes.
    pub through: Vec<PortEnd<'d>>,
}

impl<'d> Conductor<'d> {
    /// The declaration that lands on each of [`Conductor::ends`].
    pub(super) fn landing(&self) -> [Option<&Declaration<'d>>; 2] {
        [self.declarations.first(), self.declarations.last()]
    }

    /// The declarations joined to the governing one, in order.
    pub fn joined(&self) -> impl Iterator<Item = &Declaration<'d>> {
        self.declarations
            .iter()
            .filter(|declared| !std::ptr::eq(declared.wire, self.wire))
    }
}

/// One wire segment as a component's body declares it.
#[derive(Debug, Clone, Copy)]
pub struct Declaration<'d> {
    /// The instance whose body declares the wire.
    pub owner: &'d Instance,
    /// The cable the wire runs in; `None` for a loose one.
    pub cable: Option<Cable<'d>>,
    /// The wire.
    pub wire: &'d Wire,
    /// Which segment of the wire it is.
    pub segment: WireSegment<'d>,
    /// The segment's two ends, resolved, as the wire lists them.
    pub ends: [End<'d>; 2],
    /// The segment's own length.
    pub length: RowLength,
    /// Whether the wire continues one of the component its owner is placed
    /// in, rather than being declared in its own right. Its length is then
    /// not the conductor's.
    pub continuation: bool,
}

/// One cable screen: what it screens and where its drain lands.
#[derive(Debug, Clone, Copy)]
pub struct ShieldRun<'d> {
    /// The cable's overall screen, or one twisted pair's own.
    pub screened: Screened,
    /// The screen as the design holds it: its label and authored span.
    pub shield: &'d Shield,
    /// The pins its drain is terminated on, resolved.
    pub drain: Drain<'d>,
}

/// The pins a screen's drain is terminated on, resolved: the shape of
/// [`ShieldTermination`].
#[derive(Debug, Clone, Copy)]
pub enum Drain<'d> {
    /// On no pin: cut back, or bonded at a gland or housing.
    NoPin,
    /// On one pin: grounded at one end, the usual termination.
    Single(End<'d>),
    /// On two pins, in source order: grounded at both ends.
    Both([End<'d>; 2]),
}

impl<'d> Drain<'d> {
    fn of(design: &'d Design, owner: &'d Instance, termination: &'d ShieldTermination) -> Self {
        let end = |end| End::of(design, owner, end);
        match termination {
            ShieldTermination::NoPin => Self::NoPin,
            ShieldTermination::Single(only) => Self::Single(end(only)),
            ShieldTermination::Both(ends) => Self::Both(ends.each_ref().map(end)),
        }
    }

    /// The drain's ends, in source order.
    pub fn ends(&self) -> &[End<'d>] {
        match self {
            Self::NoPin => &[],
            Self::Single(end) => std::slice::from_ref(end),
            Self::Both(ends) => ends,
        }
    }
}

/// Where one end of a conductor, or of a drain, lands.
#[derive(Debug, Clone, Copy)]
pub enum End<'d> {
    /// A port of a component placed beside the wire — a child instance, or an
    /// inline connector (whose instance carries `inline`; the IR does not
    /// say which housing half a conductor is crimped into).
    Port(PortEnd<'d>),
    /// The own port of the component whose wire ends there, reached from
    /// inside: a real termination when the port is on a connector. On none,
    /// it is where the conductor leaves the component and the list cannot
    /// say what carries it on: several wires meet there, or none does.
    Boundary(PortEnd<'d>),
    /// A splice of the component whose wire ends there.
    Splice(SpliceEnd<'d>),
    /// An end the design does not resolve, as written. Only a design with
    /// errors has one; a checked design never does.
    Unresolved(&'d WireEnd),
}

impl<'d> End<'d> {
    /// `end`, written in `owner`'s body, resolved against the design.
    pub(super) fn of(design: &'d Design, owner: &'d Instance, end: &'d WireEnd) -> Self {
        let resolved = match end {
            WireEnd::Own(port) => owner.ports.get(port).map(|port| {
                Self::Boundary(PortEnd {
                    instance: owner,
                    port,
                })
            }),
            WireEnd::Child { instance, port } => owner
                .children
                .get(instance)
                .and_then(|path| design.get(path))
                .and_then(|child| {
                    let port = child.ports.get(port)?;
                    Some(Self::Port(PortEnd {
                        instance: child,
                        port,
                    }))
                }),
            WireEnd::Splice(name) => owner
                .splices
                .get(name)
                .map(|splice| Self::Splice(SpliceEnd { owner, splice })),
        };
        resolved.unwrap_or(Self::Unresolved(end))
    }

    /// The port the end lands on, for an end on a port (a placed
    /// component's or the owner's own).
    pub fn port(&self) -> Option<&PortEnd<'d>> {
        match self {
            Self::Port(port) | Self::Boundary(port) => Some(port),
            Self::Splice(_) | Self::Unresolved(_) => None,
        }
    }
}

/// The full path of what the end lands on: `Vehicle.ecu.pwr` for a port,
/// `Vehicle.sp_gnd` for a splice; an unresolved end as written.
impl fmt::Display for End<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Port(end) | Self::Boundary(end) => {
                write!(f, "{}.{}", end.instance.path, end.port.name)
            }
            Self::Splice(end) => write!(f, "{}.{}", end.owner.path, end.splice.name),
            Self::Unresolved(end) => write!(f, "{end}"),
        }
    }
}

/// An end on a port: the instance it is on (whose `path` is the full one)
/// and the port, with its name and label.
#[derive(Debug, Clone, Copy)]
pub struct PortEnd<'d> {
    /// The instance the port is on: a placed component, an inline
    /// connector, or the wire's own component for a [`End::Boundary`].
    pub instance: &'d Instance,
    /// The port: its name, label, connector and pins.
    pub port: &'d Port,
}

impl<'d> PortEnd<'d> {
    /// The connector cavity the end is crimped into, if the port is on a
    /// connector.
    pub fn contact(&self) -> Contact<'d> {
        match &self.port.connector {
            Some(connector) => Contact::Connector {
                designator: &connector.name,
                pins: &self.port.pins,
            },
            None => Contact::Connectorless,
        }
    }

    /// The inline connector's halves, when the end is on one.
    pub fn inline(&self) -> Option<&'d InlineMeta> {
        self.instance.inline.as_ref()
    }
}

/// Where on its instance a [`PortEnd`] is terminated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contact<'d> {
    /// A pin of a connector: its designator, and the pins the port
    /// occupies — several for ganged cavities (`pins [2, 3]`), none when
    /// the connector assigns it no pin. An inline connector's designator is
    /// its name.
    Connector {
        /// The connector's designator.
        designator: &'d ConnectorName,
        /// The pins the port occupies, in source order.
        pins: &'d [Pin],
    },
    /// The port is on no connector: the row is kept, with no connector or
    /// pin to name.
    Connectorless,
}

/// An end on a splice: the instance that declares it, and the splice.
#[derive(Debug, Clone, Copy)]
pub struct SpliceEnd<'d> {
    /// The instance whose body declares the splice, and the wire that ends
    /// on it.
    pub owner: &'d Instance,
    /// The splice: its name, label and part.
    pub splice: &'d Splice,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::ir::{InstanceName, InstancePath, LengthUnit, PortName};

    /// A checked design of `main` (its one top-level component is the root)
    /// beside `lib.wb`, which holds the parts it `use`s. Panics on an error.
    fn design(main: &str) -> Design {
        let dir = tempfile::tempdir().expect("tempdir");
        for (name, body) in [
            (
                "wirebug.toml",
                "[project]\nname = \"t\"\nversion = \"0.0.0\"\n",
            ),
            ("main.wb", main),
            ("lib.wb", LIB),
        ] {
            std::fs::write(dir.path().join(name), body).expect("write");
        }
        let report = crate::check_project(Some(dir.path()));
        let errors: Vec<_> = report.problems.iter().filter(|p| p.is_error()).collect();
        assert!(errors.is_empty(), "the source checks: {errors:?}");
        report.design.expect("a design")
    }

    const LIB: &str = r#"
component Ecu {
    connector x1 "ECU 6p" {
        pub port pwr   "PWR"   pin 1;
        pub port gnd   "GND"   pins [2, 3];
        pub port can_h "CAN H" pin 4;
        pub port can_l "CAN L" pin 5;
        pub port shld  "SHLD"  pin 6;
    }
    pub port sense "SENSE";
}

component Loom {
    pub port feed "FEED";
    connector x9 "Loom 1p" {
        pub port out "OUT" pin 1;
    }
    lamp: Ecu "Lamp";
    wire red   0.5 "FEED" [feed, lamp.pwr];
    wire black 0.5 "OUT"  [out, lamp.gnd];
}
"#;

    const USES: &str = "use Ecu from \"lib.wb\";\nuse Loom from \"lib.wb\";\n";

    fn path(dotted: &str) -> InstancePath {
        let mut segments = dotted.split('.').map(InstanceName::from);
        let root = InstancePath::root(segments.next().expect("a root"));
        segments.fold(root, |path, segment| path.child(segment))
    }

    fn length(value: f64, unit: LengthUnit) -> Length {
        Length::new(value, unit).expect("a positive length")
    }

    fn own(value: f64, unit: LengthUnit) -> RowLength {
        RowLength::Own(length(value, unit))
    }

    /// A port end's instance path, port name and contact.
    fn on_port<'e>(end: &'e End<'e>) -> (&'e InstancePath, &'e str, Contact<'e>) {
        let port = end.port().expect("an end on a port");
        (&port.instance.path, port.port.name.as_str(), port.contact())
    }

    fn pins(designator: &ConnectorName, pins: &[u32]) -> (String, Vec<Pin>) {
        (
            designator.to_string(),
            pins.iter().copied().map(Pin).collect(),
        )
    }

    fn contact_pins(contact: Contact<'_>) -> Option<(String, Vec<Pin>)> {
        match contact {
            Contact::Connector { designator, pins } => {
                Some((designator.to_string(), pins.to_vec()))
            }
            Contact::Connectorless => None,
        }
    }

    fn conductors<'l, 'd>(list: &'l WireList<'d>) -> Vec<&'l Conductor<'d>> {
        list.conductors().map(|(_, conductor)| conductor).collect()
    }

    #[test]
    fn a_rail_of_four_endpoints_is_three_conductors_in_written_order() {
        let design = design(&format!(
            "{USES}component Car {{ a: Ecu; b: Ecu; c: Ecu; d: Ecu;\n\
             wire white 0.5 \"WAKE\" [a.sense, b.sense, c.sense, d.sense]; }}\n"
        ));
        let list = WireList::from(&design);
        let rows: Vec<(usize, &InstancePath, &InstancePath)> = conductors(&list)
            .iter()
            .map(|c| {
                (
                    c.segment.index,
                    on_port(&c.ends[0]).0,
                    on_port(&c.ends[1]).0,
                )
            })
            .collect();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| path(&format!("Car.{name}")));
        assert_eq!(rows, [(0, &a, &b), (1, &b, &c), (2, &c, &d)]);
        assert!(
            conductors(&list)
                .iter()
                .all(|c| c.wire.color.code() == "WH" && c.wire.gauge == 0.5)
        );
    }

    #[test]
    fn a_rails_length_is_the_whole_rails_and_counts_once() {
        let design = design(&format!(
            "{USES}component Car {{ a: Ecu; b: Ecu; c: Ecu; d: Ecu;\n\
             wire white 0.5 [a.sense, b.sense, c.sense, d.sense] {{ length: 3m; }}\n\
             wire red 1 [a.pwr, b.pwr] {{ length: 40cm; }}\n\
             wire black 1 [c.pwr, d.pwr]; }}\n"
        ));
        let list = WireList::from(&design);
        let lengths: Vec<RowLength> = list.conductors().map(|(row, _)| row.length).collect();
        let total = length(3.0, LengthUnit::Metre);
        let rail = |first| RowLength::Rail { total, first };
        assert_eq!(
            lengths,
            [
                rail(true),
                rail(false),
                rail(false),
                own(40.0, LengthUnit::Centimetre),
                RowLength::Unset,
            ]
        );
        let counted: Vec<Option<Length>> = lengths.iter().map(|l| l.copper()).collect();
        assert_eq!(
            counted,
            [
                Some(total),
                None,
                None,
                Some(length(0.4, LengthUnit::Metre)),
                None
            ]
        );
        // 3 m of rail once, not three times, plus the 0.4 m wire; the
        // unmeasured wire is counted apart.
        assert_eq!(
            list.copper(),
            Copper {
                length: Some(length(3.4, LengthUnit::Metre)),
                unmeasured: 1,
            }
        );
    }

    #[test]
    fn a_list_with_no_lengths_totals_no_copper_and_counts_what_is_unmeasured() {
        let design = design(&format!(
            "{USES}component Car {{ a: Ecu; b: Ecu; c: Ecu;\n\
             wire white 0.5 [a.sense, b.sense, c.sense];\n\
             cable k {{ wire red 1 [a.pwr, b.pwr]; shield [a.shld]; }} }}\n"
        ));
        let list = WireList::from(&design);
        assert_eq!(
            list.copper(),
            Copper {
                length: None,
                unmeasured: 3,
            }
        );
    }

    #[test]
    fn a_cable_conductor_takes_the_cable_length_unless_it_sets_its_own() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; node: Ecu;\n\
             cable can \"CAN\" {{ type: \"STP\"; length: 2m;\n\
               twisted {{\n\
                 wire yellow 0.5 \"CAN H\" [ecu.can_h, node.can_h] {{ length: 150mm; part: \"TP-YE\"; }}\n\
                 wire green  0.5 \"CAN L\" [ecu.can_l, node.can_l];\n\
               }}\n\
               wire black 1 \"PWR\" [ecu.pwr, node.pwr] {{ length: 210cm; type: \"FLRY-B\"; }}\n\
             }}\n\
             wire red 1 [ecu.sense, node.sense]; }}\n"
        ));
        let list = WireList::from(&design);
        let rows: Vec<_> = list
            .conductors()
            .map(|(row, c)| {
                (
                    row.cable.map(|cable| cable.name.as_str()),
                    c.wire.label.as_deref(),
                    c.wire.twisted_group,
                    row.length,
                    c.wire.r#type.as_deref(),
                    c.wire.part.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    Some("can"),
                    Some("CAN H"),
                    Some(0),
                    own(150.0, LengthUnit::Millimetre),
                    None,
                    Some("TP-YE"),
                ),
                (
                    Some("can"),
                    Some("CAN L"),
                    Some(0),
                    own(2.0, LengthUnit::Metre),
                    None,
                    None
                ),
                (
                    Some("can"),
                    Some("PWR"),
                    None,
                    own(2.1, LengthUnit::Metre),
                    Some("FLRY-B"),
                    None,
                ),
                (None, None, None, RowLength::Unset, None, None),
            ]
        );
        let (row, _) = list.conductors().next().expect("a conductor");
        assert_eq!(
            row.cable.and_then(|c| c.meta.r#type.as_deref()),
            Some("STP")
        );
    }

    #[test]
    fn two_conductors_in_one_cavity_are_two_ordinary_rows() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; a: Ecu; b: Ecu;\n\
             wire black 1   [ecu.pwr, a.pwr];\n\
             wire brown 0.5 [ecu.pwr, b.pwr]; }}\n"
        ));
        let list = WireList::from(&design);
        let at_ecu: Vec<_> = conductors(&list)
            .iter()
            .map(|c| {
                let (path, port, contact) = on_port(&c.ends[0]);
                (
                    path.clone(),
                    port.to_string(),
                    contact_pins(contact),
                    c.wire.color.code(),
                )
            })
            .collect();
        let x1 = ConnectorName::from("x1");
        assert_eq!(
            at_ecu,
            [
                (
                    path("Car.ecu"),
                    "pwr".to_string(),
                    Some(pins(&x1, &[1])),
                    "BK".to_string()
                ),
                (
                    path("Car.ecu"),
                    "pwr".to_string(),
                    Some(pins(&x1, &[1])),
                    "BN".to_string()
                ),
            ]
        );
    }

    #[test]
    fn an_end_on_a_connectorless_port_is_kept_without_a_connector() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; bcm: Ecu; wire red 0.5 [ecu.sense, bcm.gnd]; }}\n"
        ));
        let list = WireList::from(&design);
        let [conductor] = conductors(&list)[..] else {
            panic!("one conductor");
        };
        let (path_from, port, contact) = on_port(&conductor.ends[0]);
        assert_eq!((path_from, port), (&path("Car.ecu"), "sense"));
        assert_eq!(contact, Contact::Connectorless);
        // A ganged port lands on every cavity it occupies.
        assert_eq!(
            contact_pins(on_port(&conductor.ends[1]).2),
            Some(pins(&ConnectorName::from("x1"), &[2, 3]))
        );
    }

    #[test]
    fn an_end_on_an_inline_connector_is_a_pin_of_its_designator() {
        let design = design(&format!(
            "{USES}connector_type M1 \"M 1p\" {{ }}\nconnector_type F1 \"F 1p\" {{ }}\n\
             component Car {{ ecu: Ecu; pedal: Ecu;\n\
               inline ic \"Branch\" {{ male: M1; female: F1; port sig \"SIG\" pin 1; }}\n\
               wire green 0.5 [ecu.pwr, ic.sig];\n\
               wire green 0.5 [ic.sig, pedal.pwr]; }}\n"
        ));
        let list = WireList::from(&design);
        let conductors = conductors(&list);
        for end in [&conductors[0].ends[1], &conductors[1].ends[0]] {
            let (at, port, contact) = on_port(end);
            assert_eq!((at, port), (&path("Car.ic"), "sig"));
            assert_eq!(
                contact_pins(contact),
                Some(pins(&ConnectorName::from("ic"), &[1]))
            );
            let inline = end.port().and_then(PortEnd::inline).expect("an inline end");
            assert!(inline.male.is_some() && inline.female.is_some());
        }
    }

    #[test]
    fn each_conductor_to_a_splice_has_the_splice_as_an_end() {
        let design = design(&format!(
            "{USES}component Car {{ a: Ecu; b: Ecu; bat: Ecu; splice sp \"GND splice\";\n\
             wire black 0.5 [a.gnd, sp];\n\
             wire black 0.5 [b.gnd, sp];\n\
             wire black 2.5 [sp, bat.gnd]; }}\n"
        ));
        let list = WireList::from(&design);
        let rows: Vec<(usize, &str, f64)> = conductors(&list)
            .iter()
            .map(|c| {
                let (i, splice) = c
                    .ends
                    .iter()
                    .enumerate()
                    .find_map(|(i, end)| match end {
                        End::Splice(splice) => Some((i, splice)),
                        _ => None,
                    })
                    .expect("a splice end");
                assert_eq!(splice.owner.path, path("Car"));
                assert_eq!(splice.splice.label.as_deref(), Some("GND splice"));
                (i, splice.splice.name.as_str(), c.wire.gauge)
            })
            .collect();
        assert_eq!(rows, [(1, "sp", 0.5), (1, "sp", 0.5), (0, "sp", 2.5)]);
    }

    #[test]
    fn cable_screens_follow_the_conductors_with_their_drains() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; node: Ecu;\n\
             cable can \"CAN\" {{ length: 3;\n\
               twisted {{\n\
                 wire yellow 0.5 [ecu.can_h, node.can_h];\n\
                 wire green  0.5 [ecu.can_l, node.can_l];\n\
                 shield;\n\
               }}\n\
               shield \"SHLD\" [ecu.shld];\n\
             }}\n\
             wire red 1 [ecu.pwr, node.pwr]; }}\n"
        ));
        let list = WireList::from(&design);
        let kinds: Vec<bool> = list
            .rows()
            .iter()
            .map(|row| matches!(row.kind, RowKind::Shield(_)))
            .collect();
        assert_eq!(kinds, [false, false, false, true, true]);

        let shields: Vec<_> = list.shields().collect();
        let [(overall_row, overall), (pair_row, pair)] = shields[..] else {
            panic!("two screens");
        };
        assert_eq!(overall.screened, Screened::Cable);
        assert_eq!(overall.shield.label.as_deref(), Some("SHLD"));
        assert_eq!(overall_row.cable.map(|c| c.name.as_str()), Some("can"));
        assert_eq!(overall_row.length, own(3.0, LengthUnit::Metre));
        let Drain::Single(drain) = overall.drain else {
            panic!("grounded at one end");
        };
        let (at, port, contact) = on_port(&drain);
        assert_eq!((at, port), (&path("Car.ecu"), "shld"));
        assert_eq!(
            contact_pins(contact),
            Some(pins(&ConnectorName::from("x1"), &[6]))
        );
        assert_eq!(overall_row.ends().len(), 1);

        assert_eq!(pair.screened, Screened::Pair(0));
        assert!(matches!(pair.drain, Drain::NoPin));
        assert!(pair_row.ends().is_empty());
        assert_eq!(pair_row.length, own(3.0, LengthUnit::Metre));
    }

    #[test]
    fn a_type_placed_twice_lists_its_wires_once_per_placement() {
        let design = design(&format!(
            "{USES}component Car {{ front: Loom; rear: Loom; }}\n"
        ));
        let list = WireList::from(&design);
        let rows: Vec<_> = list
            .conductors()
            .map(|(row, c)| {
                let (from, from_port, _) = on_port(&c.ends[0]);
                let (to, to_port, _) = on_port(&c.ends[1]);
                (&row.owner.path, from, from_port, to, to_port)
            })
            .collect();
        let (front, rear) = (path("Car.front"), path("Car.rear"));
        let (front_lamp, rear_lamp) = (path("Car.front.lamp"), path("Car.rear.lamp"));
        assert_eq!(
            rows,
            [
                (&front, &front, "feed", &front_lamp, "pwr"),
                (&front, &front, "out", &front_lamp, "gnd"),
                (&rear, &rear, "feed", &rear_lamp, "pwr"),
                (&rear, &rear, "out", &rear_lamp, "gnd"),
            ]
        );
    }

    #[test]
    fn a_nested_components_own_wire_continues_or_ends_at_its_boundary() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; loom: Loom;\n\
             wire red 1 [ecu.pwr, loom.feed]; }}\n"
        ));
        let list = WireList::from(&design);
        let rows: Vec<_> = list.conductors().collect();
        let owners: Vec<&InstancePath> = rows.iter().map(|(row, _)| &row.owner.path).collect();
        assert_eq!(owners, [&path("Car"), &path("Car.loom")]);

        // The car's wire goes on past the connectorless `feed`…
        let (_, feed) = rows[0];
        assert!(matches!(feed.ends[1], End::Port(_)));
        assert_eq!(on_port(&feed.ends[1]).0, &path("Car.loom.lamp"));
        let [at] = &feed.through[..] else {
            panic!("through one port");
        };
        assert_eq!(at.port.name.as_str(), "feed");
        assert_eq!(at.contact(), Contact::Connectorless);
        assert_eq!(feed.declarations.len(), 2);
        // …while the loom's wire on its own connector ends there.
        let (_, out) = rows[1];
        assert!(matches!(out.ends[0], End::Boundary(_)));
        assert_eq!(out.segment.ends[0], &WireEnd::Own(PortName::from("out")));
        assert_eq!(
            contact_pins(on_port(&out.ends[0]).2),
            Some(pins(&ConnectorName::from("x9"), &[1]))
        );
        assert_eq!(on_port(&out.ends[1]).0, &path("Car.loom.lamp"));
    }

    #[test]
    fn an_end_the_design_does_not_resolve_keeps_its_row() {
        let mut design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; node: Ecu; wire red 1 [ecu.pwr, node.pwr]; }}\n"
        ));
        let root = design.root.clone();
        let car = design.instances.get_mut(&root).expect("the root");
        car.wires[0].endpoints[1] = WireEnd::Child {
            instance: InstanceName::from("ghost"),
            port: PortName::from("pwr"),
        };
        let list = WireList::from(&design);
        let [conductor] = conductors(&list)[..] else {
            panic!("one conductor");
        };
        assert!(matches!(conductor.ends[1], End::Unresolved(_)));
        assert_eq!(conductor.ends[1].to_string(), "ghost.pwr");
    }

    #[test]
    fn an_end_displays_as_the_full_path_of_what_it_lands_on() {
        let design = design(&format!(
            "{USES}component Car {{ loom: Loom; splice sp; wire red 1 [loom.feed, sp]; wire red 1 [sp, loom.out]; }}\n"
        ));
        let list = WireList::from(&design);
        let ends: Vec<String> = list
            .rows()
            .iter()
            .flat_map(Row::ends)
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            ends,
            [
                // The loom's own wire carries the conductor on from `feed`.
                "Car.loom.lamp.pwr",
                "Car.sp",
                "Car.sp",
                "Car.loom.out",
                "Car.loom.out",
                "Car.loom.lamp.gnd",
            ]
        );
    }
}
