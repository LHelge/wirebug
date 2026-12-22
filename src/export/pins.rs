//! The per-connector pin tables: for each connector of each instance, one
//! row per cavity with everything crimped into it — what is read while
//! crimping a harness.

use std::collections::HashMap;

use indexmap::IndexMap;

use super::WireList;
use super::wires::{
    Cable, Conductor, Contact, Difference, End, PortEnd, RowKind, ShieldRun, SpliceEnd,
};
use crate::dsl::ir::{
    Connector, ConnectorLayout, ConnectorName, ConnectorPropertyValue, ConnectorTypeName, Design,
    Half, HarnessScope, Instance, InstancePath, Pin, Port, Wire, WireEnd,
};

/// A design's pin tables: one [`PinTable`] per connector of each instance,
/// built from its [`WireList`], so every conductor and drain of the list
/// that lands on a pin is in the table of that pin's connector.
///
/// Tables are per placement, like the wire list: a component type placed
/// twice yields its tables twice, each with its own instance path.
/// Connectorless ports have no table. Order is stable and follows the
/// source: instances in IR order, the root among them, then each
/// instance's connectors in declaration order — an inline connector's two
/// halves male first, whether it declares them or not — and within a table
/// its cavities by pin, then its ports without a pin in source order.
#[derive(Debug, Clone)]
#[must_use]
pub struct PinTables<'d> {
    tables: Vec<PinTable<'d>>,
}

impl<'d> From<&'d Design> for PinTables<'d> {
    fn from(design: &'d Design) -> Self {
        let mut tables: Vec<PinTable<'d>> = design
            .instances
            .values()
            .flat_map(PinTable::all_of)
            .collect();
        let mut by_connector: IndexMap<(&InstancePath, &ConnectorName), Vec<usize>> =
            IndexMap::new();
        for (i, table) in tables.iter().enumerate() {
            by_connector
                .entry((&table.instance.path, &table.connector.name))
                .or_default()
                .push(i);
        }
        for landing in Landing::all(design, &WireList::from(design)) {
            let Contact::Connector { designator, .. } = landing.at.contact() else {
                continue;
            };
            let Some(indices) = by_connector.get(&(&landing.at.instance.path, designator)) else {
                continue;
            };
            for &i in indices {
                tables[i].add(&landing);
            }
        }
        Self { tables }
    }
}

impl<'d> PinTables<'d> {
    /// Every table, in order.
    pub fn tables(&self) -> &[PinTable<'d>] {
        &self.tables
    }

    /// The table of `instance`'s connector `connector`: `None` when the
    /// instance has no connector of that name, and for an inline
    /// connector, whose tables are its halves'.
    pub(crate) fn of(
        &self,
        instance: &Instance,
        connector: &ConnectorName,
    ) -> Option<&PinTable<'d>> {
        self.tables.iter().find(|table| {
            table.half.is_none()
                && table.instance.path == instance.path
                && &table.connector.name == connector
        })
    }
}

impl<'a, 'd> IntoIterator for &'a PinTables<'d> {
    type Item = &'a PinTable<'d>;
    type IntoIter = std::slice::Iter<'a, PinTable<'d>>;

    fn into_iter(self) -> Self::IntoIter {
        self.tables.iter()
    }
}

/// One connector's pin table: one [`Cavity`] per pin, sorted by pin
/// ([`Pin`]'s order, numeric), and the connector's ports that have no pin.
#[derive(Debug, Clone)]
pub struct PinTable<'d> {
    /// The instance the connector is on; its `path` is the full one.
    pub instance: &'d Instance,
    /// The connector: designator, description, type and layout. An inline
    /// connector's is the one its synthetic instance carries, named after
    /// it; its housings are its halves' ([`PinTable::housing`]).
    pub connector: &'d Connector,
    /// For an inline connector, the housing half this table is of. An
    /// inline is a mated pair, so it has a table for each of its two halves,
    /// whether it declares that half's connector type or not
    /// ([`PinTable::is_declared`]). `None` for an ordinary connector.
    pub half: Option<Half>,
    pub cavities: Vec<Cavity<'d>>,
    /// The connector's ports that are assigned no pin (the pin-out is not
    /// known yet), in source order, with what is crimped into them: a
    /// conductor to one of them is listed here rather than dropped.
    pub unpinned: Vec<UnpinnedPort<'d>>,
}

impl<'d> PinTable<'d> {
    /// The empty tables of `instance`'s connectors: one per connector, or
    /// one per half of an inline connector. An undeclared half has no
    /// layout, so its cavities are the inline's pins.
    fn all_of(instance: &'d Instance) -> impl Iterator<Item = Self> {
        instance.connectors.values().flat_map(move |connector| {
            Self::halves(instance).into_iter().map(move |half| {
                let layout = match (half, &instance.inline) {
                    (Some(half), Some(inline)) => {
                        inline.half(half).and_then(|meta| meta.layout.as_ref())
                    }
                    (None, _) | (_, None) => connector.layout.as_ref(),
                };
                Self {
                    instance,
                    connector,
                    half,
                    cavities: Cavity::all_of(instance, connector, layout),
                    unpinned: UnpinnedPort::all_of(instance, connector),
                }
            })
        })
    }

    /// The housing this table is of: an inline connector's half's (its
    /// connector type's), else the connector's own. A half the inline does
    /// not declare is a housing of no type, described by the inline's
    /// label.
    pub fn housing(&self) -> Housing<'d> {
        let inline = self.half.zip(self.instance.inline.as_ref());
        match inline.map(|(half, inline)| inline.half(half)) {
            Some(Some(half)) => Housing {
                type_name: Some(&half.type_name),
                description: Some(&half.description),
                properties: &half.properties,
            },
            Some(None) => Housing {
                type_name: None,
                description: self.instance.label.as_deref(),
                properties: &self.connector.properties,
            },
            None => Housing {
                type_name: self.connector.type_name.as_ref(),
                description: self.connector.description.as_deref(),
                properties: &self.connector.properties,
            },
        }
    }

    /// Whether the table's housing is declared: `false` only for a half of
    /// an inline connector that names no connector type for it.
    pub fn is_declared(&self) -> bool {
        match (self.half, &self.instance.inline) {
            (Some(half), Some(inline)) => inline.half(half).is_some(),
            (None, _) | (_, None) => true,
        }
    }

    /// The halves `instance`'s connector has a table for: both halves of an
    /// inline connector, else the one connector (`None`).
    fn halves(instance: &Instance) -> Vec<Option<Half>> {
        match instance.inline {
            Some(_) => vec![Some(Half::Male), Some(Half::Female)],
            None => vec![None],
        }
    }

    /// List `landing` in the cavities of its port, when it belongs in this
    /// table's half: on an inline connector, unless the harness views draw
    /// it into the other half.
    fn add(&mut self, landing: &Landing<'d>) {
        let half = match self.half {
            Some(half) => match landing.half {
                Some(drawn) if drawn == half => HalfFit::Assigned,
                Some(_) => return,
                None => HalfFit::Undetermined,
            },
            None => HalfFit::Assigned,
        };
        let port = &landing.at.port.name;
        for cavity in &mut self.cavities {
            if cavity.port.is_some_and(|p| &p.name == port) {
                cavity.entries.push(landing.entry.with_half(half));
            }
        }
        for unpinned in &mut self.unpinned {
            if &unpinned.port.name == port {
                unpinned.entries.push(landing.entry.with_half(half));
            }
        }
    }
}

