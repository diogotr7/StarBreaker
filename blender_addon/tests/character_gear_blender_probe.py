"""Blender probe of `character/gear_scene.py` (WOR-1447) on a synthetic package.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <export root>
Writes a package as the exporter lays it out (no game data): a package root, an
entity root, a head anchor with the armature below it, an armature with a hips
bone and a turned chest bone, and a body. Then (1) puts on two copies of one
rifle (one mesh asset) on two bones, the first with a magazine and a sight whose
loadout parent (a rail) has no package child, so the sight hangs on the rifle;
(2) poses the chest bone; (3) adds a backpack and moves the first rifle onto a
node of the backpack's mesh; (4) takes the rifles off. Prints `RESULT <json>`.
"""

import json
import math
import sys
from pathlib import Path

import bpy
from mathutils import Euler, Matrix

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ADDON_ROOT), str(Path(__file__).resolve().parent)]
import probe_package  # noqa: E402

export_root = Path(sys.argv[sys.argv.index("--") + 1:][0])
NAME = "Syn_LOD0_TEX0"
SCENE_REL = f"Packages/{NAME}/scene.json"
FINISHED = {"schema": 1, "passes": {"pom_foreign_hosts": 1, "raised_sheets": 1}}  # the exporter finished the materials of the outfit


def no_slots(mesh: str) -> dict:
    """The materials of an item whose mesh has no slot."""
    return {"materials_file": None, "material_slots": {mesh: []}, "left": [], "relief_meshes": {}}


def write_asset(rel: str, name: str, helpers: dict | None = None) -> None:
    """A one-face mesh `name` with helper empties below it (name to local offset)."""
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([(0, 0, 0), (0.1, 0, 0), (0, 0.1, 0)], [], [(0, 1, 2)])
    obj = bpy.data.objects.new(name, mesh)
    data = {obj}
    for helper, offset in (helpers or {}).items():
        child = bpy.data.objects.new(helper, None)
        child.parent = obj
        child.location = offset
        data.add(child)
    path = export_root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(path), data, fake_user=True)
    for item in data:
        bpy.data.objects.remove(item)
    bpy.data.meshes.remove(mesh)
    (export_root / rel.replace(".blend", ".json")).write_text("{}")


write_asset("Data/body.blend", "body")
write_asset("Data/rifle.blend", "rifle", {"mag_helper": (0.0, 0.2, 0.0), "optic_helper": (0.0, 0.0, 0.1)})
write_asset("Data/mag.blend", "mag")
write_asset("Data/sight.blend", "sight")
write_asset("Data/pack.blend", "pack", {"wep_node": (0.3, 0.0, 0.0)})

body_item = {"object": "body", "mesh_asset": "Data/body.blend", "material_sidecar": "Data/body.json", "covered_zones": []}
(export_root / "Packages" / NAME).mkdir(parents=True)
(export_root / SCENE_REL).write_text(json.dumps({
    "version": 1,
    "root_entity": {"entity_name": "syn", "mesh_asset": "Data/head.blend",
                    "character": {"outfit": {"body": body_item, "pieces": [], "rigid": []}}},
    "children": [],
}))

# The package scene, as `scene.blend` has it (the writer stamps each instance with its entity name).
scene = bpy.context.scene
for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
collection = bpy.data.collections.new(f"StarBreaker {NAME}")
scene.collection.children.link(collection)
root = bpy.data.objects.new(f"StarBreaker {NAME}", None)
root["starbreaker_package_root"] = 1
root["starbreaker_scene_path"] = SCENE_REL
root["starbreaker_export_root"] = str(export_root)
root["starbreaker_package_name"] = NAME
root[probe_package.READY] = probe_package.ready_mark()
entity = bpy.data.objects.new("syn", None)
entity.parent = root
entity["starbreaker_entity_name"] = "syn"
head = bpy.data.objects.new("head_anchor", None)
head.parent = entity
head["starbreaker_mesh_asset"] = "Data/head.blend"
head["starbreaker_entity_name"] = "syn"
armature = bpy.data.objects.new("syn_armature", bpy.data.armatures.new("syn_armature"))
armature.parent = head
anchor = bpy.data.objects.new("body_anchor", None)
anchor.parent = entity
for obj in (root, entity, head, armature, anchor):
    collection.objects.link(obj)
anchor["starbreaker_mesh_asset"] = "Data/body.blend"
anchor["starbreaker_material_sidecar"] = "Data/body.json"
anchor["starbreaker_entity_name"] = "body"
bpy.context.view_layer.objects.active = armature
bpy.ops.object.mode_set(mode="EDIT")
hips = armature.data.edit_bones.new("Hips")
hips.head, hips.tail = (0, 0, 1), (0, 0.1, 1)
chest = armature.data.edit_bones.new("Chest")  # a turned bone: along -X, rolled
chest.head, chest.tail = (0, 0.1, 1.4), (-0.2, 0.1, 1.4)
chest.roll = math.radians(30)
chest.parent = hips
bpy.ops.object.mode_set(mode="OBJECT")

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import armour_scene, gear_scene  # noqa: E402
from starbreaker_addon.runtime import package_passes  # noqa: E402

refreshed = []
package_passes.after_a_change_of_parts = lambda context, root, objects: refreshed.extend(o.name for o in objects)

LOCAL = Matrix.Translation((0.05, 0.1, -0.02)) @ Euler((0.3, -0.2, 0.5)).to_matrix().to_4x4()


def columns(matrix: Matrix) -> list[list[float]]:
    return [list(matrix.col[c]) for c in range(4)]


