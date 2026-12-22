//! What the wires joined into one conductor declare differently, as the
//! wire list and the pin tables write it.

use serde::Serialize;

use crate::export::{DeclaredValue, Difference};

/// One value a joined wire declares and the row does not say.
#[derive(Debug, Serialize)]
pub(super) struct DifferenceRecord {
    /// The instance whose body declares the wire.
    owner: String,
    /// The wire list's column the value would be in.
    column: &'static str,
    /// The value, as that column writes it.
    value: String,
}

impl DifferenceRecord {
    pub(super) fn all(differences: &[Difference<'_>]) -> Vec<Self> {
        differences.iter().map(Self::from).collect()
    }
}

impl From<&Difference<'_>> for DifferenceRecord {
    fn from(difference: &Difference<'_>) -> Self {
        let (column, value) = match difference.value {
            DeclaredValue::Label(label) => ("label", label.to_string()),
            DeclaredValue::Color(color) => ("color", color.to_string()),
            DeclaredValue::Gauge(gauge) => ("gauge_mm2", gauge.to_string()),
            DeclaredValue::Type(wire_type) => ("type", wire_type.to_string()),
            DeclaredValue::Part(part) => ("part", part.to_string()),
            DeclaredValue::Length(length) => ("length_m", length.metres().to_string()),
            DeclaredValue::RailLength(length) => ("rail_length_m", length.metres().to_string()),
        };
        Self {
            owner: difference.owner.path.to_string(),
            column,
            value,
        }
    }
}

/// `differences` as one CSV field: `Vehicle.fuses gauge_mm2=4`, separated
/// by `;`.
pub(super) fn list(differences: &[DifferenceRecord]) -> String {
    differences
        .iter()
        .map(|d| format!("{} {}={}", d.owner, d.column, d.value))
        .collect::<Vec<_>>()
        .join(";")
}
