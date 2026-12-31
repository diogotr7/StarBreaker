//! LIVE proof of the values of the object and of the cover (WOR-4771), of
//! the number that picks the tint of a plant (WOR-4780), and of the season and
//! the health of a plant (WOR-4833): the
//! compiled shader of the game and the graph of the material give the same
//! surface for the same fixed values.
//!
//! The shader side is the reference interpreter on the SPIR-V. Its leaves get
//! the values of the binding: those of the material, the words of the engine,
//! and for each [`MeshSource::Object`] the fixed value of the object. The graph
//! side is the variant that the export writes (the export itself proves the
//! written file against the variant, `tidy::check`). Its inputs get the values
//! that the export writes for the material ([`Variant::live`]).
//!
//! The season of a plant comes from the vertex shader of the game
//! ([`vertex_outputs`]), which gets the words of the instance.
//!
//! The paths are test subjects, never production selectors. Set STARBREAKER_TEST_P4K to an
//! archive path, or use normal discovery.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::{MeshSource, TableBinding};
use starbreaker_shadergraph::difftest::RandomInputs;
use starbreaker_shadergraph::graph::{Inputs, Kind, TexMode, TexRead};
use starbreaker_shadergraph::interp::interpret;
use starbreaker_shadergraph::bind::SEASON;
use starbreaker_shadergraph::variant::{Binding, LiveValue, Variant};
use starbreaker_shadergraph::vertex::{OBJECT_SIZE, input_leaf, pixel_inputs};
use starbreaker_shadergraph::{MeshAttribute, Module};

use super::{Prepared, ShaderGraphs, TRANSLATOR_STACK, load_material_file};
use crate::mtl::SubMaterial;
use crate::planet::Season;

/// A bark and two rocks whose vertex stage has a tessellation shader, and a
/// bark without. The last has `WorldSpaceLayerTiling`: the size of the object
/// scales the UV of its layers and of its cover (WOR-4758). The bool: the material takes a cover. `BiomeAccumulationAmount`
/// raises the cover, and with 0 it stays below the surface.
const SUBJECTS: [(&str, &str, bool); 4] = [
    ("objects/planets/flora/tree/picea_mariana_01/picea_mariana_01.mtl", "bark01", true),
    ("objects/planets/flora/moss/moss_blobs_02/moss_blobs_02_green.mtl", "rock_a", false),
    ("objects/planets/flora/bush/sunset_berry_01/sunset_berry_01_green.mtl", "bark", true),
    ("objects/planets/geology/scree/angular_01/bld_a/angular_01_default_bld_a.mtl", "1001", true),
];
/// Plants whose tint is a column of a texture (`%LUT_TINTING`): with one row
/// of it, and with two rows that a mask selects.
const TINTED: [(&str, &str); 2] = [
    ("objects/planets/flora/moss/moss_tiny_01/moss_tiny_01_green.mtl", "moss"),
    ("objects/planets/flora/grass/cotton_grass_01/cotton_grass_01.mtl", "cotton"),
];
/// Plants whose colour changes with the season (`Vegetation` with no
/// `%DISABLE_SEASON`), and what of the plant changes it.
const SEASONAL: [(&str, &str, ChangedBy); 5] = [
    ("objects/planets/flora/grass/grass_01/grass_01_a.mtl", "atlas", ChangedBy::RuleAndNumber),
    ("objects/planets/flora/tree/betula_01/betula_01.mtl", "atlas", ChangedBy::RuleAndNumber),
    ("objects/planets/flora/bush/corylus_02/corylus_02_dead.mtl", "atlas", ChangedBy::Nothing),
    ("objects/planets/flora/bush/retama_01/retama_01.mtl", "leaves", ChangedBy::RuleAndNumber),
    ("objects/planets/flora/grass/high_grass_dry_01/shrubs_mix_01.mtl", "high_grass_dry", ChangedBy::Rule),
];
/// What of a plant changes its season and health.
#[derive(Clone, Copy, PartialEq)]
enum ChangedBy {
    /// The rule that placed it, and its number.
    RuleAndNumber,
    /// `RandomSeasonOffsetRange` is 0: not the number.
    Rule,
    /// `%DEBUG_SEASON`: the material has one season and one health for all plants.
    Nothing,
}
const NUMBER: &str = "object_number";
const COVERS: &str = "Data\\Materials\\planets\\layers\\surfacegroups\\";
const TRIALS: u64 = 48;

