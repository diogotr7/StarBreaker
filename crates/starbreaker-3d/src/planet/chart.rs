//! The colour chart of the game at a camera: [`chart_at`].
//!
//! A chart is a table of 32 x 32 x 32 colours that the game puts the exposed light through. The entities with an
//! [`COMPONENT_TYPE`] name them, each with a radius and a priority. The one of the highest priority whose radius holds the
//! camera is used. Those of a body are in its own container, and that of a star system is in the container of its star. Where
//! no chart holds the camera the game has a chart of its own ([`ENGINE_CHART`]).
//!
//! [`strip`] gives a chart as one image of 1024 x 32: 32 slices side by side with the blue of the slice, red goes to the
//! right and green goes down. Red, green and blue of the light have the scale `1 + log2(c / 25 + 2^-13.5) / 13.5`.
//! The files have two kinds: `_hcc` is that strip already, and `_cch` is an older strip of 256 x 16 in sRGB, with 16 colours
//! on a side. The game makes the table of the second one from it (`GradingLutGenCS`, [`from_old`]).

use serde_json::{Map, Value as Json, json};
use starbreaker_chunks::{ChunkFile, known_types::crch};
use starbreaker_cryxml::CryXml;
use starbreaker_datacore::database::Database;
use starbreaker_dds::DdsFile;
use starbreaker_gfx::uimesh_look::{linear_to_srgb, srgb_to_linear};
use starbreaker_p4k::{MappedP4k, P4kArchive};

use super::images::{exr, read_dds};
use super::material::image_path;
use super::{Planet, planet_error, stem};
use crate::Error;
use crate::decomposed::{OutputFiles, insert_binary_file, normalize_source_path, replace_extension};
use crate::socpak::fog_volume::{authored_delta, class_component, overlay};
use crate::socpak::normalize_socpak_path;

const COMPONENT_TYPE: &str = "ColorGradientComponentParams";
/// The chart that the program of the game names itself (`r_ColorGrading` 2, its value in the game). No data names it.
const ENGINE_CHART: &str = r"Engine\EngineAssets\Textures\default_hcc.dds";
/// Colours on a side of the table and of an older chart.
const SIDE: usize = 32;
const OLD_SIDE: usize = 16;

/// An exported chart.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Chart {
    /// Export path of the image.
    pub image: String,
    /// For `scene.json`.
    pub record: Json,
}

/// A chart as its entity has it.
#[derive(Debug, Clone, PartialEq)]
struct Candidate {
    entity: String,
    texture: String,
    priority: i64,
    /// Metres around the centre of the container.
    radius: f64,
}

/// The chart for a camera `from_centre` metres from the centre of the body and `from_star` metres from its star, which the
/// container `star` holds. It writes the image to `files`.
pub(super) fn chart_at(
    p4k: &MappedP4k, db: &Database, planet: &Planet, from_centre: f64, star: &str, from_star: f64, files: &mut OutputFiles,
) -> Result<Chart, Error> {
    let mut found = None;
    for (container, distance) in [(planet.container.as_str(), from_centre), (star, from_star)] {
        if let Some(chart) = highest(charts_of(p4k, db, container)?, distance) {
            found = Some((container, chart));
            break;
        }
    }
    let (path, mut record) = match found {
        Some((container, chart)) => (
            image_path(p4k, container, &chart.entity, &chart.texture)?,
            json!({
                "entity": chart.entity, "container": normalize_source_path(p4k, container), "priority": chart.priority, "radius": chart.radius,
            }),
        ),
        None => (ENGINE_CHART.to_owned(), json!({ "entity": null })),
    };
    let strip = strip(&read_dds(p4k, &path)?).map_err(|reason| planet_error(&path, reason))?;
    let file = exr((SIDE * SIDE) as u32, SIDE as u32, &strip).ok_or_else(|| planet_error(&path, "the colour chart could not be written as EXR"))?;
    let source = normalize_source_path(p4k, &path);
    let image = insert_binary_file(files, replace_extension(&source, ".chart.exr"), file);
    record["source"] = source.into();
    record["image"] = image.as_str().into();
    Ok(Chart { image, record })
}

/// The chart for a camera `distance` metres from the centre. Of two with one priority the smaller one is used: `stanton1b` has
/// two, and what the game does there is not known.
fn highest(charts: Vec<Candidate>, distance: f64) -> Option<Candidate> {
    charts.into_iter().filter(|chart| distance <= chart.radius).max_by(|a, b| a.priority.cmp(&b.priority).then(b.radius.total_cmp(&a.radius)))
}

