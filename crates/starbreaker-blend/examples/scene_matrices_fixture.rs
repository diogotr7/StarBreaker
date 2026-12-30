//! The world matrix test file: objects with random transforms, parents, bone links and armatures.
//!
//! `scene_matrices_fixture <out.blend>` writes it. It has more than an export has: lengths and
//! scales that are not 1, negative and zero scales, delta transforms, Euler angles and parent
//! inverses. A third of the objects is hidden, so some are not evaluated. Some have drivers that keep
//! them out of some rays, as the skin of a character has, and some are on a bone, as its backpack is.
//! `tests/data/scene_matrices_fixture.py` gives Blender's matrices; `tests/scene_matrices.rs`
//! compares them.

#[path = "node_tree_fixture.rs"]
#[allow(dead_code)]
mod node_tree_fixture;

use node_tree_fixture::{blend_file, Content};
use starbreaker_blend::armature::{build_armature_object, vec_roll_to_mat3, ArmatureData, BoneRest};
use starbreaker_blend::action::ID_ADT_OFFSET;
use starbreaker_blend::constraint::{set_object_constraints, CopyTransforms};
use starbreaker_blend::node_tree::{DriverVariable, ObjectDrivers};
use starbreaker_blend::*;

const OBJECTS: usize = 120;
/// From here on a scale can be zero. The matrices of all children are then singular.
const FIRST_FLAT: usize = 95;
const BONES: usize = 5;

fn main() {
    let path = std::env::args().nth(1).expect("usage: scene_matrices_fixture <out.blend>");
    std::fs::write(path, fixture()).expect("the test file is written");
}

/// The whole test file.
pub fn fixture() -> Vec<u8> {
    blend_file(scene)
}

struct Random(u32);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0 >> 8
    }

    fn below(&mut self, count: usize) -> usize {
        self.next() as usize % count
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    /// −size to size.
    fn vector<const N: usize>(&mut self, size: f32) -> [f32; N] {
        std::array::from_fn(|_| (self.next() as f32 / 8_388_608.0 - 1.0) * size)
    }

    fn scale(&mut self) -> [f32; 3] {
        self.vector::<3>(0.75).map(|v| v + 1.25)
    }
}

fn write_all(data: &mut [u8], offset: usize, values: &[f32]) {
    for (i, &value) in values.iter().enumerate() {
        write_f32(data, offset + 4 * i, value);
    }
}

fn bones(random: &mut Random) -> Vec<BoneRest> {
    (0..BONES)
        .map(|i| BoneRest {
            name: format!("bone {i}"),
            parent: (i > 0 && !random.one_in(5)).then(|| random.below(i)),
            head: random.vector(2.0),
            rotation: vec_roll_to_mat3(random.vector(1.0), random.vector::<1>(3.0)[0]),
            length: random.scale()[0],
        })
        .collect()
}

fn scene(ptrs: &mut PtrAlloc) -> Content {
    let mut random = Random(3894);
    let mut content = Content { objects: Vec::new(), blocks: Vec::new() };
    let mut armatures = Vec::new();
    let mut bone_lengths: Vec<Vec<f32>> = Vec::new();
    for i in 0..OBJECTS {
        let name = format!("object {i}");
        let parent = if i == 0 || random.one_in(12) { 0 } else { content.objects[random.below(i)] };
        let mut scale = random.scale();
        if random.one_in(6) {
            scale[random.below(3)] *= -1.0;
        }
        if i >= FIRST_FLAT && random.one_in(4) {
            scale[random.below(3)] = 0.0;
        }
        let (location, rotation) = (random.vector(3.0), random.vector(1.5));

        let armature = if i % 9 == 1 {
            let bones = bones(&mut random);
            bone_lengths.push(bones.iter().map(|bone| bone.length).collect());
            Some(ArmatureData::new(&format!("armature {i}"), &bones, ptrs).expect("the bones are valid"))
        } else {
            None
        };
        let mut data = match &armature {
            Some(armature) => build_armature_object(&name, armature.armature_ptr, location, rotation, scale, parent),
            None => build_empty_object(&name, location, rotation, scale, parent),
        };
        let is_on_bone = i % 5 == 2 && !armatures.is_empty();
        if is_on_bone {
            let (rig, bone) = (i % armatures.len(), i % BONES);
            parent_to_bone(&mut data, armatures[rig], &format!("bone {bone}"), bone_lengths[rig][bone]);
        }
        if random.one_in(5) {
            write_i16(&mut data, 1040, 1); // rotmode: XYZ
            write_all(&mut data, 796, &random.vector::<6>(3.0)); // rot, drot
        }
        if random.one_in(4) {
            write_all(&mut data, 748, &random.vector::<3>(1.0)); // dloc
            write_all(&mut data, 784, &random.scale()); // dscale
            write_all(&mut data, 836, &random.vector::<4>(1.0)); // dquat
        }
        if random.one_in(4) {
            for column in 0..4 {
                write_all(&mut data, 884 + 16 * column, &random.vector::<3>(1.5)); // parentinv
            }
        }
        if random.one_in(3) {
            write_i16(&mut data, 1082, 0x0005); // visibility_flag: hidden, as the exporter hides
        }
        let link = if parent != 0 && !armatures.is_empty() && random.one_in(2) {
            let bone = format!("bone {}", random.below(BONES));
            Some(CopyTransforms::new(armatures[random.below(armatures.len())], &bone, ptrs))
        } else {
            None
        };
        let link = link.filter(|_| !is_on_bone);
        if let Some(link) = &link {
            set_object_constraints(&mut data, link.ptr);
        }
        let drivers = (i % 7 == 3).then(|| {
            let hidden = DriverVariable { name: "hidden".into(), object: Some(content.objects[0]), data_path: "hide_render".into(), fallback: None };
            ObjectDrivers::new(ptrs, &["visible_camera", "visible_shadow"], "hidden", &hidden)
        });
        if let Some(drivers) = &drivers {
            write_ptr(&mut data, ID_ADT_OFFSET, drivers.anim_data_ptr());
        }

        let object = ptrs.alloc();
        write_block(&mut content.blocks, b"OB\0\0", SDNA_IDX_OBJECT, object, 1, &data);
        if let Some(link) = &link {
            link.write(&mut content.blocks);
        }
        if let Some(drivers) = &drivers {
            drivers.write(&mut content.blocks);
        }
        if let Some(armature) = &armature {
            armature.write(&mut content.blocks);
            armatures.push(object);
        }
        content.objects.push(object);
    }
    content
}
