"""Blender probe of the layout prototype (WOR-1511): pick / clear, the picture, the hotspots.

Run: blender -b --factory-startup --python-exit-code 1 --python <this>
A synthetic character (package root, armature with one bone, one skinned mesh),
the mock outfit block, and a scratch export root with a synthetic item catalogue
(`character_items.json`: made-up classes, not game data). Pick and clear start a
`character build` call (W2, WOR-1447); the probe records the call in place of
StarBreaker. Prints `RESULT <json>`.
"""

import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))
bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import gear, hotspots, operators, outfit, picture, slot_map, state  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_EXPORT_ROOT  # noqa: E402

# The menu of an item port is the export root's catalogue (`gear.load_items`). A
# hand takes an item with a grip for that hand: the lamp has none.
export_root = Path(tempfile.mkdtemp(prefix="sb_layout_probe_"))
(export_root / gear.ITEMS_FILE).write_text(json.dumps({
    "schema": gear.ITEMS_SCHEMA, "version": gear.ITEMS_VERSION,
    "items": [
        {"class": cls, "display_name": name, "type": "WeaponPersonal", "sub_type": "Small", "size": 1,
         "tags": [], "grips": grips}
        for cls, name, grips in (("syn_pistol", "Syn Pistol", ["LeftHand", "RightHand"]), ("syn_lamp", "Syn Lamp", []))
    ],
}))

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene
root = bpy.data.objects.new("root", None)
root[PROP_EXPORT_ROOT] = str(export_root)
root["starbreaker_ready"] = json.dumps({"schema": 1, "material_version": 1})  # not an old export (WOR-3922)
scene.collection.objects.link(root)
arm_data = bpy.data.armatures.new("rig")
armature = bpy.data.objects.new("rig", arm_data)
armature.parent = root
scene.collection.objects.link(armature)
bpy.context.view_layer.objects.active = armature
bpy.ops.object.mode_set(mode="EDIT")
for name, z in (("Head", 1.6), ("Spine2", 1.2)):
    bone = arm_data.edit_bones.new(name)
    bone.head, bone.tail = (0, 0, z), (0, 0, z + 0.1)
bpy.ops.object.mode_set(mode="OBJECT")
mesh = bpy.data.meshes.new("body")
mesh.from_pydata([(-0.3, 0, 0), (0.3, 0, 0), (0, 0, 1.7)], [], [(0, 1, 2)])
body = bpy.data.objects.new("body", mesh)
body.parent = root
scene.collection.objects.link(body)

character = state.get(scene)
character.package_root = root
mock = json.loads((ADDON_ROOT / "tests" / "fixtures" / "character_outfit_mock.json").read_text())
for row in mock[outfit.PORTS]:  # the fit fields of a `ports[]` row (gear.port_block); the mock predates them
    hand = {"weapon_attach_hand_left": "LeftHand", "weapon_attach_hand_right": "RightHand"}.get(row["port"])
    row.update(name=row["port"], hand=bool(hand), hand_mode=hand or "",
               types=[{"type": "WeaponPersonal", "sub_types": []}], min_size=1, max_size=5)
character.outfit_json = json.dumps(mock)
out = {}

order = outfit.order_by_height(outfit.Outfit.parse(character.outfit_json).rows(outfit.SLOTS), picture.anchor_heights(root))
out["order"] = [r.label for r in order[:2]]

calls = []


def record_build(*_args, **kwargs):  # stands in for StarBreaker: the result is the build's (armour_ops.apply_outfit)
    calls.append(sorted(kwargs.get("attach") or []))
    return ""


operators.start_build = record_build
before = character.outfit_json
out["menu"] = [i[0] for i in slot_map._choice_items(
    type("P", (), {"port": "weapon_attach_hand_left"})(), bpy.context)]
bpy.ops.starbreaker.character_pick(port="weapon_attach_hand_left", choice="syn_pistol")
try:  # no grip for the hand: not in the menu
    bpy.ops.starbreaker.character_pick(port="weapon_attach_hand_left", choice="syn_lamp")
    out["lamp"] = "picked"
except TypeError:
    out["lamp"] = "refused"
bpy.ops.starbreaker.character_clear(port="weapon_attach_hand_right")
out["builds"] = calls
out["outfit_unchanged"] = state.get(bpy.context.scene).outfit_json == before  # until the build's result
out["tip"] = slot_map.STARBREAKER_OT_character_pick.description(bpy.context, type("P", (), {"port": "wep_sidearm"})())
group = hotspots.STARBREAKER_GGT_character_hotspots
out["gizmo_group"] = "bl_rna" in group.__dict__  # set by register_class
out["hotspot_poll"] = [group.poll(bpy.context)]
state.get(bpy.context.scene).show_slot_hotspots = True
out["hotspot_poll"].append(group.poll(bpy.context))

# The hotspots keep no Python reference to the armature: a removed armature
# (replace, memfile undo) must not raise on redraw (WOR-1511 review). Headless
# Blender draws no gizmos, so the group methods run on a stand-in `self`.
from types import SimpleNamespace  # noqa: E402


class _Gizmos(list):
    def new(self, _kind):
        gizmo = SimpleNamespace(target_set_operator=lambda _op: SimpleNamespace())
        self.append(gizmo)
        return gizmo


fake = SimpleNamespace(gizmos=_Gizmos(), key=None)
group._build(fake, bpy.context)
out["hotspots_built"] = len(fake.gizmos)
group.draw_prepare(fake, bpy.context)
rig = picture.armature_of(state.get(bpy.context.scene).package_root)
bpy.data.objects.remove(rig)
try:
    group.draw_prepare(fake, bpy.context)
    out["draw_after_remove"] = "ok"
except ReferenceError as error:
    out["draw_after_remove"] = f"ReferenceError: {error}"
group._build(fake, bpy.context)
out["hotspots_after_remove"] = len(fake.gizmos)

scene = bpy.context.scene
root = state.get(scene).package_root
try:
    path = picture.render(scene, root)
    out["picture"] = os.path.isfile(path)
    out["scenes_after_picture"] = len(bpy.data.scenes)
except RuntimeError as error:  # no GPU for Workbench in this background session
    out["picture"] = f"skipped: {error}"
shutil.rmtree(export_root)
print("RESULT " + json.dumps(out))
