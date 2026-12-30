"""Blender probe of `character/export_again.py`: a character of an old export is exported again (WOR-4574).

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <program> <folder>
`<program>` is the fake `starbreaker` of `test_character_export_again_blender.py`: it puts the files of `<folder>/new/<package>`,
which this probe makes, over the package, and adds its arguments to `<folder>/calls.jsonl`. All data is synthetic.
Prints `RESULT <json>`. In `-b` Blender runs no timers, so the probe calls `operators._tick` itself, and it tells
`old_export_ui` that there is a window.
"""

import json
import shutil
import sys
import time
from pathlib import Path
from types import SimpleNamespace

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import blender_user_config  # noqa: E402
import probe_package  # noqa: E402

blender_user_config.require_own()
program, folder = sys.argv[sys.argv.index("--") + 1], Path(sys.argv[sys.argv.index("--") + 2])
export = folder / "export"
SUFFIX = "_LOD0_TEX2"


def new_file() -> None:
    bpy.ops.wm.read_homefile(app_template="", use_empty=True)


def package_objects(name: str, old: bool):
    """A package root, an armature with one bone and a mesh, as the exporter names them."""
    full = name + SUFFIX
    collection = bpy.data.collections.new(f"StarBreaker {full}")
    bpy.context.scene.collection.children.link(collection)
    root = bpy.data.objects.new(f"StarBreaker {full}", None)
    root["starbreaker_package_root"], root["starbreaker_package_name"] = True, full
    root["starbreaker_scene_path"] = f"Packages/{full}/scene.json"
    if not old:
        root[probe_package.READY] = probe_package.ready_mark()
    bones = bpy.data.armatures.new(f"{name}_armature")
    armature = bpy.data.objects.new(f"{name}_armature", bones)
    mesh = bpy.data.meshes.new(f"{name}_body")
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)] + ([] if old else [(1, 1, 0)]), [], [(0, 1, 2)])
    body = bpy.data.objects.new(f"{name}_body", mesh)
    body["starbreaker_entity_name"] = "body"
    armature.parent, body.parent = root, armature
    for obj in (root, armature, body):
        collection.objects.link(obj)
    bpy.context.view_layer.objects.active = armature
    bpy.ops.object.mode_set(mode="EDIT")
    bone = armature.data.edit_bones.new("Arm")
    bone.head, bone.tail = (0, 0, 0), (0, 0, 1)
    bpy.ops.object.mode_set(mode="OBJECT")
    if not old:  # an armature with no pose yet, for `write_packages`
        bpy.data.objects.remove(armature)
        armature = bpy.data.objects.new(f"{name}_armature", bones)
        armature.parent, body.parent = root, armature
        collection.objects.link(armature)
    return root, armature


def write_json(folder: Path, character: dict | None) -> None:
    (folder / "scene.json").write_text(json.dumps({"version": 1, "root_entity": {"character": character} if character else {}}))
    (folder / "palettes.json").write_text('{"palettes": []}')
    (folder / "liveries.json").write_text('{"liveries": []}')


def write_packages(name: str, character: dict | None) -> Path:
    """The old package in the export folder, and the new one that the fake program puts over it."""
    for base, old in ((export / "Packages", True), (folder / "new", False)):
        target = base / (name + SUFFIX)
        target.mkdir(parents=True)
        write_json(target, character if old else {"build": character["build"]} if character else None)
        new_file()
        root, armature = package_objects(name, old)
        if old:
            bpy.ops.wm.save_as_mainfile(filepath=str(target / "scene.blend"))
        else:  # the armature in a file of the exporter has no pose, and a save makes one
            assert armature.pose is None
            bpy.data.libraries.write(str(target / "scene.blend"), set(root.users_collection))
    return export / "Packages" / (name + SUFFIX)


DEFAULT = {"source": {"kind": "default", "file": "x.chf"}, "gender": "Female", "texture_mip": 2}
FILE = {"source": {"kind": "chf", "file": str(folder / "Me.chf")}, "gender": "Male", "texture_mip": 2,
        "choices": {"set": "selected", "styles": ["hair_01"]}}
