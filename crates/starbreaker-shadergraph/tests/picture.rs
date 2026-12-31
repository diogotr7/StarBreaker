//! The pixel inputs of a model that is a grid of pictures
//! ([`starbreaker_shadergraph::picture`]), against the same values computed as
//! the vertex shader does, and the table that a material with pictures gets.

use std::collections::BTreeMap;

use starbreaker_shadergraph::binding::{MeshSource, Table, table_of, tables};
use starbreaker_shadergraph::graph::{Graph, Inputs, Kind, TexRead};
use starbreaker_shadergraph::picture::{PictureInput, PictureValue};

const COUNT: &str = "MAT.count";
type Vector = [f32; 3];

/// The box, the shaded point from its centre, and the place of the viewer from
/// its centre.
struct Scene {
    size: Vector,
    point: Vector,
    viewer: Vector,
    count: f32,
}

impl Inputs for &Scene {
    fn leaf(&mut self, _: Kind, name: &str) -> u32 {
        let axis = || ["x", "y", "z"].iter().position(|c| name.ends_with(*c)).unwrap();
        let value = match name.rsplit_once('.').unwrap().0 {
            "MAT" => self.count,
            "mesh.box_point" => self.point[axis()],
            "mesh.box_size" => self.size[axis()],
            "view_object" => self.viewer[axis()] - self.point[axis()],
            other => panic!("no input {other}"),
        };
        value.to_bits()
    }

    fn texture(&mut self, _: &TexRead, _: &[f32], _: Option<f32>) -> [f32; 4] {
        panic!("no texture")
    }
}

impl Scene {
    fn value(&self, value: PictureValue, component: u8) -> f32 {
        let input = PictureInput { value, component, count: COUNT.to_owned() };
        assert!(input.is_valid());
        let mut graph = Graph::new();
        let root = input.emit(&mut graph);
        f32::from_bits(graph.evaluate(&[root], &mut &*self)[0])
    }

    fn vector(&self, value: PictureValue) -> Vector {
        [0, 1, 2].map(|c| self.value(value, c))
    }

    /// The direction of the picture at a place of the grid, as the pixel shader
    /// decodes it.
    fn direction_of(&self, [column, row]: [f32; 2]) -> Vector {
        let (u, v) = (column / (self.count - 1.0), row / (self.count - 1.0));
        let (x, y) = (u - v, u + v - 1.0);
        unit([x, y, 1.0 - x.abs() - y.abs()])
    }
}

fn dot(a: Vector, b: Vector) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn unit(v: Vector) -> Vector {
    v.map(|c| c / dot(v, v).sqrt())
}

fn assert_near(a: &[f32], b: &[f32], what: &str) {
    assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3), "{what}: {a:?} and {b:?}");
}

/// Points on the box and viewers around it, all above its centre.
fn scenes() -> Vec<Scene> {
    let size = [8.0, 6.0, 16.0];
    let viewers = [[200.0, 10.0, 30.0], [-90.0, 150.0, 2.0], [-40.0, -70.0, 160.0], [3.0, -120.0, 0.5], [25.0, 31.0, 400.0]];
    let points = [[4.0, 1.0, -3.0], [-2.0, 3.0, 7.0], [1.0, -2.0, 8.0]];
    viewers.iter().flat_map(|&viewer| points.map(|point| Scene { size, point, viewer, count: 8.0 })).collect()
}

#[test]
fn the_direction_is_from_the_centre_of_the_box_and_level_for_a_viewer_below_it() {
    for scene in scenes() {
        assert_near(&scene.vector(PictureValue::Direction), &unit(scene.viewer), "direction");
    }
    let below = Scene { viewer: [30.0, 40.0, -120.0], ..scenes().remove(0) };
    assert_near(&below.vector(PictureValue::Direction), &[30.0 / 130.0, 40.0 / 130.0, 0.0], "a viewer below");
}

