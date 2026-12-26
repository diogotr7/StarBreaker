//! Tests of the Blender BVH tree: cases made by hand from the rules of the tree, and the comparison
//! with the results that `tests/data/blender_bvh_fixture.py` got from Blender.

use super::tree::{Node, Tree};
use super::*;

mod fixture;

/// `count` triangles on one spot each, along x, so that the box order is the order of the numbers.
fn row(count: u32) -> BlenderBvh {
    let points = (0..count)
        .flat_map(|i| [[i as f32, 0.0, 0.0], [i as f32 + 0.5, 0.0, 0.0], [i as f32, 0.5, 0.0]])
        .collect();
    BlenderBvh::from_triangles(points, (0..count).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect())
}

/// The tree as nested lists of triangle numbers.
fn shape(tree: &Tree, node: u32) -> String {
    match tree.node(node) {
        Node::Leaf(triangle) => triangle.to_string(),
        Node::Branch(branch) => {
            let children: Vec<String> = branch.children().iter().map(|&child| shape(tree, child)).collect();
            format!("({})", children.join(" "))
        }
    }
}

fn shape_of(bvh: &BlenderBvh) -> String {
    shape(&bvh.tree, bvh.tree.root().expect("a tree with triangles"))
}

fn never(_: &[[f32; 2]], _: i32) -> Vec<[u32; 3]> {
    panic!("no polygon here needs a tessellation")
}

#[test]
fn the_front_leaves_are_one_level_deeper() {
    assert_eq!(shape_of(&row(1)), "(0)");
    assert_eq!(shape_of(&row(2)), "(0 1)");
    assert_eq!(shape_of(&row(4)), "(0 1 2 3)");
    assert_eq!(shape_of(&row(5)), "((0 1) 2 3 4)");
    assert_eq!(shape_of(&row(8)), "((0 1 2 3) (4 5) 6 7)");
    assert_eq!(shape_of(&row(17)), "(((0 1) 2 3 4) (5 6 7 8) (9 10 11 12) (13 14 15 16))");
}

#[test]
fn every_triangle_is_in_the_tree_once_and_every_branch_has_two_children() {
    for count in (2..400).chain([4096, 5461, 5462]) {
        let bvh = row(count);
        let (mut seen, mut nodes) = (Vec::new(), vec![bvh.tree.root().unwrap()]);
        while let Some(node) = nodes.pop() {
            match bvh.tree.node(node) {
                Node::Leaf(triangle) => seen.push(triangle),
                Node::Branch(branch) => {
                    assert!(branch.children().len() >= 2, "{count} triangles");
                    nodes.extend(branch.children());
                }
            }
        }
        seen.sort_unstable();
        assert_eq!(seen, (0..count).collect::<Vec<_>>());
    }
}

#[test]
fn equal_leaves_get_the_order_of_blenders_partition() {
    // Eight equal keys: each partition step swaps the leaves of its two scans, so the order turns.
    let points = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let copies = |count| BlenderBvh::from_triangles(points.clone(), vec![[0, 1, 2]; count]);
    assert_eq!(shape_of(&copies(3)), "(0 1 2)");
    assert_eq!(shape_of(&copies(4)), "(3 2 1 0)");
    // The first triangle in the order of the walk wins a tie, seen from both sides.
    let bvh = copies(4);
    let from = |z: f32| bvh.ray_cast([0.2, 0.2, z], [0.0, 0.0, -z], RAY_DISTANCE_MAX).unwrap().index;
    assert_eq!((from(1.0), from(-1.0)), (0, 0), "the split axis is y, which the ray does not follow");
    assert_eq!(bvh.find_nearest([0.2, 0.2, 1.0], NEAREST_DISTANCE_MAX).unwrap().index, 3);
}

#[test]
fn threads_do_not_change_the_tree() {
    let mut random = fixture::Lcg::new(3);
    let (points, triangles) = fixture::geometry("copies", 30_000, &mut random);
    let triangles: Vec<[u32; 3]> = triangles.iter().map(|face| [face[0], face[1], face[2]]).collect();
    let shapes = [1, 2, 7, 64].map(|threads| {
        let tree = Tree::with_threads(&points, &triangles, threads);
        shape(&tree, tree.root().unwrap())
    });
    assert!(shapes.iter().all(|other| *other == shapes[0]));
}

#[test]
fn a_ray_hits_from_both_sides_and_only_nearer_than_the_distance() {
    let bvh = row(3);
    let hit = bvh.ray_cast([1.1, 0.1, 2.0], [0.0, 0.0, -4.0], RAY_DISTANCE_MAX).unwrap();
    assert_eq!(hit, Hit { location: [1.1, 0.1, 0.0], normal: [0.0, 0.0, 1.0], index: 1, distance: 2.0 });
    let below = bvh.ray_cast([1.1, 0.1, -2.0], [0.0, 0.0, 1.0], RAY_DISTANCE_MAX).unwrap();
    assert_eq!((below.index, below.normal, below.distance), (1, [0.0, 0.0, 1.0], 2.0));
    assert_eq!(bvh.ray_cast([1.1, 0.1, 2.0], [0.0, 0.0, -1.0], 2.0), None);
    assert!(bvh.ray_cast([1.1, 0.1, 2.0], [0.0, 0.0, -1.0], 2.0f32.next_up()).is_some());
    assert_eq!(bvh.ray_cast([1.1, 0.1, 2.0], [0.0, 0.0, 1.0], RAY_DISTANCE_MAX), None);
    assert_eq!(bvh.ray_cast([1.1, 0.1, 2.0], [0.0; 3], RAY_DISTANCE_MAX), None);
}

