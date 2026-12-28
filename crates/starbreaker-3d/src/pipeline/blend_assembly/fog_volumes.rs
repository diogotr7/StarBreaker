//! The fog volumes of `scene.blend`: [`FogVolumes::plan`]. The add-on's `fog_volume_utils.py` has
//! the engine's rules.
//!
//! Each `interiors[].fog_volumes[]` record of `scene.json` with a known shape becomes a box or an
//! ellipsoid with a volume material, under the empty of its interior. The package root gets a
//! report of the built and the skipped ones.
//!
//! The materials are those of the Realistic lighting mode, the mode of a new scene.
//! [`FogVolumes::volumes`] has what `game_match.rs` needs for those of the Game match mode.

use std::collections::HashSet;

use glam::{DMat4, DQuat, DVec3};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use starbreaker_blend::{IdPropValue, PtrAlloc};
use starbreaker_nodes::{
    fog_tree, to_python_json, FogMedium, FogShape, MeshObject, Shape, HIDE_DIFFUSE, HIDE_GLOSSY, HIDE_SHADOW,
};

use super::holo_volumes::free_name;
use super::object_frame::ObjectFrame;
use super::package_files::Package;
use super::scene_materials::SceneMaterial;
use super::{interior_parent_empty_name, scene_axis_matrix};
use crate::error::Error;

/// What the engine does to the numbers of a record when it gives them to the GPU.
const ENGINE_DENSITY_SCALE: f64 = 0.1;
const ENGINE_DENSITY_OFFSET_SCALE: f64 = 0.001;

/// How much farther out the faces of each volume are than those of the volume before it, in metres
/// (WOR-4181). Cycles goes on from a face at the next larger distance, so of two faces at the same
/// distance it sees one: with two boxes that touch, it then loses a fog or keeps it too long. So no
/// two volumes can have a face in one plane. The step is only more than the rounding of a ray, and
/// the add-on takes it off again to find the probes of a volume (`fog_volume_utils.FOG_FACE_STEP_M`).
const FOG_FACE_STEP: f64 = 1e-4;

/// The fields of a record that the material does not use. The report has their values.
const NOT_MODELLED: [&str; 15] = [
    "fallOffDirLong", "fallOffDirLati", "fallOffShift", "fallOffScale", "rampStart", "rampEnd", "rampInfluence",
    "densityNoiseScale", "densityNoiseTimeFrequency", "densityNoiseSize", "densityNoiseWindInfluence", "hdrDynamic",
    "useGlobalFogColor", "affectsThisAreaOnly", "maxDistance",
];

#[derive(Deserialize)]
struct Interior {
    #[serde(default)]
    name: String,
    parent_entity_name: Option<String>,
    #[serde(default)]
    fog_volumes: Vec<Record>,
}

#[derive(Deserialize)]
struct Record {
    #[serde(default)]
    name: String,
    entity_id: Option<String>,
    position: [f64; 3],
    /// W, X, Y, Z.
    rotation: [f64; 4],
    #[serde(default = "unit_scale")]
    scale: [f64; 3],
    #[serde(default)]
    params: Map<String, Value>,
}

fn unit_scale() -> [f64; 3] {
    [1.0; 3]
}

/// The fog volumes of one `scene.blend`.
#[derive(Default)]
pub(super) struct FogVolumes {
    /// The datablocks of the objects, meshes and materials.
    pub(super) blocks: Vec<u8>,
    /// The addresses of the objects. All are in the interior collection.
    pub(super) objects: Vec<u64>,
    /// `starbreaker_fog_volume_report`. `None`: the package has no fog record.
    pub(super) report: Option<String>,
    pub(super) volumes: Vec<Volume>,
    /// The names that the materials have, without the prefix.
    pub(super) names: HashSet<String>,
}

/// A fog volume that is in the file.
pub(super) struct Volume {
    /// `starbreaker_fog_volume_id`.
    pub(super) id: String,
    /// The name of its record.
    pub(super) name: String,
    pub(super) shape: FogShape,
    pub(super) color: [f64; 3],
    pub(super) medium: FogMedium,
    /// The unit shape at its size in the record, under `parent`, the address of the empty of the interior.
    pub(super) frame: DMat4,
    /// The same with the faces out by their steps: the frame of the object.
    pub(super) drawn: DMat4,
    pub(super) parent: u64,
}

