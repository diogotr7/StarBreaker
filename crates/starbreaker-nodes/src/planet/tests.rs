//! The nodes of a body against values that were worked out by hand. `Reader` does what Cycles does
//! with these few nodes.

use starbreaker_blend::node_tree::SocketValue;

use super::*;
use crate::has_setting;

/// An image with its rows from the top, as in a file. The values are what the node gives.
pub(crate) struct Picture {
    size: [usize; 2],
    texels: Vec<[f64; 3]>,
}

impl Picture {
    pub(crate) fn one(texel: [f64; 3]) -> Self {
        Self { size: [1, 1], texels: vec![texel] }
    }

    /// Linear filtering between the centres of the texels, with `v` up.
    fn sample(&self, [u, v]: [f64; 2], repeats: bool) -> [f64; 3] {
        let [(left, right, across), (bottom, top, up)] = [0, 1].map(|axis| {
            let size = self.size[axis] as i64;
            let place = [u, v][axis] * size as f64 - 0.5;
            let texel = |index: i64| if repeats { index.rem_euclid(size) } else { index.clamp(0, size - 1) } as usize;
            (texel(place.floor() as i64), texel(place.floor() as i64 + 1), place - place.floor())
        });
        let texel = |column: usize, line: usize| self.texels[(self.size[1] - 1 - line) * self.size[0] + column];
        std::array::from_fn(|channel| {
            let row = |line| texel(left, line)[channel] * (1.0 - across) + texel(right, line)[channel] * across;
            row(bottom) * (1.0 - up) + row(top) * up
        })
    }
}

pub(crate) struct Reader<'a> {
    pub tree: &'a NodeTree,
    /// The point on the body, in the space of its object.
    pub point: [f64; 3],
    /// By the label of the node.
    pub pictures: &'a [(&'a str, &'a Picture)],
}

impl Reader<'_> {
    pub(crate) fn node(&self, label: &str) -> usize {
        self.tree.nodes().iter().position(|node| node.label == label).unwrap_or_else(|| panic!("no node {label}"))
    }

    pub(crate) fn input(&self, node: usize, index: usize) -> [f64; 3] {
        match (self.tree.source((node, index)), self.tree.node_ref(node).inputs().nth(index).unwrap().value) {
            (Some(from), _) => self.output(from),
            (None, SocketValue::Float(value)) => [value.into(); 3],
            (None, SocketValue::Vector(value)) => value.map(f64::from),
            (None, value) => panic!("{value:?}"),
        }
    }

    fn output(&self, (node, output): SocketRef) -> [f64; 3] {
        let data = self.tree.node_ref(node);
        let is = |operation: &str| has_setting(data, "operation", operation);
        let [a, b, c] = [0, 1, 2].map(|index| move || self.input(node, index));
        match data.idname() {
            "ShaderNodeTexCoord" => {
                assert_eq!(data.outputs().nth(output).unwrap().name, "Object");
                self.point
            }
            "ShaderNodeVectorMath" if is("NORMALIZE") => {
                let length = a().iter().map(|v| v * v).sum::<f64>().sqrt();
                a().map(|v| v / length)
            }
            "ShaderNodeVectorMath" if is("ADD") => std::array::from_fn(|axis| a()[axis] + b()[axis]),
            "ShaderNodeVectorMath" if is("MULTIPLY") => std::array::from_fn(|axis| a()[axis] * b()[axis]),
            "ShaderNodeVectorMath" if is("SCALE") => a().map(|v| v * self.input(node, 3)[0]),
            "ShaderNodeMath" => {
                let (a, b) = (a()[0], b()[0]);
                [match () {
                    () if is("MULTIPLY") => a * b,
                    () if is("SUBTRACT") => a - b,
                    () if is("MULTIPLY_ADD") => a * b + c()[0],
                    () if is("ARCTAN2") => a.atan2(b),
                    () if is("ARCSINE") => a.asin(),
                    () => panic!("node {}", data.name()),
                }; 3]
            }
            "ShaderNodeSeparateXYZ" | "ShaderNodeSeparateColor" => [a()[output]; 3],
            "ShaderNodeCombineXYZ" => [a()[0], b()[0], c()[0]],
            "ShaderNodeTexImage" => {
                assert!(has_setting(data, "interpolation", "Linear") && has_setting(data, "projection", "FLAT"));
                let repeats = has_setting(data, "extension", "REPEAT");
                assert!(repeats || has_setting(data, "extension", "EXTEND"));
                let (_, picture) = self.pictures.iter().find(|(label, _)| *label == data.label).unwrap();
                let [u, v, _] = a();
                picture.sample([u, v], repeats)
            }
            idname => panic!("{idname}"),
        }
    }
}