#[test]
fn the_point_of_the_face_is_on_the_ray_and_on_the_plane_that_faces_the_viewer() {
    for scene in scenes() {
        let share = scene.vector(PictureValue::Point);
        let on_face: Vector = std::array::from_fn(|i| (share[i] - 0.5) * scene.size[i]);
        assert!(dot(on_face, unit(scene.viewer)).abs() < 1e-3, "not on the plane: {on_face:?}");
        let ray = |to: Vector| unit(std::array::from_fn(|i| to[i] - scene.viewer[i]));
        assert_near(&ray(on_face), &ray(scene.point), "the ray");
        let inverse = scene.vector(PictureValue::InverseHalfSize);
        assert_near(&inverse, &scene.size.map(|size| 2.0 / size), "inverse half size");
    }
}

#[test]
fn the_three_pictures_are_around_the_direction() {
    for scene in scenes() {
        let cell = [0, 1].map(|c| scene.value(PictureValue::Cell, c));
        let [low, side, high, along_first] = [0, 1, 2, 3].map(|c| scene.value(PictureValue::Weights, c));
        assert!((low + side + high - 1.0).abs() < 1e-4 && low >= 0.0 && side >= 0.0 && high >= 0.0);
        let next = cell.map(|c| (c + 1.0).min(scene.count - 1.0));
        let corner = if along_first > 0.5 { [next[0], cell[1]] } else { [cell[0], next[1]] };
        // The weights are the shares of the corners in the flat grid, so the mix
        // of the places of the corners is the place of the direction.
        let place: [f32; 2] = std::array::from_fn(|i| low * cell[i] + side * corner[i] + high * next[i]);
        assert_near(&scene.direction_of(place), &unit(scene.viewer), "the place in the grid");
    }
}

#[test]
fn a_component_that_a_value_does_not_have_is_refused() {
    let input = |value, component| PictureInput { value, component, count: COUNT.to_owned() };
    assert!(!input(PictureValue::Cell, 2).is_valid());
    assert!(!input(PictureValue::Direction, 3).is_valid());
    assert!(input(PictureValue::Weights, 3).is_valid());
}

#[test]
fn only_a_material_with_the_flag_gets_the_table_for_pictures() {
    let tables: Vec<Table> = tables().unwrap();
    let with = tables.iter().filter_map(|t| t.pictures.as_ref().map(|rule| (t, rule))).collect::<Vec<_>>();
    assert!(!with.is_empty());
    for (table, rule) in with {
        let get = |flags: &str| &tables[table_of(&tables, &table.family.to_uppercase(), flags).unwrap()];
        assert_eq!(get(&format!("%OTHER{}", rule.flag.to_lowercase())), table);
        for flags in ["", "%OTHER", &format!("{}_NOT", rule.flag)] {
            assert_eq!(get(flags).family, table.family);
            assert!(get(flags).pictures.is_none(), "{flags}");
        }
        let sources: BTreeMap<_, _> = table.uniform_sources.iter().map(|(leaf, rule)| (leaf, &rule.source)).collect();
        assert!(sources.values().any(|source| matches!(source, MeshSource::Picture(_))));
    }
    assert_eq!(table_of(&tables, "NoSuchFamily", ""), None);
}

#[test]
fn a_table_without_pictures_cannot_name_a_value_of_the_grid() {
    let table = |rule: &str| {
        Table::parse(&format!(
            r#"{{"family": "Demo", "gbuffer_entry": "DemoPS", {rule} "material_block": "MAT.", "stage_input_prefix": "in.", "view_prefixes": [],
            "uniform_sources": {{"in.A.x": {{"source": {{"picture": "cell", "component": 0, "count": "MAT.count"}}, "assumed": "assumed: a test"}}}}}}"#
        ))
    };
    assert!(table("").is_err());
    assert!(table(r#""pictures": {"flag": "%P", "why": "a test"},"#).is_ok());
}
