//! End-to-end check of the `boundary_wires_project` fixture: a wire a
//! component continues from its own connectorless port is one conductor
//! with the wire that reaches the port from outside, in the wire list, the
//! pin tables and the bill of materials alike, and what cannot be joined
//! without a guess is left as declared and flagged.

use std::path::Path;

use wirebug::check_project;
use wirebug::dsl::ir::Design;
use wirebug::export::{Bom, CavityEntry, FarEnd, Line, PinTables, Row, RowKind, WireList};

fn checked_design() -> Design {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/boundary_wires_project");
    let report = check_project(Some(&root));
    assert!(
        report.problems.is_empty(),
        "fixture should check clean: {:?}",
        report.problems
    );
    report.design.expect("a design")
}

/// A conductor row as `owner: from -> to`, and the length it adds.
fn line(row: &Row<'_>) -> String {
    let [from, to] = row.ends() else {
        panic!("a conductor has two ends");
    };
    let length = row
        .length
        .copper()
        .map_or(String::new(), |length| format!(" {}m", length.metres()));
    format!("{}: {from} -> {to}{length}", row.owner.path)
}

#[test]
fn a_conductor_through_boundaries_is_one_row_between_its_real_ends() {
    let design = checked_design();
    let list = WireList::from(&design);
    let rows: Vec<String> = list.rows().iter().map(line).collect();
    assert_eq!(
        rows,
        [
            "Vehicle: Vehicle.ecu.lamp_l -> Vehicle.left.pod.lamp.pos 2m",
            "Vehicle: Vehicle.ecu.lamp_r -> Vehicle.right.pod.lamp.pos 3m",
            "Vehicle: Vehicle.fuses.f_fan.out -> Vehicle.fan.pos 1m",
            // Through the bulkhead: the lengths on either side of it.
            "Vehicle: Vehicle.ecu.hvil_out -> Vehicle.node.ecu.hvil_out 2m",
            // Two wires at the fuse box's `accessory`.
            "Vehicle: Vehicle.fuses.accessory -> Vehicle.ecu.pwr",
            "Vehicle: Vehicle.fuses.accessory -> Vehicle.node.ecu.pwr",
            // The CAN cable's, 4 m each.
            "Vehicle: Vehicle.ecu.can_h -> Vehicle.node.ecu.can_h 4m",
            "Vehicle: Vehicle.ecu.can_l -> Vehicle.node.ecu.can_l 4m",
            "Vehicle: Vehicle.ecu.gnd -> Vehicle.sp_gnd",
            "Vehicle: Vehicle.fan.neg -> Vehicle.sp_gnd",
            "Vehicle: Vehicle.node.sp_box -> Vehicle.sp_gnd",
            "Vehicle.fuses: Vehicle.fuses.f_acc.out -> Vehicle.fuses.accessory",
            "Vehicle.fuses: Vehicle.fuses.f_spare.out -> Vehicle.fuses.spare",
            "Vehicle.node: Vehicle.node.sp_box -> Vehicle.node.ecu.gnd",
            "Vehicle.node: Vehicle.node.sp_box -> Vehicle.node.lamp.pos",
        ]
    );
}

#[test]
fn a_joined_row_names_its_declarations_and_the_ports_it_passes() {
    let design = checked_design();
    let list = WireList::from(&design);
    let RowKind::Conductor(interlock) = &list.rows()[3].kind else {
        panic!("a conductor");
    };
    let through: Vec<String> = interlock
        .through
        .iter()
        .map(|at| format!("{}.{}", at.instance.path, at.port.name))
        .collect();
    assert_eq!(
        through,
        [
            "Vehicle.bulkhead.engine",
            "Vehicle.bulkhead.cabin",
            "Vehicle.node.hvil"
        ]
    );
    let owners: Vec<(String, bool)> = interlock
        .declarations
        .iter()
        .map(|declared| (declared.owner.path.to_string(), declared.continuation))
        .collect();
    assert_eq!(
        owners,
        [
            ("Vehicle".to_string(), false),
            ("Vehicle.bulkhead".to_string(), true),
            ("Vehicle".to_string(), false),
            ("Vehicle.node".to_string(), true),
        ]
    );
}

