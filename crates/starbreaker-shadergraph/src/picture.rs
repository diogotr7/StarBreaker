//! The pixel inputs of a far model that is a grid of pictures of the object,
//! one for each direction (an octahedral impostor, WOR-4939), as functions of
//! the shaded point ([`PictureInput`]).
//!
//! The game draws such a model as one face that turns to the viewer. Its
//! vertex shader (`OctahedralImposterVS` of the include
//! `OctahedralImposterCommon`) makes from the box of the model and the place of
//! the viewer: the direction from the centre of the box to the viewer, the three
//! pictures nearest to that direction with their weights, and the point of the
//! face. A mesh in Blender does not turn to each ray, so the exporter writes the
//! box of the model, and the graph computes the same values for each shaded
//! point of the box. It has them from three inputs:
//!
//! - `box_point` (mesh): the point, from the centre of the box;
//! - `box_size` (mesh): the size of the box;
//! - [`VIEW_OBJECT`] (view): the vector from the point to the viewer.
//!
//! All are in the axes and the lengths of the object. The point of the face is
//! where the ray through the shaded point meets the plane of the face.
//!
//! The pictures are those of the upper half of the directions
//! (`%OCTAHEDRAL_HEMI`): the direction to a viewer below the box is level.

use serde::Deserialize;

use crate::bind::{VIEW_OBJECT, mesh_leaf};
use crate::contract::MeshAttribute;
use crate::graph::{Graph, Kind, NodeId, ScalarOp as S};

/// A value that the vertex shader makes for the picture grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureValue {
    /// The point of the face in the box: 0 to 1 along each side.
    Point,
    /// 2 over the size of the box (`MeshInvBounds`).
    InverseHalfSize,
    /// The direction from the centre of the box to the viewer.
    Direction,
    /// The cell of the grid that has the direction (two components).
    Cell,
    /// The weights of the pictures at the low corner, at the side corner and at
    /// the high corner of the cell, and 1 if the side corner is the one along
    /// the first axis, else 0.
    Weights,
}

/// One component of a [`PictureValue`], as the source of a pixel input. In a
/// table: `{"picture": "cell", "component": 0, "count": "<leaf>"}`. `count` is the
/// leaf of the number of pictures along one side of the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureInput {
    pub value: PictureValue,
    pub component: u8,
    pub count: String,
}

type Vector = [NodeId; 3];

fn dot(g: &mut Graph, a: Vector, b: Vector) -> NodeId {
    let products: Vec<NodeId> = (0..3).map(|i| g.op(S::Mul, &[a[i], b[i]])).collect();
    let sum = g.op(S::Add, &[products[0], products[1]]);
    g.op(S::Add, &[sum, products[2]])
}

fn mesh(g: &mut Graph, attribute: MeshAttribute) -> Vector {
    [0, 1, 2].map(|c| g.leaf(Kind::F, &mesh_leaf(attribute, c)))
}

/// The vector from the point to the viewer.
fn viewer(g: &mut Graph) -> Vector {
    ["x", "y", "z"].map(|c| g.leaf(Kind::F, &format!("{VIEW_OBJECT}.{c}")))
}

/// The direction from the centre of the box to the viewer. As in the game, that
/// to a viewer below the box is level and is not made longer.
fn direction(g: &mut Graph) -> Vector {
    let (point, viewer) = (mesh(g, MeshAttribute::BoxPoint), viewer(g));
    let from_centre: Vector = std::array::from_fn(|i| g.op(S::Add, &[point[i], viewer[i]]));
    let square = dot(g, from_centre, from_centre);
    let length = g.op(S::Sqrt, &[square]);
    let [x, y, z] = from_centre.map(|c| g.op(S::Div, &[c, length]));
    let level = g.float(0.0);
    [x, y, g.op(S::Max, &[z, level])]
}

/// The place of the direction in the grid of pictures, along each axis.
fn grid(g: &mut Graph, count: &str) -> [NodeId; 2] {
    let [x, y, z] = direction(g);
    let [ax, ay, az] = [x, y, z].map(|c| g.op(S::Abs, &[c]));
    let sum = g.op(S::Add, &[ax, ay]);
    let sum = g.op(S::Add, &[sum, az]);
    let (x, y) = (g.op(S::Div, &[x, sum]), g.op(S::Div, &[y, sum]));
    let along = [g.op(S::Add, &[x, y]), g.op(S::Sub, &[y, x])];
    let (count, one, half) = (g.leaf(Kind::F, count), g.float(1.0), g.float(0.5));
    let last = g.op(S::Sub, &[count, one]);
    along.map(|c| {
        let c = g.op(S::Fma, &[c, half, half]);
        g.op(S::Mul, &[c, last])
    })
}

impl PictureInput {
    /// True if the value has this component.
    pub fn is_valid(&self) -> bool {
        let components = match self.value {
            PictureValue::Cell => 2,
            PictureValue::Weights => 4,
            _ => 3,
        };
        self.component < components && !self.count.trim().is_empty()
    }

    /// The value in `out`.
    pub fn emit(&self, out: &mut Graph) -> NodeId {
        let c = self.component as usize;
        match self.value {
            PictureValue::Direction => direction(out)[c],
            PictureValue::InverseHalfSize => {
                let (two, size) = (out.float(2.0), mesh(out, MeshAttribute::BoxSize)[c]);
                out.op(S::Div, &[two, size])
            }
            PictureValue::Point => {
                let (point, size) = (mesh(out, MeshAttribute::BoxPoint), mesh(out, MeshAttribute::BoxSize));
                let (viewer, direction) = (viewer(out), direction(out));
                // The ray through the point meets the plane at `point - viewer * behind`.
                let (height, slope) = (dot(out, point, direction), dot(out, viewer, direction));
                let behind = out.op(S::Div, &[height, slope]);
                let step = out.op(S::Mul, &[viewer[c], behind]);
                let on_face = out.op(S::Sub, &[point[c], step]);
                let (share, half) = (out.op(S::Div, &[on_face, size[c]]), out.float(0.5));
                out.op(S::Add, &[share, half])
            }
            PictureValue::Cell => {
                let place = grid(out, &self.count)[c];
                out.op(S::Floor, &[place])
            }
            PictureValue::Weights => {
                let [x, y] = grid(out, &self.count).map(|place| {
                    let cell = out.op(S::Floor, &[place]);
                    out.op(S::Sub, &[place, cell])
                });
                // The three are the shares in a triangle: their sum is 1.
                match c {
                    0 => {
                        let (one, high) = (out.float(1.0), out.op(S::Max, &[x, y]));
                        out.op(S::Sub, &[one, high])
                    }
                    1 => {
                        let across = out.op(S::Sub, &[x, y]);
                        out.op(S::Abs, &[across])
                    }
                    2 => out.op(S::Min, &[x, y]),
                    _ => {
                        let first = out.op(S::FGt, &[x, y]);
                        let (one, zero) = (out.float(1.0), out.float(0.0));
                        out.select(first, one, zero)
                    }
                }
            }
        }
    }
}