type Values = BTreeMap<&'static str, [f32; 3]>;

/// The values of an object in snow. `shade` changes the colours.
fn place(shade: f32) -> Values {
    BTreeMap::from([
        ("ground_color", [0.30 * shade, 0.20, 0.10]),
        ("ground_gloss", [0.25, 0.0, 0.0]),
        ("bedrock_color", [0.12, 0.18 * shade, 0.24]),
        ("bedrock_gloss", [0.40, 0.0, 0.0]),
        ("up_direction", [0.0, 0.6, 0.8]),
        ("cover_color", [0.70, 0.75, 0.80 * shade]),
        ("cover_smoothness", [0.35, 0.0, 0.0]),
        ("cover_slope_limit", [0.1, 0.0, 0.0]),
        ("cover_falloff", [0.5, 0.0, 0.0]),
        ("cover_faces_up", [1.0, 0.0, 0.0]),
        ("size", [1.75, 0.0, 0.0]),
    ])
}

/// One pixel: what the shader and the graph read.
struct Pixel<'a> {
    seed: u64,
    binding: &'a TableBinding<'a>,
    mesh: &'a BTreeMap<String, MeshSource>,
    object: &'a Values,
    /// The texture arrays of the cover: another image than the others.
    cover_images: &'a BTreeSet<String>,
    /// The values of the inputs of the graph. The shader has no such leaf.
    live: &'a BTreeMap<String, LiveValue>,
    /// What the vertex shader gives the pixel shader ([`vertex_outputs`]).
    vertex: &'a BTreeMap<String, f32>,
}

impl Pixel<'_> {
    fn random(&self, name: &str) -> f32 {
        f32::from_bits(RandomInputs { seed: self.seed }.leaf(Kind::F, name))
    }

    fn uv(&self, [u, v, u2, v2, offset]: &[f32; 5]) -> f32 {
        let uv = |set, c| self.attribute(set, c);
        let (a, b) = (MeshAttribute::Uv, MeshAttribute::Uv2);
        u * uv(a, 0) + v * uv(a, 1) + u2 * uv(b, 0) + v2 * uv(b, 1) + offset
    }

    /// A tangent frame of the world and values from 0 to 1 for the others.
    fn attribute(&self, attribute: MeshAttribute, component: u8) -> f32 {
        let c = usize::from(component);
        let unit = |v: [f32; 3]| {
            let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.map(|x| x / length)
        };
        let cross = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3]);
        let turn = self.seed as f32 * 0.7;
        let normal = unit([turn.sin(), 0.4, turn.cos()]);
        let tangent = unit(cross([0.0, 1.0, 0.0], normal));
        match attribute {
            MeshAttribute::Normal => normal[c],
            MeshAttribute::Tangent => tangent[c],
            MeshAttribute::Bitangent => cross(normal, tangent)[c],
            // The shader normalizes the position in the object, and the origin
            // has no direction: 0 / 0 there. So the range is 1 down to above 0.
            MeshAttribute::Position => 1.0 - self.random(&format!("{attribute:?}.{c}")).abs().fract(),
            _ => self.random(&format!("{attribute:?}.{c}")).abs().fract(),
        }
    }
}

