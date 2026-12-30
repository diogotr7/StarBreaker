//! The system star: its `SunLight` entity, read from game data, in system space.
//!
//! The star is the one entity with a `SunLightComponentParams` component in
//! the ALE of a container in the system directory (the sky's directory); the
//! system container places that container. The container type is not the
//! rule (Pyro's star container has an empty type). That component is a delta
//! (`__fullyInstanced="0"`) over the entity class record, so the record
//! component gives every field the delta omits (for example `lightColor.r`).
//!
//! - [`system_star`] finds the star of a sky's system and returns its index JSON.
//! - [`container_star`] reads the star of one container.
//! - [`parse_star`] reads the star entity of one ALE entity document.
//! - [`StarLight::to_json`] resolves the delta and places the star in system space.
//! - [`brightness_at`] evaluates the authored brightness curve at a distance.
//!
//! The light is a point at the star position: the direction toward the star
//! from a viewer at `p` (system space) is `normalize(position - p)`.

use glam::{DMat4, DQuat, DVec3};
use serde_json::{Map, Value as Json};
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_cryxml::CryXml;
use starbreaker_datacore::database::Database;
use starbreaker_p4k::{MappedP4k, P4kArchive};

use super::systems::{socpaks_in, system_directory};
use super::{inner_name, read_archive_file, system_placement, world_error};
use crate::Error;
use crate::decomposed::normalize_source_path;
use crate::pipeline::palette::srgb_to_linear;
use crate::socpak::fog_volume::{authored_delta, class_component, overlay};
use crate::socpak::normalize_socpak_path;

/// DataCore type of the star light component.
const COMPONENT_TYPE: &str = "SunLightComponentParams";

/// The star entity of one ALE, container-local.
#[derive(Debug, Clone, PartialEq)]
pub struct StarLight {
    pub name: String,
    /// `EntityClassGUID`: the record that holds the component defaults.
    pub class_guid: String,
    /// Entity `Pos`, container-local metres.
    pub position: [f64; 3],
    /// Entity `Rotate`.
    pub rotation: DQuat,
    /// `Material` as written: the material of the disc.
    pub material: Option<String>,
    /// The authored component delta, attribute strings by DataCore field name.
    pub authored: Map<String, Json>,
}

/// The star of the system that holds the container `path` (its sky or a body), as its `star`
/// index entry.
pub fn system_star(p4k: &MappedP4k, db: &Database, path: &str) -> Result<Json, Error> {
    let directory = system_directory(path)?;
    let mut stars = Vec::new();
    for name in socpaks_in(p4k, directory) {
        stars.extend(stars_of(p4k, name)?.into_iter().map(|star| (name.to_owned(), star)));
    }
    let [(container, star)] = stars.as_slice() else {
        let names: Vec<_> = stars.iter().map(|(path, star)| format!("{path}: {}", star.name)).collect();
        return Err(world_error(format!("{directory} needs one {COMPONENT_TYPE} entity; found {names:?}")));
    };
    index_entry(p4k, db, container, star, system_placement(p4k, container)?)
}

/// The star that the container `path` holds: its entity, its index entry and its rotation in the
/// system. `None` when the container holds no star.
pub(crate) fn container_star(p4k: &MappedP4k, db: &Database, path: &str) -> Result<Option<(StarLight, Json, DQuat)>, Error> {
    let stars = stars_of(p4k, path)?;
    let star = match stars.as_slice() {
        [] => return Ok(None),
        [star] => star.clone(),
        _ => return Err(world_error(format!("{path} holds {} {COMPONENT_TYPE} entities; expected one", stars.len()))),
    };
    let placement = system_placement(p4k, path)?;
    let json = index_entry(p4k, db, path, &star, placement)?;
    let (_, turned, _) = placement.to_scale_rotation_translation();
    let rotation = turned * star.rotation;
    Ok(Some((star, json, rotation)))
}

fn stars_of(p4k: &MappedP4k, path: &str) -> Result<Vec<StarLight>, Error> {
    let data = read_archive_file(p4k, &normalize_socpak_path(path))?;
    read_stars(&P4kArchive::from_bytes(&data).map_err(Error::P4k)?, path)
}

