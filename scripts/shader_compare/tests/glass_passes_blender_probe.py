"""Probe: a glass pane in front of the camera adds no edge points (WOR-1605).

    blender -b --factory-startup --python-exit-code 1 \\
        --python scripts/shader_compare/tests/glass_passes_blender_probe.py -- RESULT.json

Scene: a cube (opaque material) seen through a large pane whose material is
a refreshed GlassPBR material (``starbreaker_shader_family``), and a second
object with three slots: opaque, Hologram and Illum at Opacity 0.99. Renders the edge
passes (``blender_scene.render_passes``) with and without the glass, and
writes the edge-point counts and the pixels where the passes differ.
The material names are neutral on purpose: the rule must come from the shader
family, not a name.
"""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

import bpy  # noqa: E402
import numpy as np  # noqa: E402

from scripts.shader_compare.blender_scene import render_passes  # noqa: E402
from scripts.shader_compare.camera import Camera  # noqa: E402
from scripts.shader_compare.solve import edge_points_from_passes  # noqa: E402

out = Path(sys.argv[sys.argv.index("--") + 1])
scratch = out.parent / "glass_probe_scratch"
scratch.mkdir(parents=True, exist_ok=True)

for o in list(bpy.data.objects):
    bpy.data.objects.remove(o)


def material(name, family, opacity=1.0):
    m = bpy.data.materials.new(name)
    m["starbreaker_shader_family"] = family
    m["starbreaker_submaterial_json"] = json.dumps({"alpha_config": {"opacity": opacity}})
    return m


opaque = material("mat_a", "HardSurface")
see_through = material("mat_b", "GlassPBR")
additive = material("mat_c", "Hologram")
# An opaque family with authored Opacity < 1: the engine draws it blended.
faint = material("mat_d", "Illum", opacity=0.99)


def mesh_object(name, verts, faces, slots, face_slots):
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    for m in slots:
        me.materials.append(m)
    for poly, idx in zip(me.polygons, face_slots):
        poly.material_index = idx
    me.update()
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    return ob


bpy.ops.mesh.primitive_cube_add(size=2.0, location=(0.0, 0.0, 0.0))
cube = bpy.context.active_object
cube.data.materials.append(opaque)
# A pane between the camera and the cube, larger than the cube's image but not the whole frame:
# its own outline would be edge points if it were drawn.
pane = mesh_object("obj_pane", [(-2.2, -3, -1.6), (2.2, -3, -1.6), (2.2, -3, 1.6), (-2.2, -3, 1.6)],
                   [(0, 1, 2, 3)], [see_through], [0])
# Mixed object (one mesh, three slots): an opaque strip and a hologram strip on the right,
# a faint Illum strip on the left.
mixed = mesh_object("obj_mixed",
                    [(2.6, -1, -1), (3.0, -1, -1), (3.0, -1, 1), (2.6, -1, 1),
                     (3.0, -2.5, -1), (3.0, -2.5, 1), (-3.0, -1, -1), (-2.6, -1, -1), (-2.6, -1, 1), (-3.0, -1, 1)],
                    [(0, 1, 2, 3), (1, 4, 5, 2), (6, 7, 8, 9)], [opaque, additive, faint], [0, 1, 2])

cam = Camera([0.0, -9.0, 0.0], [1.5707963, 0.0, 0.0], 50.0, 160, 120)


def passes(hidden):
    pos, nrm, alpha = render_passes(cam, scratch, hidden)
    return pos, nrm, alpha, edge_points_from_passes(cam, pos, nrm, alpha)


# Truth: the scene without the glass at all (pane hidden; the mixed object's
# glass face cannot be hidden alone, so truth for it is the opaque strip only).
with_glass = passes(())
bpy.data.objects.remove(mixed)
strip = mesh_object("obj_strip", [(2.6, -1, -1), (3.0, -1, -1), (3.0, -1, 1), (2.6, -1, 1)],
                    [(0, 1, 2, 3)], [opaque], [0])
truth = passes([pane])

cover_diff = int(np.count_nonzero((with_glass[2] > 0.5) != (truth[2] > 0.5)))
pos_diff = float(np.abs(np.where((truth[2] > 0.5)[..., None], with_glass[0] - truth[0], 0.0)).max())
result = {"edge_points_with_glass": int(len(with_glass[3])), "edge_points_truth": int(len(truth[3])),
          "coverage_pixels_differ": cover_diff, "max_position_diff_m": pos_diff,
          "truth_coverage_pixels": int(np.count_nonzero(truth[2] > 0.5))}
out.write_text(json.dumps(result, indent=2))
print("[probe]", json.dumps(result))
