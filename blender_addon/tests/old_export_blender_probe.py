"""Open, append and save package files of old and new exports in Blender (WOR-3922).

``blender -b --factory-startup --python-exit-code 1 --python old_export_blender_probe.py -- <folder>``

``<folder>/result.json`` gets, for each file: what Blender printed on open, the state of the buttons, and
if the load, the mode switch or the glow changed a material. All data is synthetic. Nothing is rendered.
"""
from __future__ import annotations

import contextlib
import io
import json
import sys
from pathlib import Path
from types import SimpleNamespace

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import probe_package  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon import old_export_ui, ui  # noqa: E402
from starbreaker_addon.character import scene_import, state  # noqa: E402
ITEM_BUTTONS = ("character_pick", "character_clear", "character_set", "character_fill_magazines",
                "character_choice", "character_choice_clear")
PAINT_BUTTONS = ("apply_paint",)


def add_package(name: str, ready: str | None, character: bool = False):
    """A root and a mesh with a finished glow and an empty slot."""
    collection = bpy.data.collections.new(name)
    bpy.context.scene.collection.children.link(collection)
    root = bpy.data.objects.new(f"StarBreaker {name}", None)
    root["starbreaker_package_root"], root["starbreaker_package_name"] = True, name
    if ready is not None:
        root[probe_package.READY] = ready
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (0, 1, 0)], [], [(0, 1, 2)])
    body = bpy.data.objects.new(f"{name} body", mesh)
    body.parent = root
    for part in ("glow", "empty"):
        material = bpy.data.materials.new(f"{name}:{part}")
        if part == "empty":
            material.node_tree.nodes.clear()
        mesh.materials.append(material)
    for obj in (root, body):
        collection.objects.link(obj)
    if character:
        state.get(bpy.context.scene).package_root = root
    return root


def save(path: Path, *packages) -> None:
    bpy.ops.wm.read_homefile(app_template="", use_empty=True)
    for package in packages:
        add_package(*package)
    bpy.ops.wm.save_as_mainfile(filepath=str(path))


def look_from_other_scenes(path: Path) -> dict:
    """Two ships with an open pass, each in its own scene. The window shows a scene with no ship, then the scene of the
    second ship, then that scene with the ship excluded, then with the ship included again. The depth of a scene says if
    the pass ran there (WOR-4588)."""
    bpy.ops.wm.read_homefile(app_template="", use_empty=True)
    window, scenes = bpy.context.window_manager.windows[0], {}
    open_mark = probe_package.ready_mark(("transparent_depth",))
    for name in ("Ship", "Second"):
        window.scene = scenes[name] = bpy.data.scenes.new(name)
        add_package(name, open_mark)
    window.scene = scenes["Empty"] = bpy.data.scenes.new("Empty")
    thing = bpy.data.objects.new("Thing", None)
    scenes["Empty"].collection.objects.link(thing)
    thing.select_set(True)
    bpy.context.view_layer.objects.active = thing
    for scene in scenes.values():
        scene.cycles.transparent_max_bounces = 8
    report = {}
    for case in ("no ship", "second ship", "excluded", "included again"):
        if case == "second ship":
            window.scene = scenes["Second"]
        elif case in ("excluded", "included again"):
            window.view_layer.layer_collection.children["Second"].exclude = case == "excluded"
        bpy.ops.wm.save_as_mainfile(filepath=str(path))
        bpy.ops.wm.open_mainfile(filepath=str(path))
        window, scenes = bpy.context.window_manager.windows[0], {name: bpy.data.scenes[name] for name in scenes}
        focused, real = [], ui._sync_scene_package_controls
        ui._sync_scene_package_controls = lambda context, root: focused.append((context.scene.name, root.name))
        try:
            ui._loaded_file_timer()
            ui._deferred_focus_loaded_package_root("StarBreaker Ship", 0)
        finally:
            ui._sync_scene_package_controls = real
        active = bpy.context.view_layer.objects.active
        report[case] = {
            "depth": {name: scene.cycles.transparent_max_bounces for name, scene in scenes.items()},
            "open": [name for name in ("Ship", "Second")
                     if json.loads(bpy.data.objects[f"StarBreaker {name}"][probe_package.READY]) == json.loads(open_mark)],
            "window": window.scene.name, "active": active and active.name, "controls": focused,
            "selected": [obj.name for obj in bpy.context.selected_objects],
        }
        if case == "excluded":
            continue  # the next open gets the marks that this one left
        for scene in scenes.values():  # the next open has the pass to run again
            scene.cycles.transparent_max_bounces = 8
        for root in ("StarBreaker Ship", "StarBreaker Second"):
            bpy.data.objects[root][probe_package.READY] = open_mark
    return report


def printed(call) -> list[str]:
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        call()
    return [line for line in out.getvalue().splitlines() if line.startswith("StarBreaker: ")]


def materials(root) -> list:
    return [(slot.material.name, slot.material.cycles.emission_sampling, [node.name for node in slot.material.node_tree.nodes])
            for obj in root.children_recursive for slot in obj.material_slots]


