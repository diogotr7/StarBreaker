//! What lies on the objects of a body, and in what colour: [`Covers`], and [`SurfaceGroups`] for a body of tech V4.
//!
//! The climate of a point decides its surface group (rock, ice, sand, soil or snow). The group names a material that
//! covers the objects there, and says how: up to which slope, how soft its edge is, and in which colour. The game reads
//! the climate at the point that spawned an object, not at the object, so all objects of a point have the same look
//! (compared with the objects of three game frames on microTech, WOR-4758 and WOR-4772).

use serde::Deserialize;
use starbreaker_p4k::MappedP4k;

use super::TABLE_SIDE;
use crate::Error;
use crate::planet::material::material_path;
use crate::planet::placed::{CoverLook, SoilLook};
use crate::planet::{Ground, planet_error};

/// The engine raises a smaller falloff to this one (`FillSurfaceParams` in the shader include
/// `OrganicPlanetIntegration`, and the buffer of a game frame, WOR-4772).
const LEAST_FALLOFF: f32 = 0.001;
/// The surface group is in the bits of an entry of `groundTexIDLUT` from this one on.
const GROUP_SHIFT: u8 = 5;

/// `biomeAccumulationParams`.
#[derive(Debug, Deserialize)]
pub(super) struct Source {
    #[serde(rename = "surfaceParams")]
    groups: Vec<GroupSource>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct GroupSource {
    name: String,
    /// The game also names a second and a third material, which the shader does not read.
    #[serde(rename = "materialPath 0")]
    material: String,
    /// The cosine of the slope where the cover ends.
    #[serde(rename = "slopeThreshold")]
    slope_limit: f32,
    #[serde(rename = "blendFalloff")]
    falloff: f32,
    #[serde(rename = "isZUp")]
    faces_up: bool,
    /// The cover has the colour of the ground in place of `color`.
    #[serde(rename = "useGroundColor")]
    has_ground_color: bool,
    /// Linear.
    #[serde(rename = "albedo")]
    color: [f32; 3],
    smoothness: f32,
}

/// The surface groups of a body.
#[derive(Debug)]
pub(super) struct Covers {
    /// `material` is a P4k path.
    groups: Vec<GroupSource>,
}

impl Covers {
    /// `file` is the planet data with `source`.
    pub(super) fn load(p4k: &MappedP4k, file: &str, source: Source) -> Result<Self, Error> {
        let groups = source.groups.into_iter()
            .map(|group| Ok(GroupSource { material: material_path(p4k, file, "materialPath 0", &group.material)?, ..group }))
            .collect::<Result<_, Error>>()?;
        Ok(Self { groups })
    }

    /// The number of the group with this name.
    pub(super) fn place(&self, name: &str) -> Option<usize> {
        self.groups.iter().position(|group| group.name == name)
    }

    /// The material of each group.
    pub(super) fn materials(&self) -> impl ExactSizeIterator<Item = &str> {
        self.groups.iter().map(|group| &*group.material)
    }

    /// How the cover of a group lies on an object, and its material. `ground` is the colour of the soil there. The shader gives an
    /// object with a group that is not there no cover.
    pub(super) fn look(&self, group: usize, ground: [f32; 3]) -> Option<(CoverLook, &str)> {
        let group = self.groups.get(group)?;
        let look = CoverLook {
            color: if group.has_ground_color { ground } else { group.color },
            smoothness: group.smoothness,
            slope_limit: group.slope_limit,
            falloff: group.falloff.max(LEAST_FALLOFF),
            faces_up: group.faces_up,
        };
        Some((look, &group.material))
    }
}

#[derive(Debug)]
pub(super) struct SurfaceGroups {
    covers: Covers,
    /// The group of each entry of the climate, row by row. An entry can name a group that the body does not have.
    table: Vec<u8>,
}

impl SurfaceGroups {
    /// `file` is the planet data with `source` and `table` (`groundTexIDLUT`).
    pub(super) fn load(p4k: &MappedP4k, file: &str, source: Source, table: &[Vec<u8>]) -> Result<Self, Error> {
        let table = groups_of(table).map_err(|reason| planet_error(file, reason))?;
        Ok(Self { covers: Covers::load(p4k, file, source)?, table })
    }