/// The index entry of `star` in `container`, which `placement` places in the system.
fn index_entry(p4k: &MappedP4k, db: &Database, container: &str, star: &StarLight, placement: DMat4) -> Result<Json, Error> {
    let (record, defaults) = class_component(db, &star.class_guid, COMPONENT_TYPE)
        .ok_or_else(|| world_error(format!("entity class {} has no {COMPONENT_TYPE}", star.class_guid)))?;
    let mut json = star.to_json(placement, &defaults)?;
    json["container"] = Json::from(normalize_source_path(p4k, container));
    json["class"] = Json::from(record);
    Ok(json)
}

/// The brightness of the star light (the factor on its colour, `SunColor` of the shaders) at
/// `distance` metres from the centre of the star. `params` is the `params` of its index entry.
///
/// The curve has the points (`dist1`, `intensity1`) to (`dist4`, `intensity4`), with straight lines
/// between them. Its distance starts at the surface of the star, `radius` from the centre. Three
/// captures agree with that to 1e-3 (WOR-4650). Outside the curve the end point holds, which no
/// capture shows; [`curve_covers`] tells if that is so.
pub(crate) fn brightness_at(params: &Json, distance: f64) -> Result<f64, Error> {
    let (points, from_surface) = (curve(params)?, distance - number(params, "radius")?);
    let next = points.iter().position(|(start, _)| *start > from_surface);
    Ok(match next {
        Some(0) => points[0].1,
        None => points[points.len() - 1].1,
        Some(next) => {
            let ((start, low), (end, high)) = (points[next - 1], points[next]);
            low + (high - low) * (from_surface - start) / (end - start)
        }
    })
}

/// Whether the authored curve has points on both sides of `distance`.
pub(crate) fn curve_covers(params: &Json, distance: f64) -> Result<bool, Error> {
    let (points, from_surface) = (curve(params)?, distance - number(params, "radius")?);
    Ok((points[0].0..=points[points.len() - 1].0).contains(&from_surface))
}

fn curve(params: &Json) -> Result<[(f64, f64); 4], Error> {
    let mut points = [(0.0, 0.0); 4];
    for (index, point) in points.iter_mut().enumerate() {
        *point = (number(params, &format!("dist{}", index + 1))?, number(params, &format!("intensity{}", index + 1))?);
    }
    if points.is_sorted_by(|a, b| a.0 < b.0) {
        Ok(points)
    } else {
        Err(world_error(format!("the brightness curve of the star does not go outward: {points:?}")))
    }
}

fn number(params: &Json, key: &str) -> Result<f64, Error> {
    params[key].as_f64().ok_or_else(|| world_error(format!("the star has no number {key}")))
}

fn read_stars(archive: &P4kArchive<'_>, path: &str) -> Result<Vec<StarLight>, Error> {
    let name = inner_name(path, "ale");
    let Some(entry) = archive.entry_case_insensitive(&name) else {
        return Ok(Vec::new());
    };
    let bytes = archive.read(entry).map_err(Error::P4k)?;
    let ChunkFile::CrCh(chunks) = ChunkFile::from_bytes(&bytes)? else {
        return Err(world_error(format!("expected a CrCh ALE in {path}")));
    };
    let mut stars = Vec::new();
    for chunk in chunks.chunks().iter().filter(|chunk| chunk.chunk_type == crch::CRYXMLB) {
        let xml = starbreaker_cryxml::from_bytes(chunks.chunk_data(chunk))?;
        stars.extend(parse_star(&xml).map_err(|error| world_error(format!("{path}: {error}")))?);
    }
    Ok(stars)
}

