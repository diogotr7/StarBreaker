"""The paint table of a finished export, for ``fleet_compare_blender.py`` (WOR-3919). Runs inside Blender.

- ``check_table``: the cheap check. It opens no other file and builds nothing: each paint of ``paints.json`` is in the table, has
  a material for each slot, and each picture of each material is on the disk.
- ``no_builder``: inside it, each way to build a material or to run a closing pass is an error.
- ``GlowCopy``: a glow copy of the paint before, left in its slot on purpose. The compare must find it.
"""

from __future__ import annotations

import contextlib
import json
import os
from pathlib import Path
from unittest import mock

import bpy


class BuilderRan(RuntimeError):
    """A paint change built a material or ran a closing pass."""


def _images(material, seen: dict) -> set:
    """The images of a material, also those inside its groups."""
    def of(tree) -> set:
        if tree not in seen:
            seen[tree] = set()
            for node in tree.nodes:
                if getattr(node, "image", None) is not None:
                    seen[tree].add(node.image)
                if getattr(node, "node_tree", None) is not None:
                    seen[tree] |= of(node.node_tree)
        return seen[tree]
    return of(material.node_tree)


def missing_files(images) -> list[str]:
    missing = []
    for image in images:
        if image.source in {"FILE", "TILED"} and image.packed_file is None:
            path = os.path.normpath(bpy.path.abspath(image.filepath, library=image.library))
            tiles = [str(tile.number) for tile in image.tiles] if image.source == "TILED" else [""]
            missing += [file for file in (path.replace("<UDIM>", tile) for tile in tiles) if not os.path.isfile(file)]
    return sorted(missing)


def not_in_both(variants: list[dict], paints) -> list[str]:
    """The paints that only one of ``paints.json`` and the table has. The table can name the paint on the ship by its palette, so
    the row of that paint (``equipped``) can have another ID."""
    names, listed = {paint.id for paint in paints}, {row["palette_id"] for row in variants}
    problems = [f"{row['palette_id']} is in paints.json and not in the table" for row in variants if row["palette_id"] not in names and not row.get("equipped")]
    return problems + [f"{paint.id} is in the table and not in paints.json" for paint in paints if paint.id not in listed and not paint.authored]


def check_table(root, scene: Path) -> dict:
    """What the table holds for each paint, and ``problems``: why it is not complete."""
    from starbreaker_addon.runtime import paint_table

    rows = scene.with_name("paints.json")
    variants = json.loads(rows.read_text(encoding="utf-8"))["paint_variants"] if rows.is_file() else []
    if not paint_table.has_paint_table(root):
        return {"paints": {}, "problems": [f"no paint table, and paints.json has {len(variants)} paints"] if variants else []}
    try:
        table = paint_table._read(root)  # every row, number, mesh and material: an error is a damaged table
    except paint_table.PaintTableError as error:
        return {"paints": {}, "problems": [str(error)]}
    problems = not_in_both(variants, table.paints)
    seen, paints = {}, {}
    images = {number: _images(material, seen) for number, material in table.registry.items()}
    for number, paint in enumerate(table.paints):
        slotted = [part for part in table.parts if part.slots is not None]
        used = {part.number(number, slot) for part in slotted for slot in range(len(part.slots[number]))}
        shown = set().union(*(images[n] for n in used if n in images))
        paints[paint.id] = {
            "authored": paint.authored, "slots": sum(len(part.slots[number]) for part in slotted), "materials": len(used & set(images)),
            "to_build": sorted(part.obj.name for part in slotted if paint_table.ADD_ON_BUILDS in part.slots[number]),
            "hidden": sorted(part.obj.name for part in table.parts if part.hidden is not None and part.hidden[number]),
            "images": sorted({os.path.basename(image.filepath) for image in shown if image.filepath}),
        }
        problems += [f"{paint.id}: the add-on builds a slot of {name}" for name in paints[paint.id]["to_build"]]
        problems += [f"{paint.id}: picture is missing: {file}" for file in missing_files(shown)]
    header = table.header
    problems += [f"the table does not have the {name}" for name, there in
                 (("relief decals over other objects", header.has_hosts), ("raised sheets", header.has_sheets), ("shadow blockers", header.has_blockers),
                  ("projected decals", root.get(paint_table.PROP_PAINT_DECALS) is not None)) if not there]
    return {"paints": paints, "registry": len(table.registry), "problems": problems}


@contextlib.contextmanager
def no_builder():
    from starbreaker_addon.runtime import package_ops, paint_build
    from starbreaker_addon.runtime.importer import PackageImporter

    def failing(name: str):
        def ran(*_arguments, **_named):
            raise BuilderRan(name)
        return ran
    passes = {name: failing(f"closing pass {name}") for name in package_ops._PACKAGE_PASS_CALLS}
    builds = [name for name in dir(PackageImporter) if name.startswith("_build_") and name.endswith("_material")]
    assert "_build_managed_material" in builds, builds
    with contextlib.ExitStack() as stack:
        stack.enter_context(mock.patch.dict(package_ops._PACKAGE_PASS_CALLS, passes))
        stack.enter_context(mock.patch.object(paint_build.PaintBuilder, "__init__", failing("PaintBuilder")))
        for name in builds:
            stack.enter_context(mock.patch.object(PackageImporter, name, failing(name)))
        yield


class GlowCopy:
    """Make it in the paint before. ``leave`` puts the glow copy in its slot, ``take_away`` the right material again."""

    def __init__(self, root, named: set[int]) -> None:
        from starbreaker_addon.runtime import package_ops, package_settings
        from starbreaker_addon.runtime.constants import PROP_ENGINE_GLOW_ON, PROP_GLOW_ORIGIN, PROP_SHARED_GLOW_STRENGTH

        old = {name: root.get(name) for name in (PROP_SHARED_GLOW_STRENGTH, PROP_ENGINE_GLOW_ON)}
        # Not on the slots of a mesh, which another paint can replace.
        found = lambda: [(obj, index, slot.material) for obj in package_settings.own_objects(root) for index, slot in enumerate(obj.material_slots)
                         if slot.link == "OBJECT" and slot.material is not None and slot.material.get(PROP_GLOW_ORIGIN) is not None
                         and obj.get("starbreaker_scene_child") in named and not obj.hide_render]
        self.place = None
        for name, value in ((PROP_SHARED_GLOW_STRENGTH, 1.0), (PROP_ENGINE_GLOW_ON, True)):
            root[name] = value
            package_settings.sync_glow(root)
            if slots := found():
                obj, index, copy = slots[0]
                copy.use_fake_user = True  # it stays when no slot shows it
                self.place = obj, index, copy
                break
        for name, value in old.items():
            root.pop(name, None)
            if value is not None:
                root[name] = value
        package_settings.sync_glow(root)
        package_ops.forget_shared_glow_targets(root)

    def leave(self) -> str:
        obj, index, copy = self.place
        self.right = obj.material_slots[index].material
        obj.material_slots[index].material = copy
        return obj.name

    def take_away(self) -> None:
        obj, index, copy = self.place
        obj.material_slots[index].material = self.right
        bpy.data.materials.remove(copy)
