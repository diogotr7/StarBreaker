"""Exercise object and pose-bone transforms on an exported-style hierarchy."""

from pathlib import Path
import sys

import bpy
from mathutils import Matrix

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime import package_ops as poses

bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene


def make_object(name, data=None, parent=None):
    obj = bpy.data.objects.new(name, data)
    scene.collection.objects.link(obj)
    obj.parent = parent
    obj.rotation_mode = "QUATERNION"
    return obj


root = make_object("Package")
anchor = make_object("Instance", parent=root)
arm = make_object("Rig", bpy.data.armatures.new("Skeleton"), anchor)
bpy.context.view_layer.objects.active = arm
bpy.ops.object.mode_set(mode="EDIT")
bone = arm.data.edit_bones.new("Joint")
bone.head = (0, 1, 0)
bone.tail = (0, 2, 0)
bpy.ops.object.mode_set(mode="OBJECT")


def weighted_mesh(name):
    data = bpy.data.meshes.new(name)
    data.from_pydata([(0, 0, 0)], [], [])
    mesh = make_object(name, data, anchor)
    mesh.vertex_groups.new(name="Joint").add([0], 1, "REPLACE")
    mod = mesh.modifiers.new("StarBreaker Armature", "ARMATURE")
    mod.object = arm
    return mesh, mod


skin, skin_modifier = weighted_mesh("Skin")
rigid, rigid_modifier = weighted_mesh("Joint")
rigid.location.y = 1
constraint = rigid.constraints.new("COPY_TRANSFORMS")
constraint.target = arm
constraint.subtarget = "Joint"
constraint.owner_space = constraint.target_space = "LOCAL"
constraint.mix_mode = "AFTER_FULL"
bpy.context.view_layer.update()

clip = {"bones": {poses._object_bone_hash(rigid): {
    "position": [[0, 1, 0], [0, 1, 2]],
}}}


def world_vertex(mesh):
    bpy.context.view_layer.update()
    evaluated = mesh.evaluated_get(bpy.context.evaluated_depsgraph_get())
    return evaluated.matrix_world @ evaluated.data.vertices[0].co


def check_snap():
    for index, height in ((-1, 2), (0, 0), (-1, 2)):
        poses._apply_animation_pose(root, clip, index)
        assert abs(world_vertex(skin).z - height) < 1e-5, world_vertex(skin)
        assert abs(world_vertex(rigid).z - height) < 1e-5, world_vertex(rigid)
        assert skin_modifier.show_viewport and skin_modifier.show_render

    poses._restore_bind_pose(root)
    assert world_vertex(skin).z == world_vertex(rigid).z == 0
    assert arm.pose.bones["Joint"].matrix_basis == Matrix.Identity(4)
    assert rigid_modifier.show_viewport and rigid_modifier.show_render
    assert not constraint.mute


check_snap()

# The rig can also sit directly under the package root.
arm.parent = root
rigid.parent = root
check_snap()

# A rig with its own assigned action keeps its native animation.
arm.animation_data_create().action = bpy.data.actions.new("Native animation")
poses._apply_animation_pose(root, clip, -1)
assert world_vertex(skin).z == 0
assert not constraint.mute
assert rigid_modifier.show_viewport and rigid_modifier.show_render

# A skinned engine has bones only: its clip poses them in the rest frame, with the game's axes.
arm.animation_data_clear()
nozzle = {"frame_count": 20, "bones": {poses._object_bone_hash(rigid): {
    "position": [[0, 0, 1], [0, -2, 1]], "position_time": [0, 20],
}}}
for _ in range(2):
    assert poses._apply_middle_pose_to_rigs(nozzle, [skin, arm]) == 1
    assert abs(world_vertex(skin).z - 1) < 1e-5, world_vertex(skin)
poses._restore_bind_pose(root)
assert world_vertex(skin).z == 0
assert poses._apply_middle_pose_to_rigs({"frame_count": 20, "bones": {}}, [arm]) == 0
