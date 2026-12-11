//! The vehicle's landed attitude and landing-gear springs for decomposed exports.
//! DataCore `VehicleComponentParams` carries `landingRotationOffset` (Ang3, degrees), `landingOffset` (Vec3,
//! metres) and `landingSystem` -> `VehicleLandingGearSystem.gears[]`. [`query_landing`] reads them and
//! [`landing_json`] emits `scene.json` `root_entity.landing`; `landing.state_sequences` (the states that
//! follow the gear and the clips they play) comes from `landing_states`. Contract:
//! docs/decomposed-export-contract.md.
use serde_json::{Value as Json, json};
use starbreaker_datacore::database::Database;
use starbreaker_datacore::query::value::Value;
use starbreaker_datacore::types::Record;

/// `root_entity.landing` for a vehicle record; `None` when the record has no `VehicleComponentParams`.
pub(crate) fn query_landing(db: &Database, record: &Record) -> Option<Json> {
    let compiled = db.compile_path::<Value>(record.struct_id(), "Components[VehicleComponentParams]").ok()?;
    let params = db.query_single::<Value>(&compiled, record).ok().flatten()?;
    let mut landing = landing_json(&params);
    landing["state_sequences"] = json!(crate::landing_states::query_state_sequences(db, record));
    Some(landing)
}

/// The landing fields of one `VehicleComponentParams` value. A vehicle with no `landingSystem` has no gears.
pub(crate) fn landing_json(params: &Value) -> Json {
    let gears: Vec<Json> = field(params, "landingSystem")
        .and_then(|system| field(system, "gears"))
        .and_then(|gears| if let Value::Array(items) = gears { Some(items.as_slice()) } else { None })
        .unwrap_or_default()
        .iter()
        .map(gear_json)
        .collect();
    json!({
        "rotation_offset_deg": xyz(field(params, "landingRotationOffset")),
        "offset": xyz(field(params, "landingOffset")),
        "gears": gears,
    })
}

fn gear_json(gear: &Value) -> Json {
    let spring = field(gear, "spring").filter(|s| !matches!(s, Value::Null)).map(|s| {
        json!({
            "bone": text(field(s, "springBone")),
            "follow_bone_animation": matches!(field(s, "followBoneAnimation"), Some(Value::Bool(true))),
            "length_target": number(field(s, "lengthTarget")),
            "length_min": number(field(s, "lengthMin")),
            "length_max": number(field(s, "lengthMax")),
            "offset": xyz(field(s, "offset")),
            "rotational_offset_deg": xyz(field(s, "rotationalOffset")),
        })
    });
    json!({"bone": text(field(gear, "bone")), "spring": spring})
}

fn field<'v, 'a>(value: &'v Value<'a>, name: &str) -> Option<&'v Value<'a>> {
    match value {
        Value::Object { fields, .. } => fields.iter().find(|(k, _)| *k == name).map(|(_, v)| v),
        _ => None,
    }
}

/// An Ang3 / Vec3 as `[x, y, z]`; `null` when the struct is absent.
fn xyz(value: Option<&Value>) -> Json {
    match value {
        Some(v @ Value::Object { .. }) => json!([number(field(v, "x")), number(field(v, "y")), number(field(v, "z"))]),
        _ => Json::Null,
    }
}

fn number(value: Option<&Value>) -> Json {
    match value {
        Some(Value::Float(f)) => json!(f),
        Some(Value::Double(f)) => json!(f),
        _ => Json::Null,
    }
}

/// A string field; an empty string (DataCore's "unset") is `null`.
fn text(value: Option<&Value>) -> Json {
    match value {
        Some(Value::String(s)) if !s.is_empty() => json!(s),
        _ => Json::Null,
    }
}

#[cfg(test)]
#[path = "landing_tests.rs"]
mod tests;