impl Inputs for Pixel<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        if let Some(live) = self.live.get(name) {
            // The byte with the number is also the wear.
            if let Some(number) = self.object.get(NUMBER).filter(|_| live.live.name == "Instance Wear") {
                return (number[0] * (1.0 / 255.0)).to_bits();
            }
            return live.value.unwrap_or_else(|| panic!("the material has no value for {name}")).to_bits();
        }
        if name == SEASON {
            return self.object[SEASON][0].to_bits();
        }
        if name == SEASON_WORD {
            return season_word(self.object);
        }
        if let Some((attribute, component)) = starbreaker_shadergraph::bind::parse_mesh_leaf(name) {
            return self.attribute(attribute, component).to_bits();
        }
        if let Some([a, b]) = self.binding.product(name) {
            return (f32::from_bits(self.leaf(kind, &a)) * f32::from_bits(self.leaf(kind, &b))).to_bits();
        }
        // The shader reads the whole word of the instance, the graph its number.
        if let (Kind::I, Some(MeshSource::Object(value))) = (kind, self.mesh.get(&format!("{name}[0:8]"))) {
            return self.object[value.name.as_str()][0] as u32;
        }
        match self.mesh.get(name) {
            Some(MeshSource::Attribute { attribute, component }) => return self.attribute(*attribute, *component).to_bits(),
            Some(MeshSource::Constant(value)) => return value.to_bits(),
            Some(MeshSource::UvAffine(coefficients)) => return self.uv(coefficients).to_bits(),
            Some(MeshSource::UvAffineCells(a)) => {
                let size = |cell: &str| if cell == OBJECT_SIZE { self.object["size"][0] } else { panic!("no value for {cell}") };
                return a.cells.iter().fold(self.uv(&a.base), |sum, (cell, c)| sum + size(cell) * self.uv(c)).to_bits();
            }
            Some(MeshSource::OfObject(_)) => return self.vertex[name].to_bits(),
            Some(MeshSource::Object(value)) => {
                let number = self.object[value.name.as_str()][usize::from(value.component.unwrap_or(0))];
                return if kind == Kind::F { number.to_bits() } else { u32::from(number > 0.5) };
            }
            _ => {}
        }
        if let Some(bits) = self.binding.value(kind, name) {
            return bits;
        }
        if let Some(value) = self.binding.constant(name).filter(|_| kind == Kind::F) {
            return value.to_bits();
        }
        RandomInputs { seed: self.seed }.leaf(kind, name)
    }

    fn texture(&mut self, read: &TexRead, coords: &[f32], _: Option<f32>) -> [f32; 4] {
        if let Some(texel) = self.binding.constant_texture(&read.image) {
            return texel;
        }
        let image = if self.cover_images.contains(&read.image) { "cover" } else { "material" };
        let read = TexRead { image: image.to_owned(), sampler: String::new(), mode: TexMode::Auto, coords: 2 };
        RandomInputs { seed: 0 }.texture(&read, &coords[..2], None)
    }
}

/// A whole number or the season, as the half float in the low bits of a word.
fn half(value: f32) -> u32 {
    if value == 0.0 { 0 } else { (value.to_bits() >> 13) - (112 << 10) }
}

/// The word of the engine with the season at the camera in its low half. The
/// vertex shader reads it for a plant of a planet, and the pixel shader in the
/// build for one object.
const SEASON_WORD: &str = "CB_PER_VIEW_COMMON.g_PlanetData.y";

/// The other half is not the season.
fn season_word(object: &Values) -> u32 {
    half(0.75) << 16 | half(object[SEASON][0])
}

/// A vertex of a plant: what the vertex shader of the game reads.
struct Vertex<'a> {
    binding: &'a TableBinding<'a>,
    object: &'a Values,
}

impl Inputs for Vertex<'_> {
    fn leaf(&mut self, kind: Kind, name: &str) -> u32 {
        let byte = |name: &str| (self.object[name][0] * 255.0).round() as u32;
        let member = |member: &str| name.starts_with("cbMassiveInstancing.") && name.ends_with(member);
        if member("].matInfo.y") {
            // `UnpackUint4` has the highest byte first: the zone, the health and
            // the offset. The lowest byte has no reader here.
            return 0x4d00_004d | byte("health") << 16 | byte("season_offset") << 8;
        }
        if member("].matInfo.w") {
            return half(self.object[NUMBER][0]);
        }
        if name == SEASON_WORD {
            return season_word(self.object);
        }
        if name.starts_with("in.var.") {
            return RandomInputs { seed: 1 }.leaf(kind, name);
        }
        self.binding.value(kind, name).unwrap_or(0)
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        [0.0; 4]
    }
}