/// The housing a [`PinTable`] is of, as it is bought: its connector type
/// and that type's metadata. A connector block in a component that names no
/// type has no `type_name`, and only the metadata it writes itself.
#[derive(Debug, Clone, Copy)]
pub struct Housing<'d> {
    /// The connector type, `None` for a connector block without one.
    pub type_name: Option<&'d ConnectorTypeName>,
    /// The housing's description: its type's, or the connector block's.
    pub description: Option<&'d str>,
    /// The type's free-form metadata, `part` among it.
    pub properties: &'d IndexMap<String, ConnectorPropertyValue>,
}

impl<'d> Housing<'d> {
    /// The housing's part number, from its `part:`.
    pub fn part(&self) -> Option<&'d str> {
        match self.properties.get("part") {
            Some(ConnectorPropertyValue::Str(part)) => Some(part),
            _ => None,
        }
    }
}

/// A port of a connector that is assigned no pin, and what is crimped into
/// it: a cavity whose pin is not known yet.
#[derive(Debug, Clone)]
pub struct UnpinnedPort<'d> {
    /// The port, with its name and label; its `pins` are empty.
    pub port: &'d Port,
    /// The conductors and drains landing on the port, in wire-list order.
    pub entries: Vec<CavityEntry<'d>>,
}

impl<'d> UnpinnedPort<'d> {
    /// `connector`'s ports on `instance` that have no pin, in source order.
    fn all_of(instance: &'d Instance, connector: &'d Connector) -> Vec<Self> {
        instance
            .ports
            .values()
            .filter(|port| {
                port.pins.is_empty()
                    && port
                        .connector
                        .as_ref()
                        .is_some_and(|c| c.name == connector.name)
            })
            .map(|port| Self {
                port,
                entries: Vec::new(),
            })
            .collect()
    }
}

/// One cavity of a connector: its pin, the port it carries, and what is
/// crimped into it.
#[derive(Debug, Clone)]
pub struct Cavity<'d> {
    pub pin: Pin,
    /// The port bound to the pin, with its name and label; `None` for a
    /// cavity of the connector's layout that no port uses.
    pub port: Option<&'d Port>,
    /// The conductors and drains crimped into the cavity, in wire-list
    /// order: none for an unused pin, two for a double crimp. A ganged
    /// port's ([`Cavity::is_ganged`]) are listed in each of its cavities,
    /// since the model does not say which cavity takes which.
    pub entries: Vec<CavityEntry<'d>>,
}

impl<'d> Cavity<'d> {
    /// The cavities of `connector`, on `instance`, sorted by pin: one per
    /// pin a port is bound to, and one per cavity of `layout` no port uses.
    fn all_of(
        instance: &'d Instance,
        connector: &'d Connector,
        layout: Option<&'d ConnectorLayout>,
    ) -> Vec<Self> {
        let mut cavities: Vec<Self> = connector
            .pins
            .iter()
            .map(|binding| Self {
                pin: binding.pin,
                port: instance.ports.get(&binding.port),
                entries: Vec::new(),
            })
            .collect();
        let layout_pins: Vec<Pin> = match layout {
            Some(ConnectorLayout::Grid(grid)) => (1..=grid.rows * grid.cols).map(Pin).collect(),
            Some(ConnectorLayout::Face(face)) => face.cavities.iter().map(|c| c.pin).collect(),
            None => Vec::new(),
        };
        for pin in layout_pins {
            if !cavities.iter().any(|cavity| cavity.pin == pin) {
                cavities.push(Self {
                    pin,
                    port: None,
                    entries: Vec::new(),
                });
            }
        }
        cavities.sort_by_key(|cavity| cavity.pin);
        cavities
    }

    /// Whether the cavity's port occupies other cavities too (`pins [2,
    /// 3]`): its entries are then the port's, listed in each of them, and
    /// must not be counted once per cavity.
    pub fn is_ganged(&self) -> bool {
        self.port.is_some_and(|port| port.pins.len() > 1)
    }

    /// The other cavities the cavity's port occupies, in the order the port
    /// lists them; none unless it is ganged.
    pub fn ganged_with(&self) -> impl Iterator<Item = Pin> + '_ {
        self.port
            .into_iter()
            .flat_map(|port| port.pins.iter().copied())
            .filter(move |&pin| pin != self.pin)
    }
}

/// One thing crimped into a cavity: a conductor, or a cable screen's drain
/// (which has no colour or gauge of its own).
#[derive(Debug, Clone)]
pub enum CavityEntry<'d> {
    Conductor(CavityConductor<'d>),
    Drain(CavityDrain<'d>),
}

impl CavityEntry<'_> {
    /// Whether the entry is known to be in its table's housing half.
    pub fn half(&self) -> HalfFit {
        match self {
            Self::Conductor(conductor) => conductor.half,
            Self::Drain(drain) => drain.half,
        }
    }

    fn with_half(&self, half: HalfFit) -> Self {
        let mut entry = self.clone();
        match &mut entry {
            Self::Conductor(conductor) => conductor.half = half,
            Self::Drain(drain) => drain.half = half,
        }
        entry
    }
}

