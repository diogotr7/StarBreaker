"""Blender probe of the ship part of `character/export_again.py`, with `ship_again.py` and `ship_reopen.py` (WOR-4575).

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <program> <folder>
`<program>` is the fake `starbreaker` of `test_ship_export_again_blender.py`: it puts the files of `<folder>/new/<package>`,
which this probe makes, over the package. All data is synthetic. Prints `RESULT <json>`. In `-b` Blender runs no timers, so
the probe calls `operators._tick` itself, and it tells `old_export_ui` that there is a window.
"""

import json
import os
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


def mesh_object(name: str, vertices: int, parent) -> bpy.types.Object:
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([(n, n % 2, 0) for n in range(vertices)], [], [])
    obj = bpy.data.objects.new(name, mesh)
    obj.parent = parent
    return obj


def ship_objects(name: str, old: bool) -> list:
    """root > hull > door, and a rig whose bone the door follows. The hull has 3 vertices in the old file, 4 in the new one.
    The new export hides the part `clone`, the old one did not."""
    root = bpy.data.objects.new(f"StarBreaker {name}", None)
    root["starbreaker_package_root"], root["starbreaker_package_name"] = True, name
    root["starbreaker_scene_path"] = f"Packages/{name}/scene.json"
    if not old:
        root[probe_package.READY] = probe_package.ready_mark()
    hull = mesh_object("hull", 3 if old else 4, root)
    door = mesh_object("door", 3 if old else 4, hull)
    hatch = mesh_object("hatch" if old else "new_hatch", 3 if old else 4, hull)  # the new export has no `hatch`
    hatch["starbreaker_entity_name"] = "hatch"
    rig = bpy.data.objects.new("rig", bpy.data.armatures.new("rig"))
    rig.parent = root
    for obj in (hull, door):
        obj.data.materials.append(bpy.data.materials.new(f"{obj.name}_mtl"))
    clone = bpy.data.objects.new("clone", None)
    clone.parent, clone.hide_render, clone.hide_viewport = root, not old, not old
    return [root, hull, door, hatch, rig, clone]


def write_package(name: str, stamp: bool = True, new_is_old: bool = False) -> Path:
    for base, old in ((export / "Packages", True), (folder / "new", False)):
        target = base / name
        target.mkdir(parents=True)
        (target / "scene.json").write_text(json.dumps({"version": 1, "root_entity": {}}))
        (target / "palettes.json").write_text('{"palettes": []}')
        (target / "liveries.json").write_text('{"liveries": []}')
        if stamp:
            (target / ".export_stamp.json").write_text(json.dumps(
                {"version": 2, "entity": "EntityClassDefinition.Syn", "options": {"ui_only_files": False}}))
        bpy.ops.wm.read_homefile(app_template="", use_empty=True)
        bpy.context.scene.world = bpy.data.worlds.new("World")
        bpy.context.scene.collection.children.link(bpy.data.collections.new("Collection"))  # empty, as in a file of the exporter
        collection = bpy.data.collections.new(f"StarBreaker {name}")
        bpy.context.scene.collection.children.link(collection)
        objects = ship_objects(name, old or new_is_old)
        for obj in objects:
            collection.objects.link(obj)
        rig, door = objects[4], objects[2]
        bpy.context.view_layer.objects.active = rig
        bpy.ops.object.mode_set(mode="EDIT")
        bone = rig.data.edit_bones.new("door")
        bone.head, bone.tail = (0, 0, 0), (0, 0, 1)
        bpy.ops.object.mode_set(mode="OBJECT")
        follow = door.constraints.new("COPY_TRANSFORMS")
        follow.target, follow.subtarget = rig, "door"
        bpy.ops.wm.save_as_mainfile(filepath=str(target / "scene.blend"))
    return export / "Packages" / name


own, stale, fault, script, short, long, crowd, painted, away, broken, linked = (
    write_package(name, new_is_old=name == "stale")
    for name in ("own", "stale", "fault", "script", "short", "long", "crowd", "painted", "away", "broken", "linked"))