/// The pixel inputs that the vertex shader makes from the words of the object,
/// by leaf, from the compiled vertex shaders of the game.
fn vertex_outputs(graphs: &ShaderGraphs, family: &str, prepared: &Prepared, binding: &TableBinding, mesh: &BTreeMap<String, MeshSource>, object: &Values) -> BTreeMap<String, f32> {
    let wanted: BTreeSet<&String> = mesh.iter().filter(|(_, source)| matches!(source, MeshSource::OfObject(_))).map(|(leaf, _)| leaf).collect();
    if wanted.is_empty() {
        return BTreeMap::new();
    }
    let pixel = &prepared.selected.colour;
    let inputs = pixel_inputs(&Module::parse(&pixel.spirv).unwrap()).unwrap();
    let shaders = graphs.shared.opened().unwrap().feeding_spirv(family, prepared.selected.vertex_entry.as_deref(), pixel);
    let run = |spirv: &Vec<u8>| {
        let given = interpret(&Module::parse(spirv).unwrap(), &mut Vertex { binding, object }).unwrap().outputs;
        let names = starbreaker_shadercache::reflect::reflect(spirv).unwrap().outputs;
        let mut found = BTreeMap::new();
        for (location, name, count) in &inputs {
            let output = names.iter().find(|output| output.location == *location).expect("the vertex shader gives each input");
            let mut bits = Vec::new();
            given[&output.name].flatten(&mut bits);
            found.extend(bits.into_iter().take(*count).enumerate().map(|(i, bits)| (input_leaf(name, *count, i), f32::from_bits(bits))));
        }
        found.retain(|leaf, _| wanted.contains(leaf));
        assert_eq!(found.len(), wanted.len(), "{wanted:?}");
        found
    };
    let all: Vec<_> = shaders.iter().map(run).collect();
    assert!(all.iter().all(|found| *found == all[0]), "{all:?}");
    all[0].clone()
}

