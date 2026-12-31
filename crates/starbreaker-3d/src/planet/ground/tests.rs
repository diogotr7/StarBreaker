//! The ground of made-up bodies with made-up maps. No game data.

use serde_json::json;

use super::processor::{Blocks, Footing, Mask};
use super::textures::Overlay;
use super::*;
use crate::planet::tests::{SURFACE, ale, archive, body_json, zip};
use starbreaker_chunks::known_types::crch;

const CELLS: usize = 8;

fn tile(size: u32, value: impl Fn(u32, u32) -> f32) -> Tile {
    let texels = |value: &dyn Fn(u32, u32) -> f32| (0..size * size).map(|texel| [value(texel % size, texel / size)]).collect();
    Tile {
        height: Map::repeating([size; 2], texels(&value), 0.0).unwrap(),
        climate: Map::repeating([1; 2], vec![[0.5, 0.5]], 0.5).unwrap(),
        normal: Map::repeating([1; 2], vec![[0.0, 0.0]], 0.5).unwrap(),
        footing: Footing { climate: blocks(128, 128), spawn_mask: Mask::new(vec![0]).unwrap() },
    }
}

/// An image of 4 x 4 texels with the same two values everywhere.
fn blocks(humidity: u8, temperature: u8) -> Blocks {
    Blocks::new(4, 4, [humidity, temperature].into_iter().flat_map(|value| [value, value, 0, 0, 0, 0, 0, 0]).collect()).unwrap()
}

/// A body whose height is the value of its tiles. `cells` has the tile and the offset of a column and a row.
fn ground(offsets_in_2d: bool, tiles: Vec<Tile>, cells: impl Fn(usize, usize) -> (u8, u8)) -> Ground {
    let color = |red: f32| Map::table([(1, vec![[red, 0.0, 0.0, red / 4.0]])]);
    Ground {
        mapping: Mapping { radius: 1000.0, cells: [CELLS; 2], tiles: 4.0, offsets_in_2d },
        height_scale: 0.0,
        negative_offset: 0.0,
        tile_height_scale: 1.0 / TILE_HEIGHT_RANGE,
        influence: [0.0; 2],
        bedrock_slope: 0.2,
        height: Map::repeating([1; 2], vec![[0.0]], 0.0).unwrap(),
        climate: Map::repeating([1; 2], vec![[0.5, 0.5]], 0.5).unwrap(),
        cells: (0..CELLS * CELLS).map(|cell| cells(cell % CELLS, cell / CELLS)).collect(),
        tiles,
        near_colors: color(1.0),
        bedrock_colors: color(2.0),
        middle_colors: color(0.0),
        textures: GroundTextures::new(vec![0], vec![plain_texture()], plain_texture()),
        breakup: Breakup::new([1; 2], &[255]).unwrap(),
        footing_climate: blocks(128, 128),
        ice: None,
    }
}

/// A texture that changes no colour.
fn plain_texture() -> Overlay {
    Overlay::of(&[[crate::pipeline::palette::srgb_to_linear(0.5); 3]])
}

/// Flat ground: red 1 and gloss 0.25 for the soil, 2 and 0.5 for the bedrock.
pub(in crate::planet) fn plain_ground() -> Ground {
    ground(true, vec![tile(1, |_, _| 0.0)], |_, _| (0, 0))
}

/// The direction of a place in the global maps, 0 to 1. The latitude is that of the arcsine of the shader.
fn direction(u: f64, v: f64) -> DVec3 {
    let (mut low, mut high) = (-1.0, 1.0);
    for _ in 0..60 {
        let sine = (low + high) / 2.0;
        let at = Mapping { radius: 1.0, cells: [1; 2], tiles: 1.0, offsets_in_2d: false }.spot(DVec3::new(0.0, 0.0, sine)).global[1];
        if at > v { low = sine } else { high = sine }
    }
    let longitude = (u - 0.5) * std::f64::consts::TAU + std::f64::consts::PI;
    let level = (1.0 - low * low).sqrt();
    DVec3::new(level * longitude.cos(), level * longitude.sin(), low)
}

