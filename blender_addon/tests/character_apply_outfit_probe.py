"""Blender probe of `armour_ops.apply_outfit` (WOR-1723): a build result changes the outfit as one undo step.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <export root>
Since W2 (WOR-1447) a pick or a clear only starts a `character build`; the
outfit block changes when the result arrives. This probe writes a synthetic
package (no game data: a package root, an armature, a body linked from
`Data/`), a synthetic catalogue (`character_catalogue.json`, made-up class
`syn_suit`), gives the character a bare outfit block, then feeds
`armour_ops.apply_outfit` a synthetic build result that wears `syn_suit`. It
checks that the block takes the result and that one `ed.undo` gives back the
bare block and takes the garment out of the scene. Prints `RESULT <json>`.
"""

import json
import sys
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ADDON_ROOT), str(Path(__file__).resolve().parent)]
import probe_package  # noqa: E402

export_root = Path(sys.argv[sys.argv.index("--") + 1:][0])
NAME = "Syn_LOD0_TEX0"
SCENE_REL = f"Packages/{NAME}/scene.json"
SUIT_PORT = ["body_itemport", "Syn_Undersuit"]
FINISHED = {"schema": 1, "passes": {"pom_foreign_hosts": 1, "raised_sheets": 1}}  # the exporter finished the materials of the outfit


def no_slots(mesh: str) -> dict:
    """The materials of an item whose mesh has no slot."""
    return {"materials_file": None, "material_slots": {mesh: []}, "left": [], "relief_meshes": {}}


def write_asset(rel: str, name: str, group: str) -> None:
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)], [], [(0, 1, 2, 3)])
    obj = bpy.data.objects.new(name, mesh)
    obj.vertex_groups.new(name=group).add([0, 1, 2, 3], 1.0, "REPLACE")
    path = export_root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(path), {obj}, fake_user=True)
    bpy.data.objects.remove(obj)
    bpy.data.meshes.remove(mesh)
    (export_root / rel).with_suffix(".json").write_text("{}")


write_asset("Data/body.blend", "body", "Hips")
write_asset("Data/suit.blend", "suit", "Hips")
(export_root / "character_catalogue.json").write_text(json.dumps({
    "schema": "starbreaker.character_catalogue", "version": 4, "archive_build_id": "synthetic",
    "pieces": [{"class": "syn_suit", "display_name": "Syn Suit", "type": "SynUndersuit", "category": "armour",
                "set": "", "sexes": ["Female"], "mesh_assets": {"Female": "Data/suit.blend"}}],
    "slot_words": {"SynUndersuit": "undersuit"},
}))
body_item = {"object": "body", "mesh_asset": "Data/body.blend", "material_sidecar": "Data/body.json", "covered_zones": []}
bare = {"body": body_item, "pieces": [], "rigid": [], "bones": [], "covered_objects": [],
        "finished": FINISHED}
(export_root / "Packages" / NAME).mkdir(parents=True)
(export_root / SCENE_REL).write_text(json.dumps({
    "version": 1,
    "root_entity": {"entity_name": "syn", "mesh_asset": "Data/head.blend", "character": {"outfit": bare}},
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
armature = bpy.data.objects.new("syn_armature", bpy.data.armatures.new("syn_armature"))
armature.parent = entity
anchor = bpy.data.objects.new("body_anchor", None)
anchor.parent = entity
with bpy.data.libraries.load(str(export_root / "Data/body.blend"), link=True) as (src, dst):
    dst.meshes = ["body"]
body = bpy.data.objects.new("body", dst.meshes[0])
body.parent = anchor
body.modifiers.new("Armature", "ARMATURE").object = armature
for obj in (root, entity, armature, anchor, body):
    collection.objects.link(obj)
for obj in (anchor, body):
    obj["starbreaker_mesh_asset"] = "Data/body.blend"
    obj["starbreaker_material_sidecar"] = "Data/body.json"
bpy.context.view_layer.objects.active = armature
bpy.ops.object.mode_set(mode="EDIT")
hips = armature.data.edit_bones.new("Hips")
hips.head, hips.tail = (0, 0, 1), (0, 0.1, 1)
bpy.ops.object.mode_set(mode="OBJECT")

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import armour_ops, state  # noqa: E402
from starbreaker_addon.character.cli_result import BuildResult  # noqa: E402
from starbreaker_addon.runtime import package_passes  # noqa: E402

package_passes.after_a_change_of_parts = lambda context, root, objects: None  # no materials here

slot = {"port_path": SUIT_PORT, "types": ["SynUndersuit"], "owner": "", "display_name": ""}
character = state.get(scene)
character.package_root = root
character.outfit_json = json.dumps(armour_ops.outfit_block(
    {"outfit": bare, "slots": [slot], "ports": [], "package": NAME, "build": {"gender": "Female"}},
    armour_ops.catalogue(character), {}))
before = character.outfit_json
bpy.ops.ed.undo_push(message="probe: the bare character")  # `ed.undo` needs a step before the change

dressed = dict(bare, pieces=[{"class": "syn_suit", "object": "suit", "mesh_asset": "Data/suit.blend",
                              "material_sidecar": "Data/suit.json", "port_path": SUIT_PORT, "covered_zones": [],
                              "finished": no_slots("suit")}])
result = BuildResult(ok=True, message="", data={
    "outfit": dressed, "slots": [slot], "ports": [], "package": NAME, "build": {"gender": "Female"},
    "not_worn": [{"class": "syn_hat", "cause": "synthetic cause"}],
})


def worn(block_json: str) -> list:
    return [(r["port"], (r["current"] or {}).get("class"), r["anchor"]) for r in json.loads(block_json)["slots"]]


def suit_in_scene() -> bool:
    return any(o.get("starbreaker_mesh_asset") == "Data/suit.blend" for o in bpy.data.objects)


out = {"before": worn(before), "suit_before": suit_in_scene()}
out["message"] = armour_ops.apply_outfit(scene.name, result)
after = state.get(bpy.context.scene).outfit_json
out["after"] = worn(after)
out["suit_after"] = suit_in_scene()
out["undo_poll"] = bpy.ops.ed.undo.poll()
bpy.ops.ed.undo()
out["after_undo_equal"] = state.get(bpy.context.scene).outfit_json == before
out["suit_after_undo"] = suit_in_scene()
print("RESULT " + json.dumps(out))
