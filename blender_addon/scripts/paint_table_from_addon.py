"""Write a paint table (``starbreaker_addon/runtime/paint_table.py``) from the add-on's own materials.

    blender -b --factory-startup --python-exit-code 1 \
        --python paint_table_from_addon.py -- <finished.blend> <out.blend> [paint id ...]

A test file for the swap, until the exporter writes the table. The builder makes each paint once
(all paints of the package, or the authored one and the ones named) and the table keeps the result.
A colour-only paint changes the materials in place, so the table holds copies, taken after each
paint. The authored paint is the state of the file before the first change.
"""

from __future__ import annotations

import json
from pathlib import Path
import sys

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime import package_ops  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_ACTIVE_PAINT,
    PROP_MATERIAL_IDENTITY,
    PROP_MATERIAL_SIDECAR,
    PROP_PACKAGE_ROOT,
    PROP_PAINT_REGISTRY,
    PROP_PAINT_SLOTS_PREFIX,
    PROP_PAINT_VARIANT_SIDECAR,
    PROP_PAINTS,
    PROP_PALETTE_ID,
    PROP_PALETTE_SCOPE,
    PROP_PALETTE_SCOPE_MAP,
    PROP_SUBMATERIAL_JSON,
)


def _value(value):
    if isinstance(value, (bool, int, float, str)):
        return round(value, 6) if isinstance(value, float) else value
    return tuple(round(float(item), 6) for item in value) if hasattr(value, "__len__") else repr(value)


def digest(material) -> str:
    """Nodes, group names, images, values and links of the material's own tree."""
    tree = material.node_tree
    if tree is None:
        return ""
    rows = sorted(
        repr((node.name, node.bl_idname, getattr(getattr(node, "node_tree", None), "name", ""),
              getattr(getattr(node, "image", None), "filepath", ""),
              [_value(s.default_value) for s in (*node.inputs, *node.outputs) if hasattr(s, "default_value")]))
        for node in tree.nodes)
    links = sorted((link.from_node.name, link.from_socket.identifier, link.to_node.name, link.to_socket.identifier)
                   for link in tree.links)
    return repr((rows, links))


def slot_materials(objects) -> dict:
    return {(obj, index): slot.material for obj in objects for index, slot in enumerate(obj.material_slots)}


