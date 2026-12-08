//! The binding table of the opt-in two-lobe prototype for the old `Hair`
//! family's single-pass cap (`%HAIR_CAP`, lighting type `hair_lobes`).
//!
//! [`hair_prototype_table`] reads the checked-in `data/Hair.prototype.json`
//! (format rules only, no runtime state) and adds the supplied lab state
//! ([`lab_state`]): the scene and instance values that the cap pass reads and
//! that neither the game data nor an engine rule gives. The owner supplied
//! them as test inputs for the prototype (WOR-1069, WOR-1105). They are not
//! defaults: [`super::tables`] does not have this table, no export route,
//! scene record or checked-in table carries them, and only the explicit
//! prototype option of an export calls this builder.

use super::Table;

/// Where each lab value comes from. Every lab value of the table names it.
pub const LAB_PROVENANCE: &str =
    "supplied lab input (owner decisions WOR-1069, WOR-1105): not game data, not an engine rule";

/// The supplied lab state, by leaf name of the cap pass.
#[derive(Debug, Clone, PartialEq)]
pub struct LabState {
    /// View values: the atmosphere between the surface and the camera.
    pub view_constants: Vec<(&'static str, f32, &'static str)>,
    /// Float values of the instance.
    pub instance_floats: Vec<(&'static str, f32)>,
    /// Words of the instance, with what each one stands for.
    pub instance_words: Vec<(&'static str, u32, &'static str)>,
}

/// The lab state of the prototype (WOR-1069: instance opacity 1; WOR-1105:
/// no atmosphere, in-scatter 0 and out-scatter 1).
pub fn lab_state() -> LabState {
    const IN: &str = "in-scatter 0: no light that the atmosphere adds between the surface and the camera";
    const OUT: &str = "out-scatter 1: no light that the atmosphere takes out between the surface and the camera";
    let scatter = |axis: &'static [&'static str; 2]| [(axis[0], 0.0, IN), (axis[1], 1.0, OUT)];
    let view_constants = [
        &["ScatteringQueryResults.0[*].inscatterPtoV.x", "ScatteringQueryResults.0[*].outscatterPtoV.x"],
        &["ScatteringQueryResults.0[*].inscatterPtoV.y", "ScatteringQueryResults.0[*].outscatterPtoV.y"],
        &["ScatteringQueryResults.0[*].inscatterPtoV.z", "ScatteringQueryResults.0[*].outscatterPtoV.z"],
    ]
    .into_iter()
    .flat_map(scatter)
    .collect();
    LabState {
        view_constants,
        instance_floats: vec![("cbInstanceBuffer.InstanceBuffer[*].forwardInstData.opacity", 1.0)],
        instance_words: Vec::new(),
    }
}

/// The prototype table: the checked-in format rules with the lab state.
pub fn hair_prototype_table() -> Result<Table, String> {
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../../data/Hair.prototype.json")).map_err(|e| e.to_string())?;
    let object = json.as_object_mut().ok_or("the prototype table is not a JSON object")?;
    let lab = lab_state();
    let mut view = serde_json::Map::new();
    for (leaf, value, meaning) in &lab.view_constants {
        // A view constant's note starts with "assumed" (`Table::parse`).
        let note = format!("assumed: {LAB_PROVENANCE}. {meaning}.");
        view.insert((*leaf).to_owned(), serde_json::json!({"value": value, "assumed": note}));
    }
    let floats: serde_json::Map<_, _> =
        lab.instance_floats.iter().map(|(leaf, value)| ((*leaf).to_owned(), serde_json::json!(value))).collect();
    let words: serde_json::Map<_, _> =
        lab.instance_words.iter().map(|(leaf, word, _)| ((*leaf).to_owned(), serde_json::json!({"word": word}))).collect();
    for (key, value) in [("view_constants", view), ("instance_floats", floats), ("instance_words", words)] {
        if object.insert(key.to_owned(), serde_json::Value::Object(value)).is_some() {
            return Err(format!("the checked-in prototype table has {key}: the lab state is supplied in code only"));
        }
    }
    Table::parse(&json.to_string())
}
