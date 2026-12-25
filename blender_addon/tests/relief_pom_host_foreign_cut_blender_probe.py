"""Headless Blender probe for ``test_relief_pom_host_foreign_cut_blender.py`` (WOR-2594).

As at the Aurora Mk2 lens frame: object ``wing`` has its own host quad (``paint_blue``) far
under a relief POM decal quad (x 0.5..3.5, split slot 2 drawing the clone of ``paint_blue``).
Object ``frame``, moved by its own transform, has a host surface just under the decal that
ends at wing x 2, so the decal quad lies half over the frame and half over the wing. The
frame is two quads that meet at wing x 1 with their own copies of the vertices there (a UV
seam inside one material, as the exporter writes them): that line is no host border. Writes
the results to the JSON file named after ``--``. All values are synthetic.

Mode ``two_hosts`` (after the file name; WOR-2637, the Aurora Mk2 inner door): the frame
spans the whole decal quad (wing x 0..4), so every sample point meets the frame only, but its
two quads have two host materials, ``matte_grey`` up to wing x 2 and ``matte_dark`` after it.

Mode ``dive`` (WOR-2650, the Aurora Mk2 inner door): as ``two_hosts``, but the border between
the two materials has a vertex just inside the decal quad (wing y 1.49, the quad ends at 1.5),
and past it the frame curves away: its far row (wing y 2) lies 50 mm under the decal, far
outside the decal-to-host gap. The frame also tilts a little in x, so the gap of the decal's
sample points (the band) is wider than the gap at the border.

Mode ``strip_end`` (WOR-3760, the hinge strip on the MTC door): the decal quad is two triangles, and a
strip of ``matte_grey`` (wing x 1.2..2, from y 0.6 up) in ``matte_dark`` ends just past their shared
edge. No sample point of the lower triangle meets the strip until the cut of the upper one adds corners to it.
"""

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.constants import PROP_SUBMATERIAL_JSON  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_host_binding as binding  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_host_foreign as foreign  # noqa: E402
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402
from starbreaker_addon.runtime.importer.relief_pom_host_material import RELIEF_POM_HOST_MODE  # noqa: E402

ARGS = sys.argv[sys.argv.index("--") + 1:]
result_path = Path(ARGS[0])
DIVE = ARGS[1:] == ["dive"]
STRIP_END = ARGS[1:] == ["strip_end"]
TWO_HOSTS = ARGS[1:] == ["two_hosts"] or DIVE or STRIP_END
HOST_UV = "starbreaker_decal_host_uv"


def frame_uv(p):  # in the frame's own space
    return (0.1 * p[0] + 0.2, 0.05 * p[1] + 0.3)


def own_uv(p):  # the decal's own mapping, linear in wing space
    return (p[0] / 4.0, p[1] / 4.0)


def material(name, mtl_id, **props):
    mat = bpy.data.materials.new(name)
    mat[PROP_SUBMATERIAL_JSON] = json.dumps({"index": mtl_id})
    for key, value in props.items():
        mat[key] = value
    return mat


def fake_clone(importer, decal_mat, host):
    name = f"{BuildersMixin._decal_host_variant_base_name(decal_mat)}__host_relief_{host.name}"
    clone = bpy.data.materials.get(name)
    if clone is None:
        clone = host.copy()
        clone.name = name
        clone["host"] = False
        clone["starbreaker_mesh_decal_variant_mode"] = RELIEF_POM_HOST_MODE
    return clone


binding.ensure_relief_pom_host_clone = fake_clone

blue = material("paint_blue", 0, host=True)
grey = material("matte_grey", 0, host=True)
dark = material("matte_dark", 0, host=True)
decal = material("relief_decal", 1, relief=True)
blue_clone = fake_clone(None, decal, blue)

wing_verts = [
    (0.0, 0.0, -0.05), (4.0, 0.0, -0.05), (4.0, 4.0, -0.05), (0.0, 4.0, -0.05),
    (0.5, 0.5, 0.001), (3.5, 0.5, 0.001), (3.5, 1.5, 0.001), (0.5, 1.5, 0.001),
]
mesh = bpy.data.meshes.new("wing")
decal_quad = [(4, 5, 6), (4, 6, 7)] if STRIP_END else [(4, 5, 6, 7)]
mesh.from_pydata(wing_verts, [], [(0, 1, 2, 3), *decal_quad])
for mat in (blue, decal, decal):
    mesh.materials.append(mat)
for polygon in mesh.polygons[1:]:
    polygon.material_index = 2
mesh["starbreaker_decal_host_slots"] = [-1, -1, 0]
for name in ("UVMap", HOST_UV):
    mesh.uv_layers.new(name=name)
for loop in mesh.loops:
    p = wing_verts[loop.vertex_index]
    mesh.uv_layers["UVMap"].data[loop.index].uv = own_uv(p)
    mesh.uv_layers[HOST_UV].data[loop.index].uv = (0.9, 0.1)  # the blue quad's values
