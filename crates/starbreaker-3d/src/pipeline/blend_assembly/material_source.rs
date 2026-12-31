//! What a finished material is made from: the record of its slot in the material sidecar
//! ([`Translation`], [`About`]), or the one material of a hologram card ([`CardSource`]).

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use starbreaker_blend::IdPropValue;
use starbreaker_nodes::{
    card_refusal, compatibility_class, to_python_json, uses_instance_wear, DecalSurface, MaterialControls, MaterialInputs, Palette, TextureSlot,
};
use starbreaker_shadergraph::ShaderGraph;

use super::decal_rules::decal_surface;
use super::material_template::{culls_back, has_feature, is_active, template, Template};
use super::package_files::{text, Package, Sidecar};

/// The custom property with the mark of the exporter: `exporter:<WRITER_VERSION>`.
pub(super) const WRITER: &str = "starbreaker_material_writer";
/// The version of this writer, on each material and on the package root (`handoff.rs`). For the add-on a file
/// of an older version is an old export (`MATERIAL_WRITER_VERSION` in `runtime/material_handoff.py`).
pub(super) const WRITER_VERSION: u32 = 1;
/// The scene's wear slider when the add-on opens the file.
const DEFAULT_WEAR: f64 = 0.0;
/// What the material was made from (`PROP_MATERIAL_IDENTITY` in the add-on).
pub(super) const IDENTITY: &str = "starbreaker_material_identity";
/// How the material is built (`PROP_MATERIAL_SOURCE`), and from which variant (`PROP_TRANSLATED_VARIANT`).
pub(super) const SOURCE: &str = "starbreaker_material_source";
pub(super) const VARIANT: &str = "starbreaker_translated_variant";

/// The sidecar and the graph of a card material that the exporter can write.
pub(super) struct CardSource {
    pub(super) sidecar: Sidecar,
    pub(super) template: Template,
    pub(super) graph: ShaderGraph,
}

impl CardSource {
    pub(super) fn read(package: &Package, path: &str) -> Result<Self, String> {
        let sidecar = package.files.sidecar(path).ok_or("the sidecar of the card is not in the export")?;
        let record = one_record(&sidecar)?;
        let template = template(record).ok_or("NoDraw: the material of the card")?;
        if template.casts_no_shadow {
            return Err("decal: the material of the card".into());
        }
        if record.contains_key("missing_data") {
            return Err("missing data: the record of the card".into());
        }
        let translation = Translation::read(package, record, None, None)?;
        let graph = package.graph(translation.variant)?;
        if translation.textures.values().any(Option::is_none) {
            return Err("screen: a texture of the card is the UI of the object".into());
        }
        match card_refusal(&graph).or_else(|| translation.inputs(None).missing(&graph)) {
            Some(reason) => Err(reason),
            None => Ok(Self { sidecar, template, graph }),
        }
    }

    pub(super) fn record(&self) -> Result<&Map<String, Value>, String> {
        one_record(&self.sidecar)
    }
}

/// The card is one surface: a material set gives no rule to pick one.
fn one_record(sidecar: &Sidecar) -> Result<&Map<String, Value>, String> {
    match &*sidecar.records {
        [record] => Ok(record),
        records => Err(format!("the sidecar of the card has {} materials", records.len())),
    }
}

/// The `record_key` of [`unlisted_record`].
const NO_RECORD_KEY: &str = "no_record";

/// The record of a slot whose ID the sidecar does not have: its
/// `.mtl` hides it, so the surface is not drawn. `name`: the submaterial with that ID in the paint of the export, or nothing.
pub(super) fn unlisted_record(source_id: u32, name: &str) -> Map<String, Value> {
    let fields = [
        ("index", source_id.into()), ("submaterial_name", name.into()), ("record_key", NO_RECORD_KEY.into()),
        ("shader", "NoDraw".into()), ("shader_family", "NoDraw".into()),
    ];
    fields.into_iter().map(|(field, value): (&str, Value)| (field.to_string(), value)).collect()
}

/// The material name of an [`unlisted_record`] (`_derived_material_name`).
pub(super) fn unlisted_name(sidecar: &str, record: &Map<String, Value>) -> String {
    let file = sidecar.rsplit('/').next().unwrap_or(sidecar);
    let stem = file.strip_suffix(".materials.json").or_else(|| file.strip_suffix(".json")).unwrap_or(file);
    match text(record, "submaterial_name").filter(|name| !name.is_empty()) {
        Some(name) => format!("{stem}:{name}"),
        None => format!("{stem}:slot_{}", record["index"]),
    }
}

/// What each finished material says of its source.
pub(super) struct About<'a> {
    pub(super) record: &'a Map<String, Value>,
    pub(super) sidecar: &'a str,
    pub(super) palette: Option<&'a str>,
    pub(super) scope: &'a str,
    pub(super) identity: String,
}