#[test]
fn a_ray_in_the_plane_of_a_triangle_misses_it() {
    assert_eq!(row(3).ray_cast([-1.0, 0.1, 0.0], [1.0, 0.0, 0.0], RAY_DISTANCE_MAX), None);
}

#[test]
fn the_nearest_point_can_be_a_corner_an_edge_or_inside() {
    let bvh = BlenderBvh::from_triangles(vec![[0.0; 3], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]], vec![[0, 1, 2]]);
    let location = |x, y| bvh.find_nearest([x, y, 1.0], NEAREST_DISTANCE_MAX).unwrap().location;
    assert_eq!(location(-1.0, -1.0), [0.0, 0.0, 0.0]);
    assert_eq!(location(3.0, -1.0), [2.0, 0.0, 0.0]);
    assert_eq!(location(-1.0, 3.0), [0.0, 2.0, 0.0]);
    assert_eq!(location(0.5, -1.0), [0.5, 0.0, 0.0]);
    assert_eq!(location(-1.0, 0.5), [0.0, 0.5, 0.0]);
    assert_eq!(location(2.0, 2.0), [1.0, 1.0, 0.0]);
    assert_eq!(location(0.5, 0.5), [0.5, 0.5, 0.0]);
    assert_eq!(bvh.find_nearest([0.5, 0.5, 1.0], 1.0), None);
    assert_eq!(bvh.find_nearest_range([0.5, 0.5, 1.0], 1.0), []);
    assert_eq!(bvh.find_nearest_range([0.5, 0.5, 1.0], 1.5).len(), 1);
}

#[test]
fn a_range_comes_in_the_order_of_the_tree() {
    let indices: Vec<u32> =
        row(5).find_nearest_range([4.0, 0.1, 0.0], 3.2).iter().map(|hit| hit.index).collect();
    assert_eq!(indices, [1, 2, 3, 4]);
}

#[test]
fn crossing_triangles_overlap_but_coplanar_ones_do_not() {
    let floor = row(3);
    let wall = |x: f32, low: f32| {
        BlenderBvh::from_triangles(
            vec![[x, -1.0, low], [x, 1.0, low], [x, 0.0, low + 2.0]],
            vec![[0, 1, 2]],
        )
    };
    assert_eq!(floor.overlap(&wall(1.25, -1.0)), [(1, 0)]);
    assert_eq!(wall(1.25, -1.0).overlap(&floor), [(0, 1)]);
    assert_eq!(floor.overlap(&wall(1.25, 0.5)), []);
    assert_eq!(floor.overlap(&wall(1.5, -1.0)), [(1, 0)], "a corner on the inside of the wall");
    let beside = vec![[1.25, 0.0, -1.0], [1.25, 0.0, 1.0], [1.25, -1.0, 0.0]];
    let beside = BlenderBvh::from_triangles(beside, vec![[0, 1, 2]]);
    assert_eq!(floor.overlap(&beside), [], "an edge on an edge");
    assert_eq!(floor.overlap(&row(3)), []);
}

#[test]
fn a_polygon_is_found_by_its_own_number_and_normal() {
    let points =
        vec![[0.0; 3], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0], [5.0, 0.0, 0.0], [5.0, 1.0, 0.0]];
    let polygons = [vec![], vec![0, 1], vec![3, 2, 1, 0], vec![1, 4, 5]];
    let bvh = BlenderBvh::from_polygons(points, &polygons, |flat, sign| {
        assert_eq!(sign, 1);
        // Seen from behind, across -x: the normal of this polygon is -z.
        assert_eq!(flat, [[0.0, 2.0], [2.0, 2.0], [2.0, 0.0], [0.0, 0.0]]);
        vec![[0, 1, 2], [0, 2, 3]]
    });
    let hit = bvh.ray_cast([0.5, 1.0, 1.0], [0.0, 0.0, -1.0], RAY_DISTANCE_MAX).unwrap();
    assert_eq!((hit.index, hit.normal), (2, [0.0, 0.0, -1.0]));
    let hit = bvh.find_nearest([4.9, 0.5, 1.0], NEAREST_DISTANCE_MAX).unwrap();
    assert_eq!((hit.index, hit.normal), (3, [0.0, 0.0, 1.0]));
    let wall = [[1.0, -1.0, -1.0], [1.0, 3.0, -1.0], [1.0, 1.0, 9.0]];
    let wall = BlenderBvh::from_triangles(wall.to_vec(), vec![[0, 1, 2]]);
    assert_eq!(bvh.overlap(&wall), [(2, 0)], "both halves of the square cross the wall");
}

#[test]
fn a_tree_without_triangles_finds_nothing() {
    let empty = BlenderBvh::from_triangles(Vec::new(), Vec::new());
    assert_eq!(empty.ray_cast([0.0; 3], [0.0, 0.0, 1.0], RAY_DISTANCE_MAX), None);
    assert_eq!(empty.find_nearest([0.0; 3], NEAREST_DISTANCE_MAX), None);
    assert_eq!(empty.find_nearest_range([0.0; 3], NEAREST_DISTANCE_MAX), []);
    assert_eq!(empty.overlap(&row(2)), []);
    assert_eq!(row(2).overlap(&BlenderBvh::from_polygons(vec![[0.0; 3]; 2], &[vec![0, 1]], never)), []);
}