(folder / "new" / "broken" / "crash").touch()
in_scenes = {name: write_package(name) for name in ("away_own", "away_append", "both_own", "both_append")}
plain = write_package("plain", stamp=False)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon import old_export_ui  # noqa: E402
from starbreaker_addon.character import export_again, operators, ship_again  # noqa: E402

bpy.context.preferences.addons["starbreaker_addon"].preferences.starbreaker_program = program
shown = []
old_export_ui.show_lines = shown.extend
old_export_ui.bpy = SimpleNamespace(app=SimpleNamespace(background=False, timers=bpy.app.timers), data=bpy.data)


def roots() -> list:
    return [obj for obj in bpy.data.objects if obj.get("starbreaker_package_root")]


def finish() -> str:
    deadline = time.monotonic() + 60
    while operators._calls:
        operators._tick()
        assert time.monotonic() < deadline, "timeout"
        time.sleep(0.02)
    assert not export_again._waiting
    assert not export_again._agreed
    return bpy.context.window_manager.starbreaker_character_job_status


def part(name: str) -> bpy.types.Object:
    """The part of the ship in the file, not a copy of it."""
    return next(obj for obj in roots()[0].children_recursive if obj.name == name)


def work() -> None:
    """All kinds of work of the user on the ship in the open file."""
    root, hull, door = roots()[0], part("hull"), part("door")
    link = bpy.context.scene.collection.objects.link
    root.name, root.location = "My ship", (1, 2, 3)
    camera = bpy.data.objects.new("My camera", bpy.data.cameras.new("My camera"))
    link(camera)
    camera.parent, camera.data.dof.focus_object = hull, door
    bpy.context.scene.camera = camera
    cube = mesh_object("My cube", 5, None)
    link(cube)
    bpy.data.collections["Collection"].objects.link(cube)
    cube.modifiers.new("Mirror", "MIRROR").mirror_object = door
    door.constraints.new("LIMIT_LOCATION").name = "My limit"
    copy = door.copy()  # Shift D on a part: `door.001`
    copy.data = door.data.copy()
    link(copy)
    crate = mesh_object("crate", 6, part("hatch"))  # on a part that the new export does not have
    link(crate)
    door.keyframe_insert("location", frame=5)
    hull.hide_render = hull.hide_viewport = True
    door.hide_set(True)
    cube.hide_set(True)
    text = bpy.data.texts.new("My notes")
    text.write("notes")
    text.use_fake_user = True
    scene = bpy.context.scene
    scene.name, scene.render.resolution_x, scene.world.name = "My scene", 1234, "My world"


def look() -> dict:
    scene = bpy.context.scene
    names = bpy.data.objects
    if "My ship" not in names:
        return {"roots": [obj.name for obj in roots()]}
    door, hull = part("door"), part("hull")
    return {
        "old": [export_again.is_old_export(root) for root in roots()], "root": [root.name for root in roots()],
        "vertices": [len(obj.data.vertices) for obj in (hull, door)], "place": list(roots()[0].location),
        "camera": [names["My camera"].parent == hull, names["My camera"].data.dof.focus_object == door,
                   scene.camera == names["My camera"]],
        "mirror": names["My cube"].modifiers["Mirror"].mirror_object == door,
        "constraints": [constraint.name for constraint in door.constraints],
        "follows": door.constraints["Copy Transforms"].target == part("rig"),
        "copy": [len(names["door.001"].data.vertices), names["door.001"].parent == hull],
        "crate": [len(names["crate"].data.vertices), names["crate"].parent == (names.get("hatch") or hull)],
        "hidden": {obj.name: [obj.hide_viewport, obj.hide_render, obj.hide_get()] for obj in names
                   if obj.hide_viewport or obj.hide_render or obj.hide_get()},
        "animated": door.animation_data is not None and door.animation_data.action is not None,
        "notes": bpy.data.texts["My notes"].as_string() if "My notes" in bpy.data.texts else None,
        "scenes": [item.name for item in bpy.data.scenes], "resolution": scene.render.resolution_x,
        "world": scene.world.name, "worlds": len(bpy.data.worlds),
        "collections": sorted(item.name for item in scene.collection.children),
        "objects": sorted(obj.name for obj in names),
    }