    /// The look of an object whose point has this climate, and the material that covers it.
    pub(super) fn look(&self, ground: &Ground, climate: [u16; 2]) -> (SoilLook, Option<&str>) {
        let [column, row] = climate.map(|value| usize::from(value >> 9));
        let [ground, bedrock] = ground.object_colors(climate);
        let cover = self.covers.look(self.table[row * TABLE_SIDE + column].into(), [ground[0], ground[1], ground[2]]);
        (SoilLook { ground, bedrock, cover: cover.map(|(look, _)| look) }, cover.map(|(_, material)| material))
    }
}

fn groups_of(table: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if table.len() != TABLE_SIDE || table.iter().any(|row| row.len() != TABLE_SIDE) {
        return Err(format!("groundTexIDLUT is not {TABLE_SIDE} x {TABLE_SIDE}"));
    }
    Ok(table.iter().flatten().map(|entry| entry >> GROUP_SHIFT).collect())
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::*;
    use crate::planet::ground::tests::plain_ground;

    /// Group 0 for dry places and group 1 for wet ones, where the last entry has a group 7 that is not there.
    pub(in crate::planet::objects) fn surfaces() -> SurfaceGroups {
        let group = |material: &str, has_ground_color: bool, falloff: f32| json!({
            "name": material, "materialPath 0": material, "slopeThreshold": 0.9, "blendFalloff": falloff, "isZUp": has_ground_color,
            "useGroundColor": has_ground_color, "albedo": [0.7, 0.8, 0.9], "smoothness": 0.2,
        });
        let Source { groups } = serde_json::from_value(json!({ "surfaceParams": [group("sand.mtl", true, 0.1), group("snow.mtl", false, 0.0)] })).unwrap();
        // The low bits name a layer of the ground.
        let mut rows = vec![[vec![31; TABLE_SIDE / 2], vec![1 << GROUP_SHIFT; TABLE_SIDE / 2]].concat(); TABLE_SIDE];
        rows[TABLE_SIDE - 1][TABLE_SIDE - 1] = 7 << GROUP_SHIFT;
        SurfaceGroups { covers: Covers { groups }, table: groups_of(&rows).unwrap() }
    }

    #[test]
    fn the_climate_decides_the_cover_and_the_colours() {
        let (ground, surfaces) = (plain_ground(), surfaces());
        let [soil, bedrock] = ground.object_colors([0, 0]);
        let (dry, sand) = surfaces.look(&ground, [32767, 65535]);
        assert_eq!((dry.ground, dry.bedrock, sand), (soil, bedrock, Some("sand.mtl")));
        let color = [soil[0], soil[1], soil[2]];
        assert_eq!(dry.cover, Some(CoverLook { color, smoothness: 0.2, slope_limit: 0.9, falloff: 0.1, faces_up: true }));
        // Humidity is the column. A falloff of 0 is raised, and the group has a colour of its own.
        let (wet, snow) = surfaces.look(&ground, [32768, 0]);
        assert_eq!(snow, Some("snow.mtl"));
        assert_eq!(wet.cover, Some(CoverLook { color: [0.7, 0.8, 0.9], smoothness: 0.2, slope_limit: 0.9, falloff: 0.001, faces_up: false }));
        assert_eq!([surfaces.covers.place("snow.mtl"), surfaces.covers.place("ice")], [Some(1), None]);
        let (none, material) = surfaces.look(&ground, [65535, 65535]);
        assert_eq!((none.cover, material), (None, None));
    }

    #[test]
    fn a_table_of_another_size_is_an_error() {
        assert!(groups_of(&vec![vec![0; TABLE_SIDE]; 2]).is_err() && groups_of(&vec![vec![0; 2]; TABLE_SIDE]).is_err());
    }
}
