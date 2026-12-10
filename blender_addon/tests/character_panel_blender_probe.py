"""Blender probe of the character builder panel (`character/panel.py`, `scene_import.py`).

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <program> <export root>
`<program>` is a fake `starbreaker` (tests/test_character_panel_blender.py) that
answers with a package this probe writes first: a synthetic `scene.blend`
(package root, armature, one skinned mesh) with an empty scene.json, as the
exporter lays it out. Prints `RESULT <json>`. In `-b` Blender runs no timers,
so the probe calls the timer function `_tick` itself.
"""

import json
import sys
import time
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
program, export_root = argv[0], Path(argv[1])


def write_package(name: str) -> None:
    """A package as `character build` writes it (synthetic, no game data)."""
    folder = export_root / "Packages" / name
    folder.mkdir(parents=True)
    scene_rel = f"Packages/{name}/scene.json"
    (folder / "scene.json").write_text(json.dumps({"version": 1, "package_rule": {"package_dir": f"Packages/{name}"}}))
    (folder / "palettes.json").write_text('{"palettes": []}')
    (folder / "liveries.json").write_text('{"liveries": []}')
    collection = bpy.data.collections.new(f"StarBreaker {name}")
    extra = bpy.data.collections.new("Collection")  # the exporter's file also has an empty one
    root = bpy.data.objects.new(f"StarBreaker {name}", None)
    root["starbreaker_package_root"] = 1
    root["starbreaker_scene_path"] = scene_rel
    armature = bpy.data.objects.new(f"{name}_armature", bpy.data.armatures.new(f"{name}_armature"))
    armature.parent = root
    mesh = bpy.data.meshes.new(f"{name}_body")
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
    body = bpy.data.objects.new(f"{name}_body", mesh)
    body.parent = root
    body.modifiers.new("Armature", "ARMATURE").object = armature
    for obj in (root, armature, body):
        collection.objects.link(obj)
    data = {collection, extra, root, armature, body}
    bpy.data.libraries.write(str(folder / "scene.blend"), data, fake_user=False)
    for obj in (body, armature, root):
        bpy.data.objects.remove(obj)
    for c in (collection, extra):
        bpy.data.collections.remove(c)


write_package("default_male_LOD0_TEX0")
write_package("default_female_LOD0_TEX0")

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import operators, state  # noqa: E402

prefs = bpy.context.preferences.addons["starbreaker_addon"].preferences
prefs.starbreaker_program = program
scene = bpy.context.scene
character = state.get(scene)
out = {}


def run_to_end(timeout: float = 60) -> str:
    assert bpy.app.timers.is_registered(operators._tick), "no timer"
    bpy.app.timers.unregister(operators._tick)
    deadline = time.monotonic() + timeout
    while operators._tick() is not None:
        assert time.monotonic() < deadline, "timeout"
        time.sleep(0.05)
    return bpy.context.window_manager.starbreaker_character_job_status


def snapshot() -> dict:
    character = state.get(bpy.context.scene)
    roots = [o.name for o in bpy.data.objects if o.get("starbreaker_package_root")]
    root = character.package_root
    return {
        "roots": roots,
        "state_root": root.name if root else None,
        "export_root": root.get("starbreaker_export_root") if root else None,
        "user_object": "UserObject" in bpy.data.objects,
        "armatures": sorted(o.name for o in bpy.data.objects if o.type == "ARMATURE"),
        "skinned": sorted(o.name for o in bpy.data.objects if any(m.type == "ARMATURE" and m.object for m in o.modifiers)),
        "scene_collections": sorted(c.name for c in bpy.context.scene.collection.children),
        "collections": sorted(c.name for c in bpy.data.collections),
        "build": character.build,
    }


user = bpy.data.objects.new("UserObject", None)
scene.collection.objects.link(user)
out["no_folder"] = None
try:
    bpy.ops.starbreaker.character_new(gender="male")
except RuntimeError as exc:
    out["no_folder"] = str(exc)

character.export_root = str(export_root)
bpy.ops.ed.undo_push(message="probe: before")
assert sorted(bpy.ops.starbreaker.character_new(gender="male")) == ["FINISHED"]
out["male_status"] = run_to_end()
out["male"] = snapshot()

bpy.ops.ed.undo()
out["after_undo"] = snapshot()
bpy.ops.ed.redo()
out["after_redo"] = snapshot()

assert sorted(bpy.ops.starbreaker.character_new(gender="female")) == ["FINISHED"]
out["female_status"] = run_to_end()
out["female"] = snapshot()

state.get(bpy.context.scene).show_face = True
saved = export_root / "probe.blend"
bpy.ops.wm.save_as_mainfile(filepath=str(saved))
bpy.ops.preferences.addon_disable(module="starbreaker_addon")
bpy.ops.wm.read_homefile(app_template="")
bpy.ops.wm.open_mainfile(filepath=str(saved))
bpy.ops.preferences.addon_enable(module="starbreaker_addon")
reopened = state.get(bpy.context.scene)
out["reopened"] = snapshot()
out["reopened_sections"] = [reopened.show_character, reopened.show_face, reopened.show_body]

bpy.ops.preferences.addon_disable(module="starbreaker_addon")
print("RESULT " + json.dumps(out))