/// The charts of a container. The entities of a body are in its `.soc`, and those of a star in its `.soc` or its `.ale`.
fn charts_of(p4k: &MappedP4k, db: &Database, container: &str) -> Result<Vec<Candidate>, Error> {
    let path = normalize_socpak_path(container);
    let entry = p4k.entry_case_insensitive(&path).ok_or_else(|| planet_error(&path, "not in the game data"))?;
    let data = p4k.read(entry).map_err(|error| planet_error(&path, error))?;
    let archive = P4kArchive::from_bytes(&data).map_err(|error| planet_error(&path, error))?;
    let mut charts = Vec::new();
    for extension in ["soc", "ale"] {
        let name = format!("{}.{extension}", stem(&path));
        let lacks = |reason: String| planet_error(format!("{path}::{name}"), reason);
        let Some(entry) = archive.entry_case_insensitive(&name) else { continue };
        let bytes = archive.read(entry).map_err(|error| lacks(error.to_string()))?;
        let ChunkFile::CrCh(chunks) = ChunkFile::from_bytes(&bytes)? else {
            return Err(lacks("expected a CrCh file".into()));
        };
        for chunk in chunks.chunks().iter().filter(|chunk| chunk.chunk_type == crch::CRYXMLB) {
            let xml = starbreaker_cryxml::from_bytes(chunks.chunk_data(chunk))?;
            charts.extend(parse(&xml, |guid| class_component(db, guid, COMPONENT_TYPE).map(|(_, defaults)| defaults)).map_err(lacks)?);
        }
    }
    Ok(charts)
}

/// The charts of an entity document. `defaults` gives the component of an entity class: an entity writes only what differs from it.
fn parse(xml: &CryXml, defaults: impl Fn(&str) -> Option<Map<String, Json>>) -> Result<Vec<Candidate>, String> {
    let mut charts = Vec::new();
    for entity in xml.node_children(xml.root()).filter(|node| xml.node_tag(node) == "Entity") {
        let Some(component) = xml.node_children(entity)
            .filter(|node| xml.node_tag(node) == "PropertiesDataCore")
            .flat_map(|node| xml.node_children(node))
            .find(|node| xml.node_attributes(node).any(|(key, value)| key == "__type" && value == COMPONENT_TYPE))
        else {
            continue;
        };
        let attribute = |key: &str| xml.node_attributes(entity).find(|(name, _)| *name == key).map(|(_, value)| value);
        let name = attribute("Name").unwrap_or_default();
        let lacks = |what: &str| format!("the colour chart {name} has no {what}");
        // The charts of the game are all at the centre. Another place needs the axes of the camera, and it has never been seen.
        if let Some(place) = attribute("Pos") && place.split(',').any(|number| number.trim().parse() != Ok(0.0)) {
            return Err(format!("the colour chart {name} is not at the centre: {place}"));
        }
        let class = attribute("EntityClassGUID").ok_or_else(|| lacks("EntityClassGUID"))?;
        let params = overlay(&defaults(class).ok_or_else(|| lacks("class with its component"))?, &authored_delta(xml, component));
        charts.push(Candidate {
            entity: name.to_owned(),
            texture: params.get("texturePath").and_then(Json::as_str).ok_or_else(|| lacks("texturePath"))?.to_owned(),
            priority: params.get("priority").and_then(Json::as_i64).ok_or_else(|| lacks("priority"))?,
            radius: params.get("radius").and_then(Json::as_f64).ok_or_else(|| lacks("radius"))?,
        });
    }
    Ok(charts)
}

/// The RGB of the strip of 1024 x 32, row by row from the top.
fn strip(file: &DdsFile) -> Result<Vec<f32>, String> {
    let size = |side: usize| ((side * side) as u32, side as u32);
    let rgb = |texel: &[f32; 4]| [texel[0], texel[1], texel[2]];
    if file.dimensions(0) == size(SIDE)
        && let Some(texels) = file.decode_rgba_f32(0).map_err(|error| error.to_string())?
    {
        return Ok(texels.as_chunks::<4>().0.iter().flat_map(rgb).collect());
    }
    if file.dimensions(0) == size(OLD_SIDE) {
        let texels = file.decode_rgba(0).map_err(|error| error.to_string())?;
        let texels: Vec<[f32; 3]> = texels.as_chunks::<4>().0.iter().map(|texel| [texel[0], texel[1], texel[2]].map(|byte| f32::from(byte) / 255.0)).collect();
        return Ok(from_old(&texels));
    }
    Err(format!("a colour chart of an unknown kind, {:?} pixels", file.dimensions(0)))
}

