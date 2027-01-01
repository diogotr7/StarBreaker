//! The nodes of the shell go from a line of sight to the texel that [`AirLayout`] has for it.

use starbreaker_blend::node_tree::SocketValue;

use super::*;
use crate::planet::tests::{Picture, Reader};

const TOP: f64 = 1.05;
const RADIUS: f64 = 295.0;

fn shell() -> (Library, NodeTree) {
    let mut library = Library::default();
    let shell = AirShell { rayleigh: "//r.exr", mie: "//m.exr", light: "//l.exr", ground_radius: RADIUS, top: TOP, mie_g: 0.6, sun: [2.0, 3.0, 4.0] };
    let tree = library.air_tree(&mut PtrAlloc::new(0x1000), &shell, None, None);
    (library, tree)
}

fn add(a: [f64; 3], b: [f64; 3], factor: f64) -> [f64; 3] {
    std::array::from_fn(|axis| a[axis] + b[axis] * factor)
}

/// Where a line of sight comes into the air, and its direction. The sun is at +Z.
fn line_of(view: &AirView) -> ([f64; 3], [f64; 3]) {
    let (height, side) = (view.sun_height, side_of(view.sun_height));
    let (up, to_sun, across) = ([side, 0.0, height], [-height, 0.0, side], [0.0, 1.0, 0.0]);
    let flat = add(to_sun.map(|axis| axis * view.side), across, side_of(view.side));
    let Sight { nearest, hits_ground } = view.sight;
    let (radius, down) = if hits_ground { (1.0, side_of(nearest)) } else { (nearest, 0.0) };
    let sight = add(flat.map(|axis| axis * side_of(down)), up, -down);
    let way = TOP * side_of(nearest / TOP) - down;
    (add(up.map(|axis| axis * radius), sight, -way).map(|axis| axis * RADIUS), sight)
}

#[test]
fn each_line_of_sight_reads_its_texel() {
    let (_, tree) = shell();
    let layout = AirLayout::new(TOP);
    let numbered = |[width, lines]: [usize; 2]| Picture {
        size: [width, lines],
        texels: (0..width * lines).map(|texel| [(texel % width) as f64, (texel / width) as f64, 1.0]).collect(),
    };
    let [views, light] = [AirLayout::VIEW_SIZE, AirLayout::LIGHT_SIZE].map(numbered);
    let middle = (AirLayout::LIGHT_BAND as f64 - 1.0) / 2.0;
    let pictures = [("Air Rayleigh", &views), ("Air Mie", &views), ("Air Through", &light)];
    // A hundredth of a texel: near the horizon a small error of a 32-bit constant grows.
    let near = |got: f64, wanted: usize| (got - wanted as f64).abs() < 1e-2;
    let mut seen = 0;
    // Not the first and last height of the sun, where all angles are the same, and not the two
    // lines of sight that only touch the ground.
    for column in (0..AirLayout::VIEW_SIZE[0]).filter(|column| ![0, SUN_HEIGHTS - 1].contains(&(column % SUN_HEIGHTS))).step_by(37) {
        for line in (0..AirLayout::VIEW_SIZE[1]).filter(|line| ![SIGHTS - 1, SIGHTS].contains(line)).step_by(7) {
            let view = layout.view([column, line]);
            let (point, sight) = line_of(&view);
            let reader = Reader { incoming: sight.map(|axis| -axis), ..Reader::of_body(&tree, point, &pictures) };
            for label in ["Rayleigh Light", "Mie Light"] {
                let [read_column, read_line, _] = reader.output((reader.node(label), 0));
                assert!(near(read_column, column) && near(read_line, line), "{view:?}: {read_column} {read_line}, not {column} {line}");
            }
            let [through, first_line, _] = reader.output((reader.node("Air Through"), 0));
            assert!(near(through, AirLayout::VIEW_SIZE[1] - 1 - line) && (first_line - middle).abs() < 1e-6, "{view:?}: {through} {first_line}");
            assert_eq!(layout.sight(AirLayout::VIEW_SIZE[1] - 1 - line), view.sight);
            assert!((view.to_sun() - sight[2]).abs() < 1e-12, "{view:?}: {}", sight[2]);
            seen += 1;
        }
    }
    assert!(seen > 200, "{seen}");
}

