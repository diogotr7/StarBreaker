//! Tests for cover selection and mirrored corner data in `NodeCovers::under`.

use super::{DAffine3, DMat3, DVec3, DecalAlpha, DecalTriangle, NodeCovers};

#[test]
fn under_filters_moved_covers_and_keeps_mirrored_corner_data_in_order() {
    // Synthetic geometry in node space, with different corner rises and UVs.
    let alpha = DecalAlpha::new(1, 1, vec![u8::MAX]);
    let cover = DecalTriangle {
        points: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        rises: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        light: false,
        lifted: true,
        paint: Some((&alpha, [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]])),
    };
    let nodes = NodeCovers {
        places: vec![
            Some(DAffine3::IDENTITY),
            Some(DAffine3::from_translation(3.0 * DVec3::X)),
            Some(DAffine3::from_translation(2.0 * DVec3::X)),
            Some(DAffine3::from_mat3_translation(
                DMat3::from_cols(-DVec3::X, DVec3::Y, DVec3::Z),
                DVec3::X,
            )),
        ],
        covers: vec![(3, cover.clone()), (1, cover.clone()), (2, cover)],
    };

    let found = nodes.under(0, [0.0; 3], [2.0; 3]);
    let [mirrored, touching] = found.as_slice() else {
        panic!("expected the mirrored and touching covers, got {}", found.len());
    };
    assert_eq!(mirrored.points, [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 0.0, 0.0]]);
    assert_eq!(mirrored.rises, [[-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]);
    let (found_alpha, uvs) = mirrored.paint.unwrap();
    assert!(std::ptr::eq(found_alpha, &alpha));
    assert_eq!(uvs, [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0]]);
    assert_eq!(touching.points, [[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 1.0, 0.0]]);
}