fn body() -> (Library, NodeTree) {
    let mut library = Library::default();
    let ground = Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] };
    let tree = library.planet_tree(&mut PtrAlloc::new(0x1000), &PlanetSurface { ground, reflectance: [0.03, 0.04, 0.05] });
    (library, tree)
}

fn gas_giant() -> (Library, NodeTree) {
    let mut library = Library::default();
    let ground = Ground::Gas { clouds: "//clouds.exr", tint: "//tint.exr" };
    let tree = library.planet_tree(&mut PtrAlloc::new(0x1000), &PlanetSurface { ground, reflectance: [0.03, 0.04, 0.05] });
    (library, tree)
}

/// The place on the climate map in the game's own numbers: `v` goes down from the north pole.
fn game_uv(point: [f64; 3]) -> [f64; 2] {
    let (_, tree) = body();
    let reader = Reader { tree: &tree, point, pictures: &[] };
    let [u, v, _] = reader.input(reader.node("Climate Map"), 0);
    [u, 1.0 - v]
}

/// The colour of the ground where the climate is `climate` everywhere.
fn color(climate: [f64; 2], first: &Picture, second: &Picture) -> [f64; 3] {
    let (_, tree) = body();
    let climate = Picture::one([climate[0], climate[1], 0.0]);
    let pictures = [("Climate Map", &climate), ("Colour Table Mip 0", first), ("Colour Table Mip 1", second)];
    let reader = Reader { tree: &tree, point: [0.0, -1.0, 0.0], pictures: &pictures };
    reader.output((reader.node("Mip 0.5"), 0))
}

pub(crate) fn assert_near<const N: usize>(got: [f64; N], wanted: [f64; N]) {
    assert!(got.iter().zip(&wanted).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}, not {wanted:?}");
}

#[test]
fn each_axis_has_its_place_on_the_map() {
    assert_near(game_uv([-1.0, 0.0, 0.0]), [0.5, 0.5]);
    assert_near(game_uv([0.0, -1.0, 0.0]), [0.75, 0.5]);
    assert_near(game_uv([0.0, 1.0, 0.0]), [0.25, 0.5]);
    // 45 degrees east of -X and 30 degrees north, on a body of any radius.
    let (sin, cos) = (45f64.to_radians().sin(), 30f64.to_radians().cos());
    assert_near(game_uv([-295.0 * cos * sin, -295.0 * cos * sin, 295.0 * 0.5]), [0.625, 1.0 / 3.0]);
}

#[test]
fn the_poles_are_the_first_and_the_last_row() {
    for (z, row) in [(1.0, 0.0), (-1.0, 1.0)] {
        let [u, v] = game_uv([0.0, 0.0, z]);
        assert!(u.is_finite() && (v - row).abs() < 1e-6, "{u} {v}");
    }
}

#[test]
fn the_map_has_no_step_at_the_seam() {
    let [[west, _], [east, _]] = [1e-4, -1e-4].map(|y| game_uv([1.0, y, 0.0]));
    assert!((0.0..1e-4).contains(&west) && (1.0 - 1e-4..=1.0).contains(&east), "{west} {east}");
    // The last and the first column have other values. Both sides of the seam are half-way between.
    let climate = Picture { size: [4, 1], texels: vec![[0.2, 0.0, 0.0], [0.5; 3], [0.5; 3], [0.8, 0.0, 0.0]] };
    let (_, tree) = body();
    for y in [1e-6, -1e-6] {
        let reader = Reader { tree: &tree, point: [1.0, y, 0.0], pictures: &[("Climate Map", &climate)] };
        assert!((reader.output((reader.node("Climate Map"), 0))[0] - 0.5).abs() < 1e-5);
    }
}

/// Mip 0: the column is in red, the row in green. Mip 1 is blue.
fn tables() -> [Picture; 2] {
    let first = (0..16).map(|i| [f64::from(i % 4), f64::from(i / 4), 0.0]).collect();
    let second = (0..4).map(|i| [0.0, 0.0, f64::from(i)]).collect();
    [Picture { size: [4, 4], texels: first }, Picture { size: [2, 2], texels: second }]
}

