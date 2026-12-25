"""Headless Blender probe for ``test_relief_pom_host_foreign_blender.py`` (WOR-2524, WOR-2528).

As at a ship's lens frame: object ``wing`` has its own host quad (slot 0, ``paint_blue``) far
under a relief POM decal quad. As the exporter writes it, the decal face sits in a split slot
(slot 2, host slot 0) that the object step gave the clone of ``paint_blue``, and the
``starbreaker_decal_host_*`` layers hold the blue quad's values. Object ``frame``, moved by its
own transform, has a host quad (``matte_grey``) just under the decal; ``hidden`` has one nearer
still but does not render. A second object, ``twin``, shares the wing mesh (a linked mesh).
The game blends the decal over the surface under each pixel, from any object, so the face
takes the frame's host. Writes the results to the JSON file named after ``--``. All values
are synthetic.
"""

import json
import math
import sys
from pathlib import Path
from types import SimpleNamespace

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.constants import DECAL_OFFSET_MODIFIER_NAME, PROP_ATTACHMENT_INSTANCE, PROP_SUBMATERIAL_JSON  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_host_binding as binding  # noqa: E402
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402
from starbreaker_addon.runtime.importer.slot_ids import slot_mtl_ids  # noqa: E402
from starbreaker_addon.runtime.importer import relief_pom_host_foreign as foreign  # noqa: E402
from starbreaker_addon.runtime.importer.relief_pom_host_material import RELIEF_POM_HOST_MODE  # noqa: E402

result_path = Path(sys.argv[sys.argv.index("--") + 1])
HOST = {"UVMap": "starbreaker_decal_host_uv", "UVMap.001": "starbreaker_decal_host_uv2", "Color": "starbreaker_decal_host_color"}


def frame_uv(p):  # in the frame's own space
    return (0.1 * p[0] + 0.2, 0.05 * p[1] + 0.3)


def frame_uv2(p):
    return (0.25 * p[0], -0.5 * p[1] + 1.0)


def frame_color(p):
    return (0.3 + 0.1 * p[0], 0.2 * p[1], 0.5, 1.0)  # in 0..1: byte storage


def material(name, mtl_id, **props):
    mat = bpy.data.materials.new(name)
    mat[PROP_SUBMATERIAL_JSON] = json.dumps({"index": mtl_id})  # the .mtl ID a built material records
    for key, value in props.items():
        mat[key] = value
    return mat


def make_object(name, mesh_or_verts, faces, slots, location):
    if isinstance(mesh_or_verts, bpy.types.Mesh):
        mesh = mesh_or_verts
    else:
        mesh = bpy.data.meshes.new(name)
        mesh.from_pydata(mesh_or_verts, [], faces)
        for mat in slots:
            mesh.materials.append(mat)
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    obj.location = location
    return obj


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
red = material("hidden_red", 0, host=True)
decal = material("relief_decal", 1, relief=True)
blue_clone = fake_clone(None, decal, blue)

wing_verts = [
    (0.0, 0.0, -0.05), (4.0, 0.0, -0.05), (4.0, 4.0, -0.05), (0.0, 4.0, -0.05),  # own host, far under
    (0.5, 0.5, 0.001), (3.5, 0.5, 0.001), (3.5, 1.5, 0.001), (0.5, 1.5, 0.001),  # decal
]
wing = make_object("wing", wing_verts, [(0, 1, 2, 3), (4, 5, 6, 7)], [blue, decal, decal], (0.0, 0.0, 0.0))
wing.data.polygons[1].material_index = 2
wing.data["starbreaker_decal_host_slots"] = [-1, -1, 0]
own = {}
for name in ("UVMap", "UVMap.001", HOST["UVMap"], HOST["UVMap.001"]):
    wing.data.uv_layers.new(name=name)
for name in ("Color", HOST["Color"]):
    wing.data.color_attributes.new(name, "BYTE_COLOR", "CORNER")
for loop in wing.data.loops:
    i = loop.index
    own[i] = {"uv": (0.9 - 0.01 * i, 0.7 + 0.02 * i), "uv2": (0.5, 0.5), "color": (0.3, 0.6, 0.9, 0.25)}
    wing.data.uv_layers["UVMap"].data[i].uv = own[i]["uv"]
    wing.data.uv_layers["UVMap.001"].data[i].uv = own[i]["uv2"]
    wing.data.color_attributes["Color"].data[i].color = own[i]["color"]
    wing.data.uv_layers[HOST["UVMap"]].data[i].uv = (0.9, 0.1)  # the blue quad's values
    wing.data.uv_layers[HOST["UVMap.001"]].data[i].uv = (0.4, 0.4)
    wing.data.color_attributes[HOST["Color"]].data[i].color = (0.1, 0.1, 0.8, 1.0)