def files(package: Path) -> list[str]:
    return sorted(path.name for path in package.iterdir() if "blend" in path.name and not path.name.endswith("blend1"))


out = {}

# The file of the ship itself, with work that is not saved.
bpy.ops.wm.open_mainfile(filepath=str(own / "scene.blend"))
work()
old_export_ui.announce(roots())
status = finish()
out["own"] = {"status": status, "shown": shown[:], "file": bpy.data.filepath == str(own / "scene.blend"), "look": look(),
              "files": files(own), "carried_marks": [obj.name for obj in bpy.data.objects if "starbreaker_old_part" in obj]}
bpy.ops.wm.save_mainfile()
bpy.ops.wm.open_mainfile(filepath=str(own / "scene.blend"))
out["own"]["saved"] = look()
bpy.ops.wm.open_mainfile(filepath=str(own / export_again.BACKUP))
out["own"]["backup"] = look()

# A program that writes the old materials again: the file with the work of the user is open.
bpy.ops.wm.open_mainfile(filepath=str(stale / "scene.blend"))
work()
shown.clear()
old_export_ui.announce(roots())
finish()
out["stale"] = {"shown": shown[:], "file": Path(bpy.data.filepath).name, "look": look(), "files": files(stale)}

# A fault in the last step, when the old ship is gone already.
bpy.ops.wm.open_mainfile(filepath=str(fault / "scene.blend"))
work()
shown.clear()
finish_swap = ship_again.ShipSwap.finish
ship_again.ShipSwap.finish = lambda swap, new: 1 / 0
old_export_ui.announce(roots())
finish()
ship_again.ShipSwap.finish = finish_swap
out["fault"] = {"shown": shown[:], "file": Path(bpy.data.filepath).name, "look": look()}

# A driver of the file that Blender did not let run does not run in the new file.
bpy.ops.wm.open_mainfile(filepath=str(script / "scene.blend"))
roots()[0].driver_add("scale", 0).driver.expression = "__import__('math').sqrt(4)"
bpy.ops.wm.save_mainfile()
bpy.context.preferences.filepaths.use_scripts_auto_execute = True
bpy.ops.wm.open_mainfile(filepath=str(script / "scene.blend"), use_scripts=False)
bpy.context.view_layer.update()
blocked = bpy.app.autoexec_fail
old_export_ui.announce(roots())
finish()
bpy.context.view_layer.update()
out["script"] = {"blocked": blocked, "old": [export_again.is_old_export(root) for root in roots()],
                 "drivers": len(roots()[0].animation_data.drivers), "scale": roots()[0].evaluated_get(
                     bpy.context.evaluated_depsgraph_get()).scale.x}


def append(*packages: Path) -> None:
    """A new file of the user with these packages."""
    bpy.ops.wm.read_homefile(app_template="", use_empty=True)
    bpy.context.scene.world = bpy.data.worlds.new("World")
    for path in packages:
        with bpy.data.libraries.load(str(path / "scene.blend"), link=False) as (source, target):
            target.collections = [name for name in source.collections if name.startswith("StarBreaker")]
        bpy.context.scene.collection.children.link(target.collections[0])
    bpy.context.scene.collection.children.link(bpy.data.collections.new("Collection"))
    for root in roots():
        root["starbreaker_export_root"], root["starbreaker_export_root_from_append"] = str(export), True


# In another file: a short append goes in by itself.
append(short)
work()
shown.clear()
old_export_ui.announce(roots())
out["short"] = {"status": finish(), "shown": shown[:], "look": look()}

# The window shows another scene than the one of the ship, or the ship is in two scenes (Scene > New > Linked Copy) and the
# window shows the second one.