def placed(obj: str, parent: str, node: str, asset: str, local: Matrix = LOCAL) -> dict:
    return {"object": obj, "mesh_asset": asset, "material_sidecar": asset.replace(".blend", ".json"),
            "parent_entity_name": parent, "parent_node_name": node,
            "local_transform_sc": columns(local), "source_transform_basis": "gltf_y_up",
            "finished": no_slots(Path(asset).stem)}


def rifle(obj: str, bone: str, parent: str = "syn", parts: bool = False) -> dict:
    item = dict(placed(obj, parent, bone, "Data/rifle.blend"), **{"class": "syn_rifle", "bone": bone})
    item["loadout"] = [
        placed(f"mag@{obj}", obj, "mag_helper", "Data/mag.blend", Matrix.Identity(4)) | {"parent": obj},
        {"object": f"rail@{obj}", "parent": obj},  # a node with no geometry: no package child
        placed(f"sight@{obj}", obj, "optic_helper", "Data/sight.blend", Matrix.Identity(4)) | {"parent": f"rail@{obj}"},
    ] if parts else []
    return item


def outfit(*rigid: dict) -> dict:
    return {"body": body_item, "pieces": [], "rigid": list(rigid), "bones": [], "covered_objects": [], "finished": FINISHED}


def world(name: str) -> Matrix:
    bpy.context.view_layer.update()
    tops = gear_scene.entity_tops(root)[name]
    return next(o for o in gear_scene.objects_of(tops[0]) if o.type == "MESH").matrix_world.copy()


def close(a: Matrix, b: Matrix) -> bool:
    return all(abs(a[r][c] - b[r][c]) < 1e-5 for r in range(4) for c in range(4))


def bone_world(name: str, pose: bool) -> Matrix:
    bone = armature.pose.bones[name] if pose else armature.data.bones[name]
    return armature.matrix_world @ (bone.matrix if pose else bone.matrix_local)


out = {}
# (1) Two copies of one rifle on two bones; the first with its parts.
armour_scene.apply_outfit(bpy.context, root, outfit(rifle("rifle@chest", "Chest", parts=True), rifle("rifle@hips", "Hips")))
tops = gear_scene.entity_tops(root)
out["objects"] = sorted(n for n in tops if n not in ("syn", "body"))
first = tops["rifle@chest"][0]
out["rifle_parent"] = [first.parent.name, first.parent_type, first.parent_bone]
out["chest_turned"] = not close(armature.data.bones["Chest"].matrix_local.to_3x3().to_4x4(), Matrix.Identity(4))
out["rifle_at_bone_head_times_local"] = close(world("rifle@chest"), bone_world("Chest", False) @ LOCAL)
out["two_rifles_apart"] = not close(world("rifle@chest"), world("rifle@hips"))
mag_top = gear_scene.entity_tops(root)["mag@rifle@chest"][0]
sight_top = gear_scene.entity_tops(root)["sight@rifle@chest"][0]
out["mag_parent"] = gear_scene.base_name(mag_top.parent.name)
out["sight_parent"] = gear_scene.base_name(sight_top.parent.name)  # the rifle's node, not the rail
out["refreshed"] = sorted(gear_scene.base_name(n) for n in refreshed)

# (2) The rifle follows its bone in a pose.
before = bone_world("Chest", True).inverted() @ world("rifle@chest")
armature.pose.bones["Chest"].rotation_mode = "XYZ"
armature.pose.bones["Chest"].rotation_euler = (0.4, 0.2, -0.3)
armature.pose.bones["Hips"].location = (0.0, 0.1, 0.05)
moved = world("rifle@chest")
out["follows_pose"] = close(bone_world("Chest", True).inverted() @ moved, before) and not close(moved, before)
armature.pose.bones["Chest"].rotation_euler = (0, 0, 0)
armature.pose.bones["Hips"].location = (0, 0, 0)

# (3) A backpack takes the first rifle on a node of its mesh; the rifle object stays.
# The rifle comes before its new backpack in `rigid[]`: the contract sets no order.
rifle_object = first.name
pack = {"object": "pack", "class": "syn_pack", "bone": "Hips", **placed("pack", "syn", "Hips", "Data/pack.blend")}
moved_rifle = rifle("rifle@chest", "wep_node", parent="pack", parts=True)
armour_scene.apply_outfit(bpy.context, root, outfit(moved_rifle, pack, rifle("rifle@hips", "Hips")))
tops = gear_scene.entity_tops(root)
first = tops["rifle@chest"][0]
out["rifle_kept"] = first.name == rifle_object and len(tops["rifle@chest"]) == 1
out["rifle_on_pack"] = [gear_scene.base_name(first.parent.name), first.parent_type]
node = next(o for o in gear_scene.objects_of(tops["pack"][0]) if gear_scene.base_name(o.name) == "wep_node")
out["rifle_at_node_times_local"] = close(world("rifle@chest"), node.matrix_world @ LOCAL)
out["mag_still_on_rifle"] = gear_scene.base_name(gear_scene.entity_tops(root)["mag@rifle@chest"][0].parent.name)

# (4) The rifles come off: their objects and parts go, nothing is left behind.
count = len(bpy.data.objects)
armour_scene.apply_outfit(bpy.context, root, outfit(pack))
tops = gear_scene.entity_tops(root)
out["after_off"] = sorted(n for n in tops if n not in ("syn", "body"))
out["removed_objects"] = count - len(bpy.data.objects)
out["orphans"] = sorted(o.name for o in bpy.data.objects if o.parent is None and o not in (root,))
print("RESULT " + json.dumps(out))
