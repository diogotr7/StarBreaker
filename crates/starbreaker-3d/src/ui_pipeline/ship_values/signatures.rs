//! At-rest emissions header (IR / EM / CS) of the power MFD.
//!
//! The header reads `vehicle/signaturesystem/signatures/[000i]/{emitted,ambient}`
//! through clone namespaces IR=[0000], EM=[0001], CS=[0002].
//!
//! - CS comes from the vehicle's
//!   `Components[SSCSignatureSystemParams].radarProperties.crossSectionParams`:
//!   a `SSCSignatureSystemManualCrossSectionParams.crossSection` (one area per
//!   axis); the header shows the largest axis (Apollo Medivac 25730 → capture
//!   "25.7K", Clipper 18692 → capture "18.6K"). Other cross-section kinds (SDF,
//!   actor) are computed by the engine from geometry, so no value is written.
//! - IR / EM are NOT derived: the game data holds only per-item nominal
//!   signatures (`ItemResourceComponentParams.states[].signatureParams`); the
//!   shown value is the engine's live resource-network output, whose formula is
//!   not decoded. The values below are the Clipper's reference-verified at-rest
//!   pins, flagged in `crates/starbreaker-ui/docs/ui-fallback-register.md`.
//!
//! [`signature_paths`] builds the binding overrides; [`manual_cross_section`] is
//! the pure CS rule.

use std::collections::HashMap;

use serde_json::Value as Json;
use starbreaker_ui::canvas::Value as UiValue;

use super::component;

/// FLAGGED hard-coding (ui-fallback-register.md): the Clipper's at-rest
/// (IR emitted, IR ambient) and EM emitted from its Screen_Left_Lower_RTT
/// capture. Every other ship shows these until the live formula is decoded
/// (WOR-2296).
const IR_EMITTED_PIN: f64 = 3500.0;
const IR_AMBIENT_PIN: f64 = 294.1;
const EM_EMITTED_PIN: f64 = 14900.0;

/// The largest axis of the vehicle's manual cross-section, or `None` when the
/// vehicle has no manual cross-section (the engine computes it at runtime).
pub(crate) fn manual_cross_section(vehicle_json: &Json) -> Option<f64> {
    let params = component(vehicle_json, "SSCSignatureSystemParams")?
        .get("radarProperties")?
        .get("crossSectionParams")?;
    if params.get("_Type_")?.as_str()? != "SSCSignatureSystemManualCrossSectionParams" {
        return None;
    }
    let cs = params.get("crossSection")?;
    ["x", "y", "z"]
        .iter()
        .map(|axis| cs.get(*axis).and_then(Json::as_f64))
        .collect::<Option<Vec<f64>>>()?
        .into_iter()
        .reduce(f64::max)
}

/// The emissions header binding overrides for one vehicle.
pub(crate) fn signature_paths(vehicle_json: &Json) -> HashMap<String, UiValue> {
    let path = |i: u32, field: &str| format!("vehicle/signaturesystem/signatures/[{i:04}]/{field}");
    let mut paths = HashMap::new();
    paths.insert(path(0, "emitted"), UiValue::Float(IR_EMITTED_PIN));
    paths.insert(path(0, "ambient"), UiValue::Float(IR_AMBIENT_PIN));
    paths.insert(path(1, "emitted"), UiValue::Float(EM_EMITTED_PIN));
    paths.insert(path(1, "ambient"), UiValue::Float(0.0));
    if let Some(cs) = manual_cross_section(vehicle_json) {
        paths.insert(path(2, "emitted"), UiValue::Float(cs));
        paths.insert(path(2, "ambient"), UiValue::Float(0.0));
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vehicle(cross_section: Json) -> Json {
        json!({ "Components": [{
            "_Type_": "SSCSignatureSystemParams",
            "radarProperties": { "crossSectionParams": cross_section }
        }]})
    }

    #[test]
    fn cs_is_the_largest_manual_axis() {
        let v = vehicle(json!({
            "_Type_": "SSCSignatureSystemManualCrossSectionParams",
            "crossSection": { "x": 11328.0, "y": 4032.0, "z": 25730.0 }
        }));
        assert_eq!(manual_cross_section(&v), Some(25730.0));
        assert_eq!(
            signature_paths(&v).get("vehicle/signaturesystem/signatures/[0002]/emitted"),
            Some(&UiValue::Float(25730.0))
        );
    }

    #[test]
    fn engine_computed_cross_section_writes_no_cs() {
        let v = vehicle(json!({ "_Type_": "SSCSignatureSystemSDFCrossSectionParams" }));
        assert_eq!(manual_cross_section(&v), None);
        assert!(!signature_paths(&v).contains_key("vehicle/signaturesystem/signatures/[0002]/emitted"));
    }

    /// Live data: CS comes from each vehicle's own record (WOR-2242).
    #[test]
    fn live_cs_comes_from_the_vehicle_record() {
        use starbreaker_datacore::Database;
        use starbreaker_p4k::MappedP4k;
        let Ok(found) = starbreaker_common::discover::find_p4k() else {
            eprintln!("skipping: no Data.p4k installed");
            return;
        };
        let p4k = MappedP4k::open(found.path).unwrap();
        let bytes = p4k
            .read_file(r"Data\Game2.dcb")
            .or_else(|_| p4k.read_file(r"Data\Game.dcb"))
            .unwrap();
        let db = Database::from_bytes(&bytes).unwrap();
        let cs = |name: &str| {
            super::super::UiShipData::derive(&db, name)
                .derived_values
                .and_then(|v| v.get("vehicle/signaturesystem/signatures/[0002]/emitted").cloned())
        };
        assert_eq!(cs("RSI_Apollo_Medivac"), Some(UiValue::Float(25730.0)));
        assert_eq!(cs("EntityClassDefinition.DRAK_Clipper"), Some(UiValue::Float(18692.0)));
    }
}