own = {i: {k: list(wing.data.uv_layers["UVMap"].data[i].uv) if k == "uv" else v for k, v in d.items()} for i, d in own.items()}
# The object step: the split slot draws the clone of its exporter host, on the object.
wing.material_slots[2].link = "OBJECT"
wing.material_slots[2].material = blue_clone
linked_mesh = wing.data
twin = make_object("twin", linked_mesh, None, None, (10.0, 0.0, 0.0))
twin.material_slots[2].link = "OBJECT"
twin.material_slots[2].material = blue_clone

# The frame's quad covers wing x 0..4, y 0..2 at z 0; in its own space it is moved by -1 in x.
frame_verts = [(-1.0, 0.0, 0.0), (3.0, 0.0, 0.0), (3.0, 2.0, 0.0), (-1.0, 2.0, 0.0)]
frame = make_object("frame", frame_verts, [(0, 1, 2, 3)], [grey], (1.0, 0.0, 0.0))
uv = frame.data.uv_layers.new(name="UVMap")
uv2 = frame.data.uv_layers.new(name="UVMap.001")
color = frame.data.color_attributes.new("Color", "FLOAT_COLOR", "CORNER")
for loop in frame.data.loops:
    p = frame_verts[loop.vertex_index]
    uv.data[loop.index].uv = frame_uv(p)
    uv2.data[loop.index].uv = frame_uv2(p)
    color.data[loop.index].color = frame_color(p)
hidden_verts = [(0.0, 0.0, 0.0005), (4.0, 0.0, 0.0005), (4.0, 2.0, 0.0005), (0.0, 2.0, 0.0005)]
hidden = make_object("hidden", hidden_verts, [(0, 1, 2, 3)], [red], (0.0, 0.0, 0.0))
hidden.hide_render = True
root = bpy.data.objects.new("root", None)
bpy.context.scene.collection.objects.link(root)
for obj in (wing, twin, frame, hidden):
    obj.parent = root
bpy.context.view_layer.update()


class Importer(BuildersMixin):
    """The real slot restore of a palette rebuild; these material tests read the probe's marks."""

    removed: list[str] = []
    package = SimpleNamespace(resolve_path=Path)

    def _remove_replaced_slot_material(self, mat):
        if mat is not None:
            self.removed.append(mat.name)

    def _material_is_mesh_decal_host_candidate(self, mat):
        return mat is not None and bool(mat.get("host"))

    def _relief_pom_multiplies_host(self, mat):
        return mat is not None and bool(mat.get("relief"))

    def _decal_host_variant_base_material(self, mat):  # by name, as the real one (no node tree here)
        return bpy.data.materials.get(self._decal_host_variant_base_name(mat), mat)


def corners(mesh):
    out = {}
    for loop in range(4, 8):
        p = wing_verts[mesh.loops[loop].vertex_index]
        local = (p[0] - 1.0, p[1], 0.0)
        out[str(loop)] = {
            "host_uv": list(mesh.uv_layers[HOST["UVMap"]].data[loop].uv),
            "host_uv2": list(mesh.uv_layers[HOST["UVMap.001"]].data[loop].uv),
            "host_color": list(mesh.color_attributes[HOST["Color"]].data[loop].color),
            "uv": list(mesh.uv_layers["UVMap"].data[loop].uv),
            "own_uv": own[loop]["uv"],
            "want_uv": list(frame_uv(local)),
            "want_uv2": list(frame_uv2(local)),
            "want_color": list(frame_color(local)),
        }
    return out


def state(obj):
    face = obj.data.polygons[1]
    return {
        "material": obj.material_slots[face.material_index].material.name,
        "slot": face.material_index,
        "own_mesh": obj.data != linked_mesh,
        "host_slots": list(obj.data["starbreaker_decal_host_slots"]),
        "corners": corners(obj.data),
    }


report = {"before": state(wing)}
importer = Importer()
report["pass"] = foreign.bind_relief_pom_foreign_hosts(importer, root)
report["after"] = state(wing)
report["twin_material"] = twin.material_slots[linked_mesh.polygons[1].material_index].material.name
report["twin_host_uv"] = list(linked_mesh.uv_layers[HOST["UVMap"]].data[4].uv)
mesh_after = wing.data.name
report["second_pass"] = foreign.bind_relief_pom_foreign_hosts(importer, root)
report["second"] = state(wing)
report["second_same_mesh"] = wing.data.name == mesh_after
report["second_slots"] = len(wing.data.materials)


