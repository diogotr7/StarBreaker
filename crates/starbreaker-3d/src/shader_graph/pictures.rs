//! A model that is a grid of pictures of the object, one for each direction
//! (`Table::pictures`, WOR-4939): what its graph needs besides the translation.
//!
//! - [`picture_grid`]: the pictures of a texture array in one image. Blender has
//!   no image with layers.
//! - [`object_to_world`]: the normal of the shader, which is in the axes of the
//!   object, in the world.

use starbreaker_dds::{DdsError, DdsFile};
use starbreaker_shadergraph::bind::OBJECT_AXES;
use starbreaker_shadergraph::graph::{Graph, Kind, NodeId, ScalarOp};
use starbreaker_shadergraph::reads::PictureGrid;

/// The pictures of a texture array in one image (red, green, blue, alpha), in
/// a grid that is as near to a square as it can be, along each row from the top
/// left, with the grid. A place with no picture stays 0.
pub(super) fn picture_grid(dds: &DdsFile) -> Result<(PictureGrid, Vec<u8>), DdsError> {
    let pictures = dds.decode_array_rgba()?;
    let count = pictures.len() as u32;
    let columns = (1..=count).find(|n| n * n >= count).unwrap_or(count);
    let picture @ [width, height] = <[u32; 2]>::from(dds.dimensions(0));
    let grid = PictureGrid { picture, columns, rows: count.div_ceil(columns) };
    let (row, line) = (width as usize * 4, width as usize * columns as usize * 4);
    let mut rgba = vec![0u8; line * height as usize * grid.rows as usize];
    for (k, pixels) in pictures.iter().enumerate() {
        let (column, first) = (k % columns as usize, k / columns as usize * height as usize);
        for (y, source) in pixels.chunks_exact(row).enumerate() {
            rgba[(first + y) * line + column * row..][..row].copy_from_slice(source);
        }
    }
    Ok((grid, rgba))
}

/// A direction in the axes of the object, turned to the world with the `view`
/// inputs of those axes ([`OBJECT_AXES`]).
pub(super) fn object_to_world(g: &mut Graph, direction: [NodeId; 3]) -> [NodeId; 3] {
    ["x", "y", "z"].map(|c| {
        let parts = std::array::from_fn::<_, 3, _>(|i| {
            let axis = g.leaf(Kind::F, &format!("{}.{c}", OBJECT_AXES[i]));
            g.op(ScalarOp::Mul, &[direction[i], axis])
        });
        let sum = g.op(ScalarOp::Add, &[parts[0], parts[1]]);
        g.op(ScalarOp::Add, &[sum, parts[2]])
    })
}
