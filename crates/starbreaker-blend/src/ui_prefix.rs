//! The window, workspace and screens that each written `.blend` opens with.
//!
//! Generated from a Blender 5.1.1 startup file during Phase 2 format debugging.
//! It contains the coherent WM/Workspace/bScreen DATA graph required for
//! FileGlobal.curscreen to resolve without entering Blender's library-only path.
//! [`startup_ui_prefix_bytes`] gives it as it is, [`startup_ui_through_camera`] with 3D views that
//! look through a camera of the file.

use crate::dna::layout;

/// The size of the head of a block: code, struct index, address, byte length and struct count.
const BLOCK_HEAD: usize = 32;
/// `RV3D_CAMOB` in `RegionView3D.persp`: the view of the camera.
const VIEW_OF_CAMERA: u8 = 2;
/// `V3D_SHADING_USE_COMPOSITOR_ALWAYS` in `View3DShading.use_compositor`.
const COMPOSITE_ALWAYS: u8 = 2;

pub const STARTUP_UI_SCREEN_PTR: u64 = 0x1e42_868e_10d0_f740;

const STARTUP_UI_PREFIX_ZSTD_BASE64: &str = concat!(
    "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",
);

fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u8;

    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\n' | b'\r' | b'\t' | b' ' => continue,
            _ => panic!("invalid base64 byte in embedded startup UI prefix"),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }

    out
}

pub fn startup_ui_prefix_bytes() -> Vec<u8> {
    let compressed = decode_base64(STARTUP_UI_PREFIX_ZSTD_BASE64);
    let mut decoder = structured_zstd::decoding::StreamingDecoder::new(&compressed[..]);
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut decoder, &mut bytes)
        .expect("embedded Blender startup UI prefix must decompress");
    patch_startup_view3d_lens(&mut bytes);
    bytes
}

/// [`startup_ui_prefix_bytes`] with each 3D view looking through the camera object at `camera`. A
/// view also clips at `clip_start` and `clip_end` (in units of the scene) when it leaves the camera. With `composited` a view
/// in the rendered mode shows the picture through the compositor tree of the scene, also when it leaves the camera.
pub fn startup_ui_through_camera(camera: u64, clip_start: f32, clip_end: f32, composited: bool) -> Vec<u8> {
    let mut bytes = startup_ui_prefix_bytes();
    let (view, region) = (layout("View3D"), layout("RegionView3D"));
    let mut head = 0;
    while head < bytes.len() {
        let number = |at: usize, size: usize| bytes[head + at..][..size].iter().rev().fold(0, |value, byte| value << 8 | *byte as usize);
        let (sdna, length) = (number(4, 4), number(16, 8));
        let data = head + BLOCK_HEAD;
        let mut put = |field: usize, value: &[u8]| bytes[data + field..][..value.len()].copy_from_slice(value);
        if sdna == view.sdna_index as usize {
            put(view.offset("camera"), &camera.to_le_bytes());
            put(view.offset("near"), &clip_start.to_le_bytes());
            put(view.offset("far"), &clip_end.to_le_bytes());
            if composited {
                put(view.offset("shading.use_compositor"), &[COMPOSITE_ALWAYS]);
            }
        } else if sdna == region.sdna_index as usize {
            put(region.offset("persp"), &[VIEW_OF_CAMERA]);
        }
        head = data + length;
    }
    bytes
}

fn patch_startup_view3d_lens(bytes: &mut [u8]) {
    const LENS_100MM: [u8; 4] = 100.0f32.to_le_bytes();
    const LENS_50MM: [u8; 4] = 50.0f32.to_le_bytes();

    let mut patched = 0usize;
    for idx in 0..bytes.len().saturating_sub(LENS_100MM.len() - 1) {
        if bytes[idx..idx + LENS_100MM.len()] == LENS_100MM {
            bytes[idx..idx + LENS_50MM.len()].copy_from_slice(&LENS_50MM);
            patched += 1;
        }
    }
    assert_eq!(
        patched, 2,
        "embedded startup UI prefix should contain two View3D 100mm lens values"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{f32_at, ptr_at, BlendFile};
    use crate::BLEND_MAGIC;

    #[test]
    fn each_view_looks_through_the_camera() {
        let bytes = startup_ui_through_camera(0x1234, 2.0, 4000.0, true);
        assert_eq!(bytes.len(), startup_ui_prefix_bytes().len());
        let file = BlendFile::parse(&[BLEND_MAGIC, &bytes].concat()).unwrap();
        let blocks = |name: &str| file.blocks().filter(|block| block.sdna == layout(name).sdna_index).collect::<Vec<_>>();
        let (views, regions) = (blocks("View3D"), blocks("RegionView3D"));
        assert!(!views.is_empty() && !regions.is_empty());
        let at = |field: &str| layout("View3D").offset(field);
        for view in views {
            assert_eq!((ptr_at(view.data, at("camera")), f32_at(view.data, at("near")), f32_at(view.data, at("far"))), (0x1234, 2.0, 4000.0));
            assert_eq!(f32_at(view.data, at("lens")), 50.0, "other fields stay");
            assert_eq!(view.data[at("shading.use_compositor")], COMPOSITE_ALWAYS);
        }
        assert!(regions.iter().all(|region| region.data[layout("RegionView3D").offset("persp")] == VIEW_OF_CAMERA));
    }
}
