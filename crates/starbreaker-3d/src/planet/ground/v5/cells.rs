//! The small cells of the ground of a tech v5 body: [`GroundV5::small_cells`].
//!
//! The game puts one image of the ground on each cell of about 2 m. The cells lie on the side of the cube around the body, and each has a
//! random number. The rule is that of WOR-4949.

use glam::DVec2;

use super::GroundV5;
use super::relief::Page;

/// The game counts the small cells of the ground in 16 bits.
const CELL_NUMBERS: f64 = 65536.0;

impl GroundV5 {
    /// Metres of a small cell: about 2, and a power of two of them fits on half a side of the cube.
    pub(super) fn small_cell(&self) -> f64 {
        small_cell(self.mapping.radius)
    }
}

fn small_cell(radius: f64) -> f64 {
    radius * (-(radius / 2.0).log2().round()).exp2()
}

/// The number of a cell, for its random numbers ([`super::relief::random`]). `cell` is from [`Page::small_cells`].
pub(super) fn cell_number(cell: DVec2) -> DVec2 {
    let cell = cell.floor();
    cell - (cell / CELL_NUMBERS).floor() * CELL_NUMBERS
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;

    /// The numbers come from `frame.py` of WOR-4949, which is checked against a GPU frame on two sides of the cube.
    #[test]
    fn a_cell_has_the_number_of_the_game_on_each_side_of_the_cube() {
        let radius = 1e6;
        for (up, wanted) in [
            ([0.9, 0.23, -0.31], [2912.0, 16019.0]),
            ([-0.9, 0.23, -0.31], [62623.0, 16019.0]),
            ([0.13, 0.8, 0.31], [45875.0, 6553.0]),
            ([0.13, -0.8, 0.31], [19660.0, 6553.0]),
            ([0.21, 0.37, 0.9], [56797.0, 18932.0]),
            ([0.21, 0.37, -0.9], [8738.0, 18932.0]),
        ] {
            let cell = cell_number(Page::of(DVec3::from(up).normalize(), radius).small_cells(small_cell(radius)));
            assert_eq!(cell.to_array(), wanted, "{up:?}");
        }
    }
}