def write_table(root, paint_ids: list[str] | None = None) -> dict:
    """Write the table on ``root``; the authored paint is active. Returns some counts."""
    context = bpy.context
    package = package_ops._load_package_from_root(root)
    objects = [obj for obj in (root, *root.children_recursive) if obj.type == "MESH"]
    authored = package.scene.root_entity.palette_id
    if (root.get(PROP_PALETTE_ID) or authored) != authored or root.get(PROP_PAINT_VARIANT_SIDECAR):
        raise RuntimeError("the file does not show the authored paint")
    wanted = [p for p in (paint_ids or sorted({*package.paints, *package_ops.exterior_palette_ids(package)}))
              if p != authored]
    own_mtl = [p for p in wanted if p in package.paints and package.paints[p].exterior_material_sidecar]
    colour_only = [p for p in wanted if p not in own_mtl]
    state = {obj: (obj.get(PROP_MATERIAL_SIDECAR), obj.get(PROP_PALETTE_ID)) for obj in objects}
    frozen: dict = {}  # (material, digest) -> its copy; the first one of a material is the oldest
    marks: dict = {}

    def freeze() -> dict:
        """What the slots show now, in copies that no later paint can change: the add-on finds a
        material to change or to use again by its marks, so the copies have none until the end."""
        for block in (*bpy.data.materials, *bpy.data.node_groups, *bpy.data.images):
            if block.library is None:  # until the registry points to them
                block.use_fake_user = True
        now = slot_materials(objects)
        shown = {}
        for material in {m for m in now.values() if m is not None}:
            if material.library is not None:
                shown[material] = material
                continue
            key = (material, digest(material))
            if key not in frozen:
                copy = frozen[key] = material.copy()
                marks[copy] = {name: copy.pop(name, None) for name in (PROP_SUBMATERIAL_JSON, PROP_MATERIAL_IDENTITY)}
            shown[material] = frozen[key]
        return {key: shown.get(m) for key, m in now.items()}

    table = {authored: freeze()}
    for paint in own_mtl:
        package_ops.apply_paint_to_package_root(context, root, paint)
        table[paint] = freeze()
    if own_mtl:
        package_ops.apply_paint_to_package_root(context, root, authored)
    in_place = set()
    for paint in colour_only:
        known = set(frozen.values())
        package_ops.apply_paint_to_package_root(context, root, paint)
        table[paint] = freeze()
        scope = json.loads(root[PROP_PALETTE_SCOPE_MAP])[paint]
        for copy in set(frozen.values()) - known:
            # The builder changes the colours in place but not these marks. With the marks of the
            # authored paint, a later build of an authored slot would take this copy for its own.
            copy[PROP_PALETTE_SCOPE] = scope
            in_place.add(copy)
    named = set()
    for (material, _digest), copy in frozen.items():
        for name, value in marks[copy].items():
            if value is not None and not (name == PROP_MATERIAL_IDENTITY and copy in in_place):
                copy[name] = value
        if material not in named:
            named.add(material)
            name = material.name
            material.name = f"{name}_replaced"
            copy.name = name

    paints = [authored, *own_mtl, *colour_only]
    numbers: dict = {}
    rows = slots = 0
    for obj in objects:
        keys = [(obj, index) for index in range(len(obj.material_slots))]
        if not any(table[p][key] != table[authored][key] for p in paints for key in keys):
            for key in keys:
                obj.material_slots[key[1]].material = table[authored][key]
            continue
        for number, paint in enumerate(paints):
            obj[f"{PROP_PAINT_SLOTS_PREFIX}{number}"] = [
                -1 if table[paint][key] is None else numbers.setdefault(table[paint][key], len(numbers)) for key in keys]
        for key in keys:
            slot = obj.material_slots[key[1]]
            slot.link = "OBJECT"
            slot.material = table[authored][key]
        rows += 1
        slots += len(keys)
    for obj, values in state.items():
        for prop, value in zip((PROP_MATERIAL_SIDECAR, PROP_PALETTE_ID), values):
            if value is None:
                obj.pop(prop, None)
            else:
                obj[prop] = value
    root.pop(PROP_PAINT_VARIANT_SIDECAR, None)
    root[PROP_PALETTE_ID] = authored
    names = {p: package.paints[p].display_name if p in package.paints else None for p in paints}
    root[PROP_PAINTS] = json.dumps({
        "schema": 2, "objects": rows, "slots": slots,
        "paints": [{"id": p, "name": names[p] or p, "authored": p == authored} for p in paints]})
    root[PROP_PAINT_REGISTRY] = {str(number): material for material, number in numbers.items()}
    root[PROP_ACTIVE_PAINT] = authored
    for block in (*bpy.data.materials, *bpy.data.node_groups, *bpy.data.images):
        if block.library is None:
            block.use_fake_user = False
    bpy.data.orphans_purge(do_local_ids=True, do_linked_ids=False, do_recursive=True)
    return {"paints": paints, "own_mtl": own_mtl, "colour_only": colour_only,
            "materials": len(numbers), "objects": rows, "slots": slots}


def main(source: str, target: str, *paints: str) -> None:
    bpy.ops.wm.open_mainfile(filepath=source, load_ui=False)
    import starbreaker_addon

    starbreaker_addon.register()
    for root in [obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT)]:
        print("PAINT TABLE", json.dumps(write_table(root, list(paints) or None)), flush=True)
    bpy.ops.wm.save_as_mainfile(filepath=target, copy=True, compress=True)


if __name__ == "__main__":
    main(*sys.argv[sys.argv.index("--") + 1:])