def palette_change(number):
    """A palette rebuild as ``apply_material_sidecar`` does it (orchestration.py): each slot
    with a .mtl ID gets the new palette's material (real ``slot_mtl_ids``), the real
    ``_restore_generated_decal_host_variant_polygons`` folds faces of generated slots back to
    their decal's first slot, then E2-Lite (simulated: its result for this layout) gives the
    split slot the clone of its new host and the decal slot that now owns faces an
    object-wide host variant that is not a relief clone. Then the pass runs."""
    new_blue = material(f"paint_blue_p{number}", 0, host=True)
    new_grey = material(f"matte_grey_p{number}", 0, host=True)
    by_id = {"wing": {0: new_blue, 1: decal}, "twin": {0: new_blue, 1: decal}, "frame": {0: new_grey}, "hidden": {0: red}}
    for obj in (wing, twin, frame, hidden):
        ids = slot_mtl_ids([s.material for s in obj.material_slots], list(obj.data.materials), None, {}, {})
        for index, mtl_id in enumerate(ids):
            if mtl_id is not None:
                obj.material_slots[index].link = "OBJECT"
                obj.material_slots[index].material = by_id[obj.name][mtl_id]
        importer._restore_generated_decal_host_variant_polygons(obj, protected_slot_count=min(len(ids), len(obj.material_slots)))
    for obj in (wing, twin):
        obj.material_slots[2].material = fake_clone(None, decal, new_blue)
        used = {p.material_index for p in obj.data.polygons}
        if 1 in used:
            variant = decal.copy()
            variant.name = f"relief_decal__host_rgb_p{number}"
            variant["relief"] = False
            obj.material_slots[1].material = variant
    report[f"p{number}_pass"] = foreign.bind_relief_pom_foreign_hosts(importer, root)
    face = wing.data.polygons[1]
    used = {p.material_index for p in wing.data.polygons}
    report[f"p{number}"] = {
        **state(wing),
        "slots": len(wing.data.materials),
        "want": f"relief_decal__host_relief_matte_grey_p{number}",
        "added_slots": list(wing.data.get("starbreaker_decal_foreign_host_slots", [])),
        "unused_added_clone_slots": [  # a slot the pass added, with a clone but no face
            index for index in wing.data.get("starbreaker_decal_foreign_host_slots", [])
            if index not in used and wing.material_slots[index].material is not None
        ],
        "face_slot_material": wing.material_slots[face.material_index].material.name,
    }


palette_change(2)
palette_change(3)
report["removed"] = list(importer.removed)


def under_own_host():
    """A decal face 30 um under its own host, with the back of another surface 19 mm below
    (an Aurora Mk2 door lock, WOR-2657): the ray down meets only the back face, which the
    decal cannot blend over, so the first host is the one just above."""
    from mathutils import Vector
    from mathutils.bvhtree import BVHTree

    above = [(-1.0, -1.0, 3e-5), (1.0, -1.0, 3e-5), (0.0, 1.0, 3e-5)]  # faces +z, as the decal
    back = [(-1.0, -1.0, -0.019), (0.0, 1.0, -0.019), (1.0, -1.0, -0.019)]  # faces -z
    tree = BVHTree.FromPolygons(above + back, [(0, 1, 2), (3, 4, 5)], all_triangles=True)
    hit = foreign._first_host(tree, Vector((0.0, 0.0, 0.0)), Vector((0.0, 0.0, 1.0)), 0.027)
    return None if hit is None else [hit[0], hit[1]]


report["under_own_host"] = under_own_host()


def under_mirrored_host():
    """The same decal under a host object placed with a mirror (scale -1 on x): the mirror
    turns the world winding round, but the side the game draws still faces the decal, so
    the host 30 um above is still its first host (WOR-2657 review)."""
    from mathutils import Vector

    mesh = bpy.data.meshes.new("mirrored_host")
    mesh.from_pydata([(-1.0, -1.0, 3e-5), (1.0, -1.0, 3e-5), (0.0, 1.0, 3e-5)], [], [(0, 1, 2)])
    obj = bpy.data.objects.new("mirrored_host", mesh)
    bpy.context.scene.collection.objects.link(obj)
    obj.scale = (-1.0, 1.0, 1.0)
    bpy.context.view_layer.update()
    tree, _owners = foreign._world_host_tree([obj], [{0: None}])
    hit = foreign._first_host(tree, Vector((0.0, 0.0, 0.0)), Vector((0.0, 0.0, 1.0)), 0.027)
    return None if hit is None else [hit[0], hit[1]]


report["under_mirrored_host"] = under_mirrored_host()


def over_two_sided_host():
    """A decal drawn 1 mm above a host whose front and back lie at the same place (a MOLE
    relay, WOR-3163), with each side first in the tree. Returns each hit and the front's index."""
    from mathutils import Vector
    from mathutils.bvhtree import BVHTree

    points = [(-1.0, -1.0, 2e-4), (1.0, -1.0, 2e-4), (0.0, 1.0, 2e-4)]
    out = []
    for triangles, front in (([(0, 1, 2), (0, 2, 1)], 0), ([(0, 2, 1), (0, 1, 2)], 1)):
        tree = BVHTree.FromPolygons(points, triangles, all_triangles=True)
        hit = foreign._first_host(tree, Vector((0.0, 0.0, 0.0)), Vector((0.0, 0.0, 1.0)), 0.02, 0.001)
        out.append([None if hit is None else [hit[0], hit[1]], front])
    return out