/// The height at a place in cells of the splat map.
fn height(ground: &Ground, x: f64, y: f64) -> f64 {
    ground.height_at(direction(x / CELLS as f64, y / CELLS as f64), 0.0) + 0.5
}

fn near(found: f64, wanted: f64) -> bool {
    (found - wanted).abs() < 1e-5
}

/// Four tiles in a square of cells: right is one more, down is ten more. A mix of the wrong cells, or of the right
/// ones in another order, has another height.
#[test]
fn a_point_is_a_mix_of_its_cell_and_the_next_ones_right_and_down() {
    let tiles = [0.0, 1.0, 10.0, 11.0].map(|value| tile(1, move |_, _| value)).into();
    let ground = ground(true, tiles, |column, row| ((column % 2 + row % 2 * 2) as u8, 0));
    // 1/4 of the way the part of the next cell is 0.103515625, not 1/4.
    let quarter = 0.103_515_625;
    for (x, y, wanted) in [
        (4.0, 4.0, 0.0), (5.0, 4.0, 1.0), (4.0, 3.0, 10.0),
        (4.25, 4.0, quarter), (4.0, 4.25, 10.0 * quarter), (4.25, 4.5, quarter + 5.0),
    ] {
        let found = height(&ground, x, y);
        assert!(near(found, wanted), "{x}, {y}: {found} is not {wanted}");
    }
}

/// The last column and the first one are neighbours. Below the last row there is no other row.
#[test]
fn the_splat_map_closes_around_the_body() {
    let tiles = vec![tile(1, |_, _| 0.0), tile(1, |_, _| 1.0)];
    let ground = ground(true, tiles, |column, row| (u8::from(column == 0 || row == 0), 0));
    let found = [7.0, 7.5, 7.999_999].map(|x| height(&ground, x, 4.0));
    assert!(near(found[0], 0.0) && near(found[1], 0.5) && near(found[2], 1.0), "{found:?}");
    assert!(near(height(&ground, 0.0, 4.0), 1.0));
    assert!(near(height(&ground, 4.0, 7.9), 0.0));
}

/// The tile has another value in each texel, so the height says which one was read.
#[test]
fn both_kinds_of_offset_move_the_tile() {
    let numbers = || vec![tile(256, |column, row| (column + 1000 * row) as f32)];
    // 0x21 is 1/16 right and 2/16 down, or 33/256 both ways. 4 tiles on 8 cells: cell 4 is at the start of a tile.
    for (in_2d, column, row) in [(true, 16.0, 32.0), (false, 33.0, 33.0)] {
        let found = height(&ground(in_2d, numbers(), |_, _| (0, 0x21)), 4.0, 4.0);
        assert!((found - (column + 1000.0 * row)).abs() < 0.02, "{in_2d}: {found}");
    }
}

/// One texel of the tile is high. A grid of points that picks texels has it in few points or in none.
#[test]
fn a_step_over_the_texels_gets_the_average_of_the_tile() {
    let spike = ground(true, vec![tile(16, |column, row| if (column, row) == (0, 0) { 256.0 } else { 0.0 })], |_, _| (0, 0));
    assert!(near(height(&spike, 4.0, 4.0), 256.0));
    let coarse = |x: f64| spike.height_at(direction(x / CELLS as f64, 0.5), 1e6) + 0.5;
    assert!([4.0, 4.3, 5.9].into_iter().all(|x| near(coarse(x), 1.0)), "{}", coarse(4.3));
}

