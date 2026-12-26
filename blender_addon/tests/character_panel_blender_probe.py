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
sys.path.insert(0, str(Path(__file__).resolve().parent))
import blender_user_config  # noqa: E402

blender_user_config.require_own()  # it sets the export folder (WOR-2049)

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
    root["starbreaker_ready"] = json.dumps({"schema": 1, "material_version": 1})  # not an old export (WOR-3922)
    root["starbreaker_scene_path"] = scene_rel
    armature = bpy.data.objects.new(f"{name}_armature", bpy.data.armatures.new(f"{name}_armature"))
    armature.parent = root
    # The exporter links each mesh from a shared `Data/` library (WOR-1320).
    library = export_root / "Data" / "Objects" / f"{name}_body.blend"
    library.parent.mkdir(parents=True, exist_ok=True)
    source = bpy.data.meshes.new(f"{name}_body")
    source.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
    bpy.data.libraries.write(str(library), {source}, fake_user=True)
    bpy.data.meshes.remove(source)
    with bpy.data.libraries.load(str(library), link=True) as (src, dst):
        dst.meshes = [f"{name}_body"]
    mesh = dst.meshes[0]
    body = bpy.data.objects.new(f"{name}_body", mesh)
    body.parent = root
    body.modifiers.new("Armature", "ARMATURE").object = armature
    for obj in (root, armature, body):
        collection.objects.link(obj)
    data = {collection, extra, root, armature, body}
    bpy.data.libraries.write(str(folder / "scene.blend"), data, fake_user=False, path_remap="RELATIVE_ALL")
    for obj in (body, armature, root):
        bpy.data.objects.remove(obj)
    for c in (collection, extra):
        bpy.data.collections.remove(c)
    bpy.data.libraries.remove(mesh.library)


write_package("default_male_LOD0_TEX0")
write_package("default_female_LOD0_TEX0")
# Each `character build` call leaves the armour and clothes catalogue in the export root (WOR-1444).
(export_root / "character_catalogue.json").write_text(json.dumps(
    {"schema": "starbreaker.character_catalogue", "version": 4, "archive_build_id": "synthetic",
     "slot_words": {}, "pieces": []}
))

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
        "body_meshes": sorted(
            # [mesh, vertex count, linked from a library, library missing]
            [o.data.name, len(o.data.vertices), o.data.library is not None,
             bool(o.data.library and o.data.library.is_missing)]
            for o in bpy.data.objects
            if any(m.type == "ARMATURE" for m in o.modifiers)
        ),
        "status": bpy.context.window_manager.starbreaker_character_job_status,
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

# A failed import after the append leaves the scene as it was (WOR-1482).
from starbreaker_addon.runtime import package_ops  # noqa: E402

refresh = package_ops.refresh_materials_for_package_root


def failing_refresh(context, root):
    raise RuntimeError("probe: refresh failed")


package_ops.refresh_materials_for_package_root = failing_refresh
try:
    assert sorted(bpy.ops.starbreaker.character_new(gender="male")) == ["FINISHED"]
    out["failed_status"] = run_to_end()
finally:
    package_ops.refresh_materials_for_package_root = refresh
out["after_failure"] = snapshot()

# A result with no export folder gives a plain message.
from starbreaker_addon.character import cli_result, panel  # noqa: E402

try:
    panel.apply_result(bpy.context.scene.name, cli_result.BuildResult(ok=True, message="", data={"scene": "x"}))
    out["no_export_root"] = None
except Exception as exc:  # noqa: BLE001
    out["no_export_root"] = str(exc)

state.get(bpy.context.scene).show_face = True
# Saved in another folder than the package: the linked meshes must still resolve.
saved = export_root.parent / "saves" / "deep" / "probe.blend"
saved.parent.mkdir(parents=True)
bpy.ops.wm.save_as_mainfile(filepath=str(saved))
bpy.ops.preferences.addon_disable(module="starbreaker_addon")
bpy.ops.wm.read_homefile(app_template="")
bpy.ops.wm.open_mainfile(filepath=str(saved))
bpy.ops.preferences.addon_enable(module="starbreaker_addon")
reopened = state.get(bpy.context.scene)
out["reopened"] = snapshot()
out["reopened_sections"] = [reopened.show_character, reopened.show_face, reopened.show_body]

# A replace whose result has no outfit block drops the old outfit (WOR-1511 review).
from starbreaker_addon.character import operators, outfit, state  # noqa: E402

bpy.context.preferences.addons["starbreaker_addon"].preferences.starbreaker_program = program

state.get(bpy.context.scene).outfit_json = (ADDON_ROOT / "tests" / "fixtures" / "character_outfit_mock.json").read_text()
assert sorted(bpy.ops.starbreaker.character_new(gender="female")) == ["FINISHED"]
run_to_end()
replaced = outfit.Outfit.parse(state.get(bpy.context.scene).outfit_json)
out["outfit_after_replace"] = [r.port for k in (outfit.SLOTS, outfit.PORTS) for r in replaced.rows(k)]

bpy.ops.preferences.addon_disable(module="starbreaker_addon")
print("RESULT " + json.dumps(out))
