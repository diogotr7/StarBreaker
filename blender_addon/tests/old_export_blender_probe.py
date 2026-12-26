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
import starbreaker_addon  # noqa: E402
from starbreaker_addon import old_export_ui, ui  # noqa: E402
from starbreaker_addon.character import scene_import, state  # noqa: E402
from starbreaker_addon.runtime import package_ops  # noqa: E402
from starbreaker_addon.runtime.material_handoff import MATERIAL_WRITER_VERSION, STEPS  # noqa: E402

READY = "starbreaker_ready"
ITEM_BUTTONS = ("character_pick", "character_clear", "character_set", "character_fill_magazines",
                "character_choice", "character_choice_clear")
PAINT_BUTTONS = ("apply_paint", "apply_palette", "apply_livery", "refresh_materials")


def mark(open_steps: tuple[str, ...] = ()) -> str:
    done = {step.name: step.version for step in STEPS if step.name not in open_steps}
    ready = {"schema": 1, "material_version": MATERIAL_WRITER_VERSION, "passes": done}
    if "materials" in done:
        ready["materials"] = done.pop("materials")
    return json.dumps(ready)


def add_package(name: str, ready: str | None, character: bool = False):
    """A root and a mesh with a finished glow and an empty slot. An empty slot starts a load."""
    collection = bpy.data.collections.new(name)
    bpy.context.scene.collection.children.link(collection)
    root = bpy.data.objects.new(f"StarBreaker {name}", None)
    root["starbreaker_package_root"], root["starbreaker_package_name"] = True, name
    if ready is not None:
        root[READY] = ready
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
    loads: list[str] = []
    real, ui.start_material_load = ui.start_material_load, lambda _context, root, *_rest: loads.append(root["starbreaker_package_name"])
    try:
        ui._material_refresh_prompt_timer()
    finally:
        ui.start_material_load = real
    report = {"printed": lines, "box": boxes(), "loads": loads, "buttons": {}}
    for root in roots:
        report["buttons"][root["starbreaker_package_name"]] = buttons(root)
    report["changed"] = [materials(root) for root in roots] != before
    return report


def main(folder: Path) -> None:
    starbreaker_addon.register()
    # These two read the export folder: there is none.
    ui._focus_loaded_package_root = lambda _context, _root: None
    ui.dirty_package_material_objects = lambda root: [obj for obj in root.children if len(obj.material_slots) == 2]
    files = {
        "old_ship": (("Ship", None),), "old_room": (("Room", None),), "old_character": (("Person", None, True),),
        "new_ship": (("Ship", mark()),), "new_character": (("Person", mark(), True),),
        "not_finished": (("Ship", mark(("world",))),), "two": (("New", mark()), ("Old", None)),
    }
    result = {}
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
    refreshed: list = []
    package_ops.refresh_materials_for_package_root = lambda _context, root, *_a, **_k: refreshed.append(root["starbreaker_package_name"])
    for name in ("old_character", "new_character"):
        bpy.ops.wm.read_homefile(app_template="", use_empty=True)
        (folder / name).mkdir()
        (folder / f"{name}.blend").replace(folder / name / "scene.blend")
        refreshed.clear()
        lines = printed(lambda: scene_import.import_character(bpy.context, bpy.context.scene, str(folder), f"{name}/scene.json"))
        result[f"import_{name}"] = {"printed": lines, "refreshed": list(refreshed)}
    (folder / "result.json").write_text(json.dumps(result), encoding="utf-8")


main(Path(sys.argv[sys.argv.index("--") + 1]))