report["over_two_sided_host"] = over_two_sided_host()


def sunk_under_paint(strength):
    """A vent decal stored 3 mm under the paint of two other objects that meet at its middle,
    with the front of a damage mesh 19 cm below (the MOLE engine, WOR-3163). Its Displace
    modifier draws it ``strength`` above the stored face. Returns the host clone and x range
    of each decal face after the pass."""
    def quad(name, mat, low, high, z, margin=0.5):  # a host reaches past the decal on y
        verts = [(low, -margin, z), (high, -margin, z), (high, 1.0 + margin, z), (low, 1.0 + margin, z)]
        return make_object(f"{name}_{strength}", verts, [(0, 1, 2, 3)], [mat], (0.0, 0.0, 0.0))

    vent = quad("vent", decal, 0.0, 1.0, 0.0, margin=0.0)
    modifier = vent.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE")
    modifier.strength, modifier.mid_level = strength, 0.0
    paint = [quad("paint_left", grey, -1.0, 0.5, 0.003), quad("paint_right", blue, 0.5, 2.0, 0.003)]
    parent = bpy.data.objects.new("sunk_root", None)
    bpy.context.scene.collection.objects.link(parent)
    for obj in (vent, *paint, quad("damage", red, -1.0, 2.0, -0.19)):
        obj.parent = parent
    bpy.context.view_layer.update()
    foreign.bind_relief_pom_foreign_hosts(importer, parent)
    faces = []
    for polygon in vent.data.polygons:
        xs = [vent.data.vertices[v].co.x for v in polygon.vertices]
        faces.append([vent.material_slots[polygon.material_index].material.name, min(xs), max(xs)])
    return sorted(faces, key=lambda face: face[1])


def between_two_hosts():
    """A decal 1 mm above its panel and 2.4 mm under the rim of a switch, drawn 5 mm up (the
    MOLE switch labels, WOR-3163). Returns the hit; the panel is triangle 0, the rim 1."""
    from mathutils import Vector
    from mathutils.bvhtree import BVHTree

    points = [(x, y, z) for z in (-1e-3, 2.4e-3) for x, y in ((-1.0, -1.0), (1.0, -1.0), (0.0, 1.0))]
    tree = BVHTree.FromPolygons(points, [(0, 1, 2), (3, 4, 5)], all_triangles=True)
    return foreign._first_host(tree, Vector((0.0, 0.0, 0.0)), Vector((0.0, 0.0, 1.0)), 0.02, 0.005)


def under_a_bar(name, width):
    """A 1 m decal drawn 5 mm up, 1 mm over a blue panel, with a grey bar of another object 2.4 mm
    above its middle, ``width`` wide on both axes (WOR-3636). The bar meets only the middle sample, so
    the face is not cut. Returns the material of the decal face."""
    def quad(label, mat, low, high, z):
        verts = [(low, low, z), (high, low, z), (high, high, z), (low, high, z)]
        return make_object(f"{label}_{name}", verts, [(0, 1, 2), (0, 2, 3)] if label == "bar" else [(0, 1, 2, 3)], [mat], (0.0, 0.0, 0.0))

    label = make_object(f"label_{name}", [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)], [(0, 1, 2)], [decal], (0.0, 0.0, 0.0))
    modifier = label.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE")
    modifier.strength, modifier.mid_level = 0.005, 0.0
    third = 1.0 / 3.0
    bar, panel = quad("bar", grey, third - width / 2, third + width / 2, 2.4e-3), quad("panel", blue, -1.0, 2.0, -1e-3)
    parent = bpy.data.objects.new(f"bar_root_{name}", None)
    bpy.context.scene.collection.objects.link(parent)
    for obj in (label, bar, panel):
        obj.parent = parent
    bpy.context.view_layer.update()
    meshes, slots = [label, bar, panel], [{}, {0: grey}, {0: blue}]
    tree, owners = foreign._world_host_tree(meshes, slots)
    over = foreign._faces_over_others(tree, owners, label, 0, [0], slots)
    return {1: "bar", 2: "panel"}[over[0][0]]