/// Column 4 of the climate map is humid and the others are dry. At cell 4 its centre is read, not the edge.
#[test]
fn the_climate_map_is_read_half_a_cell_further() {
    let mut ground = ground(true, vec![tile(1, |_, _| 0.0)], |_, _| (0, 0));
    ground.climate = Map::repeating([CELLS as u32; 2], (0..CELLS * CELLS).map(|cell| [if cell % CELLS == 4 { 0.75 } else { 0.0 }, 0.5]).collect(), 0.5).unwrap();
    // Red is the humidity, from a table of 2 x 2 texels.
    ground.near_colors = Map::table([(2, [0.25, 0.75, 0.25, 0.75].map(|red| [red, 0.0, 0.0, 0.0]).to_vec())]);
    let red = |x: f64| ground.color_at(direction(x / CELLS as f64, 0.5), 0.0).far[0];
    assert!((red(4.0) - 0.75).abs() < 1e-5 && (red(4.5) - 0.375).abs() < 1e-5 && (red(5.0) - 0.25).abs() < 1e-5, "{} {}", red(4.0), red(4.5));
}

#[test]
fn steep_ground_has_the_colour_of_bedrock_unless_it_is_dry() {
    let color = |humidity: f32, normal: [f32; 2], v: f64| {
        let mut tile = tile(1, |_, _| 0.0);
        tile.climate = Map::repeating([1; 2], vec![[humidity, 0.5]], 0.5).unwrap();
        tile.normal = Map::repeating([1; 2], vec![normal], 0.5).unwrap();
        ground(true, vec![tile], |_, _| (0, 0)).color_at(direction(0.3, v), 0.0).far[0]
    };
    // A normal 0.7 to the side is 0.714 up: 0.286 of slope. 0.5 to the side is 0.134.
    for v in [0.5, 0.1] {
        assert_eq!([color(0.5, [0.7, 0.0], v), color(0.5, [0.0, -0.7], v), color(0.5, [0.5, 0.0], v), color(0.2, [0.7, 0.0], v)], [2.0, 2.0, 1.0, 1.0]);
    }
    // The limit of the mask, 0.01, is a little over the start of the slope.
    assert_eq!([0.2, 0.207, 0.209].map(|slope| is_bedrock(slope, 0.2, 1.0)), [false, false, true]);
}

