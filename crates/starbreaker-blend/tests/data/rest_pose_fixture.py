"""Blender's Armature modifier at rest (WOR-3996), read by `src/projected_decals/rest_pose.rs`.

    blender -b --factory-startup --python-exit-code 1 --python rest_pose_fixture.py -- <out file>

One record on each line. `f` is the hex of little endian float32 numbers, a matrix is by rows:
  object <world matrix f16> <world matrix of the armature f16>
  bone <name> <matrix_local f16> <pose matrix f16> <matrix_channel f16>      for each bone
  groups <name>...                                                           the vertex groups of the mesh
  vert <position f3> <position after the modifier f3> <number>:<weight f>... for each vertex
"""
import random
import sys

import bpy
import numpy as np
from mathutils import Matrix, Quaternion, Vector

random.seed(3996)
out = open(sys.argv[sys.argv.index("--") + 1], "w")
BONES = 5


def f(*values):
    return np.array(values, "<f4").tobytes().hex()


def rows(matrix):
    return f(*(value for row in matrix for value in row))


def vector(size):
    return Vector([random.uniform(-size, size) for _ in range(3)])


def world(scale):
    return Matrix.LocRotScale(vector(9), Quaternion(vector(1).normalized(), random.uniform(-3, 3)), scale)


def new_armature(index):
    armature = bpy.data.objects.new(f"armature {index}", bpy.data.armatures.new(f"armature {index}"))
    bpy.context.scene.collection.objects.link(armature)
    bpy.context.view_layer.objects.active = armature
    bpy.ops.object.mode_set(mode="EDIT")
    bones = armature.data.edit_bones
    for number in range(BONES):
        bone = bones.new(f"bone{number}")
        bone.head = vector(2)
        bone.tail = bone.head + vector(1)
        bone.roll = random.uniform(-3, 3)
        if number and random.random() < 0.8:
            bone.parent = bones[random.randrange(number)]
    bpy.ops.object.mode_set(mode="OBJECT")
    return armature


def new_object(index, armature):
    mesh = bpy.data.meshes.new(f"mesh {index}")
    mesh.from_pydata([vector(3) for _ in range(40)], [], [])
    obj = bpy.data.objects.new(mesh.name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    names = [f"bone{number}" for number in range(BONES)] + ["no_bone"]
    random.shuffle(names)
    groups = [obj.vertex_groups.new(name=name) for name in names]
    for vert in range(len(mesh.vertices)):
        # Also none, one weight of 1, and weights that add up to almost nothing.
        for group in random.sample(groups, vert % 5):
            group.add([vert], 1.0 if vert % 5 == 1 else random.choice((0.0, 0.00002, random.random(), random.random())), "REPLACE")
    modifier = obj.modifiers.new("armature", "ARMATURE")
    modifier.object, modifier.use_vertex_groups, modifier.use_bone_envelopes = armature, True, False
    return obj


for index in range(6):
    armature = new_armature(index)
    obj = new_object(index, armature)
    # The first two have the place of a part of a ship: one space for both.
    armature.matrix_world = world((1, 1, 1) if index < 2 else vector(0.5) + Vector((1.5, 1.5, 1.5)))
    obj.matrix_world = armature.matrix_world if index < 2 else world((1, 1, 1))
    depsgraph = bpy.context.evaluated_depsgraph_get()
    line = [obj.evaluated_get(depsgraph), armature.evaluated_get(depsgraph)]
    print("object", *(rows(item.matrix_world) for item in line), file=out)
    for bone in line[1].pose.bones:
        print("bone", bone.name, rows(bone.bone.matrix_local), rows(bone.matrix), rows(bone.matrix_channel), file=out)
    print("groups", *(group.name for group in obj.vertex_groups), file=out)
    for before, after in zip(obj.data.vertices, line[0].data.vertices, strict=True):
        print("vert", f(*before.co), f(*after.co), *(f"{g.group}:{f(g.weight)}" for g in before.groups), file=out)
out.close()
print("REST POSE", bpy.app.version_string)