/// The entities of an ALE entity document that carry a star light component.
pub fn parse_star(xml: &CryXml) -> Result<Vec<StarLight>, String> {
    let mut stars = Vec::new();
    for entity in xml.node_children(xml.root()).filter(|node| xml.node_tag(node) == "Entity") {
        let Some(component) = xml.node_children(entity)
            .filter(|node| xml.node_tag(node) == "PropertiesDataCore")
            .flat_map(|node| xml.node_children(node))
            .find(|node| xml.node_attributes(node).any(|(key, value)| key == "__type" && value == COMPONENT_TYPE))
        else {
            continue;
        };
        let attribute = |key: &str| xml.node_attributes(entity).find(|(name, _)| *name == key).map(|(_, value)| value);
        let name = attribute("Name").unwrap_or_default().to_owned();
        let class_guid = attribute("EntityClassGUID")
            .ok_or_else(|| format!("star entity {name} has no EntityClassGUID"))?
            .to_owned();
        let position = attribute("Pos").map_or(Ok([0.0; 3]), |text| numbers(&name, "Pos", text))?;
        let [w, x, y, z] = attribute("Rotate").map_or(Ok([1.0, 0.0, 0.0, 0.0]), |text| numbers(&name, "Rotate", text))?;
        let rotation = DQuat::from_xyzw(x, y, z, w);
        if !((rotation.length() - 1.0).abs() < 1e-5) {
            return Err(format!("star entity {name} Rotate is not a rotation: {rotation}"));
        }
        let material = attribute("Material").map(str::to_owned);
        stars.push(StarLight {
            name, class_guid, position, rotation: rotation.normalize(), material, authored: authored_delta(xml, component),
        });
    }
    Ok(stars)
}

/// The `N` numbers of the attribute `key` of the entity `name`.
fn numbers<const N: usize>(name: &str, key: &str, text: &str) -> Result<[f64; N], String> {
    let values: Vec<f64> = text.split(',').map(|v| v.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|error| format!("star entity {name} {key} {text:?}: {error}"))?;
    values.try_into().map_err(|_| format!("star entity {name} {key} {text:?} is not {N} values"))
}

/// The linear RGB of the sRGB8 value `key` of `params`.
pub(crate) fn linear_color(params: &Json, key: &str) -> Result<[f64; 3], Error> {
    let channel = |name: &str| params[key][name].as_f64()
        .ok_or_else(|| world_error(format!("{key}.{name} of the star is not a number: {}", params[key])))
        .map(|value| f64::from(srgb_to_linear((value / 255.0) as f32)));
    Ok([channel("r")?, channel("g")?, channel("b")?])
}