/// A conductor in a cavity, with where it goes. Its colour (name and IEC
/// 60757 code), gauge, label and twisted-pair number are its wire's fields
/// (`conductor.wire`).
#[derive(Debug, Clone)]
pub struct CavityConductor<'d> {
    /// The instance whose body declares the conductor, as the wire list has
    /// it ([`Row::owner`](super::Row::owner)).
    pub owner: &'d Instance,
    /// The cable it runs in; `None` for a loose wire.
    pub cable: Option<Cable<'d>>,
    /// The conductor, as the wire list has it.
    pub conductor: Conductor<'d>,
    /// The end across the conductor from this cavity.
    pub far: FarEnd<'d>,
    /// What the wires joined into the conductor declare otherwise
    /// ([`Row::differences`](super::Row::differences)).
    pub differences: Vec<Difference<'d>>,
    pub half: HalfFit,
}

/// A screen's drain terminated in a cavity.
#[derive(Debug, Clone)]
pub struct CavityDrain<'d> {
    /// The instance whose body declares the cable.
    pub owner: &'d Instance,
    /// The cable the screen is of.
    pub cable: Cable<'d>,
    /// The screen: what it screens, and all the pins its drain lands on.
    pub shield: ShieldRun<'d>,
    /// The drain's other end, for a screen grounded at both ends.
    pub far: Option<End<'d>>,
    pub half: HalfFit,
}

/// Whether an entry is known to be crimped into the housing half its
/// table is of. An inline connector is a mated pair: each conductor on it
/// is in one of its two halves, declared or not, and only the harness views
/// say which. Outside an inline's tables an entry is always
/// [`HalfFit::Assigned`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalfFit {
    /// The housing is known: an ordinary connector, or the half of an
    /// inline the harness views of the conductor's component draw it into,
    /// when no view draws it into the other (an entry drawn into the other
    /// half is in that half's table only).
    Assigned,
    /// The harness views draw the entry into neither half, or into both:
    /// it is listed under each half, flagged, rather than guessed. A half
    /// the inline does not declare cannot be included in a view, so an
    /// entry is never assigned to it: what is not drawn into the declared
    /// half is undetermined.
    Undetermined,
}

/// Where a conductor goes from a cavity: the end across it.
#[derive(Debug, Clone)]
pub enum FarEnd<'d> {
    /// A port of a placed component, whose [`PortEnd::contact`] says which
    /// connector pin, or that it is on none.
    Port(PortEnd<'d>),
    /// The own port of the component whose wire ends there
    /// ([`End::Boundary`]): on no connector, the conductor leaves the
    /// component and what carries it on is not known.
    Boundary(PortEnd<'d>),
    /// A splice, with what it joins beyond it.
    Splice(FarSplice<'d>),
    /// An end the design does not resolve; a checked design has none.
    Unresolved(&'d WireEnd),
}

/// A splice a conductor runs to, and every other conductor end its net
/// joins: through linked splices, in wire order, the conductor's own end
/// left out. A joined conductor may run on to a splice of another
/// component, whose ends then follow.
#[derive(Debug, Clone)]
pub struct FarSplice<'d> {
    pub splice: SpliceEnd<'d>,
    pub beyond: Vec<SplicedEnd<'d>>,
}

/// The conductors of a wire list, found by the wires they are declared as.
struct Conductors<'l, 'd> {
    all: Vec<&'l Conductor<'d>>,
    /// By the wire's address: wires have no name, and two placements of a
    /// type hold two wires. Only looked up, never iterated.
    by_wire: HashMap<*const Wire, usize>,
}

impl<'l, 'd> Conductors<'l, 'd> {
    fn of(list: &'l WireList<'d>) -> Self {
        let all: Vec<&Conductor<'d>> = list.conductors().map(|(_, c)| c).collect();
        let by_wire = all
            .iter()
            .enumerate()
            .flat_map(|(i, c)| c.declarations.iter().map(move |d| (d.wire as *const _, i)))
            .collect();
        Self { all, by_wire }
    }

    /// `end`, the far end of `conductor`.
    fn far(&self, conductor: &Conductor<'d>, end: End<'d>) -> FarEnd<'d> {
        match end {
            End::Port(port) => FarEnd::Port(port),
            End::Boundary(port) => FarEnd::Boundary(port),
            End::Unresolved(end) => FarEnd::Unresolved(end),
            End::Splice(splice) => FarEnd::Splice(FarSplice {
                splice,
                beyond: self.beyond(conductor, splice),
            }),
        }
    }

    /// Every end the net of `splice` joins but `reached_by`'s own.
    fn beyond(&self, reached_by: &Conductor<'d>, splice: SpliceEnd<'d>) -> Vec<SplicedEnd<'d>> {
        let mut ends = Vec::new();
        let mut listed = vec![reached_by];
        let mut splices = vec![splice];
        let mut next = 0;
        while let Some(&SpliceEnd { owner, splice }) = splices.get(next) {
            next += 1;
            for net in owner.splice_net(&splice.name).ends {
                let Some(conductor) = self
                    .by_wire
                    .get(&(net.wire as *const _))
                    .map(|&i| self.all[i])
                else {
                    continue;
                };
                if listed.iter().any(|&seen| std::ptr::eq(seen, conductor)) {
                    continue;
                }
                listed.push(conductor);
                match conductor.across_from_splice(net.wire) {
                    // A conductor joined through a boundary may end on a
                    // splice of another component: the net goes on there.
                    End::Splice(further) => splices.push(further),
                    end => ends.push(SplicedEnd {
                        end,
                        wire: conductor.wire,
                    }),
                }
            }
        }
        ends
    }
}

impl<'d> Conductor<'d> {
    /// The end across the conductor from the splice `wire`, one of the
    /// wires it is declared as, ends on.
    fn across_from_splice(&self, wire: &Wire) -> End<'d> {
        let [first, _] = self.landing();
        let from_first = matches!(self.ends[0], End::Splice(_))
            && first.is_some_and(|declared| std::ptr::eq(declared.wire, wire));
        self.ends[usize::from(from_first)]
    }
}

/// One end a splice's net joins, and the conductor bringing it in.
#[derive(Debug, Clone, Copy)]
pub struct SplicedEnd<'d> {
    pub end: End<'d>,
    pub wire: &'d Wire,
}

/// One conductor or drain end landing on a port, as a table entry: the
/// port, the entry, and the half the harness views draw it into when the
/// port is an inline connector's.
struct Landing<'d> {
    at: PortEnd<'d>,
    entry: CavityEntry<'d>,
    half: Option<Half>,
}

