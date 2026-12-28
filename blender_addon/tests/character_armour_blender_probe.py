"""Blender probe of `character/armour_scene.py` (WOR-1444) on a synthetic package.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <export root>
Writes a package as the exporter lays it out (no game data): a package root,
an entity root, a head anchor with the armature below it (as the exporter
nests them), an armature with one bone, and a body (anchor + skinned mesh
linked from `Data/`, two faces with the zone attribute). Then puts on an
outfit with a garment (its vertex group names a bone the outfit adds) and a
rigid item on that bone, with one body zone and the head covered (the rigid
item below the armature below the head stays visible); then takes it all off
again. Prints `RESULT <json>`.
"""

import json
import sys
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ADDON_ROOT), str(Path(__file__).resolve().parent)]
import probe_package  # noqa: E402
from node_group_report import described  # noqa: E402

export_root = Path(sys.argv[sys.argv.index("--") + 1:][0])
NAME = "Syn_LOD0_TEX0"
SCENE_REL = f"Packages/{NAME}/scene.json"
ZONE = 0xC0FFEE01  # a synthetic zone hash above 2^31 (stored as a negative i32)
FINISHED = {"schema": 1, "passes": {"pom_foreign_hosts": 1, "raised_sheets": 1}}  # the exporter finished the materials of the outfit


def no_slots(mesh: str) -> dict:
    """The materials of an item whose mesh has no slot."""
    return {"materials_file": None, "material_slots": {mesh: []}, "left": [], "relief_meshes": {}}


def write_asset(rel: str, name: str, verts, faces, *, zones=None, group=None, helper=False) -> None:
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(verts, [], faces)
    if zones is not None:
        attribute = mesh.attributes.new("starbreaker_zone", "INT", "FACE")
        attribute.data.foreach_set("value", zones)
    obj = bpy.data.objects.new(name, mesh)
    data = {obj}
    if group:
        obj.vertex_groups.new(name=group).add(list(range(len(verts))), 1.0, "REPLACE")
    if helper:  # a rigid item's node below its mesh, as a .cga asset has
        child = bpy.data.objects.new(f"{name}_helper", None)
        child.parent = obj
        data.add(child)
    path = export_root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(path), data, fake_user=True)
    for item in data:
        bpy.data.objects.remove(item)
    bpy.data.meshes.remove(mesh)


QUADS = [(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1), (2, 0, 0), (2, 0, 1)]
write_asset("Data/body.blend", "body", QUADS, [(0, 1, 2, 3), (1, 4, 5, 2)], zones=[ZONE - (1 << 32), 7], group="Hips")
write_asset("Data/suit.blend", "suit", QUADS[:4], [(0, 1, 2, 3)], group="Strap")
write_asset("Data/pack.blend", "pack", QUADS[:4], [(0, 1, 2, 3)], helper=True)
for rel in ("Data/body.json", "Data/suit.json", "Data/pack.json"):
    (export_root / rel).write_text("{}")

body_item = {"object": "body", "mesh_asset": "Data/body.blend", "material_sidecar": "Data/body.json", "covered_zones": []}
(export_root / "Packages" / NAME).mkdir(parents=True)
(export_root / SCENE_REL).write_text(json.dumps({
    "version": 1,
    "root_entity": {"entity_name": "syn", "mesh_asset": "Data/head.blend", "character": {"outfit": {"body": body_item, "pieces": [], "rigid": []}}},
    "children": [],
}))

# The package scene, as `scene.blend` has it.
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
head = bpy.data.objects.new("head_anchor", None)
head.parent = entity
head["starbreaker_mesh_asset"] = "Data/head.blend"
armature = bpy.data.objects.new("syn_armature", bpy.data.armatures.new("syn_armature"))
armature.parent = head
anchor = bpy.data.objects.new("body_anchor", None)
anchor.parent = entity
with bpy.data.libraries.load(str(export_root / "Data/body.blend"), link=True) as (src, dst):
    dst.meshes = ["body"]
body = bpy.data.objects.new("body", dst.meshes[0])
body.parent = anchor
body.modifiers.new("Armature", "ARMATURE").object = armature
for obj in (root, entity, head, armature, anchor, body):
    collection.objects.link(obj)
    if obj in (anchor, body):
        obj["starbreaker_mesh_asset"] = "Data/body.blend"
        obj["starbreaker_material_sidecar"] = "Data/body.json"