def buttons(root) -> dict[str, bool]:
    bpy.context.view_layer.objects.active = root
    return {name: getattr(bpy.ops.starbreaker, name).poll() for name in (*PAINT_BUTTONS, *ITEM_BUTTONS)}


class Layout:
    """Takes the place of a panel: keeps the text of the labels."""

    def __init__(self) -> None:
        self.text: list[str] = []

    def box(self):
        return self

    def label(self, text: str, icon: str = "") -> None:
        self.text.append(text)


def boxes() -> str:
    layout = Layout()
    preferences = SimpleNamespace(system=SimpleNamespace(ui_scale=1.0))  # it is 0 with no window
    old_export_ui.draw_old_exports(layout, SimpleNamespace(region=SimpleNamespace(width=600), preferences=preferences))
    return " ".join(layout.text)


def look(path: Path) -> dict:
    lines = printed(lambda: bpy.ops.wm.open_mainfile(filepath=str(path)))
    roots = [obj for obj in bpy.data.objects if obj.get("starbreaker_package_root")]
    before = [materials(root) for root in roots]
    ran: dict[str, list[str]] = {}
    real = ui.complete_package

    def complete(context, root, **options) -> set[str]:
        names = real(context, root, **options)
        ran[root["starbreaker_package_name"]] = sorted(names)
        return names

    ui.complete_package = complete
    try:
        ui._loaded_file_timer()
    finally:
        ui.complete_package = real
    report = {"printed": lines, "box": boxes(), "ran": ran, "buttons": {}}
    for root in roots:
        report["buttons"][root["starbreaker_package_name"]] = buttons(root)
    report["changed"] = [materials(root) for root in roots] != before
    return report


def look_at_version(folder: Path, version: int) -> list[str]:
    """What the user reads after the open of a finished ship, all passes done, whose ``scene.json`` has ``version``."""
    package = folder / f"version{version}" / "Packages" / "Ship"
    package.mkdir(parents=True)
    for name, data in (("scene", {"version": version}), ("palettes", {}), ("liveries", {})):
        (package / f"{name}.json").write_text(json.dumps(data), encoding="utf-8")
    bpy.ops.wm.read_homefile(app_template="", use_empty=True)
    add_package("Ship", probe_package.ready_mark())["starbreaker_scene_path"] = "Packages/Ship/scene.json"
    bpy.ops.wm.save_as_mainfile(filepath=str(package / "scene.blend"))
    bpy.ops.wm.open_mainfile(filepath=str(package / "scene.blend"))
    return printed(ui._loaded_file_timer)


def main(folder: Path) -> None:
    starbreaker_addon.register()
    other_scenes = look_from_other_scenes(folder / "scenes.blend")
    ui._focus_loaded_package_root = lambda _context, _root: None  # it reads the export folder: there is none
    mark = probe_package.ready_mark
    files = {
        "old_ship": (("Ship", None),), "old_room": (("Room", None),), "old_character": (("Person", None, True),),
        "new_ship": (("Ship", mark()),), "new_character": (("Person", mark(), True),),
        "not_finished": (("Ship", mark(("world",))),), "open_pass": (("Ship", mark(("transparent_depth",))),), "two": (("New", mark()), ("Old", None)),
    }
    result = {"other_scenes": other_scenes, "versions": {n: look_at_version(folder, n) for n in (1, 2, 3)}}
    for name, packages in files.items():
        save(folder / f"{name}.blend", *packages)
        result[name] = look(folder / f"{name}.blend")

    bpy.ops.wm.open_mainfile(filepath=str(folder / "new_ship.blend"))
    (folder / "elsewhere").mkdir()
    bpy.ops.wm.save_as_mainfile(filepath=str(folder / "elsewhere/mine.blend"))
    result["new_ship_saved"] = look(folder / "elsewhere/mine.blend")

    # Append and the Character Builder.
    for name, collection in (("old_ship", "Ship"), ("new_ship", "Ship")):
        bpy.ops.wm.read_homefile(app_template="", use_empty=True)
        blend = folder / f"{name}.blend"
        lines = printed(lambda: bpy.ops.wm.append(directory=f"{blend}/Collection/", filename=collection))
        result[f"append_{name}"] = {"printed": lines, "box": boxes()}
    for name in ("old_character", "new_character"):
        bpy.ops.wm.read_homefile(app_template="", use_empty=True)
        (folder / name).mkdir()
        (folder / f"{name}.blend").replace(folder / name / "scene.blend")
        bpy.context.scene.world = bpy.data.worlds.new("own")  # else the package gives its sky from the export folder
        bpy.context.scene.cycles.transparent_max_bounces = 8
        lines = printed(lambda: scene_import.import_character(bpy.context, bpy.context.scene, str(folder), f"{name}/scene.json"))
        result[f"import_{name}"] = {"printed": lines, "depth": bpy.context.scene.cycles.transparent_max_bounces}
    (folder / "result.json").write_text(json.dumps(result), encoding="utf-8")


main(Path(sys.argv[sys.argv.index("--") + 1]))
