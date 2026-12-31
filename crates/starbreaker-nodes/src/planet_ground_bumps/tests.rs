//! The nodes of the bumps against the rule of the shader, worked out in its own axes: those of the flat mapping at the point.

use starbreaker_blend::node_tree::NodeTree;
use starbreaker_blend::PtrAlloc;

use crate::planet::tests::{assert_near, Picture, Reader, AIR};
use crate::{AreaColors, Ground, GroundFades, GroundTextures, Ice, Library, PlanetSurface, Sea, SeaLook, SeaPart, TextureAtlas, GROUND_CLIMATE, GROUND_GLOSS};

const FADES: GroundFades = GroundFades { middle: [0.055, 0.0825], far: [0.05, 0.3] };
/// The smoothness of the near table, and with the middle one.
const GLOSS: [f64; 2] = [0.2, 0.08];
const ICE: Sea = Sea {
    height: "//height.exr", height_size: [4, 2], level: 0.25,
    look: SeaLook::Ice(Ice {
        snow_share: "//snow.png",
        ice: SeaPart { albedo: [0.0, 0.1, 0.2], reflectance: [0.05; 3], smoothness: 0.8 },
        ice_under_snow: [0.4, 0.5, 0.6],
        snow: SeaPart { albedo: [0.8, 0.9, 1.0], reflectance: [0.03; 3], smoothness: 0.4 },
    }),
};

fn area(origin: [f64; 3], sea: Option<Sea>) -> NodeTree {
    let surface = PlanetSurface { ground: Ground::Rock { climate: "//c.exr", colors: ["//m0.exr", "//m1.exr"] }, sea, reflectance: [0.03; 3], air: AIR };
    let textures = GroundTextures {
        image: "//textures.png", bumps: "//bumps.png", atlas: TextureAtlas { size: 1, levels: 1, textures: 1 }, table: "//types.png", table_size: 2, bedrock: None,
        origin, repeats: 240_000.0,
    };
    Library::default().area_tree(&mut PtrAlloc::new(0x1000), &surface, &AreaColors { fades: FADES, textures: Some(textures), cells: None }, 0xC1)
}

/// The normal and the smoothness that the light gets, for a texture with this texel: the normal along `u` and `v`, and the smoothness.
fn lit(tree: &NodeTree, at: [f64; 3], [u, v, gloss]: [f64; 3], distance: f64, climate: [f64; 3], area_part: f64, height: f64) -> ([f64; 3], f64) {
    let bumps = Picture::one([(127.0 * u + 128.0) / 255.0, (127.0 * v + 128.0) / 255.0, gloss]);
    // The first entry of the table is the texture, and the others are not in the package.
    let table = Picture { size: [2, 2], texels: [0, 255, 255, 255].map(|entry| [f64::from(entry) / 255.0; 3]).into() };
    let snow = Picture::one([0.0; 3]);
    let instance = [
        (GROUND_CLIMATE, climate), (GROUND_GLOSS, [GLOSS[0], GLOSS[1], 0.0]), ("Random For Each Sample", [0.5; 3]), ("Pixel Size (persp, X)", [0.001; 3]),
        ("Pixel Size (ortho, X)", [0.0; 3]),
    ];
    let pictures = [("Ground Bumps", &bumps), ("Type Table", &table), ("Snow On Ice", &snow)];
    let reader = Reader { near_color: [0.1, 0.2, 0.3, area_part], view_distance: distance, height, in_body: [0.0, -1.0, 0.0], instance: &instance, ..Reader::of_body(tree, at, &pictures) };
    let lighting = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeGroup").unwrap();
    let input = |name: &str| reader.input(lighting, tree.node_ref(lighting).inputs().position(|socket| socket.name == name).unwrap());
    (input("Normal"), input("Smoothness")[0])
}

const SOIL: [f64; 3] = [0.1, 0.1, -0.01];
/// The normal of the mesh in [`Reader`].
const MESH: [f64; 3] = [0.0, 0.0, 1.0];

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|axis| a[axis] * b[axis]).sum()
}

fn unit(a: [f64; 3]) -> [f64; 3] {
    a.map(|value| value / dot(a, a).sqrt())
}

/// `u` and `v` of the flat mapping, from the centre of the body.
fn flat([x, y, z]: [f64; 3]) -> [f64; 2] {
    let length = dot([x, y, z], [x, y, z]).sqrt();
    [x, y].map(|axis| axis / length / (1.0 + (z / length).abs()))
}