OUTFIT = {"pieces": [{"class": "syn_suit"}], "rigid": [{"class": "syn_helmet"}, {"class": "syn_gun", "port_path": ["syn_suit", "back"]}]}
(folder / "Me.chf").write_text("synthetic")
hero = write_packages("syn hero", {"build": DEFAULT, "outfit": OUTFIT})
friend = write_packages("friend", {"build": FILE})
stale = write_packages("stale program", {"build": DEFAULT})
shutil.rmtree(folder / "new" / stale.name)  # the program writes the old package again
ship = write_packages("ship", None)
twin, shared, rigged, away, both = (
    write_packages(name, {"build": DEFAULT}) for name in ("twin", "shared", "rigged", "away", "both"))
(export / "character_catalogue.json").write_text(json.dumps(
    {"schema": "starbreaker.character_catalogue", "version": 4, "slot_words": {}, "pieces": [
        {"class": name, "display_name": name, "type": "t", "category": "Armour"} for name in ("syn_suit", "syn_helmet")]}))

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon import old_export_ui  # noqa: E402
from starbreaker_addon.character import export_again, operators, picture, scene_import, state  # noqa: E402

bpy.context.preferences.addons["starbreaker_addon"].preferences.starbreaker_program = program
shown = []
old_export_ui.show_lines = shown.extend
# As with a window: a message after an open or an append comes from a timer, and here no timer runs.
old_export_ui.bpy = SimpleNamespace(app=SimpleNamespace(background=False, timers=bpy.app.timers), data=bpy.data)


def announce() -> None:
    """What the timer does after a file opened."""
    old_export_ui.announce(roots())


def roots() -> list:
    return [obj for obj in bpy.data.objects if obj.get("starbreaker_package_root")]


def finish() -> str:
    deadline = time.monotonic() + 60
    while operators._calls:
        operators._tick()
        assert time.monotonic() < deadline, "timeout"
        time.sleep(0.02)
    assert not export_again._waiting
    return bpy.context.window_manager.starbreaker_character_job_status