impl<'d> Landing<'d> {
    /// Every end of `list` that lands on a port, in list order: each
    /// conductor's two ends, then each drain end.
    fn all(design: &'d Design, list: &WireList<'d>) -> Vec<Self> {
        let conductors = Conductors::of(list);
        let mut landings = Vec::new();
        for row in list {
            match &row.kind {
                RowKind::Conductor(conductor) => {
                    let differences = row.differences();
                    for (i, (end, declared)) in
                        conductor.ends.iter().zip(conductor.landing()).enumerate()
                    {
                        let (Some(&at), Some(declared)) = (end.port(), declared) else {
                            continue;
                        };
                        landings.push(Self {
                            at,
                            // The views draw a wire as its own component
                            // declares it, whatever continues it.
                            half: at.drawn_half(design, declared.owner, |scope| {
                                scope.draws(declared.wire, declared.segment.ends)
                            }),
                            entry: CavityEntry::Conductor(CavityConductor {
                                owner: row.owner,
                                cable: row.cable,
                                conductor: conductor.clone(),
                                far: conductors.far(conductor, conductor.ends[1 - i]),
                                differences: differences.clone(),
                                half: HalfFit::Assigned,
                            }),
                        });
                    }
                }
                RowKind::Shield(shield) => {
                    let Some(cable) = row.cable else { continue };
                    let ends = shield.drain.ends();
                    for (i, (end, written)) in ends.iter().zip(shield.shield.ends()).enumerate() {
                        let Some(&at) = end.port() else { continue };
                        let drawn = |scope: &HarnessScope<'d>| {
                            scope.draws_drain(cable.name, shield.screened, written)
                        };
                        landings.push(Self {
                            at,
                            half: at.drawn_half(design, row.owner, drawn),
                            entry: CavityEntry::Drain(CavityDrain {
                                owner: row.owner,
                                cable,
                                shield: *shield,
                                far: ends.get(1 - i).copied(),
                                half: HalfFit::Assigned,
                            }),
                        });
                    }
                }
            }
        }
        landings
    }
}