fn planet(change: impl FnOnce(&mut serde_json::Value), files: &[(&str, Vec<u8>)]) -> (super::super::tests::Archive, Planet) {
    let mut json = body_json();
    change(&mut json["data"]);
    let body = zip(&[("moon1.ale", ale(&[(crch::PLANET, json.to_string().as_bytes())]))]);
    let mut all = vec![
        (r"Data\System\Test\moon1.socpak", body),
        (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(SURFACE)),
        (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
        (r"Data\Textures\Moon\s.dds", vec![0]),
        (r"Data\Textures\Moon\h.dds", vec![0]),
    ];
    all.extend(files.iter().cloned());
    let archive = archive(&all);
    let planet = crate::planet::find_planet(&archive.p4k, "moon1").unwrap();
    (archive, planet)
}

const CENTRE: [f64; 3] = [2.0, 0.0, 0.0];

#[test]
fn a_body_with_another_kind_of_ground_is_refused() {
    let changes: [(fn(&mut serde_json::Value), &str); 2] = [
        (|data| data["General"]["tSphere"]["bGasGiant"] = true.into(), "gas giant"),
        (|data| data["General"]["tSphere"]["bHemisphereMapping"] = true.into(), "hemisphere"),
    ];
    for (change, reason) in changes {
        let (archive, planet) = planet(change, &[]);
        let errors = [
            Ground::load(&archive.p4k, &planet).err().unwrap(),
            plan_area(&archive.p4k, &planet, CENTRE, 100.0, None).unwrap_err(),
            highest_ground(&planet).unwrap_err(),
        ].map(|error| error.to_string());
        assert!(errors.iter().all(|error| error.starts_with(r"Data\System\Test\moon1.socpak: ") && error.contains(reason)), "{errors:?}");
    }
}

/// A body with the newer ground has more settings, and a missing one is an error of the body.
#[test]
fn a_v5_body_needs_its_own_settings() {
    let mut json = body_json();
    json["data"]["General"]["bV5Planet"] = "eV5".into();
    let body = zip(&[("moon1.ale", ale(&[(crch::PLANET, json.to_string().as_bytes())]))]);
    let archive = archive(&[
        (r"Data\System\Test\moon1.socpak", body),
        (r"Data\Textures\Moon\surface.mtl", crate::test_xml::encode(SURFACE)),
        (r"Data\Textures\Moon\odd_splat_name.dds", vec![0]),
        (r"Data\Textures\Moon\s.dds", vec![0]),
        (r"Data\Textures\Moon\h.dds", vec![0]),
    ]);
    let error = crate::planet::find_planet(&archive.p4k, "moon1").unwrap_err().to_string();
    assert!(error.contains("moon1.ale") && error.contains("missing field `bMediumLayerEnabled`"), "{error}");
}

#[test]
fn the_cost_of_an_area_comes_from_its_points() {
    let eco = |guid: &str| json!({ "GUID": guid, "Textures": {
        "elevationTexture": "a/A.r16", "ecoSystemClimateTexture": "a/c.dds", "ecoSystemNormalTexture": "a/n.tif",
        "ObjectPresetSpawnMask": "a/m.r8",
    }}).to_string().into_bytes();
    let files = [
        // The case of the GUID and of the path is not that of the planet data.
        (r"Data\Libs\EcoSystems\x\one.eco", eco("ABC")),
        (r"Data\Textures\planets\terrain\a\a.r16", vec![0; 2 * 64 * 64]),
        (r"Data\Textures\planets\terrain\a\c.dds", vec![0]),
        (r"Data\Textures\planets\terrain\a\n.dds", vec![0]),
        (r"Data\Textures\planets\terrain\a\m.r8", vec![0]),
    ];
    let (archive, planet) = planet(|_| {}, &files);
    // 4 cells and 2 cells per tile: 2 tiles from pole to pole, 64 texels each.
    let finest = std::f64::consts::PI * 295_000.0 / 128.0;
    let plan = |step: Option<f64>| plan_area(&archive.p4k, &planet, CENTRE, 10.0 * finest, step).unwrap();
    // No step is finer than the ground, and a width that does not divide by the step gets a smaller one.
    for (step, side) in [(None, 11), (Some(1.0), 11), (Some(5.0 * finest), 3), (Some(4.0 * finest), 4)] {
        let (area, cost) = plan(step);
        assert_eq!((area.side(), area.points(), cost.blocked), (side, u64::from(side).pow(2), None), "{step:?}");
        assert!((cost.finest_step - finest).abs() < 1e-6 && (cost.step * f64::from(side - 1) - 10.0 * finest).abs() < 1e-6);
        assert!(cost.points > area.points(), "with the rings");
    }
    let [few, many] = [Some(5.0 * finest), None].map(|step| plan(step).1);
    assert!(few.memory < many.memory && few.file < many.file);

    let gone = planet_with_tile("abd");
    let error = plan_area(&gone.0.p4k, &gone.1, CENTRE, 1000.0, Some(10.0)).unwrap_err().to_string();
    assert!(error.contains("no .eco file has the GUID abd"), "{error}");
}

fn planet_with_tile(guid: &str) -> (super::super::tests::Archive, Planet) {
    planet(|data| data["General"]["uniqueEcoSystemsGUIDs"] = json!([guid]), &[])
}

#[test]
fn an_area_is_a_grid_around_its_centre() {
    let (_archive, planet) = planet(|_| {}, &[]);
    let radius = f64::from(planet.radius);
    let area = Area::new(&planet, CENTRE, 2000.0, 1000.0).unwrap();
    assert_eq!((area.side(), area.points(), area.step()), (3, 9, 1000.0));
    assert_eq!(area.direction(1, 1), [1.0, 0.0, 0.0]);
    // Columns go east and rows go north, 1000 m along the ground.
    let angle = 1000.0 / radius;
    for ([column, row], wanted) in [([2, 1], [angle.cos(), angle.sin(), 0.0]), ([1, 2], [angle.cos(), 0.0, angle.sin()])] {
        let found = area.direction(column, row);
        assert!(found.iter().zip(wanted).all(|(found, wanted)| (found - wanted).abs() < 1e-12), "{found:?}");
    }
    assert_eq!(area.collect(|up| up.to_array())[5], area.direction(2, 1));

    // Points of the widest area are at most a step apart, also in a corner and at a pole.
    let widest = std::f64::consts::FRAC_PI_4 * radius;
    let area = Area::new(&planet, [0.0, 0.0, -1.0], widest, widest / 10.0).unwrap();
    let apart = |a: (u32, u32), b: (u32, u32)| DVec3::from(area.direction(a.0, a.1)).angle_between(area.direction(b.0, b.1).into()) * radius;
    for (a, b) in [((5, 5), (6, 5)), ((9, 10), (10, 10)), ((0, 5), (1, 5)), ((5, 0), (6, 0))] {
        assert!((0.8..1.000_001).contains(&(apart(a, b) / area.step())), "{a:?} {b:?}");
    }

    for (centre, width, step) in [([0.0; 3], 10.0, 1.0), (CENTRE, 0.0, 1.0), (CENTRE, widest * 1.01, 1e4), (CENTRE, 10.0, 0.0), (CENTRE, 10.0, -1.0), (CENTRE, 10.0, f64::NAN), (CENTRE, 1e5, 1e-9)] {
        assert!(Area::new(&planet, centre, width, step).is_err(), "{centre:?} {width} {step}");
    }

    // 4000 steps are the most.
    let blocked = |step: f64| Area::new(&planet, CENTRE, 8000.0, step).unwrap().blocked();
    assert_eq!(blocked(8000.0 / 4000.0), None);
    let reason = blocked(1.0).unwrap();
    assert!(reason.contains("8 km wide with a point each 1.00 m has 64 million points, and at most 16 million fit. Take a detail of 2.00 m or more"), "{reason}");
}

#[test]
fn a_point_says_which_width_has_it() {
    let (_archive, planet) = planet(|_| {}, &[]);
    let area = Area::new(&planet, CENTRE, 2000.0, 1000.0).unwrap();
    let up = |east: f64, north: f64| area.at([east, north].map(|metres| metres / f64::from(planet.radius)));
    for (point, wanted) in [(up(300.0, -400.0), 800.0), (up(-700.0, 0.0), 1400.0), (up(0.0, 0.0), 0.0)] {
        assert!((area.width_to(point) - wanted).abs() < 1e-6, "{}", area.width_to(point));
    }
    assert_eq!(area.width_to(-up(0.0, 0.0)), f64::INFINITY);
    // No point of a circle of 700 m needs less than the least width, and the nearest one not much more.
    for (east, north) in [(0.0, 0.0), (900.0, -300.0), (4000.0, 4000.0), (-20_000.0, 90_000.0), (250_000.0, 200_000.0)] {
        let (middle, angle) = (up(east, north), 700.0 / 295_000.0);
        let least = area.least_width_to(middle, angle);
        let (first, second) = middle.any_orthonormal_pair();
        let needed = (0..720).map(|turn| {
            let (sine, cosine) = (f64::from(turn) / 720.0 * std::f64::consts::TAU).sin_cos();
            area.width_to(middle * angle.cos() + (first * cosine + second * sine) * angle.sin())
        }).fold(f64::INFINITY, f64::min);
        assert!(least <= needed + 1e-6 && (needed - least < 1000.0), "{east} {north}: {least} {needed}");
    }

    let point = up(1200.0, 0.0);
    assert_eq!([0.0, 199.0, 201.0].map(|margin| area.contains(point, margin)), [false, false, true]);
    let wide = area.with_width(2401.0);
    assert!(wide.contains(point, 0.0) && wide.centre() == area.centre() && !wide.contains(up(0.0, 1201.0), 0.0));
}

/// A wide step takes the mean of the colours: the slope of a tile is steep on one half of it, and in the mean it is not.
#[test]
fn a_wide_step_keeps_its_share_of_bedrock() {
    let mut steep = tile(4, |_, _| 0.5);
    steep.normal = Map::repeating([4; 2], (0..16).map(|texel| if texel % 4 < 2 { [0.0, 0.8] } else { [0.0, 0.0] }).collect(), 0.5).unwrap();
    let ground = ground(false, vec![steep], |_, _| (0, 0));
    let up = direction(0.31, 0.49);
    // Four texels: one tile of the equator mapping.
    let step = std::f64::consts::PI * 1000.0 / 4.0;
    assert_eq!(ground.color_at(up, step).far[0], 1.0, "the colour of the mean slope is that of flat ground");
    let red = ground.mean_color(up, step).far[0];
    assert!((1.2..1.8).contains(&red), "{red}");
    assert_eq!(ground.mean_color(up, 0.0), ground.color_at(up, 0.0));
}

/// Soil has the middle table from some distance on and its texture close by. Bedrock has no middle table, and another texture.
#[test]
fn the_colour_depends_on_the_distance() {
    let mut ground = plain_ground();
    ground.near_colors = Map::table([(1, vec![[0.2, 0.2, 0.2, 0.25]])]);
    ground.middle_colors = Map::table([(1, vec![[0.4, 0.2, 0.0, 0.1]])]);
    ground.bedrock_colors = Map::table([(1, vec![[0.3, 0.3, 0.3, 0.5]])]);
    // Under the grey in the middle an overlay is a factor: 0.107 of 0.214 makes half of the light.
    let half = Overlay::of(&[[crate::pipeline::palette::srgb_to_linear(0.5) / 2.0; 3]]);
    ground.textures = GroundTextures::new(vec![0], vec![half], plain_texture());
    let same = |found: [f32; 3], wanted: [f32; 3]| assert!(found.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-5), "{found:?} is not {wanted:?}");
    // The noise is 1 everywhere, so the share is 4 times the cover.
    let colors = ground.color_at(direction(0.3, 0.5), 0.0);
    same(colors.far, [0.28, 0.2, 0.12]);
    same(colors.middle, [0.14, 0.1, 0.06]);
    same(colors.close, [0.1; 3]);
    // The texture of the material lies over a colour without its mean. The ground is flat, so it is soil.
    same(colors.bare, [0.2; 3]);
    same(colors.soil, [0.5, 0.5, -0.01 - 0.2 / 0.8 * 0.3]);
    // The middle table has no smoothness, and its share is 0.4.
    same(colors.gloss, [0.25, 0.15, 0.0]);
    ground.bedrock_slope = -1.0;
    let colors = ground.color_at(direction(0.3, 0.5), 0.0);
    for color in [colors.close, colors.middle, colors.far, colors.bare] {
        same(color, [0.3; 3]);
    }
    assert!(colors.soil[2] > 0.0, "{colors:?}");
    same(colors.gloss, [0.5, 0.5, 0.0]);
}