impl FogVolumes {
    /// `anchor` gives the address of the interior's empty by its name.
    pub(super) fn plan(ptrs: &mut PtrAlloc, package: &Package, anchor: impl Fn(&str) -> Option<u64>) -> Result<Self, Error> {
        let mut made = Self::default();
        let Some(interiors) = package.scene.get("interiors") else { return Ok(made) };
        let interiors = Vec::<Interior>::deserialize(interiors).map_err(|error| Error::Other(format!("interiors of scene.json: {error}")))?;
        let (mut rows, mut skipped) = (Vec::new(), Map::new());
        for (index, interior) in interiors.iter().enumerate() {
            let anchor = anchor(&interior_parent_empty_name(&interior.name, interior.parent_entity_name.as_deref(), Some(index)));
            for record in &interior.fog_volumes {
                let built = record.fog().and_then(|fog| Ok((fog, anchor.ok_or("container_anchor_missing")?)));
                let mut row = record.report_row(&interior.name);
                match built {
                    Ok((fog, anchor)) => {
                        let name = free_name(&mut made.names, &record.name);
                        row["object"] = json!(format!("fog_{name}"));
                        made.write(ptrs, record, &fog, index, &name, anchor)?;
                    }
                    Err(reason) => {
                        row["skip"] = json!(reason);
                        skipped.insert(record.name.clone(), json!(reason));
                    }
                }
                rows.push(row);
            }
        }
        if !rows.is_empty() {
            log::info!("[blend] scene.blend has {} fog volumes, {} skipped", made.objects.len(), skipped.len());
            made.report = Some(to_python_json(&json!({
                "built": made.objects.len(),
                "lighting_mode": "realistic",
                "ambient_probes_skipped": {},
                "world_hidden_from_volume_scatter": false,
                "skipped": skipped,
                "volumes": rows,
            })));
        }
        Ok(made)
    }

    fn write(&mut self, ptrs: &mut PtrAlloc, record: &Record, fog: &Fog, interior: usize, name: &str, parent: u64) -> Result<(), Error> {
        let material_ptr = ptrs.alloc();
        let medium = record.medium();
        let tree = fog_tree(ptrs, fog.shape, fog.color, &medium, None);
        SceneMaterial::plain(ptrs, tree).write(&mut self.blocks, &format!("SB Fog Volume {name}"), material_ptr)?;
        let half = fog.size.map(|edge| edge / 2.0);
        let drawn = record.frame(record.half_apart(half, self.volumes.len()));
        let frame = ObjectFrame::from_matrix(drawn);
        let id = record.entity_id.as_deref().filter(|id| !id.is_empty()).unwrap_or(&record.name);
        let id = format!("{interior}:{id}");
        let object = MeshObject {
            name: &format!("fog_{name}"),
            shape: match fog.shape {
                FogShape::Box => Shape::FogBox,
                FogShape::Ellipsoid => Shape::FogEllipsoid,
            },
            vertex_scale: [1.0; 3],
            material: material_ptr,
            parent,
            location: frame.location,
            rotation: frame.rotation,
            scale: frame.scale,
            // The fog changes only the view, as in the engine.
            hidden_from: HIDE_DIFFUSE | HIDE_GLOSSY | HIDE_SHADOW,
            wire: true,
            properties: vec![
                ("starbreaker_fog_volume_id".into(), IdPropValue::String(id.clone())),
                ("starbreaker_fog_volume_params".into(), IdPropValue::String(to_python_json(&Value::Object(record.params.clone())))),
            ],
        };
        self.objects.push(object.write(ptrs, &mut self.blocks));
        self.volumes.push(Volume { id, name: record.name.clone(), shape: fog.shape, color: fog.color, medium, frame: record.frame(half), drawn, parent });
        Ok(())
    }
}

/// What a record must have to become a volume.
struct Fog {
    shape: FogShape,
    size: [f64; 3],
    color: [f64; 3],
}