impl<'d> PortEnd<'d> {
    /// The housing half the harness views of `owner`'s component draw this
    /// end into, when it is on an inline connector and they agree: each
    /// view that `drawn` says draws it includes the inline through one
    /// half, and the answer is that half when there is exactly one. `None`
    /// when no view draws it, when views draw it into different halves, and
    /// for an end on an ordinary connector.
    fn drawn_half(
        &self,
        design: &'d Design,
        owner: &'d Instance,
        drawn: impl Fn(&HarnessScope<'d>) -> bool,
    ) -> Option<Half> {
        self.inline()?;
        let inline = self.instance.path.segments().last()?;
        let mut halves: Vec<Half> = Vec::new();
        for view in &design.views {
            if !view.kind.is_harness() || view.subject != owner.type_name {
                continue;
            }
            let scope = HarnessScope::new(design, owner, view);
            if let Some(half) = scope.half(inline)
                && drawn(&scope)
                && !halves.contains(&half)
            {
                halves.push(half);
            }
        }
        match halves[..] {
            [half] => Some(half),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::ir::InstanceName;
    use crate::export::records::tests::design as checked;

    /// A checked design of `main` (its one top-level component is the root)
    /// beside `lib.wb`, which holds the parts it `use`s. Panics on an error;
    /// warnings (a conductor no harness view draws) are expected.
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
connector_type Quad "Quad 4p" {
    layout grid { rows: 1; cols: 4; }
}

component Ecu {
    connector x1 "ECU 10p" {
        pub port shld "SHLD" pin 10;
        pub port gnd  "GND"  pins [2, 3];
        pub port pwr  "PWR"  pin 1;
        pub port can  "CAN"  pin 4;
    }
    connector x2: Quad {
        pub port aux "AUX" pin 3;
        pub port en  "EN"  pin 1;
    }
    pub port sense "SENSE";
}

component Dev {
    connector x1 "X" {
        pub port a "A";
        pub port b "B" pin 2;
        pub port c "C";
    }
}

component Loom {
    connector x9 "Loom 1p" {
        pub port out "OUT" pin 1;
    }
    lamp: Ecu "Lamp";
    wire black 0.5 "OUT" [out, lamp.pwr];
}
"#;

    const USES: &str = "use Ecu from \"lib.wb\";\nuse Loom from \"lib.wb\";\n";

    fn path(dotted: &str) -> InstancePath {
        let mut segments = dotted.split('.').map(InstanceName::from);
        let root = InstancePath::root(segments.next().expect("a root"));
        segments.fold(root, |path, segment| path.child(segment))
    }

    /// The table of `connector` on `instance` (and `half`, for an inline).
    fn table<'t, 'd>(
        tables: &'t PinTables<'d>,
        instance: &str,
        connector: &str,
        half: Option<Half>,
    ) -> &'t PinTable<'d> {
        tables
            .tables()
            .iter()
            .find(|t| {
                t.instance.path == path(instance)
                    && t.connector.name.as_str() == connector
                    && t.half == half
            })
            .unwrap_or_else(|| panic!("a table of {instance}.{connector} ({half:?})"))
    }

    fn cavity<'t, 'd>(table: &'t PinTable<'d>, pin: u32) -> &'t Cavity<'d> {
        table
            .cavities
            .iter()
            .find(|c| c.pin == Pin(pin))
            .unwrap_or_else(|| panic!("cavity {pin}"))
    }

    fn conductors<'c, 'd>(cavity: &'c Cavity<'d>) -> Vec<&'c CavityConductor<'d>> {
        cavity
            .entries
            .iter()
            .filter_map(|entry| match entry {
                CavityEntry::Conductor(conductor) => Some(conductor),
                CavityEntry::Drain(_) => None,
            })
            .collect()
    }

    /// A far end as `kind:path`, for comparing.
    fn far(end: &FarEnd<'_>) -> String {
        match end {
            FarEnd::Port(port) => format!("port:{}.{}", port.instance.path, port.port.name),
            FarEnd::Boundary(port) => {
                format!("boundary:{}.{}", port.instance.path, port.port.name)
            }
            FarEnd::Splice(splice) => format!(
                "splice:{}.{}",
                splice.splice.owner.path, splice.splice.splice.name
            ),
            FarEnd::Unresolved(end) => format!("unresolved:{end}"),
        }
    }

    fn fars(cavity: &Cavity<'_>) -> Vec<String> {
        conductors(cavity).iter().map(|c| far(&c.far)).collect()
    }

    #[test]
    fn cavities_are_sorted_by_pin_and_unused_ones_are_listed_empty() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; node: Ecu; wire red 1 [ecu.pwr, node.pwr]; }}\n"
        ));
        let tables = PinTables::from(&design);
        let x1 = table(&tables, "Car.ecu", "x1", None);
        let rows: Vec<(u32, Option<&str>, usize)> = x1
            .cavities
            .iter()
            .map(|c| (c.pin.0, c.port.map(|p| p.label.as_str()), c.entries.len()))
            .collect();
        assert_eq!(
            rows,
            [
                (1, Some("PWR"), 1),
                (2, Some("GND"), 0),
                (3, Some("GND"), 0),
                (4, Some("CAN"), 0),
                (10, Some("SHLD"), 0),
            ]
        );
        // A typed connector's layout lists the cavities no port uses too.
        let x2 = table(&tables, "Car.ecu", "x2", None);
        let rows: Vec<(u32, Option<&str>)> = x2
            .cavities
            .iter()
            .map(|c| (c.pin.0, c.port.map(|p| p.name.as_str())))
            .collect();
        assert_eq!(
            rows,
            [(1, Some("en")), (2, None), (3, Some("aux")), (4, None)]
        );
    }

    #[test]
    fn every_connector_of_every_instance_has_a_table_in_ir_order() {
        let design = design(&format!(
            "{USES}component Car {{\n\
               connector j1 \"Car 1p\" {{ port feed \"FEED\" pin 1; }}\n\
               port free \"FREE\";\n\
               front: Loom; rear: Loom;\n\
             }}\n"
        ));
        let tables = PinTables::from(&design);
        let names: Vec<String> = tables
            .into_iter()
            .map(|t| format!("{}.{}", t.instance.path, t.connector.name))
            .collect();
        assert_eq!(
            names,
            [
                "Car.j1",
                "Car.front.x9",
                "Car.front.lamp.x1",
                "Car.front.lamp.x2",
                "Car.rear.x9",
                "Car.rear.lamp.x1",
                "Car.rear.lamp.x2",
            ]
        );
        // Each placement's table holds its own placement's conductor.
        for loom in ["Car.front", "Car.rear"] {
            let out = cavity(table(&tables, loom, "x9", None), 1);
            assert_eq!(fars(out), [format!("port:{loom}.lamp.pwr")]);
            let pwr = cavity(table(&tables, &format!("{loom}.lamp"), "x1", None), 1);
            assert_eq!(fars(pwr), [format!("boundary:{loom}.out")]);
        }
    }

    #[test]
    fn a_table_is_found_by_its_instance_and_connector_but_never_as_an_inline_half() {
        let design = design(&format!(
            "{USES}{INLINE}component Car {{ front: Loom; rear: Loom;\n\
               inline ic \"Branch\" {{ male: M2; port sig \"SIG\" pin 1; }} }}\n"
        ));
        let tables = PinTables::from(&design);
        let instance = |dotted: &str| design.get(&path(dotted)).expect("an instance");
        let x9 = ConnectorName::from("x9");
        let rear = tables.of(instance("Car.rear"), &x9).expect("a table");
        assert_eq!(rear.instance.path, path("Car.rear"));
        assert_eq!(rear.connector.name, x9);
        assert!(tables.of(instance("Car.rear"), &"x1".into()).is_none());
        assert!(tables.of(instance("Car.ic"), &"ic".into()).is_none());
    }

    #[test]
    fn a_double_crimp_lists_both_conductors_in_wire_order() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; a: Ecu; b: Ecu;\n\
             wire black 1   \"PWR A\" [ecu.pwr, a.pwr];\n\
             cable c \"C\" {{ twisted {{\n\
               wire brown 0.5 \"PWR B\" [ecu.pwr, b.pwr];\n\
               wire white 0.5 [ecu.can, b.can];\n\
             }} }} }}\n"
        ));
        let tables = PinTables::from(&design);
        let pwr = cavity(table(&tables, "Car.ecu", "x1", None), 1);
        let entries: Vec<_> = conductors(pwr)
            .iter()
            .map(|c| {
                let wire = c.conductor.wire;
                (
                    wire.color.code(),
                    wire.gauge,
                    wire.label.as_deref(),
                    c.cable.map(|cable| cable.name.as_str()),
                    wire.twisted_group,
                    far(&c.far),
                    c.half,
                )
            })
            .collect();
        assert_eq!(
            entries,
            [
                (
                    "BK".to_string(),
                    1.0,
                    Some("PWR A"),
                    None,
                    None,
                    "port:Car.a.pwr".to_string(),
                    HalfFit::Assigned,
                ),
                (
                    "BN".to_string(),
                    0.5,
                    Some("PWR B"),
                    Some("c"),
                    Some(0),
                    "port:Car.b.pwr".to_string(),
                    HalfFit::Assigned,
                ),
            ]
        );
        // The far side lists it from its end.
        let b = cavity(table(&tables, "Car.b", "x1", None), 1);
        assert_eq!(fars(b), ["port:Car.ecu.pwr"]);
    }

    #[test]
    fn a_ganged_port_is_listed_in_each_of_its_cavities_marked_as_ganged() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; bat: Ecu; wire black 2.5 [ecu.gnd, bat.gnd]; }}\n"
        ));
        let tables = PinTables::from(&design);
        let x1 = table(&tables, "Car.ecu", "x1", None);
        for (pin, other) in [(2, 3), (3, 2)] {
            let gnd = cavity(x1, pin);
            assert!(gnd.is_ganged());
            assert_eq!(gnd.ganged_with().collect::<Vec<_>>(), [Pin(other)]);
            assert_eq!(fars(gnd), ["port:Car.bat.gnd"]);
        }
        let pwr = cavity(x1, 1);
        assert!(!pwr.is_ganged());
        assert_eq!(pwr.ganged_with().count(), 0);
    }

    #[test]
    fn a_drain_on_a_pin_is_an_entry_of_its_own_with_its_other_end() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; node: Ecu; lamp: Ecu;\n\
             cable can \"CAN\" {{\n\
               wire yellow 0.5 [ecu.can, node.can];\n\
               shield \"SHLD\" [ecu.shld, node.shld];\n\
             }}\n\
             cable other \"Other\" {{\n\
               wire green 0.5 [ecu.aux, lamp.aux];\n\
               shield [lamp.shld];\n\
             }} }}\n"
        ));
        let tables = PinTables::from(&design);
        let drains = |instance: &str| -> Vec<(String, Option<String>)> {
            let shld = cavity(table(&tables, instance, "x1", None), 10);
            assert!(conductors(shld).is_empty(), "a drain is not a conductor");
            shld.entries
                .iter()
                .filter_map(|entry| match entry {
                    CavityEntry::Drain(drain) => Some((
                        format!(
                            "{}:{}",
                            drain.cable.name,
                            drain.shield.shield.label.as_deref().unwrap_or("-")
                        ),
                        drain.far.map(|end| end.to_string()),
                    )),
                    CavityEntry::Conductor(_) => None,
                })
                .collect()
        };
        assert_eq!(
            drains("Car.ecu"),
            [("can:SHLD".to_string(), Some("Car.node.shld".to_string()))]
        );
        assert_eq!(
            drains("Car.node"),
            [("can:SHLD".to_string(), Some("Car.ecu.shld".to_string()))]
        );
        assert_eq!(drains("Car.lamp"), [("other:-".to_string(), None)]);
    }

    #[test]
    fn a_conductor_to_a_splice_names_the_splice_and_what_its_net_joins() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; a: Ecu; bat: Ecu;\n\
             splice sp \"GND\"; splice sp2;\n\
             wire black 1   [ecu.gnd, sp];\n\
             wire black 0.5 [a.gnd, sp];\n\
             wire black 2.5 [sp, sp2];\n\
             wire black 2.5 [sp2, bat.gnd];\n\
             wire black 0.5 [ecu.sense, sp2]; }}\n"
        ));
        let tables = PinTables::from(&design);
        let gnd = cavity(table(&tables, "Car.ecu", "x1", None), 2);
        let [conductor] = conductors(gnd)[..] else {
            panic!("one conductor");
        };
        let FarEnd::Splice(splice) = &conductor.far else {
            panic!("a splice far end");
        };
        assert_eq!(splice.splice.splice.name.as_str(), "sp");
        assert_eq!(splice.splice.splice.label.as_deref(), Some("GND"));
        let beyond: Vec<(String, f64)> = splice
            .beyond
            .iter()
            .map(|b| (b.end.to_string(), b.wire.gauge))
            .collect();
        // Its own end is left out; the linked splice's ends, a
        // connectorless one among them, are in.
        assert_eq!(
            beyond,
            [
                ("Car.a.gnd".to_string(), 0.5),
                ("Car.bat.gnd".to_string(), 2.5),
                ("Car.ecu.sense".to_string(), 0.5),
            ]
        );
    }

    #[test]
    fn a_conductor_joined_through_a_boundary_lands_in_each_half_of_an_inline_undetermined() {
        // The car's wire runs from its inline into the pod, past `feed`. A
        // harness view draws the inline's other conductor, but no view can
        // draw one that ends on a port on no connector.
        let lib = format!(
            "{LIB}component Pod {{ pub port feed \"FEED\"; lamp: Ecu;\n\
             wire orange 2.5 [feed, lamp.pwr]; }}\n"
        );
        let design = checked(
            &lib,
            &format!(
                "{USES}use Pod from \"lib.wb\";\n{INLINE}component Car {{ ecu: Ecu; pod: Pod;\n\
                 inline ic {{ male: M2; female: F2; port sig \"SIG\" pin 1; }}\n\
                 wire green 0.5 [ecu.pwr, ic.sig];\n\
                 wire green 0.5 [ic.sig, pod.feed]; }}\n\
                 view harness \"ECU side\" {{ include ecu.x1 at (0, 0);\n\
                   include ic.female at (10, 0); }}\n"
            ),
        );
        let tables = PinTables::from(&design);
        let listed = |half: Half| -> Vec<(String, HalfFit)> {
            conductors(cavity(table(&tables, "Car.ic", "ic", Some(half)), 1))
                .iter()
                .map(|c| (far(&c.far), c.half))
                .collect()
        };
        let into_the_pod = ("port:Car.pod.lamp.pwr".to_string(), HalfFit::Undetermined);
        assert_eq!(
            listed(Half::Female),
            [
                ("port:Car.ecu.pwr".to_string(), HalfFit::Assigned),
                into_the_pod.clone()
            ]
        );
        assert_eq!(listed(Half::Male), [into_the_pod]);
        // From the lamp's side: the car's colour and gauge, and what the
        // pod declares instead.
        let pwr = cavity(table(&tables, "Car.pod.lamp", "x1", None), 1);
        let [lamp] = conductors(pwr)[..] else {
            panic!("one conductor");
        };
        assert_eq!(far(&lamp.far), "port:Car.ic.sig");
        assert_eq!(lamp.conductor.wire.gauge, 0.5);
        assert_eq!(lamp.owner.path, path("Car"));
        assert_eq!(lamp.differences.len(), 2);
    }

    #[test]
    fn excludes_tell_apart_the_halves_two_views_with_both_sides_draw() {
        // Each view includes both devices, so by its includes alone it would
        // draw all four conductors, into the half it shows.
        let car = |ecu_side: &str, pedal_side: &str| {
            design(&format!(
                "{USES}{INLINE}component Car {{ ecu: Ecu; pedal: Ecu;\n\
                 inline ic {{ male: M2; female: F2;\n\
                   port sig \"SIG\" pin 1; port ret \"RET\" pin 2; }}\n\
                 wire green 0.5 [ecu.pwr, ic.sig]; wire black 0.5 [ecu.can, ic.ret];\n\
                 wire green 0.5 [ic.sig, pedal.pwr]; wire black 0.5 [ic.ret, pedal.can]; }}\n\
                 view harness \"ECU side\" {{ include ecu.x1 at (0, 0);\n\
                   include ic.female at (15, 0); include pedal.x1 at (30, 0); {ecu_side} }}\n\
                 view harness \"Pedal side\" {{ include ecu.x1 at (0, 0);\n\
                   include ic.male at (15, 0); include pedal.x1 at (30, 0); {pedal_side} }}\n"
            ))
        };
        let listed = |design: &Design, half: Half| -> Vec<(String, HalfFit)> {
            let tables = PinTables::from(design);
            let table = table(&tables, "Car.ic", "ic", Some(half));
            [1, 2]
                .into_iter()
                .flat_map(|pin| conductors(cavity(table, pin)))
                .map(|c| (far(&c.far), c.half))
                .collect()
        };
        let excluding = car(
            "exclude pedal.pwr; exclude pedal.can;",
            "exclude ecu.pwr; exclude ecu.can;",
        );
        let assigned = |ends: [&str; 2]| ends.map(|end| (end.to_string(), HalfFit::Assigned));
        assert_eq!(
            listed(&excluding, Half::Female),
            assigned(["port:Car.ecu.pwr", "port:Car.ecu.can"])
        );
        assert_eq!(
            listed(&excluding, Half::Male),
            assigned(["port:Car.pedal.pwr", "port:Car.pedal.can"])
        );
        // Without them the views disagree, and nothing is assigned.
        let including = car("", "");
        for half in [Half::Male, Half::Female] {
            let all = listed(&including, half);
            assert_eq!(all.len(), 4);
            assert!(all.iter().all(|(_, fit)| *fit == HalfFit::Undetermined));
        }
    }

    #[test]
    fn a_boundary_port_on_the_owners_connector_lists_the_inside_and_the_outside() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; loom: Loom; wire red 1 [ecu.pwr, loom.out]; }}\n"
        ));
        let tables = PinTables::from(&design);
        let out = cavity(table(&tables, "Car.loom", "x9", None), 1);
        let entries: Vec<(String, String)> = conductors(out)
            .iter()
            .map(|c| (c.owner.path.to_string(), far(&c.far)))
            .collect();
        assert_eq!(
            entries,
            [
                ("Car".to_string(), "port:Car.ecu.pwr".to_string()),
                ("Car.loom".to_string(), "port:Car.loom.lamp.pwr".to_string()),
            ]
        );
    }

    const INLINE: &str = "connector_type M2 \"M 3p\" { layout grid { rows: 1; cols: 3; } }\n\
         connector_type F2 \"F 3p\" { }\n";

    #[test]
    fn an_inline_has_a_table_per_half_and_the_views_place_its_conductors() {
        let design = design(&format!(
            "{USES}{INLINE}component Car {{ ecu: Ecu; pedal: Ecu; lamp: Ecu; bcm: Ecu;\n\
               inline ic \"Branch\" {{ male: M2; female: F2;\n\
                 port sig \"SIG\" pin 1; port gnd \"GND\" pin 2; port drn \"DRN\" pin 3; }}\n\
               wire green 0.5 \"ECU SIG\"   [ecu.pwr, ic.sig];\n\
               cable can \"CAN\" {{ wire yellow 0.5 [ecu.can, bcm.can]; shield [ic.drn]; }}\n\
               wire green 0.5 \"PEDAL SIG\" [ic.sig, pedal.pwr];\n\
               wire black 0.5 \"LAMP GND\"  [ic.gnd, lamp.pwr];\n\
               wire black 0.5 \"BOTH GND\"  [ic.gnd, bcm.pwr];\n\
             }}\n\
             view harness \"ECU side\" {{ include ecu.x1 at (0, 0); include ic.female at (10, 0);\n\
               include bcm.x1 at (20, 0); }}\n\
             view harness \"Pedal side\" {{ include ic.male at (0, 0); include pedal.x1 at (10, 0); }}\n\
             view harness \"BCM\" {{ include ic.male at (0, 0); include bcm.x1 at (10, 0); }}\n"
        ));
        let tables = PinTables::from(&design);
        let halves: Vec<Option<Half>> = tables
            .into_iter()
            .filter(|t| t.instance.path == path("Car.ic"))
            .map(|t| t.half)
            .collect();
        assert_eq!(halves, [Some(Half::Male), Some(Half::Female)]);

        let listed = |half: Half, pin: u32| -> Vec<(Option<&str>, HalfFit)> {
            conductors(cavity(table(&tables, "Car.ic", "ic", Some(half)), pin))
                .iter()
                .map(|c| (c.conductor.wire.label.as_deref(), c.half))
                .collect()
        };
        // A view decides: each loom's conductor is in the half its view
        // includes.
        assert_eq!(
            listed(Half::Female, 1),
            [(Some("ECU SIG"), HalfFit::Assigned)]
        );
        assert_eq!(
            listed(Half::Male, 1),
            [(Some("PEDAL SIG"), HalfFit::Assigned)]
        );
        // No view draws the lamp's, and two views draw the BCM's, one into
        // each half: both are listed under each half, flagged.
        let undecided = [
            (Some("LAMP GND"), HalfFit::Undetermined),
            (Some("BOTH GND"), HalfFit::Undetermined),
        ];
        assert_eq!(listed(Half::Male, 2), undecided);
        assert_eq!(listed(Half::Female, 2), undecided);
        // Each half's table takes its own housing's layout.
        let pins = |half| -> Vec<u32> {
            table(&tables, "Car.ic", "ic", Some(half))
                .cavities
                .iter()
                .map(|c| c.pin.0)
                .collect()
        };
        assert_eq!(pins(Half::Male), [1, 2, 3]);
        assert_eq!(pins(Half::Female), [1, 2, 3]);
        // A drain is placed like a conductor: the main view draws its cable
        // and includes the female half; the BCM view does not draw the
        // cable.
        let drains = |half| -> Vec<HalfFit> {
            cavity(table(&tables, "Car.ic", "ic", Some(half)), 3)
                .entries
                .iter()
                .map(CavityEntry::half)
                .collect()
        };
        assert_eq!(drains(Half::Female), [HalfFit::Assigned]);
        assert_eq!(drains(Half::Male), []);
    }

    #[test]
    fn a_conductor_into_a_port_without_a_pin_is_listed_under_the_unpinned_ports() {
        let design = design(
            "use Dev from \"lib.wb\";\n\
             component Car { ecu: Dev; lamp: Dev; wire red 0.5 [ecu.a, lamp.a]; }\n",
        );
        let tables = PinTables::from(&design);
        for (instance, other) in [("Car.ecu", "Car.lamp"), ("Car.lamp", "Car.ecu")] {
            let x1 = table(&tables, instance, "x1", None);
            let cavities: Vec<(u32, usize)> = x1
                .cavities
                .iter()
                .map(|c| (c.pin.0, c.entries.len()))
                .collect();
            assert_eq!(cavities, [(2, 0)]);
            let unpinned: Vec<(&str, Vec<String>)> = x1
                .unpinned
                .iter()
                .map(|u| {
                    let fars = u
                        .entries
                        .iter()
                        .map(|entry| match entry {
                            CavityEntry::Conductor(c) => far(&c.far),
                            CavityEntry::Drain(_) => "drain".to_string(),
                        })
                        .collect();
                    (u.port.label.as_str(), fars)
                })
                .collect();
            // Every pinless port is listed, in source order, used or not.
            assert_eq!(
                unpinned,
                [("A", vec![format!("port:{other}.a")]), ("C", Vec::new()),]
            );
        }
    }

    #[test]
    fn a_tables_housing_is_its_connector_type_or_its_inline_halfs() {
        let design = design(&format!(
            "{USES}{INLINE}connector_type Box \"Box 2p\" {{ part: \"BX-2\"; }}\n\
             component Car {{ ecu: Ecu; pedal: Ecu;\n\
               connector j1: Box {{ port a \"A\" pin 1; }}\n\
               inline ic \"Branch\" {{ male: M2; female: F2; port sig \"SIG\" pin 1; }}\n\
               wire green 0.5 [ecu.pwr, ic.sig];\n\
               wire green 0.5 [ic.sig, pedal.pwr];\n\
             }}\n"
        ));
        let tables = PinTables::from(&design);
        let housing = |instance: &str, connector: &str, half| {
            let housing = table(&tables, instance, connector, half).housing();
            (
                housing.type_name.map(|t| t.as_str().to_string()),
                housing.description.map(str::to_string),
                housing.part().map(str::to_string),
            )
        };
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            housing("Car", "j1", None),
            (some("Box"), some("Box 2p"), some("BX-2"))
        );
        assert_eq!(
            housing("Car.ecu", "x1", None),
            (None, some("ECU 10p"), None)
        );
        assert_eq!(
            housing("Car.ic", "ic", Some(Half::Male)),
            (some("M2"), some("M 3p"), None)
        );
        assert_eq!(
            housing("Car.ic", "ic", Some(Half::Female)),
            (some("F2"), some("F 3p"), None)
        );
    }

    #[test]
    fn an_inline_with_one_half_keeps_a_table_for_the_other_and_assigns_only_what_a_view_draws() {
        let design = design(&format!(
            "{USES}{INLINE}component Car {{ ecu: Ecu; lamp: Ecu;\n\
               inline ic \"Branch\" {{ male: M2; port a \"A\" pin 1; port b \"B\" pin 2; }}\n\
               wire green 0.5 \"E-A\" [ecu.pwr, ic.a];\n\
               wire green 0.5 \"L-A\" [ic.a, lamp.pwr];\n\
             }}\n\
             view harness \"ECU side\" {{ include ecu.x1 at (0, 0); include ic.male at (10, 0); }}\n"
        ));
        let tables = PinTables::from(&design);
        // Each table's half, whether it is declared, housing type and pins.
        type Shape<'a> = (Option<Half>, bool, Option<&'a str>, Vec<u32>);
        let ic: Vec<Shape> = tables
            .into_iter()
            .filter(|t| t.instance.path == path("Car.ic"))
            .map(|t| {
                let housing = t.housing();
                (
                    t.half,
                    t.is_declared(),
                    housing.type_name.map(|name| name.as_str()),
                    t.cavities.iter().map(|c| c.pin.0).collect(),
                )
            })
            .collect();
        // A mated pair has two halves: the undeclared one is a table of no
        // housing type, its cavities the inline's pins.
        assert_eq!(
            ic,
            [
                (Some(Half::Male), true, Some("M2"), vec![1, 2, 3]),
                (Some(Half::Female), false, None, vec![1, 2]),
            ]
        );
        let female = table(&tables, "Car.ic", "ic", Some(Half::Female));
        assert_eq!(female.housing().description, Some("Branch"));

        let listed = |half: Half| -> Vec<(Option<&str>, HalfFit)> {
            conductors(cavity(table(&tables, "Car.ic", "ic", Some(half)), 1))
                .iter()
                .map(|c| (c.conductor.wire.label.as_deref(), c.half))
                .collect()
        };
        // The view draws E-A into the male half; no view draws L-A, so it
        // may be in either: it is not assigned to the declared half.
        assert_eq!(
            listed(Half::Male),
            [
                (Some("E-A"), HalfFit::Assigned),
                (Some("L-A"), HalfFit::Undetermined),
            ]
        );
        assert_eq!(listed(Half::Female), [(Some("L-A"), HalfFit::Undetermined)]);
    }

    #[test]
    fn an_inline_with_no_halves_has_two_undeclared_tables_of_undetermined_conductors() {
        let design = design(&format!(
            "{USES}component Car {{ ecu: Ecu; pedal: Ecu;\n\
               inline ic \"Branch\" {{ port sig \"SIG\" pin 1; }}\n\
               wire green 0.5 [ecu.pwr, ic.sig];\n\
               wire green 0.5 [ic.sig, pedal.pwr];\n\
             }}\n"
        ));
        let tables = PinTables::from(&design);
        let ic: Vec<&PinTable> = tables
            .into_iter()
            .filter(|t| t.instance.path == path("Car.ic"))
            .collect();
        let halves: Vec<(Option<Half>, bool)> =
            ic.iter().map(|t| (t.half, t.is_declared())).collect();
        assert_eq!(
            halves,
            [(Some(Half::Male), false), (Some(Half::Female), false)]
        );
        for table in ic {
            let sig = cavity(table, 1);
            assert_eq!(fars(sig), ["port:Car.ecu.pwr", "port:Car.pedal.pwr"]);
            assert!(
                conductors(sig)
                    .iter()
                    .all(|c| c.half == HalfFit::Undetermined)
            );
        }
        // An ordinary connector's table is declared, its entries assigned.
        let x1 = table(&tables, "Car.ecu", "x1", None);
        assert!(x1.is_declared());
        assert!(
            conductors(cavity(x1, 1))
                .iter()
                .all(|c| c.half == HalfFit::Assigned)
        );
    }
}