def own_metal_above(name, height, depth):
    """A 1 m decal drawn 1 mm up, with metal of its own mesh ``height`` above it and a panel of
    another object ``depth`` under it (the side racks of the Mule, WOR-3764). Returns whether the
    pass gives the face the panel."""
    def quad(z):
        return [(-1.0, -1.0, z), (2.0, -1.0, z), (2.0, 2.0, z), (-1.0, 2.0, z)]

    rack = make_object(
        f"rack_{name}", [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), *quad(height)],
        [(0, 1, 2), (3, 4, 5, 6)], [decal, blue], (0.0, 0.0, 0.0),
    )
    rack.data.polygons[1].material_index = 1
    modifier = rack.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE")
    modifier.strength, modifier.mid_level = 0.001, 0.0
    skirting = make_object(f"skirting_{name}", quad(-depth), [(0, 1, 2, 3)], [grey], (0.0, 0.0, 0.0))
    bpy.context.view_layer.update()
    meshes, slots = [rack, skirting], [{1: blue}, {0: grey}]
    tree, owners = foreign._world_host_tree(meshes, slots)
    return 0 in foreign._faces_over_others(tree, owners, rack, 0, [0], slots)


report["own_metal_above"] = {
    "far_part_below": own_metal_above("far", 2.7e-3, 0.04),
    "part_just_below": own_metal_above("near", 2.7e-3, 3e-3),
    "own_metal_too_high": own_metal_above("high", 7e-3, 0.04),
}
report["narrow_bar"] = under_a_bar("narrow", 0.1)
report["wide_bar"] = under_a_bar("wide", 3.0)
report["between_two_hosts"] = between_two_hosts()
report["sunk_drawn_over"] = sunk_under_paint(0.005)
report["sunk_drawn_under"] = sunk_under_paint(0.001)


def light_under_copy(
    name, gap, margin=0.0, own=False, alpha=None, glow=1.0, relief_alpha=None, host=None, at=0.0, released=False,
    opacity="1", lifted=False,
):
    """The seat button of the Nox (WOR-3529): two decal quads that share an edge (one stamp), 1 mm
    over the panel of another object, with a light on a third object ``gap`` metres under the
    decal (negative: above it) that covers x < ``margin`` of the stamp's 0..2. The decal offset
    draws the decal 5 mm up. ``own``: the exporter had bound the stamp to a clone. ``alpha``: the
    light is a colour decal with that alpha in its map, and ``glow`` 0 makes it paint or dirt.
    ``relief_alpha``: the alpha in the map of the relief decal itself, or of its two halves.
    ``host``: the light is a host too, on its own object ("other") or on the decal's ("own").
    ``at``: where the ship part lies on each axis (metres). ``released``: the exporter gave the face
    over the light of its own mesh no host (WOR-3643). ``opacity``: of the light; below 1 it blends (WOR-3725).
    ``lifted``: the exporter put it in the group of the decals.
    Returns the material of each decal face after the pass, and after a second one."""
    def alpha_map(label, value):
        path = result_path.parent / f"{label}.png"
        image = bpy.data.images.new(label, 8, 8, alpha=True)
        left, right = value if isinstance(value, tuple) else (value, value)
        image.pixels.foreach_set(([0.5, 0.5, 0.5, left] * 4 + [0.5, 0.5, 0.5, right] * 4) * 8)
        image.filepath_raw, image.file_format = str(path), "PNG"
        image.save()
        return [{"slot": "TexSlot1", "export_path": str(path)}]

    def plane(label, mat, low, high, z, lo_y=-0.5, hi_y=1.5):
        verts = [(low, lo_y, z), (high, lo_y, z), (high, hi_y, z), (low, hi_y, z)]
        return make_object(f"{label}_{name}", verts, [(0, 1, 2, 3)], [mat], (0.0, 0.0, 0.0))

    record = {"shader_family": "Illum", "emissive": {"color": [1.0, 1.0, 1.0], "strength": glow}}
    record["authored_attributes"] = [{"name": "Opacity", "value": opacity}]
    if alpha is not None:
        record["decoded_feature_flags"] = {"tokens": ["DECAL"]}
        record["texture_slots"] = alpha_map(name, alpha)
    light = bpy.data.materials.new(f"light_{name}")
    light[PROP_SUBMATERIAL_JSON] = json.dumps(record)
    light["host"] = host is not None
    verts = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (2.0, 0.0, 0.0), (0.0, 1.0, 0.0), (1.0, 1.0, 0.0), (2.0, 1.0, 0.0)]
    faces, slots = [(0, 1, 4, 3), (1, 2, 5, 4)], [decal, blue_clone] if own else [decal]
    if host == "own":  # the exporter bound the first face to the light in its own mesh
        verts += [(-1.0, -0.5, -gap), (margin, -0.5, -gap), (margin, 1.5, -gap), (-1.0, 1.5, -gap)]
        faces.append((6, 7, 8, 9))
        slots = [decal, fake_clone(None, decal, light), light]
    stamp = make_object(f"stamp_{name}", verts, faces, slots, (0.0, 0.0, 0.0))
    uvs = stamp.data.uv_layers.new(name="UVMap")
    for loop in stamp.data.loops:  # one shape of the atlas over both quads
        uvs.data[loop.index].uv = (0.5 * verts[loop.vertex_index][0], verts[loop.vertex_index][1])
    for polygon in stamp.data.polygons:
        polygon.material_index = 1 if own else 0
    if host == "own":
        stamp.data.polygons[0].material_index, stamp.data.polygons[2].material_index = 0 if released else 1, 2
    modifier = stamp.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE")
    modifier.strength, modifier.mid_level = 0.005, 0.0
    card = plane("card", light, -1.0, margin, -gap)
    card.data.uv_layers.new(name="UVMap")
    if lifted:
        card.vertex_groups.new(name="starbreaker_decal_offset").add(range(4), 1.0, "REPLACE")
        offset = card.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE")
        offset.strength, offset.mid_level, offset.vertex_group = 0.005, 0.0, "starbreaker_decal_offset"
    parent = bpy.data.objects.new(f"root_{name}", None)
    bpy.context.scene.collection.objects.link(parent)
    card.hide_render = host == "own"
    for obj in (stamp, card, plane("panel", grey, -1.0, 3.0, -0.001)):
        obj.parent = parent
    parent.location = (at, at, at)
    bpy.context.view_layer.update()
    own_record = decal[PROP_SUBMATERIAL_JSON]
    if relief_alpha is not None:
        decal[PROP_SUBMATERIAL_JSON] = json.dumps({"index": 1, "texture_slots": alpha_map(f"relief_{name}", relief_alpha)})
    out = []
    for _ in range(2):
        foreign.bind_relief_pom_foreign_hosts(importer, parent)
        out.append([stamp.material_slots[p.material_index].material.name for p in stamp.data.polygons[:2]])
    decal[PROP_SUBMATERIAL_JSON] = own_record
    return out