#[test]
fn the_colour_is_the_mean_of_two_filtered_mips() {
    let [first, second] = tables();
    // The centre of column 2, row 1 of mip 0: (2.5 / 4, 1.5 / 4). In mip 1 that is column 0.75,
    // row 0.25, and its texels are column + 2 * row.
    assert_near(color([0.625, 0.375], &first, &second), [1.0, 0.5, (0.75 + 0.5) / 2.0]);
    // Half-way between the columns 0 and 1, on row 3. In mip 1: column 0, row 1.
    assert_near(color([0.25, 0.875], &first, &second), [0.25, 1.5, 1.0]);
}

#[test]
fn the_edges_of_the_table_are_held() {
    let [first, second] = tables();
    assert_near(color([0.0, 0.0], &first, &second), [0.0, 0.0, 0.0]);
    assert_near(color([1.0, 0.0], &first, &second), [1.5, 0.0, 0.5]);
    assert_near(color([0.0, 1.0], &first, &second), [0.0, 1.5, 1.0]);
    assert_near(color([1.0, 1.0], &first, &second), [1.5, 1.5, 1.5]);
}

#[test]
fn the_images_have_linear_values() {
    let images = |library: Library| library.images().map(|image| (image.path.to_string(), image.color_space)).collect::<Vec<_>>();
    let wanted = |images: &[(&str, &'static str)]| images.iter().map(|(path, space)| (path.to_string(), *space)).collect::<Vec<_>>();
    assert_eq!(images(body().0), wanted(&[("//c.exr", "Non-Color"), ("//m0.exr", LINEAR), ("//m1.exr", LINEAR)]));
    assert_eq!(images(gas_giant().0), wanted(&[("//clouds.exr", "Non-Color"), ("//tint.exr", LINEAR)]));
}

#[test]
fn a_gas_giant_has_the_tint_at_the_green_of_its_clouds() {
    // The first row has the columns 0 to 3 in red. The rows below it do not count.
    let tint = Picture { size: [4, 2], texels: (0..8).map(|i| [f64::from(i % 4), 0.5, f64::from(i / 4)]).collect() };
    let (_, tree) = gas_giant();
    let color = |green: f64, point: [f64; 3]| {
        // The west half of the map has the value, the east half has 0.
        let clouds = Picture { size: [4, 1], texels: vec![[0.9, green, 0.7], [0.9, green, 0.7], [0.0; 3], [0.0; 3]] };
        let pictures = [("Cloud Map", &clouds), ("Tint Gradient", &tint)];
        let reader = Reader { tree: &tree, point, pictures: &pictures };
        let lighting = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeGroup").unwrap();
        let albedo = tree.node_ref(lighting).inputs().position(|socket| socket.name == "Albedo").unwrap();
        reader.output(tree.source((lighting, albedo)).unwrap())
    };
    let west = [0.0, 1.0, 0.0];
    // Column 1.5 and column 0.5 of the texel centres; both ends are held.
    for (green, red) in [(0.5, 1.5), (0.25, 0.5), (0.0, 0.0), (1.0, 3.0)] {
        assert_near(color(green, west), [red, 0.5, 0.0]);
    }
    assert_near(color(1.0, [0.0, -1.0, 0.0]), [0.0, 0.5, 0.0]);
}

#[test]
fn no_smoothness_is_full_roughness() {
    let (library, tree) = body();
    let lighting = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeGroup").unwrap();
    let value = |name: &str| tree.node_ref(lighting).inputs().find(|socket| socket.name == name).unwrap().value;
    assert_eq!([value("Smoothness"), value("Alpha")], [SocketValue::Float(0.0), SocketValue::Float(1.0)]);
    assert_eq!(value("Reflectance"), SocketValue::Vector([0.03, 0.04, 0.05]));

    // In the group: `Roughness = 1 - Smoothness`.
    let group = &library.groups[library.group(SURFACE_GROUP).unwrap()].tree;
    let principled = group.nodes().iter().position(|node| node.name() == "Principled BSDF").unwrap();
    let (subtract, _) = group.source(group.input(principled, "Roughness").unwrap()).unwrap();
    assert!(has_setting(group.node_ref(subtract), "operation", "SUBTRACT"));
    assert_eq!(group.node_ref(subtract).inputs().next().unwrap().value, SocketValue::Float(1.0));
    let (node, output) = group.source((subtract, 1)).unwrap();
    assert_eq!(group.node_ref(node).outputs().nth(output).unwrap().name, "Smoothness");
}