impl Record {
    fn number(&self, field: &str) -> Option<f64> {
        self.params.get(field).and_then(Value::as_f64)
    }

    fn numbers(&self, field: &str, parts: [&str; 3]) -> Option<[f64; 3]> {
        let value = self.params.get(field)?;
        let [a, b, c] = parts.map(|part| value.get(part).and_then(Value::as_f64));
        Some([a?, b?, c?])
    }

    fn shape(&self) -> Option<FogShape> {
        match self.number("volumeType")? as i64 {
            0 => Some(FogShape::Ellipsoid),
            1 => Some(FogShape::Box),
            _ => None,
        }
    }

    fn size(&self) -> Option<[f64; 3]> {
        self.numbers("size", ["x", "y", "z"])
    }

    fn color(&self) -> Option<[f64; 3]> {
        self.numbers("color", ["r", "g", "b"])
    }

    /// The volume, or why there is none (as `fog_skip_reason` in the add-on). A missing field is a
    /// reason, not a default: `scene.json` has the value of each field.
    fn fog(&self) -> Result<Fog, String> {
        if self.params.is_empty() {
            return Err("params_missing".into());
        }
        if self.params.get("active") == Some(&Value::Bool(false)) {
            return Err("inactive".into());
        }
        let shape = self.shape().ok_or_else(|| {
            let value = self.params.get("volumeType").map_or_else(|| "None".to_string(), Value::to_string);
            format!("volume_type_unknown:{value}")
        })?;
        let size = self.size().ok_or("size_missing")?;
        if size.iter().any(|edge| *edge <= 0.0) || self.scale.contains(&0.0) {
            return Err("zero_size".into());
        }
        let color = self.color().ok_or("color_missing")?;
        if self.number("globalDensity").ok_or("density_missing")? <= 0.0 {
            return Err("zero_density".into());
        }
        Ok(Fog { shape, size, color })
    }

    fn medium(&self) -> FogMedium {
        FogMedium {
            density: ENGINE_DENSITY_SCALE * self.number("globalDensity").unwrap_or(0.0),
            offset: ENGINE_DENSITY_OFFSET_SCALE * self.number("densityOffset").unwrap_or(0.0),
            inv_soft_edge: self.number("softEdges").filter(|edge| *edge > 0.0).map(|edge| 1.0 / edge),
            noise_offset: self.number("densityNoiseOffset").map_or(1.0, |offset| offset.clamp(0.0, 1.0)),
        }
    }

    /// Half of the size, with the faces of volume `number` of the file out by its steps ([`FOG_FACE_STEP`]).
    fn half_apart(&self, half: [f64; 3], number: usize) -> [f64; 3] {
        [0, 1, 2].map(|axis| half[axis] + FOG_FACE_STEP * number as f64 / self.scale[axis].abs())
    }

    /// The unit shape under the empty of the interior: the scene axes, the frame of the record,
    /// and half of the size.
    fn frame(&self, half: [f64; 3]) -> DMat4 {
        let [w, x, y, z] = self.rotation;
        let rotation = DQuat::from_xyzw(x, y, z, w).normalize();
        scene_axis_matrix().as_dmat4()
            * DMat4::from_scale_rotation_translation(self.scale.into(), rotation, self.position.into())
            * DMat4::from_scale(DVec3::from(half))
    }

    /// `fog_report_row` in the add-on, with no `skip` reason.
    fn report_row(&self, interior: &str) -> Value {
        let medium = self.medium();
        let not_modelled: Map<String, Value> =
            NOT_MODELLED.iter().filter_map(|field| Some((field.to_string(), self.params.get(*field)?.clone()))).collect();
        json!({
            "name": self.name,
            "interior": interior,
            "skip": null,
            "shape": self.shape().map(|shape| match shape {
                FogShape::Box => "box",
                FogShape::Ellipsoid => "ellipsoid",
            }),
            "size": self.size(),
            "scale": self.scale,
            "density": self.number("globalDensity"),
            "color": self.color(),
            "medium": {
                "density": medium.density,
                "offset": medium.offset,
                "inv_soft_edge": medium.inv_soft_edge,
                "noise_offset": medium.noise_offset,
            },
            "not_modelled": not_modelled,
        })
    }
}