report["light"] = {
    "between": light_under_copy("between", 6e-4, 1.0),
    "touching": light_under_copy("touching", 2e-5, 1.0),
    "above_the_stored_face": light_under_copy("above", -3e-3, 1.0),
    "above_the_drawn_face": light_under_copy("over", -8e-3, 1.0),
    "under_the_host": light_under_copy("under", 4e-3, 1.0),
    "bound_by_the_exporter": light_under_copy("own", 6e-4, 1.0, own=True),
    "host_of_its_own_object": light_under_copy("own_host", 6e-4, 1.0, host="own"),
    "released_over_its_own_light": light_under_copy("released", 6e-4, 1.0, host="own", released=True),
    "released_over_no_light": light_under_copy("released_off", 6e-4, 1.0, glow=0.0, host="own", released=True),
    "beside_the_host_of_the_face": light_under_copy("beside", 6e-4, 0.3, host="own"),
    "host_of_another_object": light_under_copy("other_host", 6e-4, 1.0, host="other"),
    # Float32 positions are 4 to 8 um apart there: the ray and the plane of one light differ.
    "far_host_of_another_object": [
        light_under_copy(f"far_{n}", 6e-4, 1.0, host="other", at=n) for n in (37.3, 52.7, 61.9, 88.1)
    ],
    "blended_under": light_under_copy("blended_under", 4e-4, 1.0, opacity="0.98"),
    "blended_over": light_under_copy("blended_over", -3e-4, 1.0, opacity="0.19"),
    "blended_over_the_drawn_face": light_under_copy("blended_high", -8e-3, 1.0, opacity="0.19"),
    "blended_under_the_host": light_under_copy("blended_low", 4e-3, 1.0, opacity="0.19"),
    "lifted_over": light_under_copy("lifted_over", -3e-4, 1.0, opacity="0.19", lifted=True),
    "lifted_level": light_under_copy("lifted_level", 0.0, 1.0, opacity="0.19", lifted=True),
    "lifted_under": light_under_copy("lifted_under", 4e-4, 1.0, opacity="0.19", lifted=True),
    "marking_in_its_plane": light_under_copy("plane", 2e-6, 1.0, alpha=1.0, glow=0.0),
    "at_the_rim": light_under_copy("rim", 6e-4, 0.03),
    "off": light_under_copy("off", 6e-4, 1.0, glow=0.0),
    "glow_decal": light_under_copy("glow_decal", 6e-4, 1.0, alpha=0.6),
    "painted_marking": light_under_copy("marking", 6e-4, 1.0, alpha=1.0, glow=0.0),
    "faint_relief": light_under_copy("faint", 6e-4, 1.0, relief_alpha=0.05),
    "soft_rim_on_paint": light_under_copy("soft", 6e-4, 1.0, alpha=1.0, glow=0.0, relief_alpha=(0.05, 1.0)),
    "soft_rim_on_light": light_under_copy("soft_light", 6e-4, 1.0, relief_alpha=(0.05, 1.0)),
    "soft_rim_on_glow_decal": light_under_copy("soft_glow", 6e-4, 1.0, alpha=0.6, relief_alpha=(0.05, 1.0)),
    # The same strip as "at_the_rim": 2.9 % of the stamp, 5.9 % of its strong half.
    "strong_part_of_a_faint_stamp": light_under_copy("strong", 6e-4, 0.03, relief_alpha=(1.0, 0.05)),
    "faint_relief_on_paint": light_under_copy("faint_paint", 6e-4, 1.0, alpha=1.0, glow=0.0, relief_alpha=0.05),
    "clear_relief": light_under_copy("clear", 6e-4, 1.0, relief_alpha=0.0),
    "dirt": light_under_copy("dirt", 6e-4, 1.0, alpha=0.6, glow=0.0),
}


