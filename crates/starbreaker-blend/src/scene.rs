//! The scene datablock with its render views: [`write_scene`].

use crate::dna::Record;
use crate::{BlendSink, PtrAlloc};

/// The names and the suffixes of the render views of a new Blender scene. The compositor of a 3D view reads the name of a
/// view for each Image node, and Blender 5.3.1 crashes when the scene has none (WOR-5002).
const VIEWS: [[&str; 2]; 2] = [["left", "_L"], ["right", "_R"]];

/// Write the `Scene` struct `data` with the address `scene`, and the render views of a new Blender scene.
/// The other DATA blocks of the scene must come directly after it.
pub fn write_scene(out: &mut dyn BlendSink, ptrs: &mut PtrAlloc, scene: u64, data: Vec<u8>) {
    let views = VIEWS.map(|_| ptrs.alloc());
    Record::from_bytes("Scene", data).list("r.views", &views).write(out, b"SC\0\0", scene);
    for (index, [name, suffix]) in VIEWS.into_iter().enumerate() {
        let beside = |index: usize| views.get(index).copied().unwrap_or(0);
        Record::new("SceneRenderView")
            .ptr("next", beside(index + 1))
            .ptr("prev", beside(index.wrapping_sub(1)))
            .text("name", name)
            .text("suffix", suffix)
            .write(out, b"DATA", views[index]);
    }
}