def look_at_scenes() -> dict:
    window = bpy.context.window
    return {"window": [window.scene.name, window.view_layer.name], "ships": {scene.name: {
        root.name: [export_again.is_old_export(root), *(part("door").hide_get(view_layer=layer) for layer in scene.view_layers)]
        for root in scene.objects if root.get("starbreaker_package_root")} for scene in bpy.data.scenes}}


for name, package in in_scenes.items():
    if name.endswith("own"):
        bpy.ops.wm.open_mainfile(filepath=str(package / "scene.blend"))
    else:
        append(package)
    home, window = bpy.context.scene, bpy.context.window
    if name.startswith("both"):
        fleet, (owner,) = bpy.data.collections.new("Fleet"), roots()[0].users_collection
        bpy.ops.scene.new(type="LINK_COPY")
        window.scene.collection.children.unlink(owner)
        window.scene.collection.children.link(fleet)
        fleet.children.link(owner)
    else:
        window.scene = bpy.data.scenes.new("Other")
    window.scene.name = "Other"
    window.view_layer = window.scene.view_layers.new("Mine")
    if name.startswith("both"):
        part("door").hide_set(True, view_layer=window.view_layer)
    bpy.context.view_layer.update()
    bpy.ops.ed.undo_push(message="probe: before")
    shown.clear()
    old_export_ui.announce(roots())
    finish()
    for scene in bpy.data.scenes:
        for layer in scene.view_layers:
            layer.update()
    out[name] = {"shown": shown[:], "fleet": [child.name.split(".")[0] for child in bpy.data.collections["Fleet"].children]
                 if "Fleet" in bpy.data.collections else [], **look_at_scenes()}
    if name.endswith("append"):
        bpy.ops.ed.undo()
        out[name]["undo"] = look_at_scenes()["ships"]

# A long one waits for the button.
export_again.SHORT_SECONDS = 0
append(long)
work()
shown.clear()
old_export_ui.announce(roots())
finish()
out["long"] = {"shown": shown[:], "old": look()["old"]}
shown.clear()
bpy.ops.starbreaker.character_export_again(root="My ship")
finish()
out["long"] |= {"shown_after": shown[:], "look": look(), "files": files(long)}

# The ship's own file with more in it than the ship: to open the new file would append all that.
bpy.ops.wm.open_mainfile(filepath=str(crowd / "scene.blend"))
for index in range(5):
    extra = mesh_object(f"extra {index}", 3, None)
    extra.data.materials.append(bpy.data.materials.new(f"extra {index}"))
    bpy.context.scene.collection.objects.link(extra)
shown.clear()
old_export_ui.announce(roots())
finish()
out["crowd"] = {"shown": len(shown), "old": [export_again.is_old_export(root) for root in roots()]}

# A picture with paint that is not saved: an open would lose it, and it is not in the copy.
bpy.ops.wm.open_mainfile(filepath=str(painted / "scene.blend"))
picture = bpy.data.images.new("My paint", 2, 2)
picture.pixels[:] = [0.5] * 16
picture.use_fake_user = True
shown.clear()
old_export_ui.announce(roots())
finish()
out["painted"] = {"shown": shown[:], "old": [export_again.is_old_export(root) for root in roots()],
                  "dirty": bpy.data.images["My paint"].is_dirty}
bpy.data.images["My paint"].pack()
shown.clear()
bpy.ops.starbreaker.character_export_again(root=roots()[0].name)
finish()
out["painted"] |= {"shown_after": shown[:], "new": [export_again.is_old_export(root) for root in roots()],
                   "pixel": round(bpy.data.images["My paint"].pixels[0], 1)}