#[test]
fn the_pin_tables_reach_the_real_termination_from_both_sides() {
    let design = checked_design();
    let tables = PinTables::from(&design);
    let far = |instance: &str, pin: u32| -> String {
        let cavity = tables
            .tables()
            .iter()
            .find(|table| table.instance.path.to_string() == instance)
            .and_then(|table| table.cavities.iter().find(|cavity| cavity.pin.0 == pin))
            .unwrap_or_else(|| panic!("{instance} pin {pin}"));
        let [CavityEntry::Conductor(conductor)] = &cavity.entries[..] else {
            panic!("one conductor in {instance} pin {pin}");
        };
        match &conductor.far {
            FarEnd::Port(at) => format!("{}.{}", at.instance.path, at.port.name),
            FarEnd::Boundary(at) => format!("boundary {}.{}", at.instance.path, at.port.name),
            FarEnd::Splice(splice) => {
                let beyond: Vec<String> = splice.beyond.iter().map(|b| b.end.to_string()).collect();
                format!("{} ({})", splice.splice.splice.name, beyond.join(", "))
            }
            FarEnd::Unresolved(end) => panic!("unresolved: {end}"),
        }
    };
    assert_eq!(far("Vehicle.ecu", 5), "Vehicle.left.pod.lamp.pos");
    assert_eq!(far("Vehicle.left.pod.lamp", 1), "Vehicle.ecu.lamp_l");
    assert_eq!(far("Vehicle.right.pod.lamp", 1), "Vehicle.ecu.lamp_r");
    assert_eq!(far("Vehicle.node.ecu", 7), "Vehicle.ecu.hvil_out");
    assert_eq!(
        far("Vehicle.fuses.f_acc", 2),
        "boundary Vehicle.fuses.accessory"
    );
    // The two splices are one net, seen from either component.
    assert_eq!(
        far("Vehicle.ecu", 2),
        "sp_gnd (Vehicle.fan.neg, Vehicle.node.ecu.gnd, Vehicle.node.lamp.pos)"
    );
    assert_eq!(
        far("Vehicle.node.lamp", 1),
        "sp_box (Vehicle.node.ecu.gnd, Vehicle.ecu.gnd, Vehicle.fan.neg)"
    );
}

#[test]
fn the_bill_of_materials_counts_each_conductor_once_and_flags_what_to_look_at() {
    let design = checked_design();
    let bom = Bom::from(&design);
    let wires: Vec<_> = bom
        .lines()
        .iter()
        .filter_map(|line| match line {
            Line::Wire(wire) => Some((
                format!("{} {}", wire.color.code(), wire.gauge),
                wire.rows.len(),
                wire.length().length.map(|length| length.metres()),
                wire.boundary(),
                wire.differing(),
            )),
            _ => None,
        })
        .collect();
    // The CAN cable's conductors go on as loose wire inside the node box:
    // they come with the cable, so no white wire is listed.
    assert_eq!(
        wires,
        [
            // Each pod declares 20 cm inside a conductor of 2 m or 3 m.
            ("YE 0.75".to_string(), 2, Some(5.0), 0, 2),
            // Declared as 4 mm² inside the fuse box.
            ("RD 2.5".to_string(), 1, Some(1.0), 0, 1),
            ("VT 0.5".to_string(), 1, Some(2.0), 0, 0),
            ("RD 1".to_string(), 4, None, 2, 0),
            ("BK 1".to_string(), 5, None, 0, 0),
        ]
    );
}

#[test]
fn a_cable_counts_its_conductors_a_different_wire_carries_on() {
    let design = checked_design();
    let bom = Bom::from(&design);
    let cables: Vec<_> = bom
        .lines()
        .iter()
        .filter_map(|line| match line {
            Line::Cable(cable) => Some((
                cable.cables.len(),
                cable.conductors.len(),
                cable.differing(),
            )),
            _ => None,
        })
        .collect();
    // CAN L goes on as 0.35 mm² inside the node box, CAN H as it was.
    assert_eq!(cables, [(1, 2, 1)]);
}