/// An object stands on the same ground, in steps of 32-bit numbers: 1/32 m on a body of 295 km.
#[test]
fn an_object_stands_on_the_ground_in_steps() {
    let mut ground = ground(true, vec![tile(64, |column, _| column as f32), tile(64, |_, row| 100.0 + row as f32)], |column, row| ((column + row) as u8 % 2, 0x21));
    ground.mapping.radius = 295_000.0;
    for (x, y) in [(4.2, 4.1), (1.7, 3.6), (6.3, 0.9), (2.5, 7.2)] {
        let up = direction(x / CELLS as f64, y / CELLS as f64).normalize();
        let (found, exact) = (ground.object_height(up), ground.height_at(up, 0.0));
        assert!((found - exact).abs() < 0.03 && (found * 32.0).fract() == 0.0, "{x}, {y}: {found} is not {exact}");
    }
    // Ice hides the ground, and what is far below it does not count.
    ground.ice = Some(900.0);
    assert_eq!(ground.object_height(direction(0.5, 0.5).normalize()), 860.0);
}

#[test]
fn the_soil_of_an_object_is_the_mix_of_the_maps() {
    let mut ground = ground(true, vec![tile(1, |_, _| 0.0), tile(1, |_, _| 0.0)], |column, _| ((column % 2) as u8, 0));
    ground.influence = [64.0 / 255.0; 2];
    ground.tiles[1].footing = Footing { climate: blocks(255, 0), spawn_mask: Mask::new(vec![201]).unwrap() };
    let soil = |x: f64| ground.object_soil(direction(x / CELLS as f64, 0.5));
    // 1/10 of the way the part of the next cell is 0.00856: 1.7, 100.5 and 199.3 lose their fraction.
    assert_eq!([4.1, 4.5, 4.9].map(|x| soil(x).mask), [1, 100, 199]);
    // The body has 128 of 255, which is entry 64 of 128. 255 and 0 in the tile move it by half of 64, a little less here.
    assert_eq!([4.1, 4.9].map(|x| soil(x).entry), [[64, 64], [80, 48]]);
    assert_eq!(soil(4.5).climate, [191, 64]);
    // The place has the same climate in steps of 1/65535.
    assert_eq!([4.1, 4.9].map(|x| soil(x).place_climate.map(|value| usize::from(value >> 9))), [4.1, 4.9].map(|x| soil(x).entry));
    assert_eq!(ground.object_colors([0, 65535]), [[1.0, 0.0, 0.0, 0.25], [2.0, 0.0, 0.0, 0.5]]);
}