impl StarLight {
    /// The star's index entry: the record component `defaults` overlaid with
    /// the authored delta (`params`, DataCore names), the position in system
    /// space (`placement` places the star container in the system), and the
    /// light colour as linear RGB.
    pub fn to_json(&self, placement: DMat4, defaults: &Map<String, Json>) -> Result<Json, Error> {
        let params = Json::Object(overlay(defaults, &self.authored));
        let position = placement.transform_point3(DVec3::from_array(self.position));
        Ok(serde_json::json!({
            "entity": self.name,
            "position": position.to_array(),
            "color": linear_color(&params, "lightColor")?,
            "params": params,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic star ALE: the delta omits `lightColor.r` and `distCull`.
    const ALE: &str = r#"<Entities sorted="1">
<Entity Name="SyntheticStar" Pos="10,0,0" Rotate="0.6,0,0,0.8" Material="stars/x_class" EntityClass="SunLight" EntityClassGUID="class-guid">
  <PropertiesDataCore __fullyInstanced="0" __version="2">
    <SunLight __type="SunLightComponentParams" surfaceIntensity="30" dist2="2e+10" intensity2="1.5">
      <lightColor __type="SRGB8" g="219" b="195"/>
    </SunLight>
  </PropertiesDataCore>
</Entity>
<Entity Name="Haze" EntityClassGUID="other"><PropertiesDataCore/></Entity>
</Entities>"#;

    fn defaults() -> Map<String, Json> {
        serde_json::json!({
            "_Type_": "SunLightComponentParams",
            "lightColor": { "_Type_": "SRGB8", "r": 255, "g": 255, "b": 255 },
            "surfaceIntensity": 1.0,
            "dist2": 1.0e9,
            "intensity2": 8.0,
            "distCull": 5.0e10
        }).as_object().unwrap().clone()
    }

    fn star() -> StarLight {
        let bytes = crate::test_xml::encode(ALE);
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        let mut stars = parse_star(&xml).unwrap();
        assert_eq!(stars.len(), 1, "only the entity with the star component");
        stars.remove(0)
    }

    #[test]
    fn star_entity_is_parsed() {
        let star = star();
        assert_eq!(star.name, "SyntheticStar");
        assert_eq!(star.class_guid, "class-guid");
        assert_eq!(star.position, [10.0, 0.0, 0.0]);
        assert_eq!((star.rotation, star.material.as_deref()), (DQuat::from_xyzw(0.0, 0.0, 0.8, 0.6), Some("stars/x_class")));
        assert_eq!(star.authored["surfaceIntensity"], "30");
    }

    #[test]
    fn a_star_that_is_not_turned_can_leave_the_rotation_out() {
        let parse = |text: &str| parse_star(&starbreaker_cryxml::from_bytes(&crate::test_xml::encode(text)).unwrap());
        assert_eq!(parse(&ALE.replace("Rotate=\"0.6,0,0,0.8\"", "")).unwrap()[0].rotation, DQuat::IDENTITY);
        for broken in ["0,0,0,0", "1,0,0", "a,0,0,0"] {
            let error = parse(&ALE.replace("0.6,0,0,0.8", broken)).unwrap_err();
            assert!(error.contains("SyntheticStar Rotate"), "{error}");
        }
    }

    #[test]
    fn delta_overlays_the_record_and_star_is_placed_in_the_system() {
        let placement = DMat4::from_translation(DVec3::new(0.0, 5.0, 0.0))
            * DMat4::from_rotation_z(std::f64::consts::FRAC_PI_2);
        let json = star().to_json(placement, &defaults()).unwrap();
        let position: Vec<f64> = serde_json::from_value(json["position"].clone()).unwrap();
        assert!((position[0]).abs() < 1e-9 && (position[1] - 15.0).abs() < 1e-9 && position[2] == 0.0, "{position:?}");
        let params = &json["params"];
        assert_eq!(params["surfaceIntensity"], 30.0);
        assert_eq!(params["dist2"], 2.0e10);
        assert_eq!(params["intensity2"], 1.5);
        assert_eq!(params["distCull"], 5.0e10, "omitted field keeps the record value");
        assert_eq!(params["lightColor"]["r"], 255, "omitted channel keeps the record value");
        assert!(params.get("_Type_").is_none());
        // Linear colour of SRGB8 (255, 219, 195).
        let color: Vec<f64> = serde_json::from_value(json["color"].clone()).unwrap();
        for (got, want) in color.iter().zip([1.0, 0.708_38, 0.545_73]) {
            assert!((got - want).abs() < 1e-4, "{color:?}");
        }
    }

    #[test]
    fn the_brightness_curve_starts_at_the_surface_of_the_star() {
        let params = serde_json::json!({
            "radius": 100.0, "dist1": 1000.0, "intensity1": 2.0, "dist2": 2000.0, "intensity2": 1.5,
            "dist3": 3000.0, "intensity3": 1.0, "dist4": 5000.0, "intensity4": 0.5,
        });
        for (distance, brightness, covered) in [
            (1100.0, 2.0, true), (1600.0, 1.75, true), (2100.0, 1.5, true), (4600.0, 0.625, true), (5100.0, 0.5, true),
            (1000.0, 2.0, false), (9000.0, 0.5, false),
        ] {
            assert_eq!(brightness_at(&params, distance).unwrap(), brightness, "{distance}");
            assert_eq!(curve_covers(&params, distance).unwrap(), covered, "{distance}");
        }
        let mut broken = params.clone();
        broken["dist3"] = 1500.0.into();
        assert!(brightness_at(&broken, 1600.0).is_err());
        broken["dist3"] = Json::Null;
        assert!(brightness_at(&broken, 1600.0).unwrap_err().to_string().contains("dist3"));
    }
}