TILT = (0.6 ** 0.5 * 0.5, 0.0, (1.0 - 0.15) ** 0.5)  # an authored decal normal, unit length
mesh.normals_split_custom_set([(0.0, 0.0, 1.0)] * 4 + [TILT] * (len(mesh.loops) - 4))
wing =bpy.data.objects.new("wing", mesh)
bpy.context.scene.collection.objects.link(wing)
wing.material_slots[2].link = "OBJECT"
wing.material_slots[2].material = blue_clone

# Wing x 0..2, y 0..2 at z 0; in its own space moved by -1 in x. Two quads, split at wing x 1.
# Mode two_hosts: wing x 0..4, split at wing x 2 between grey and dark.
frame_verts = [
    (-1.0, 0.0, 0.0), (0.0, 0.0, 0.0), (0.0, 2.0, 0.0), (-1.0, 2.0, 0.0),
    (0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 2.0, 0.0), (0.0, 2.0, 0.0),
]
if TWO_HOSTS:
    frame_verts = [(-1.0 + 2.0 * (v[0] + 1.0), v[1], v[2]) for v in frame_verts]
frame_faces = [(0, 1, 2, 3), (4, 5, 6, 7)]
if DIVE:  # rows at wing y 0, 1.49 and 2; wing x 0, 2 (two copies, one per material) and 4
    def frame_point(x, y):
        return (x - 1.0, y, -0.001 * (4.0 - x) - (0.05 if y == 2.0 else 0.0))
    frame_verts = [frame_point(x, y) for y in (0.0, 1.49, 2.0) for x in (0.0, 2.0, 2.0, 4.0)]
    frame_faces = [(0, 1, 5, 4), (4, 5, 9, 8), (2, 3, 7, 6), (6, 7, 11, 10)]
if STRIP_END:  # a grid of 3 x 2 quads; the grey one first
    frame_verts = [(x - 1.0, y, 0.0) for y in (0.0, 0.6, 2.0) for x in (0.0, 1.2, 2.0, 4.0)]
    frame_faces = [(i, i + 1, i + 5, i + 4) for i in (5, 0, 1, 2, 4, 6)]
frame_mesh = bpy.data.meshes.new("frame")
frame_mesh.from_pydata(frame_verts, [], frame_faces)
frame_mesh.materials.append(grey)
if TWO_HOSTS:
    frame_mesh.materials.append(dark)
    for polygon in frame_mesh.polygons[1 if STRIP_END else len(frame_faces) // 2:]:
        polygon.material_index = 1
uv = frame_mesh.uv_layers.new(name="UVMap")
for loop in frame_mesh.loops:
    uv.data[loop.index].uv = frame_uv(frame_verts[loop.vertex_index])
frame = bpy.data.objects.new("frame", frame_mesh)
bpy.context.scene.collection.objects.link(frame)
frame.location = (1.0, 0.0, 0.0)
root = bpy.data.objects.new("root", None)
bpy.context.scene.collection.objects.link(root)
for obj in (wing, frame):
    obj.parent = root
bpy.context.view_layer.update()


class Importer(BuildersMixin):
    removed: list[str] = []

    def _remove_replaced_slot_material(self, mat):
        if mat is not None:
            self.removed.append(mat.name)

    def _material_is_mesh_decal_host_candidate(self, mat):
        return mat is not None and bool(mat.get("host"))

    def _relief_pom_multiplies_host(self, mat):
        return mat is not None and bool(mat.get("relief"))

    def _decal_host_variant_base_material(self, mat):
        return bpy.data.materials.get(self._decal_host_variant_base_name(mat), mat)


def decal_faces():
    """Each face that is not the wing's own host: its material and corners."""
    m = wing.data
    out = []
    for polygon in m.polygons:
        if polygon.index == 0:
            continue
        corners = []
        for loop in polygon.loop_indices:
            p = tuple(m.vertices[m.loops[loop].vertex_index].co)
            corners.append({
                "co": list(p),
                "uv": list(m.uv_layers["UVMap"].data[loop].uv),
                "want_uv": list(own_uv(p)),
                "host_uv": list(m.uv_layers[HOST_UV].data[loop].uv),
                "want_frame_uv": list(frame_uv((p[0] - 1.0, p[1], 0.0))),
                "normal": list(m.corner_normals[loop].vector),
                "want_normal": list(TILT),
            })
        out.append({"material": wing.material_slots[polygon.material_index].material.name, "area": polygon.area, "corners": corners})
    return sorted(out, key=lambda face: min(c["co"][0] for c in face["corners"]))


importer = Importer()
report = {"pass": foreign.bind_relief_pom_foreign_hosts(importer, root), "faces": decal_faces()}
report["polygons"] = len(wing.data.polygons)
report["second_pass"] = foreign.bind_relief_pom_foreign_hosts(importer, root)
report["second_faces"] = decal_faces()
report["second_polygons"] = len(wing.data.polygons)
result_path.write_text(json.dumps(report), encoding="utf-8")
