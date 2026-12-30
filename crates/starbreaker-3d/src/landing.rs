//! The vehicle's landed attitude, gear controls and springs for decomposed exports.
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
    let system = field(params, "landingSystem");
    let gears: Vec<Json> = system.and_then(|system| field(system, "gears"))
        .and_then(|gears| if let Value::Array(items) = gears { Some(items.as_slice()) } else { None })
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(index, gear)| gear_json(index, gear))
        .collect();
    json!({
        "rotation_offset_deg": xyz(field(params, "landingRotationOffset")),
        "offset": xyz(field(params, "landingOffset")),
        "gears": gears,
        "fragment": text(system.and_then(|s| field(s, "fragment"))),
        "deploy_tag": text(system.and_then(|s| field(s, "fragmentDeploy"))),
        "retract_tag": text(system.and_then(|s| field(s, "fragmentRetract"))),
        "compress_tag": text(system.and_then(|s| field(s, "fragmentCompress"))),
    })
}

fn gear_json(index: usize, gear: &Value) -> Json {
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
    let geometry = field(gear, "geometry");
    let path = geometry.and_then(|value| field(value, "path").or_else(|| {
        field(field(field(value, "Geometry")?, "Geometry")?, "path")
    }));
    let path = text(path);
    let kind = if matches!(gear, Value::Null) {
        "unused"
    } else if path.is_null() {
        "none"
    } else {
        "external"
    };
    json!({
        "index": index,
        "authored_geometry_path": path,
        "attachment_kind": kind,
        "bone": text(field(gear, "bone")),
        "scope_context": text(field(gear, "scopeContext")),
        "vehicle_scope_context": text(field(gear, "vehicleScopeContext")),
        "always_visible": match field(gear, "alwaysVisible") {
            Some(Value::Bool(value)) => Some(*value),
            _ => None,
        },
        "spring": spring,
    })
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