bpy.context.view_layer.objects.active = armature
bpy.ops.object.mode_set(mode="EDIT")
hips = armature.data.edit_bones.new("Hips")
hips.head, hips.tail = (0, 0, 1), (0, 0.1, 1)
bpy.ops.object.mode_set(mode="OBJECT")

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import armour_scene  # noqa: E402
from starbreaker_addon.runtime import package_passes  # noqa: E402

refreshed = []
package_passes.after_a_change_of_parts = lambda context, root, objects: refreshed.extend(o.name for o in objects)


def visible_faces(obj) -> int:
    depsgraph = bpy.context.evaluated_depsgraph_get()
    depsgraph.update()
    return len(obj.evaluated_get(depsgraph).data.polygons)


out = {"faces_before": visible_faces(body)}
item_to_bone = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0.5, 0, 0, 1]  # 0.5 m along the bone's X
dressed = {
    "body": dict(body_item, covered_zones=[ZONE]),
    "pieces": [{"class": "syn_suit", "object": "suit", "mesh_asset": "Data/suit.blend",
                "material_sidecar": "Data/suit.json", "port_path": ["body_itemport", "Armor_Undersuit"],
                "covered_zones": [], "finished": no_slots("suit")}],
    "rigid": [{"class": "syn_pack", "object": "pack", "mesh_asset": "Data/pack.blend",
               "material_sidecar": "Data/pack.json", "bone": "Strap", "bone_to_item": item_to_bone,
               "parent_entity_name": "syn", "parent_node_name": "Strap", "source_transform_basis": "gltf_y_up",
               "local_transform_sc": [item_to_bone[c:c + 4] for c in range(0, 16, 4)],
               "finished": no_slots("pack")}],
    "bones": [{"name": "Strap", "parent": "Hips", "head": [0, 0, 1.2], "length": 0.2,
               "rotation": [[1, 0, 0], [0, 0, 1], [0, -1, 0]]}],
    "covered_objects": ["syn"],
    "finished": FINISHED,
}
out["added"] = armour_scene.apply_outfit(bpy.context, root, dressed)
strap = armature.data.bones.get("Strap")
out["strap"] = strap and [[round(v, 4) for v in strap.head_local], [round(v, 4) for v in strap.tail_local], strap.parent.name]
anchors = armour_scene._anchors(root)
suit = next(o for o in anchors["Data/suit.blend"].children_recursive if o.type == "MESH")
out["suit"] = {
    "modifiers": [(m.type, m.object.name if getattr(m, "object", None) else None) for m in suit.modifiers],
    "mesh_linked": suit.data.library is not None,
    "sidecar": suit.get("starbreaker_material_sidecar"),
}
pack_anchor = anchors["Data/pack.blend"]
pack_mesh = next(o for o in pack_anchor.children_recursive if o.type == "MESH")
bpy.context.view_layer.update()
out["pack"] = {
    "parent": [pack_anchor.parent.name, pack_anchor.parent_type, pack_anchor.parent_bone],
    "origin": [round(v, 4) for v in pack_mesh.matrix_world.translation],
    "helper_kept": any(o.type == "EMPTY" for o in pack_anchor.children_recursive),
}
out["faces_covered"] = visible_faces(body)
out["hidden"] = {"head": head.hide_get(), "armature": armature.hide_get(), "pack": pack_mesh.hide_get(),
                 "suit": suit.hide_get()}
out["refreshed"] = sorted(refreshed)
out["linked_objects_left"] = sum(1 for o in bpy.data.objects if o.library is not None)

undressed = {"body": body_item, "pieces": [], "rigid": [], "bones": [], "covered_objects": [], "finished": FINISHED}
armour_scene.apply_outfit(bpy.context, root, undressed)
out["after_undress"] = {
    "assets": sorted(armour_scene._anchors(root)),
    "faces": visible_faces(body),
    "zone_modifier": armour_scene.ZONE_MODIFIER in body.modifiers,
    "head_hidden": head.hide_get(),
    "stored": json.loads(root[armour_scene.PROP_OUTFIT])["pieces"],
}
out["zone_group"] = described(armour_scene._zone_group(body, armour_scene.armour.zone_values([7, ZONE, 9])))
print("RESULT " + json.dumps(out))