impl About<'_> {
    /// The custom properties of each material, and the writer's mark.
    pub(super) fn properties(self, built_as: &str, template_key: &str) -> Vec<(String, IdPropValue)> {
        let text_property = |value: &str| IdPropValue::String(value.to_string());
        let properties = [
            (WRITER, text_property(&format!("exporter:{WRITER_VERSION}"))),
            (SOURCE, text_property(built_as)),
            ("starbreaker_shader_family", text_property(text(self.record, "shader_family").unwrap_or_default())),
            ("starbreaker_template_key", text_property(template_key)),
            ("starbreaker_palette_id", text_property(self.palette.unwrap_or("none"))),
            ("starbreaker_palette_scope", text_property(self.scope)),
            ("starbreaker_material_sidecar", text_property(self.sidecar)),
            (IDENTITY, IdPropValue::String(self.identity)),
            ("starbreaker_submaterial_json", IdPropValue::String(to_python_json(&Value::Object(self.record.clone())))),
            ("starbreaker_surface_shader_mode", text_property("principled_first")),
            ("starbreaker_has_pom", IdPropValue::Bool(has_feature(self.record, "has_parallax_occlusion_mapping"))),
        ];
        properties.into_iter().map(|(key, value)| (key.to_string(), value)).collect()
    }
}

/// What a record gives to the graph of its variant.
pub(super) struct Translation<'r> {
    pub(super) variant: &'r str,
    values: Map<String, Value>,
    pub(super) textures: FxHashMap<&'r str, Option<String>>,
    slots: FxHashMap<&'r str, TextureSlot<'r>>,
    /// The face controls of a character that move its values.
    pub(super) face: Option<MaterialControls<'r>>,
    pub(super) cull_back: bool,
    /// [`MaterialInputs::shrinks_textures`].
    pub(super) shrinks_textures: bool,
    casts_no_shadow: bool,
    decal: Option<DecalSurface>,
    /// The name of the package in the add-on.
    package: &'r str,
    palette: Option<&'r Map<String, Value>>,
    /// The decal of the palette: its path and its colour space.
    palette_decal: Option<(String, &'static str)>,
}

impl<'r> Translation<'r> {
    /// `picture`: the UI on the object.
    pub(super) fn read(
        package: &'r Package, record: &'r Map<String, Value>, palette: Option<&'r Map<String, Value>>, picture: Option<&str>,
    ) -> Result<Self, String> {
        let translation = record.get("shader_graph").and_then(Value::as_object).ok_or("the record has no graph")?;
        Ok(Self {
            variant: text(translation, "variant_key").ok_or("the graph has no variant key")?,
            values: translation.get("values").and_then(Value::as_object).cloned().unwrap_or_default(),
            textures: package.textures(translation, palette, is_active(record), picture)?,
            slots: package.texture_slots(translation),
            face: None,
            cull_back: culls_back(record),
            shrinks_textures: false,
            casts_no_shadow: template(record).is_some_and(|template| template.casts_no_shadow),
            decal: decal_surface(record),
            package: package.folder_name(),
            palette,
            palette_decal: palette.and_then(|palette| package.palette_decal(palette)),
        })
    }

    pub(super) fn palette<'t>(&'t self, scope: &'t str) -> Option<Palette<'t>> {
        let decal = self.palette_decal.as_ref().map(|(path, color_space)| (&**path, *color_space));
        self.palette.map(|record| Palette { package: self.package, scope, record, decal })
    }

    pub(super) fn inputs<'t>(&'t self, palette: Option<Palette<'t>>) -> MaterialInputs<'t> {
        MaterialInputs {
            values: &self.values, textures: &self.textures, instance_wear: DEFAULT_WEAR, palette,
            casts_no_shadow: self.casts_no_shadow, shrinks_textures: self.shrinks_textures, cull_back: self.cull_back, decal: self.decal, slots: &self.slots, face: self.face.as_ref(),
        }
    }

    /// The custom properties that only a translated material has.
    pub(super) fn properties(&self, graph: &ShaderGraph) -> Vec<(String, IdPropValue)> {
        let mut properties = vec![(VARIANT.to_string(), IdPropValue::String(self.variant.to_string()))];
        if let Some(class) = compatibility_class(graph) {
            properties.push(("starbreaker_translated_class".to_string(), IdPropValue::String(class.to_string())));
        }
        if uses_instance_wear(graph) {
            properties.push(("starbreaker_translated_wear".to_string(), IdPropValue::Double(DEFAULT_WEAR)));
        }
        properties
    }
}

/// The family and the variant of a record, for the log.
pub(super) fn shader(record: Option<&Map<String, Value>>) -> String {
    let family = record.and_then(|record| text(record, "shader_family")).unwrap_or("no family");
    let graph = record.and_then(|record| record.get("shader_graph")).and_then(Value::as_object);
    format!("{family}, {}", graph.and_then(|graph| text(graph, "variant_key")).unwrap_or("no variant"))
}
