//! LIVE proof of the values of the object and of the cover (WOR-4771), and of
//! the number that picks the tint of a plant (WOR-4780): the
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
//! The paths are test subjects, never production selectors. Set STARBREAKER_TEST_P4K to an
//! archive path, or use normal discovery.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use starbreaker_p4k::MappedP4k;
use starbreaker_shadergraph::binding::{MeshSource, TableBinding};
use starbreaker_shadergraph::difftest::RandomInputs;
use starbreaker_shadergraph::graph::{Inputs, Kind, TexMode, TexRead};
use starbreaker_shadergraph::interp::interpret;
use starbreaker_shadergraph::variant::{Binding, LiveValue, Variant};
use starbreaker_shadergraph::vertex::OBJECT_SIZE;
use starbreaker_shadergraph::{MeshAttribute, Module};

use super::{ShaderGraphs, TRANSLATOR_STACK, load_material_file};
use crate::mtl::SubMaterial;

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

/// The packed albedo of `variant` in each trial, after the comparison with `module`.
fn compared<'a>(module: &Module, variant: &Variant, pixel: impl Fn(u64) -> Pixel<'a>, what: &str) -> Vec<[f32; 3]> {
    // Channels that no surface value reads are 0 in the variant (`drawn`):
    // the opacity of the albedo, and the last two of the specular target.
    let targets = starbreaker_shadergraph::tidy::surface::Targets::from_roots(&(0..variant.roots.len() as u32).collect::<Vec<_>>()).unwrap();
    let unread = [targets.albedo[3], targets.specular[2], targets.specular[3]];
    let (mut colours, mut wrong) = (Vec::new(), Vec::new());
    for seed in 0..TRIALS {
        let shader = interpret(module, &mut pixel(seed)).unwrap();
        let ours = variant.graph.evaluate(&variant.roots, &mut pixel(seed));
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
        colours.push([0, 1, 2].map(|c| ours[targets.albedo[c] as usize]));
    }
    assert!(wrong.is_empty(), "{what}: {} values differ:\n{}", wrong.len(), wrong.join("\n"));
    colours
}

/// The albedo of the material `sub` on an object with the values `object`,
/// after the comparison of the shader and the graph.
fn colours(graphs: &mut ShaderGraphs, p4k: &MappedP4k, sub: &SubMaterial, object: &Values, what: &str) -> Vec<[f32; 3]> {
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
    let module = Module::parse(&prepared.selected.colour.spirv).unwrap();
    let pixel = |seed| Pixel { seed, binding: &binding, mesh: &values.mesh, object, cover_images: &cover_images, live: &variant.live };
    compared(&module, &variant, pixel, what)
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
