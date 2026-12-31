//! The areas of a body that keep objects away, such as the ground of an outpost: [`KeepOut`].

use glam::{DMat3, DVec3};
use serde::Deserialize;

/// What an area does. A hole in the ground keeps objects away too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(super) enum AreaKind {
    #[serde(rename = "eHole")]
    Hole,
    /// It is only for the objects of the large layer: trees, rocks and large plants.
    #[serde(rename = "eExcludeLargeScaleObjects")]
    LargeObjects,
    #[serde(rename = "eExcludeAllObjects")]
    AllObjects,
    /// It keeps only animals away.
    #[serde(rename = "eExcludeJustFauna")]
    Animals,
}

/// An entry of `areas` in the planet data.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct AreaSource {
    #[serde(rename = "type")]
    pub kind: AreaKind,
    /// Three rows: half of each side of the box, then its centre, in the axes of the body.
    #[serde(rename = "planetRelativeTM")]
    pub matrix: [[f64; 4]; 3],
}

/// A box that keeps objects away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct KeepOut {
    pub kind: AreaKind,
    pub centre: DVec3,
    axes: DMat3,
    half: DVec3,
}

impl KeepOut {
    /// `None` for a box with no size.
    pub(super) fn new(source: &AreaSource) -> Option<Self> {
        let column = |index: usize| DVec3::from_array(source.matrix.map(|row| row[index]));
        let sides = [column(0), column(1), column(2)];
        let half = DVec3::from_array(sides.map(DVec3::length));
        let [x, y, z] = sides.map(DVec3::try_normalize);
        Some(Self { kind: source.kind, centre: column(3), axes: DMat3::from_cols(x?, y?, z?), half })
    }

    /// No part of the box is farther from its centre.
    pub(super) fn reach(&self) -> f64 {
        self.half.length()
    }

    /// Whether the box touches a cube around `at`, which reaches `margin` metres along each axis of the body. Two boxes
    /// are apart if they are apart along a side of one of them or along a direction at right angles to a side of each.
    pub(super) fn touches(&self, at: DVec3, margin: f64) -> bool {
        let between = self.centre - at;
        let apart_along = |axis: DVec3| {
            let reach = margin * axis.abs().element_sum() + (self.axes.transpose() * axis).abs().dot(self.half);
            // Two sides in the same direction give no axis, and the noise of one must not part the boxes.
            between.dot(axis).abs() > reach + 1e-9 * (margin + self.reach())
        };
        let own = [self.axes.x_axis, self.axes.y_axis, self.axes.z_axis];
        !DVec3::AXES.into_iter().any(|axis| apart_along(axis) || own.iter().any(|own| apart_along(axis.cross(*own)))) && !own.into_iter().any(apart_along)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box with half sides of 10, 2 and 1 m around (100, 0, 0), turned by `angle` around the z axis.
    fn area(angle: f64) -> KeepOut {
        let turn = DMat3::from_rotation_z(angle);
        let [x, y, z] = [turn.x_axis * 10.0, turn.y_axis * 2.0, turn.z_axis];
        let row = |axis: usize| [x[axis], y[axis], z[axis], [100.0, 0.0, 0.0][axis]];
        KeepOut::new(&AreaSource { kind: AreaKind::Hole, matrix: [row(0), row(1), row(2)] }).unwrap()
    }

    #[test]
    fn the_columns_of_the_matrix_are_half_sides() {
        let area = area(0.0);
        let touches = |x: f64, y: f64, z: f64| area.touches(DVec3::new(100.0 + x, y, z), 2.0);
        assert!(touches(0.0, 0.0, 0.0) && touches(11.9, 0.0, 0.0) && touches(0.0, -3.9, 0.0) && touches(0.0, 0.0, 2.9));
        // The height counts too.
        assert!(!touches(12.1, 0.0, 0.0) && !touches(0.0, -4.1, 0.0) && !touches(0.0, 0.0, 3.1));
    }

    #[test]
    fn a_turned_box_keeps_away_what_is_in_the_turned_box() {
        let area = area(std::f64::consts::FRAC_PI_4);
        let touches = |along: f64, across: f64, margin: f64| {
            let (x, y) = ((along - across) / 2.0_f64.sqrt(), (along + across) / 2.0_f64.sqrt());
            area.touches(DVec3::new(100.0 + x, y, 0.0), margin)
        };
        assert!(touches(9.9, 0.0, 0.0) && !touches(10.1, 0.0, 0.0) && touches(0.0, 1.9, 0.0) && !touches(0.0, 2.1, 0.0));
        // The cube around the point stays in the axes of the body: its corner points along the box.
        assert!(touches(10.0 + 2.8, 0.0, 2.0) && !touches(10.0 + 2.9, 0.0, 2.0));
    }

    #[test]
    fn a_flat_box_is_no_area() {
        let source = AreaSource { kind: AreaKind::Hole, matrix: [[1.0, 0.0, 0.0, 5.0], [0.0, 1.0, 0.0, 0.0], [0.0; 4]] };
        assert_eq!(KeepOut::new(&source), None);
    }
}