/// The strip of an older chart, by the rule of the shader `GradingLutGenCS`. Such a chart is for light from 0 to 1, so the light gets a
/// shoulder before it and loses it after it.
fn from_old(chart: &[[f32; 3]]) -> Vec<f32> {
    let light = |index: usize| 25.0 * (2f32.powf(13.5 * index as f32 / (SIDE - 1) as f32 - 13.5) - 2f32.powf(-13.5));
    let mut strip = Vec::with_capacity(SIDE * SIDE * SIDE * 3);
    for green in 0..SIDE {
        for (blue, red) in (0..SIDE).flat_map(|blue| (0..SIDE).map(move |red| (blue, red))) {
            let color = [red, green, blue].map(light);
            let most = color.into_iter().fold(1e-6, f32::max);
            let shoulder = if most < 0.2 { 1.0 } else { (0.2 + 0.8 * (1.0 - (-(most - 0.2) / 0.8).exp())) / most };
            let graded = between(chart, color.map(|channel| linear_to_srgb(channel * shoulder)));
            strip.extend(graded.map(|channel| srgb_to_linear(channel) / shoulder));
        }
    }
    strip
}

/// The colour of an older chart at `color`, 0 to 1, from the 8 entries around it.
fn between(chart: &[[f32; 3]], color: [f32; 3]) -> [f32; 3] {
    let place = color.map(|channel| channel * (OLD_SIDE - 1) as f32);
    let first = place.map(|place| (place as usize).min(OLD_SIDE - 2));
    let mut sum = [0.0; 3];
    for corner in 0..8 {
        let step: [usize; 3] = std::array::from_fn(|axis| corner >> axis & 1);
        let part: f32 = (0..3).map(|axis| {
            let way = place[axis] - first[axis] as f32;
            if step[axis] == 1 { way } else { 1.0 - way }
        }).product();
        let [red, green, blue] = std::array::from_fn(|axis| first[axis] + step[axis]);
        let entry = chart[(green * OLD_SIDE + blue) * OLD_SIDE + red];
        (0..3).for_each(|channel| sum[channel] += entry[channel] * part);
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOC: &str = r#"<Entities>
<Entity Name="Near" EntityClass="ColorGradient" EntityClassGUID="chart">
  <PropertiesDataCore><EntityComponentColorGradient __type="ColorGradientComponentParams" texturePath="a/near_hcc.tif" priority="5" radius="1000"/></PropertiesDataCore>
</Entity>
<Entity Name="Far" Pos="0,0,0" EntityClassGUID="chart">
  <PropertiesDataCore><EntityComponentColorGradient __type="ColorGradientComponentParams" texturePath="a/far_cch.dds" priority="4" radius="5000"/></PropertiesDataCore>
</Entity>
<Entity Name="Plain" EntityClassGUID="chart">
  <PropertiesDataCore><EntityComponentColorGradient __type="ColorGradientComponentParams" texturePath="a/plain.dds" radius="9000"/></PropertiesDataCore>
</Entity>
<Entity Name="Haze" EntityClassGUID="other"><PropertiesDataCore/></Entity>
</Entities>"#;

    fn charts(text: &str) -> Result<Vec<Candidate>, String> {
        let defaults = json!({ "_Type_": COMPONENT_TYPE, "texturePath": "", "priority": 0, "radius": 0.0, "fadeInTime": 0.5 });
        let bytes = crate::test_xml::encode(text);
        let xml = starbreaker_cryxml::from_bytes(&bytes).unwrap();
        parse(&xml, |guid| (guid == "chart").then(|| defaults.as_object().unwrap().clone()))
    }

    #[test]
    fn the_chart_has_the_highest_priority_that_holds_the_camera() {
        let all = charts(SOC).unwrap();
        assert_eq!(all.len(), 3, "only the entities with the component");
        let at = |distance| highest(all.clone(), distance).map(|chart| chart.entity);
        assert_eq!([900.0, 1000.0, 1001.0, 6000.0, 9001.0].map(at), [Some("Near"), Some("Near"), Some("Far"), Some("Plain"), None].map(|name| name.map(str::to_owned)));
        assert_eq!((all[2].priority, all[0].texture.as_str()), (0, "a/near_hcc.tif"), "a priority that is left out is that of the class");
        let same = charts(&SOC.replace("priority=\"4\"", "priority=\"5\"")).unwrap();
        assert_eq!(highest(same, 900.0).unwrap().entity, "Near", "the smaller of two with one priority");
        assert!(charts(&SOC.replace("0,0,0", "0,20,0")).unwrap_err().contains("Far"));
    }

    /// A DDS with one level. `masks` are red, green, blue and alpha; `four_cc` 113 is RGBA of 16-bit floats.
    fn dds([width, height]: [u32; 2], four_cc: u32, masks: [u32; 4], texels: &[u8]) -> DdsFile {
        let mut file = vec![0u8; 128];
        let (flags, bits) = if four_cc == 0 { (0x41, 32) } else { (4, 0) };
        let head = [(0, 0x2053_4444), (4, 124), (12, height), (16, width), (28, 1), (76, 32), (80, flags), (84, four_cc), (88, bits)];
        for (place, value) in head.into_iter().chain((0..4).map(|index| (92 + 4 * index, masks[index]))) {
            file[place..place + 4].copy_from_slice(&u32::to_le_bytes(value));
        }
        file.extend(texels);
        DdsFile::from_bytes(&file).unwrap()
    }

    #[test]
    fn a_new_chart_is_the_strip() {
        // 1.0, 0.5, 2.0 and 1.0 as 16-bit floats, and a mark at column 33 of row 2: blue 1, red 1, green 2.
        let mut texels: Vec<u8> = [0x3c00u16, 0x3800, 0x4000, 0x3c00].iter().flat_map(|half| half.to_le_bytes()).collect::<Vec<_>>().repeat(1024 * 32);
        let mark = (2 * 1024 + 33) * 8;
        texels[mark..mark + 2].copy_from_slice(&0x4400u16.to_le_bytes());
        let strip = strip(&dds([1024, 32], 113, [0; 4], &texels)).unwrap();
        assert_eq!((strip.len(), &strip[..3]), (1024 * 32 * 3, &[1.0, 0.5, 2.0][..]));
        assert_eq!(&strip[(2 * 1024 + 33) * 3..][..3], [4.0, 0.5, 2.0]);
        assert!(super::strip(&dds([16, 16], 0, [0xff_0000, 0xff00, 0xff, 0xff00_0000], &[0; 1024])).is_err());
    }

    #[test]
    fn an_old_chart_that_changes_nothing_gives_the_light_back() {
        // The bytes are blue, green, red and alpha, as the older files have them.
        let texels: Vec<u8> = (0..16u8).flat_map(|green| (0..16u8).flat_map(move |blue| (0..16u8).flat_map(move |red| [blue * 17, green * 17, red * 17, 255]))).collect();
        let strip = strip(&dds([256, 16], 0, [0xff_0000, 0xff00, 0xff, 0xff00_0000], &texels)).unwrap();
        let light = |index: f32| 25.0 * (2f32.powf(13.5 * index / 31.0 - 13.5) - 2f32.powf(-13.5));
        for [red, green, blue] in [[0, 0, 0], [31, 0, 0], [10, 20, 5], [25, 24, 23], [3, 31, 16]] {
            let got = &strip[(green * 1024 + blue * 32 + red) * 3..][..3];
            for (got, index) in got.iter().zip([red, green, blue]) {
                assert!((got - light(index as f32)).abs() < 2e-4 + 2e-4 * light(index as f32), "{red} {green} {blue}: {got}");
            }
        }
    }

    #[test]
    fn an_old_chart_mixes_its_colours() {
        // All entries are mid grey but those with full red: they are white.
        let chart: Vec<[f32; 3]> = (0..4096).map(|index| if index % 16 == 15 { [1.0; 3] } else { [0.5; 3] }).collect();
        assert_eq!(between(&chart, [0.0, 0.3, 0.9]), [0.5; 3]);
        let half = between(&chart, [14.5 / 15.0, 0.3, 0.9]);
        assert!(half.iter().all(|channel| (channel - 0.75).abs() < 1e-6), "{half:?}");
        assert!(between(&chart, [1.0; 3]).iter().all(|channel| (channel - 1.0).abs() < 1e-6));
    }
}