/// Between two angles the light is mixed, also where the even angle is the second one.
#[test]
fn an_angle_between_two_reads_both() {
    let (_, tree) = shell();
    let [width, lines] = AirLayout::VIEW_SIZE;
    let sides = Picture { size: [width, lines], texels: (0..width * lines).map(|texel| [(texel % width / SUN_HEIGHTS) as f64; 3]).collect() };
    let pictures = [("Air Rayleigh", &sides), ("Air Mie", &sides)];
    let view = AirLayout::new(TOP).view([SUN_HEIGHTS / 2 + 9, 80]);
    for place in [0.0, 0.25, 1.75, 2.5, 5.5, 6.9, 7.0] {
        let (point, sight) = line_of(&AirView { side: 2.0 * place / 7.0 - 1.0, ..view });
        let reader = Reader { incoming: sight.map(|axis| -axis), ..Reader::of_body(&tree, point, &pictures) };
        let [got, _, _] = reader.output((reader.node("Mie Light"), 0));
        assert!((got - place).abs() < 1e-3, "{got}, not {place}");
    }
}

#[test]
fn the_light_has_the_two_phases_and_the_sun() {
    let (_, tree) = shell();
    let (rayleigh, mie, light) = (Picture::one([1.0, 0.0, 1.0]), Picture::one([0.0, 1.0, 1.0]), Picture::one([1.0; 3]));
    let pictures = [("Air Rayleigh", &rayleigh), ("Air Mie", &mie), ("Air Through", &light)];
    // The sight is 60 degrees from the sun: the cosine is 0.5, and G is 0.6.
    let sight = [0.75f64.sqrt(), 0.0, 0.5];
    let reader = Reader { incoming: sight.map(|axis| -axis), ..Reader::of_body(&tree, [-RADIUS * TOP, 0.0, 0.0], &pictures) };
    let got = reader.output((reader.node("Air Light"), 0));
    let phases = [3.0 / (16.0 * PI) * 1.25, 3.0 / (8.0 * PI) * (0.64 / 2.36) * 1.25 / 0.76f64.powf(1.5)];
    for (got, wanted) in got.iter().zip([2.0 * phases[0], 3.0 * phases[1], 4.0 * (phases[0] + phases[1])]) {
        assert!((got - wanted).abs() < 1e-6, "{got}, not {wanted}");
    }
}

/// A ray that leaves the ground meets the inner side. It must find no light there, whatever kind of ray it is: the ground has the
/// light of the sky already. A ray that comes from outside, as the reflection in a ship, still meets the air.
#[test]
fn the_inner_side_lets_every_ray_through() {
    let (_, tree) = shell();
    let end = tree.nodes().iter().position(|node| node.idname() == "ShaderNodeOutputMaterial").unwrap();
    let (mix, _) = tree.source((end, 0)).unwrap();
    assert_eq!(tree.node_ref(mix).idname(), "ShaderNodeMixShader");
    let (side, output) = tree.source((mix, 0)).unwrap();
    assert_eq!(tree.node_ref(side).outputs().nth(output).unwrap().name, "Backfacing");
    let [outer, inner] = [1, 2].map(|input| tree.source((mix, input)).unwrap().0);
    assert_eq!(tree.node_ref(outer).idname(), "ShaderNodeAddShader");
    assert_eq!(tree.node_ref(inner).idname(), "ShaderNodeBsdfTransparent");
    assert!(tree.source((inner, 0)).is_none());
    let color = tree.node_ref(inner).inputs().next().unwrap().value;
    assert!(matches!(color, SocketValue::Color([1.0, 1.0, 1.0, _])), "{color:?}");
}

#[test]
fn the_images_are_linear() {
    let (library, _) = shell();
    let images: Vec<_> = library.images().map(|image| (&*image.path, image.color_space)).collect();
    assert_eq!(images, [("//l.exr", LINEAR), ("//r.exr", LINEAR), ("//m.exr", LINEAR)]);
}