def small_lamp_under_a_large_decal():
    """The wing lamps of the Gladiator (WOR-3689): a round lamp on another object lies across the edge
    that two large decal triangles share, away from their centres and corners. Returns, after the
    pass and after a second one, the area of each decal material and the number of faces."""
    record = {"shader_family": "Illum", "emissive": {"color": [1.0, 1.0, 1.0], "strength": 1.0}}
    record["authored_attributes"] = [{"name": "Opacity", "value": "1"}]
    lamp_material = bpy.data.materials.new("light_small_lamp")
    lamp_material[PROP_SUBMATERIAL_JSON] = json.dumps(record)
    lamp_material["host"] = True
    corners = [(0.0, 0.0, 0.0), (2.0, 0.0, 0.0), (2.0, 2.0, 0.0), (0.0, 2.0, 0.0)]
    stamp = make_object("stamp_small_lamp", corners, [(0, 1, 2), (0, 2, 3)], [decal], (0.0, 0.0, 0.0))
    uvs = stamp.data.uv_layers.new(name="UVMap")
    for loop in stamp.data.loops:
        x, y, _z = corners[loop.vertex_index]
        uvs.data[loop.index].uv = (0.5 * x, 0.5 * y)
    modifier = stamp.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE")
    modifier.strength, modifier.mid_level = 0.005, 0.0
    turn = [2.0 * math.pi * (k + 0.5) / 8 for k in range(8)]
    ring = [(0.6 + 0.3 * math.cos(t), 0.6 + 0.3 * math.sin(t), -6e-4) for t in turn]
    lamp = make_object("lamp_small_lamp", ring, [tuple(range(8))], [lamp_material], (0.0, 0.0, 0.0))
    plate = [(-1.0, -1.0, -1e-3), (3.0, -1.0, -1e-3), (3.0, 3.0, -1e-3), (-1.0, 3.0, -1e-3)]
    panel = make_object("panel_small_lamp", plate, [(0, 1, 2, 3)], [grey], (0.0, 0.0, 0.0))
    parent = bpy.data.objects.new("root_small_lamp", None)
    bpy.context.scene.collection.objects.link(parent)
    for obj in (stamp, lamp, panel):
        obj.parent = parent
    bpy.context.view_layer.update()
    out = {"lamp_area": lamp.data.polygons[0].area, "passes": []}
    for _ in range(2):
        foreign.bind_relief_pom_foreign_hosts(importer, parent)
        areas = {}
        for polygon in stamp.data.polygons:
            name = stamp.material_slots[polygon.material_index].material.name
            areas[name] = areas.get(name, 0.0) + polygon.area
        out["passes"].append([areas, len(stamp.data.polygons)])
    return out


report["small_lamp"] = small_lamp_under_a_large_decal()