def calls() -> list:
    path = folder / "calls.jsonl"
    lines = [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []
    path.unlink(missing_ok=True)
    return lines


def look() -> dict:
    """Each package: is it old, and the vertices of its body (3 in the old file, 4 in the new one)."""
    return {root["starbreaker_package_name"]: [export_again.is_old_export(root), *(
        len(obj.data.vertices) for obj in root.children_recursive if obj.type == "MESH")] for root in roots()}


out = {}

# The file of the package itself, with work of the user in it.
bpy.ops.wm.open_mainfile(filepath=str(hero / "scene.blend"))
(root,) = roots()
armature = picture.armature_of(root)
root.location = (3, 4, 0)
armature.pose.bones["Arm"].location = (0, 0, 0.5)
armature.pose.bones["Arm"].constraints.new("LIMIT_SCALE").name = "My limit"
bpy.context.scene.world = bpy.data.worlds.new("My world")  # with none, a pass updates the scene and hides a missing pose
camera = bpy.data.objects.new("My camera", bpy.data.cameras.new("My camera"))
bpy.context.scene.collection.objects.link(camera)
camera.parent, camera.parent_type, camera.parent_bone = armature, "BONE", "Arm"
camera.constraints.new("TRACK_TO").target = armature
camera.data.dof.focus_object = armature
bpy.ops.wm.save_mainfile()
saved = (hero / "scene.blend").read_bytes()
bpy.ops.wm.open_mainfile(filepath=str(hero / "scene.blend"))
bpy.ops.ed.undo_push(message="probe: before")  # a Blender with a window has this step
announce()
announce()  # an open and an append can both tell of the same package
waiting = [export_again.is_waiting(root) for root in roots()]
status = finish()
(root,) = roots()
armature, camera = picture.armature_of(root), bpy.data.objects["My camera"]
out["open"] = {
    "waiting": waiting, "status": status, "calls": calls(), "shown": shown[:], "packages": look(),
    "place": list(root.location), "pose": list(armature.pose.bones["Arm"].location),
    "bone_constraints": [constraint.name for constraint in armature.pose.bones["Arm"].constraints],
    "camera": [camera.parent == armature, camera.parent_bone, camera.constraints[0].target == armature,
               camera.data.dof.focus_object == armature],
    "builder": state.get(bpy.context.scene).package_root == root,
    "backup": (hero / export_again.BACKUP).read_bytes() == saved, "files": sorted(path.name for path in hero.iterdir()),
}
bpy.ops.ed.undo()
out["undo"] = look()



def append(*packages: Path) -> None:
    """A new file of the user with these packages."""
    new_file()
    for path in packages:
        with bpy.data.libraries.load(str(path / "scene.blend"), link=False) as (source, target):
            target.collections = [name for name in source.collections if name.startswith("StarBreaker")]
        bpy.context.scene.collection.children.link(target.collections[0])
    for root in roots():
        root["starbreaker_export_root"] = str(export)


def save_work(package: Path) -> bytes:
    """The user saves work in the file of the package; its content."""
    bpy.ops.wm.open_mainfile(filepath=str(package / "scene.blend"))
    bpy.context.scene.collection.objects.link(bpy.data.objects.new("My work", None))
    bpy.ops.wm.save_mainfile()
    return (package / "scene.blend").read_bytes()


def kept_files(package: Path) -> list[str]:
    return sorted(path.name for path in package.glob("*before_export*"))


# The file with the work of the user is kept, also when the character is exported two times: two copies of it in one
# file, and then one copy in each of two files.
saved = save_work(twin)
append(twin, twin)
announce()
finish()
out["twin"] = {"calls": len(calls()), "old": [export_again.is_old_export(root) for root in roots()],
               "kept": (twin / export_again.BACKUP).read_bytes() == saved, "files": kept_files(twin)}
saved = save_work(shared)
for name in ("first.blend", "second.blend"):
    append(shared)
    bpy.ops.wm.save_as_mainfile(filepath=str(folder / name))
kept = []
for name in ("first.blend", "second.blend"):
    bpy.ops.wm.open_mainfile(filepath=str(folder / name))
    announce()
    finish()
    kept.append((shared / export_again.BACKUP).read_bytes() == saved)
# An old file again, with other work in it: both stay.
shutil.copy(folder / "first.blend", shared / "scene.blend")
other = (shared / "scene.blend").read_bytes()
bpy.ops.wm.open_mainfile(filepath=str(folder / "second.blend"))
announce()
finish()
out["shared"] = {"kept": kept, "files": kept_files(shared), "calls": len(calls()),
                 "both": [work in [path.read_bytes() for path in shared.glob("*before_export*")] for work in (saved, other)]}

# All that a user can hang on a character or add to it.
append(rigged)
(root,) = roots()
armature = picture.armature_of(root)
body = next(obj for obj in root.children_recursive if obj.type == "MESH")
link = bpy.context.scene.collection.objects.link


def mesh_object(name: str, parent) -> bpy.types.Object:
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
    obj = bpy.data.objects.new(name, mesh)
    link(obj)
    obj.parent = parent
    return obj


coat = mesh_object("My coat", armature)
coat.modifiers.new("Armature", "ARMATURE").object = armature
coat.modifiers.new("Wrap", "SHRINKWRAP").target = body
hook = coat.modifiers.new("Hook", "HOOK")
hook.object, hook.subtarget = armature, "Arm"
hook.matrix_inverse[0][3] = 5
nodes = bpy.data.node_groups.new("My nodes", "GeometryNodeTree")
socket = nodes.interface.new_socket("Body", in_out="INPUT", socket_type="NodeSocketObject")
coat.modifiers.new("Nodes", "NODES").node_group = nodes
getattr(coat.modifiers["Nodes"].properties.inputs, socket.identifier).value = body
coat.constraints.new("ARMATURE").targets.new().target = armature
driver = coat.driver_add("location", 0).driver
driver.variables.new().targets[0].id = armature
copy = body.copy()  # Shift D on a part
link(copy)
info = bpy.data.node_groups.new("My info", "GeometryNodeTree")  # nothing moves this link: the message tells it
info.use_fake_user = True
mesh_object("My other", None).modifiers.new("Nodes", "NODES").node_group = info
info.nodes.new("GeometryNodeObjectInfo").inputs["Object"].default_value = body

goal = bpy.data.objects.new("My goal", None)
link(goal)
goal.parent = root
ik = armature.pose.bones["Arm"].constraints.new("IK")
ik.target, ik.chain_count, ik.influence = goal, 1, 0.25
limit = armature.pose.bones["Arm"].constraints.new("COPY_ROTATION")
limit.target, limit.subtarget = armature, "Arm"
armature.driver_add("pose.bones[\"Arm\"].scale", 0).driver.expression = "2"
body.modifiers.new("My solidify", "SOLIDIFY")
body.data.materials.append(bpy.data.materials.new("My gold"))
armature.animation_data_create().nla_tracks.new().name = "My walk"

# Another package on the hand, and a second character on the root with the same names of its entities.
gun = bpy.data.objects.new("StarBreaker gun_LOD0_TEX0", None)
gun["starbreaker_package_root"], gun["starbreaker_package_name"] = True, "gun"
gun[probe_package.READY] = probe_package.ready_mark()
link(gun)
gun.parent, gun.parent_type, gun.parent_bone = armature, "BONE", "Arm"
barrel = mesh_object("barrel", gun)
barrel["starbreaker_entity_name"] = "barrel"
rider, rider_armature = package_objects("a rider", False)
rider.parent = root
before = {obj.name for obj in bpy.data.objects}
shown.clear()
export_again.old_export_ui.announce([root])
status = finish()
calls()
root = next(obj for obj in roots() if obj["starbreaker_package_name"] == rigged.name)
armature = picture.armature_of(root)
body = next(obj for obj in armature.children if obj.get("starbreaker_entity_name") and len(obj.data.vertices) == 4)
bone = armature.pose.bones["Arm"]
targets = {
    "parent": coat.parent, "armature": coat.modifiers["Armature"].object, "hook": coat.modifiers["Hook"].object,
    "constraint": coat.constraints[0].targets[0].target, "driver": driver.variables[0].targets[0].id,
    "gun": gun.parent, "copy": copy.parent, "bone": bone.constraints["Copy Rotation"].target}
out["rigged"] = {
    "status": status, "shown": shown[:], "old": export_again.is_old_export(root),
    "gone": sorted(before - {obj.name for obj in bpy.data.objects}),
    "not_on_the_new_armature": sorted(key for key, value in targets.items() if value != armature),
    "not_on_the_new_body": [name for name, value in (
        ("wrap", coat.modifiers["Wrap"].target),
        ("nodes", getattr(coat.modifiers["Nodes"].properties.inputs, socket.identifier).value)) if value != body],
    "hook": [coat.modifiers["Hook"].subtarget, coat.modifiers["Hook"].matrix_inverse[0][3]],
    "gun_bone": gun.parent_bone, "barrel": barrel.parent == gun,
    "rider": [rider.parent == root, rider_armature.parent == rider, len(rider.children_recursive)],
    "ik": [bone.constraints["IK"].target == goal, goal.parent == root, bone.constraints["IK"].influence],
    "drivers": [curve.data_path for curve in armature.animation_data.drivers],
}

# The window shows another scene than the one of the character, or a linked copy of it.
for package in (away, both):
    append(package)
    if package == both:
        state.get(bpy.context.scene).package_root = roots()[0]
        bpy.ops.scene.new(type="LINK_COPY")
    else:
        bpy.context.window.scene = bpy.data.scenes.new("Other")
    bpy.context.window.scene.name = "Other"
    shown.clear()
    announce()
    finish()
    out[package.name] = {"shown": shown[:], "window": bpy.context.window.scene.name, "packages": look(), "scenes": {
        scene.name: [[root.name for root in roots() if root.name in scene.objects],
                     getattr(state.get(scene).package_root, "name", None)] for scene in bpy.data.scenes}}
calls()

# The builder still points at a character that the user deleted: the next one goes in the scene.
new_file()
scene = bpy.context.scene
gone = state.get(scene).package_root = bpy.data.objects.new("gone", None)
root = scene_import.import_character(bpy.context, scene, str(export), f"Packages/{away.name}/scene.json", replace=gone)
out["deleted"] = [root.name in scene.objects, "gone" in bpy.data.objects]

# Two characters and a ship in a file of the user.
append(friend, stale, ship)
shown.clear()
announce()
finish()
out["mixed"] = {"calls": calls(), "shown": shown[:], "packages": look()}

# Cancel: the character that waits does not start.
queue = [write_packages(name, {"build": DEFAULT}) for name in ("first", "second")]
append(*queue)
shown.clear()
announce()
waiting = len(export_again._waiting)
operators.cancel_build(f"export_again:{export_again._waiting[0][0]}")
finish()
calls()  # the first one can have started
out["cancel"] = {"waiting": waiting, "shown": shown[:], "packages": look()}

# Values of the wrong type: the old message with the cause, and no call that stays.
out["bad_values"] = {}
for name, character in {
    "mip": {"build": {**DEFAULT, "texture_mip": "many"}}, "source": {"build": {**DEFAULT, "source": ["x"]}},
    "wear": {"build": DEFAULT, "outfit": {"pieces": [{"class": "a\0b"}]}}, "outfit": {"build": DEFAULT, "outfit": [1]},
    "block": ["x"], "network": {"build": {**FILE, "source": {"kind": "chf", "file": "//nas/Me.chf"}}},
}.items():
    append(write_packages(f"bad {name}", {"build": DEFAULT}))
    write_json(export / "Packages" / f"bad {name}{SUFFIX}", character)
    shown.clear()
    announce()
    finish()
    out["bad_values"][name] = [shown[:], calls(), [path.name for path in (export / "Packages").glob("bad*/*before*")]]

# A package that is not in a Packages folder: nothing starts, and no folder outside it is touched.
loose = folder / "downloads" / "loose"
shutil.copytree(friend, loose)
(loose / "scene.before_export.blend").unlink(missing_ok=True)
write_json(loose, {"build": DEFAULT})
(folder / "home").mkdir()
inside = folder / "home" / ".." / "export" / "Packages" / stale.name / "scene.json"
out["places"] = {}
for name, scene_path in {"relative": "scene.json", "dots": f"{folder}/home/../downloads/../downloads/loose/scene.json",
                         "dots_in_an_export": str(inside)}.items():
    new_file()
    root, _ = package_objects("loose", True)
    root["starbreaker_scene_path"] = scene_path
    bpy.ops.wm.save_as_mainfile(filepath=str(loose / "scene.blend"))
    shown.clear()
    announce()
    waiting = len(export_again._waiting)
    finish()
    roots_given = (folder / "roots.txt").read_text().split("\n")[:-1]
    out["places"][name] = {"waiting": waiting, "shown": len(shown), "calls": len(calls()), "root": roots_given[-1],
                           "refused": export_again.start(roots()[0]) if not waiting else ""}

# Only a full program path is used.
shutil.copy(program, stale / "starbreaker")
bpy.ops.wm.open_mainfile(filepath=str(stale / "scene.blend"))
bpy.context.preferences.addons["starbreaker_addon"].preferences.starbreaker_program = "//starbreaker"
shown.clear()
announce()
out["relative_program"] = {"shown": shown[:], "waiting": len(export_again._waiting), "calls": len(calls())}

# The program is not there.
append(friend, stale, ship)
bpy.context.preferences.addons["starbreaker_addon"].preferences.starbreaker_program = str(folder / "none")
shown.clear()
announce()
out["no_program"] = {"shown": shown[:], "packages": look(), "waiting": len(export_again._waiting)}
old_export_ui.bpy = bpy
bpy.ops.preferences.addon_disable(module="starbreaker_addon")
print("RESULT " + json.dumps(out))