/// `LayerAttribs_CombineLayerAsDetail` of the shader. The two axes along the ground are where `u` and `v` grow, by differences.
fn game(from_centre: [f64; 3], [u, v, gloss]: [f64; 3], macro_gloss: f64, fade: f64) -> ([f64; 3], f64) {
    let up = unit(from_centre);
    let any = unit([up[1], -up[0], 0.0]);
    let other = [up[1] * any[2] - up[2] * any[1], up[2] * any[0] - up[0] * any[2], up[0] * any[1] - up[1] * any[0]];
    let step = 1e-5;
    let moved = |way: [f64; 3]| {
        let [plus, minus] = [step, -step].map(|step| flat(std::array::from_fn(|axis| up[axis] + step * way[axis])));
        [plus[0] - minus[0], plus[1] - minus[1]]
    };
    let [first, second] = [moved(any), moved(other)];
    let axes: [[f64; 3]; 2] = std::array::from_fn(|axis| unit(std::array::from_fn(|k| first[axis] * any[k] + second[axis] * other[k])));

    let rough = |gloss: f64| (1.0 - gloss).powi(2);
    // A slope variance is 2 times the square of the roughness.
    let variance = 2.0 * rough(macro_gloss).powi(2);
    let scale = (variance * fade / 2.0).sqrt() / rough(0.5);
    let detail = unit([u * scale, v * scale, (1.0 - u * u - v * v).sqrt()]);
    let sum = variance * (1.0 - fade) + 2.0 * (rough(gloss) * scale).powi(2);
    let smoothness = (1.0 - (sum / 2.0).sqrt().sqrt()).max(0.0);

    let mut base = [dot(MESH, axes[0]), dot(MESH, axes[1]), dot(MESH, up)];
    base[2] += 1.0;
    let turned = [-detail[0], -detail[1], detail[2]];
    let along = dot(base, turned);
    let normal = unit(std::array::from_fn(|axis| base[axis] * along - turned[axis] * base[2]));
    (std::array::from_fn(|axis| axes[0][axis] * normal[0] + axes[1][axis] * normal[1] + up[axis] * normal[2]), smoothness)
}

#[test]
fn a_bump_lies_on_the_ground_as_in_the_shader() {
    let at = [0.3, -0.2, 0.1];
    // North and south of the equator. Under it the images are mirrored.
    for origin in [[100.0, -200.0, 250.0], [-300.0, 40.0, -90.0], [10.0, 20.0, 900.0], [250.0, 160.0, 20.0]] {
        let tree = area(origin, None);
        let from_centre = std::array::from_fn(|axis| origin[axis] + at[axis]);
        for texel in [[0.0, 0.0, 0.5], [0.3, 0.0, 0.5], [0.0, 0.3, 0.7], [-0.4, 0.2, 0.9]] {
            // From 82.5 m on the middle table is there in full, and at 175 m half of the texture is gone.
            for (distance, macro_gloss, fade) in [(0.01, GLOSS[0], 1.0), (0.175, GLOSS[1], 0.5), (0.301, GLOSS[1], 0.0)] {
                let (normal, smoothness) = lit(&tree, at, texel, distance, SOIL, 1.0, 1.0);
                let (wanted, wanted_smoothness) = game(from_centre, texel, macro_gloss, fade);
                assert!(normal.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-5), "{origin:?} {texel:?} {distance}: {normal:?} is not {wanted:?}");
                assert!((smoothness - wanted_smoothness).abs() < 1e-5, "{texel:?} {distance}: {smoothness} is not {wanted_smoothness}");
            }
        }
    }
}

#[test]
fn only_a_texture_that_is_there_has_bumps() {
    let tree = area([100.0, -200.0, 250.0], None);
    let texel = [0.4, -0.3, 0.9];
    let far = lit(&tree, [0.0; 3], texel, 0.301, SOIL, 1.0, 1.0);
    assert_near(far.0, MESH);
    assert_near([far.1], [GLOSS[1]]);
    // A type of the table that is not in the package: the ground with its own smoothness.
    let without = lit(&tree, [0.0; 3], texel, 0.01, [0.9, 0.1, -0.01], 1.0, 1.0);
    assert_near(without.0, MESH);
    assert_near([without.1], [GLOSS[0]]);
    // Where the area goes over into the body, which has no smoothness.
    assert_near([0.25, 0.0].map(|part| lit(&tree, [0.0; 3], texel, 0.301, SOIL, part, 1.0).1), [GLOSS[1] / 4.0, 0.0]);
}

#[test]
fn ice_over_the_ground_has_no_bumps() {
    let tree = area([100.0, -200.0, 250.0], Some(ICE));
    let texel = [0.4, -0.3, 0.9];
    let (normal, smoothness) = lit(&tree, [0.0; 3], texel, 0.01, SOIL, 1.0, 0.2);
    assert_near(normal, MESH);
    assert_near([smoothness], [0.8]);
    let (normal, smoothness) = lit(&tree, [0.0; 3], texel, 0.01, SOIL, 1.0, 0.3);
    let (wanted, wanted_smoothness) = game([100.0, -200.0, 250.0], texel, GLOSS[0], 1.0);
    assert!(normal.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-5) && (smoothness - wanted_smoothness).abs() < 1e-5, "{normal:?} {smoothness}");
}