def sheet_over_a_hole(name, low, high, depth, near=0.001, relief_alpha=None, flat_corner=False, floats=False,
                      trim=None, item=True):
    """A relief sheet of two quads that share an edge (one stamp, x 0..2, y 0..1), drawn 1 mm up,
    ``near`` metres over the paint of its own object. The paint has a hole at x ``low``..``high``
    over the whole width, with a part of another object ``depth`` metres under the sheet
    (WOR-3766, the thruster of the Shiv). ``relief_alpha``: the alpha of the two halves of the
    relief map. ``flat_corner``: the first quad has two more corners at one place on its edge over the hole,
    so the part over the hole has a triangle without area. ``floats``: no hole and no own paint, but one closed
    surface of the other object, ``near`` under the sheet up to x ``low`` and then down to ``depth`` at x 3. ``trim``: paint of its own object 1 mm under the sheet from this x on. ``item``: the other object
    is an item mounted on the ship, not a part of the ship itself. Returns the materials the sheet draws
    after the pass, and after a second one."""
    verts = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (2.0, 0.0, 0.0), (0.0, 1.0, 0.0), (1.0, 1.0, 0.0), (2.0, 1.0, 0.0)]
    faces = [(0, 1, 4, 3), (1, 2, 5, 4)]
    if flat_corner:
        verts += [(0.5, 1.0, 0.0)] * 2
        faces[0] = (0, 1, 4, 6, 7, 3)
    paint = [] if floats else [(-1.0, low, -near), (high, 3.0, -near)]
    for left, right, z in paint + ([] if trim is None else [(trim, 3.0, -0.001)]):
        first = len(verts)
        verts += [(left, -0.5, z), (right, -0.5, z), (right, 1.5, z), (left, 1.5, z)]
        faces.append((first, first + 1, first + 2, first + 3))
    sheet = make_object(f"sheet_{name}", verts, faces, [decal, blue_clone, blue], (0.0, 0.0, 0.0))
    uvs = sheet.data.uv_layers.new(name="UVMap")
    for loop in sheet.data.loops:
        x, y, _z = verts[loop.vertex_index]
        uvs.data[loop.index].uv = (0.5 * x, y)
    for polygon in sheet.data.polygons:
        polygon.material_index = 1 if polygon.index < 2 else 2
    modifier = sheet.modifiers.new(DECAL_OFFSET_MODIFIER_NAME, "DISPLACE")
    modifier.strength, modifier.mid_level = 0.001, 0.0
    ends = [(low - 0.1, -0.5, -depth), (high + 0.1, -0.5, -depth), (high + 0.1, 1.5, -depth), (low - 0.1, 1.5, -depth)]
    quads = [(0, 1, 2, 3)]
    if floats:
        ends = [(x, y, -z) for x, z in ((-1.0, near), (low, near), (3.0, depth)) for y in (-0.5, 1.5)]
        quads = [(0, 2, 3, 1), (2, 4, 5, 3)]
    part = make_object(f"part_{name}", ends, quads, [grey], (0.0, 0.0, 0.0))
    parent = bpy.data.objects.new(f"root_{name}", None)
    bpy.context.scene.collection.objects.link(parent)
    sheet.parent = part.parent = parent
    if item:
        anchor = bpy.data.objects.new(f"anchor_{name}", None)
        bpy.context.scene.collection.objects.link(anchor)
        anchor[PROP_ATTACHMENT_INSTANCE] = "7"
        anchor.parent, part.parent = parent, anchor
    bpy.context.view_layer.update()
    own_record = decal[PROP_SUBMATERIAL_JSON]
    if relief_alpha is not None:
        path = result_path.parent / f"{name}.png"
        image = bpy.data.images.new(name, 8, 8, alpha=True)
        image.pixels.foreach_set(([0.5, 0.5, 0.5, relief_alpha[0]] * 4 + [0.5, 0.5, 0.5, relief_alpha[1]] * 4) * 8)
        image.filepath_raw, image.file_format = str(path), "PNG"
        image.save()
        slots = [{"slot": "TexSlot1", "export_path": str(path)}]
        decal[PROP_SUBMATERIAL_JSON] = json.dumps({"index": 1, "texture_slots": slots})
    out = []
    for _ in range(2):
        foreign.bind_relief_pom_foreign_hosts(importer, parent)
        names = {sheet.material_slots[p.material_index].material.name for p in sheet.data.polygons}
        out.append(sorted(names - {blue.name}))
    decal[PROP_SUBMATERIAL_JSON] = own_record
    return out


report["hole"] = {
    "deep": sheet_over_a_hole("deep", 0.3, 0.7, 0.019),
    "deep_part_of_the_ship": sheet_over_a_hole("own_deep", 0.3, 0.7, 0.019, item=False),
    "level": sheet_over_a_hole("level", 0.3, 0.7, 0.0012),
    "inside_the_largest_lift": sheet_over_a_hole("inside_lift", 0.3, 0.7, 0.0045),
    "narrow": sheet_over_a_hole("narrow", 0.65, 0.685, 0.019),
    "clear_relief_over_it": sheet_over_a_hole("clear_hole", 0.3, 0.7, 0.019, relief_alpha=(0.0, 1.0)),
    "face_without_area": sheet_over_a_hole("no_area", 0.3, 0.7, 0.019, relief_alpha=(1.0, 1.0), flat_corner=True),
    "floats_over_one_part": sheet_over_a_hole("floats", 0.3, 0.7, 0.03, floats=True),
    "floats_beside_a_trim": sheet_over_a_hole("trim", 0.3, 0.7, 0.014, near=0.012, floats=True, trim=1.9),
    "all_deep": sheet_over_a_hole("all_deep", 0.3, 0.7, 0.019, near=0.018),
}
result_path.write_text(json.dumps(report), encoding="utf-8")