#[test]
fn the_normal_of_an_object_points_up_and_leans_down_the_slope() {
    // 1 m of height for each texel, and 4 tiles of 64 texels from pole to pole.
    let mut ground = ground(true, vec![tile(64, |_, row| row as f32)], |_, _| (0, 0));
    let up = direction(4.3 / CELLS as f64, 4.3 / CELLS as f64).normalize();
    let height = ground.object_height(up);
    let texel = std::f64::consts::PI * 1000.0 / 256.0;
    let normal = ground.object_normal(up, height, 2.0);
    // The height grows to the south, so the normal leans to the north.
    let north = (DVec3::Z - up * up.z).normalize();
    assert!((normal.dot(north) - 1.0 / texel.hypot(1.0)).abs() < 5e-3 && normal.dot(up) > 0.99, "{normal}");
    ground.tiles[0] = tile(1, |_, _| 0.0);
    assert!(ground.object_normal(up, ground.object_height(up), 2.0).dot(up) > 0.999_99);
}

#[test]
fn an_area_knows_what_is_inside() {
    let (_archive, planet) = planet(|_| {}, &[]);
    let area = Area::new(&planet, CENTRE, 2000.0, 1000.0).unwrap();
    let at = |east: f64, north: f64| DVec3::new(1.0, (east / 295_000.0).tan(), (north / 295_000.0).tan()).normalize();
    assert!(area.contains(at(999.0, -999.0), 0.0) && !area.contains(at(1001.0, 0.0), 0.0) && area.contains(at(1001.0, 0.0), 2.0) && !area.contains(at(0.0, -1003.0), 2.0));
    assert!(!area.contains(-DVec3::X, 1e9));
    assert!((area.corner() * 295_000.0 - 2.0_f64.sqrt() * 1000.0).abs() < 0.1);
}