/// The packed albedo of `variant` in each trial, after the comparison with `module`.
/// With no `module` there is no comparison.
fn compared<'a>(module: Option<&Module>, variant: &Variant, pixel: impl Fn(u64) -> Pixel<'a>, what: &str) -> Vec<[f32; 3]> {
    // Channels that no surface value reads are 0 in the variant (`drawn`):
    // the opacity of the albedo, and the last two of the specular target.
    let targets = starbreaker_shadergraph::tidy::surface::Targets::from_roots(&(0..variant.roots.len() as u32).collect::<Vec<_>>()).unwrap();
    let unread = [targets.albedo[3], targets.specular[2], targets.specular[3]];
    let (mut colours, mut wrong) = (Vec::new(), Vec::new());
    for seed in 0..TRIALS {
        let ours = variant.graph.evaluate(&variant.roots, &mut pixel(seed));
        let colour = |ours: &[u32]| [0, 1, 2].map(|c| f32::from_bits(ours[targets.albedo[c] as usize]));
        colours.push(colour(&ours));
        let Some(module) = module else { continue };
        let shader = interpret(module, &mut pixel(seed)).unwrap();
        assert_eq!(ours[variant.roots.len() - 1] != 0, shader.discarded, "{what}, trial {seed}: the discard");
        let ours: Vec<f32> = ours.into_iter().map(f32::from_bits).collect();
        for target in 0..3 {
            let name = format!("SV_TARGET{target}");
            let (_, value) = shader.outputs.iter().find(|(output, _)| output.ends_with(&name)).expect("a G-buffer target");
            let mut bits = Vec::new();
            value.flatten(&mut bits);
            for (channel, want) in bits.into_iter().map(f32::from_bits).enumerate() {
                let place = target * 4 + channel;
                if shader.discarded || unread.contains(&(place as u32)) {
                    continue;
                }
                let got = ours[place];
                if !(want.is_finite() && (want - got).abs() <= 1e-3 * want.abs().max(1.0)) {
                    wrong.push(format!("trial {seed}, target {target} channel {channel}: the shader gives {want}, the graph {got}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{what}: {} values differ:\n{}", wrong.len(), wrong.join("\n"));
    colours
}

/// The albedo of the material `sub` on an object with the values `object`,
/// after the comparison of the shader and the graph.
fn colours(graphs: &mut ShaderGraphs, p4k: &MappedP4k, sub: &SubMaterial, object: &Values, what: &str) -> Vec<[f32; 3]> {
    graph_colours(graphs, p4k, sub, object, what, true)
}

/// The albedo of the material `sub` on an object with the values `object`.
/// `compare`: after the comparison of the shader and the graph.
fn graph_colours(graphs: &mut ShaderGraphs, p4k: &MappedP4k, sub: &SubMaterial, object: &Values, what: &str, compare: bool) -> Vec<[f32; 3]> {
    graphs.material_graph(p4k, sub).unwrap_or_else(|why| panic!("{what}: {why}"));
    let table = graphs.shared.table(&sub.shader).unwrap();
    let prepared = graphs.prepare(table, sub).unwrap();
    let (sizes, averages) = (graphs.material_texture_sizes(p4k, sub), graphs.layer_texture_averages(p4k, sub));
    let source = graphs.shared.opened().unwrap();
    let (variant, mesh) = graphs
        .shared
        .specialized(source, table, sub, &prepared, false, BTreeMap::new(), sizes.clone(), averages.clone())
        .unwrap();
    let mut values = graphs.shared.values(source, table, sub, false);
    (values.mesh, values.texture_sizes, values.texture_averages) = (mesh, sizes, averages);
    let rule = &graphs.shared.tables[table];
    let cover_images = rule.cover.iter().flat_map(|cover| cover.textures.keys().cloned()).collect();
    let binding = TableBinding::new(rule, &values);
    let module = compare.then(|| Module::parse(&prepared.selected.colour.spirv).unwrap());
    let vertex = if compare { vertex_outputs(graphs, &sub.shader, &prepared, &binding, &values.mesh, object) } else { BTreeMap::new() };
    let pixel = |seed| Pixel { seed, binding: &binding, mesh: &values.mesh, object, cover_images: &cover_images, live: &variant.live, vertex: &vertex };
    compared(module.as_ref(), &variant, pixel, what)
}

fn game() -> Option<MappedP4k> {
    let path = std::env::var_os("STARBREAKER_TEST_P4K")
        .map(std::path::PathBuf::from)
        .or_else(|| starbreaker_common::discover::find_p4k().ok().map(|p| p.path));
    let Some(path) = path else {
        eprintln!("skipping: no Data.p4k installed");
        return None;
    };
    Some(MappedP4k::open(path).unwrap())
}

fn a_number_picks_the_tint_body() {
    let Some(p4k) = game() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    for (path, name) in TINTED {
        let file = load_material_file(&p4k, path).unwrap();
        let sub = file.materials.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{path} has no {name}"));
        let [_, first, some, last] = [0.0, 1.0, 37.0, 255.0].map(|number| {
            colours(&mut graphs, &p4k, sub, &Values::from([(NUMBER, [number, 0.0, 0.0])]), &format!("{path} {name}, number {number}"))
        });
        assert!(first != some && some != last && last != first, "{path} {name}: the number changes the colour");
    }
}

/// The compiled shaders of the game for a plant of a planet, against the graph.
/// A plant with no values of its own has the colour of the build for one object.
fn a_plant_has_its_own_season_body() {
    let Some(p4k) = game() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let mut one_object = ShaderGraphs::open(&p4k, None).unwrap();
    for table in &mut one_object.shared.tables {
        table.placed_build = None;
    }
    for (path, name, by) in SEASONAL {
        let file = load_material_file(&p4k, path).unwrap();
        let sub = file.materials.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{path} has no {name}"));
        let what = |plant: &Values| format!("{path} {name}, {plant:?}");
        // Seasons that a half float holds: near those of the frames of the forest and of the snow.
        for season in [0.8896484375, 0.10333251953125, 0.5] {
            let plant = |number: f32, offset: f32, health: f32| {
                Values::from([(NUMBER, number), ("season_offset", offset), ("health", health), (SEASON, season)].map(|(name, value)| (name, [value, 0.0, 0.0])))
            };
            let mut game = |plant: Values| colours(&mut graphs, &p4k, sub, &plant, &what(&plant));
            let of = |number: f32, season: Season| plant(number, season.offset, season.health);
            let tree = game(of(1.0, Season::SINGLE));
            let by_rule = by != ChangedBy::Nothing;
            assert_eq!(tree != game(of(255.0, Season::SINGLE)), by == ChangedBy::RuleAndNumber, "{path} {name}: the number moves the season");
            assert_eq!(tree != game(of(1.0, Season::GROUND_COVER)), by_rule, "{path} {name}: ground cover is healthy");
            assert_eq!(tree != game(plant(1.0, 1.0, 0.0)), by_rule, "{path} {name}: the offset moves the season");
            game(plant(37.0, 0.0, 0.4));

            // The defaults of the table. The build for one object reads no word of
            // the object, so this also proves which byte is the health and which the
            // offset: the comparison above gives both sides the same bytes.
            let table = graphs.shared.table(&sub.shader).unwrap();
            let mut bare = plant(0.0, 0.0, 0.0);
            for (name, rule) in &graphs.shared.tables[table].object_values {
                bare.iter_mut().find(|(known, _)| **known == name.as_str()).expect("a value of a plant").1[0] = rule.default[0] as f32;
            }
            let ours = graph_colours(&mut graphs, &p4k, sub, &bare, &what(&bare), false);
            let before = colours(&mut one_object, &p4k, sub, &bare, &what(&bare));
            let near = |(a, b): (&[f32; 3], &[f32; 3])| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-3);
            assert!(ours.iter().zip(&before).all(near), "{path} {name}, no values:\n{ours:?}\n{before:?}");
        }
    }
}

fn the_graph_has_the_colour_of_the_shader_body() {
    let Some(p4k) = game() else { return };
    let mut graphs = ShaderGraphs::open(&p4k, None).unwrap();
    let cover = p4k.entries().iter().map(|e| &e.name).find(|n| n.starts_with(COVERS) && n.ends_with(".mtl")).expect("a cover material");
    let cover = load_material_file(&p4k, cover).unwrap().materials.into_iter().next().unwrap();
    for (path, name, takes_cover) in SUBJECTS {
        let file = load_material_file(&p4k, path).unwrap();
        let bare = file.materials.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{path} has no {name}"));
        let covered = SubMaterial { cover: Some(Arc::new(cover.clone())), ..bare.clone() };
        let mut run = |sub: &SubMaterial, object: Values| {
            colours(&mut graphs, &p4k, sub, &object, &format!("{path} {name}, cover: {}", sub.cover.is_some()))
        };
        let plain = run(bare, place(1.0));
        let snow = run(&covered, place(1.0));
        assert_eq!(plain != snow, takes_cover, "{path} {name}: the cover changes the colour");
        let scaled = bare.public_params.iter().any(|p| p.name == "WorldSpaceLayerTiling" && p.value.parse() != Ok(0.0f32));
        let larger = Values::from_iter(place(1.0).into_iter().chain([("size", [3.5, 0.0, 0.0])]));
        assert_eq!(snow != run(&covered, larger), scaled, "{path} {name}: the size of the object changes the UV");
        assert_ne!(snow, run(&covered, place(0.5)), "{path} {name}: the values of the object change the colour");
    }
}

/// The passes recurse one time for each nested construct of the shader.
fn with_a_large_stack(body: fn()) {
    let body = std::thread::Builder::new().stack_size(TRANSLATOR_STACK).spawn(body).unwrap();
    if let Err(panic) = body.join() {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn the_graph_has_the_colour_of_the_shader_for_fixed_values_of_the_object() {
    with_a_large_stack(the_graph_has_the_colour_of_the_shader_body);
}

#[test]
fn the_graph_has_the_tint_of_the_shader_for_the_number_of_a_plant() {
    with_a_large_stack(a_number_picks_the_tint_body);
}

#[test]
fn the_graph_has_the_season_of_the_shader_for_a_plant_of_a_planet() {
    with_a_large_stack(a_plant_has_its_own_season_body);
}
