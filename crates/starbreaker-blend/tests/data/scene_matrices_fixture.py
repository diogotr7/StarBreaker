"""Blender's world matrices for ``tests/scene_matrices.rs``.

    blender -b --factory-startup --python-exit-code 1 --python scene_matrices_fixture.py -- <scene.blend> <out.txt> [...]

Each line of the output is one object: the float32 bits of ``matrix_world``, row by row, as 16
numbers of 8 hex digits, a space, and the name. ``scene_matrices.txt`` is the result for the file that
``cargo run -p starbreaker-blend --example scene_matrices_fixture -- <scene.blend>`` writes. Any
exported ``scene.blend`` works too: see ``tests/scene_matrices.rs``.
"""
import struct
import sys

import bpy

arguments = sys.argv[sys.argv.index("--") + 1:]
for scene, out in zip(arguments[::2], arguments[1::2], strict=True):
    bpy.ops.wm.open_mainfile(filepath=scene)
    bpy.context.view_layer.update()
    with open(out, "w", encoding="utf-8") as lines:
        for obj in bpy.data.objects:
            if obj.library is None:
                bits = "".join(struct.pack(">f", v).hex() for row in obj.matrix_world for v in row)
                lines.write(f"{bits} {obj.name}\n")
    print("MATRICES", bpy.app.version_string, len(bpy.data.objects), out)