# The user hid the whole ship: its collection is off in one view layer, and hidden from the render.
bpy.ops.wm.open_mainfile(filepath=str(away / "scene.blend"))
second = bpy.context.scene.view_layers.new("Second")
second.layer_collection.children["StarBreaker away"].exclude = True
part("door").hide_set(True)
bpy.context.view_layer.layer_collection.children["StarBreaker away"].hide_viewport = True
bpy.data.collections["StarBreaker away"].hide_render = True
shown.clear()
old_export_ui.announce(roots())
finish()
out["away"] = {
    "shown": shown[:], "old": [export_again.is_old_export(root) for root in roots()],
    "layers": {layer.name: [layer.layer_collection.children["StarBreaker away"].exclude,
                            layer.layer_collection.children["StarBreaker away"].hide_viewport,
                            part("door").hide_get(view_layer=layer)] for layer in bpy.context.scene.view_layers},
    "collection": [bpy.data.collections["StarBreaker away"].hide_viewport, bpy.data.collections["StarBreaker away"].hide_render]}

# Links at the names that Blender writes to before it renames the file: the files behind them stay as they are.
others = [folder / "of the user 1", folder / "of the user 2"]
for other, name in zip(others, (export_again.BACKUP, f".scene.{os.getpid()}.work.blend")):
    other.write_text("mine")
    (linked / f"{name}@").symlink_to(other)
bpy.ops.wm.open_mainfile(filepath=str(linked / "scene.blend"))
shown.clear()
old_export_ui.announce(roots())
finish()
out["linked"] = {"shown": shown[:], "old": [export_again.is_old_export(root) for root in roots()],
                 "others": [other.read_bytes() == b"mine" for other in others],
                 "copy": (linked / export_again.BACKUP).stat().st_size > 1000,
                 "work": [name for name in files(linked) if "work" in name and "@" not in name]}

# Only a regular file of a normal size is a stamp.
stamp, text = linked / ".export_stamp.json", (linked / ".export_stamp.json").read_text()
stamps = [ship_again.is_ship(linked / "scene.json")]
stamp.write_text(text + " " * (1 << 20))
stamps.append(ship_again.is_ship(linked / "scene.json"))
stamp.unlink()
(folder / "stamp").write_text(text)
stamp.symlink_to(folder / "stamp")
stamps.append(ship_again.is_ship(linked / "scene.json"))
stamp.unlink()
if hasattr(os, "mkfifo"):
    os.mkfifo(stamp)
stamps.append(ship_again.is_ship(linked / "scene.json"))
out["stamps"] = stamps

# What the add-on hides itself is not the work of the user.
marked = {}
for mark, value in (("starbreaker_stowed_hidden", True), ("starbreaker_pilot_view_hidden", True),
                    ("starbreaker_paint_hidden", [0, 1]), ("starbreaker_projected_decals_off", [0, 0]), ("mine", True)):
    empty = bpy.data.objects.new(mark, None)
    empty.hide_viewport = empty.hide_render = True
    empty[mark] = value
    marked[mark] = ship_again._hidden(empty, 1)
    if mark in ("starbreaker_paint_hidden", "starbreaker_projected_decals_off"):  # the user hides it too
        ship_again._hide(empty, False, True, 1)
        marked[f"{mark} and the user"] = ship_again._hidden(empty, 1)
out["marked"] = marked

# The yes of the user goes with a program that fails, and with a package that cannot be exported.
append(broken)
shown.clear()
bpy.ops.starbreaker.character_export_again(root=roots()[0].name)
finish()
append(plain)
out["yes"] = {"shown": len(shown), "message": export_again.start(roots()[0], agreed=True), "left": len(export_again._agreed)}

# A bake is a job that an open would stop.
real_bpy = export_again.bpy
for job in ("RENDER", "OBJECT_BAKE", "RENDER_PREVIEW"):
    export_again.bpy = SimpleNamespace(app=SimpleNamespace(is_job_running=lambda kind: kind == job))
    out.setdefault("waits", []).append(export_again._is_rendering())
export_again.bpy = real_bpy

# A ship with no stamp keeps the message.
append(plain)
shown.clear()
old_export_ui.announce(roots())
out["plain"] = {"shown": shown[:], "waiting": len(export_again._waiting)}

old_export_ui.bpy = bpy
bpy.ops.preferences.addon_disable(module="starbreaker_addon")
print("RESULT " + json.dumps(out))
