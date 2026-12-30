"""A small synthetic ship as the exporter finishes it, for the probes that run in Blender.

- ``export(folder)`` writes the files of the export: one mesh file with a cube of two slots (``hull`` and ``trim``),
  the material files of the ship and of the paint ``variant``, and the package files. The path of ``scene.json``.
- ``ship(scene_path)`` makes the finished package in a new file: ``(root, mesh)``.
- ``write_table(root)`` adds the paint table with the three paints of ``COLOURS``.
- ``package()`` finds ``(root, mesh)`` in the open file, ``colours(mesh)`` reads what the slots show.

Each material is a Principled BSDF with its colour in the node ``colour``. All data is synthetic.
"""
from __future__ import annotations

import json
from pathlib import Path

import bpy

from starbreaker_addon.runtime import material_handoff
from starbreaker_addon.runtime.container_scope import writer_anchor_name

WRITER, READY = "starbreaker_material_writer", "starbreaker_ready"
IDENTITY, SIDECAR = "starbreaker_material_identity", "starbreaker_material_sidecar"
FINISHED = f"{material_handoff.WRITER_PREFIX}{material_handoff.MATERIAL_WRITER_VERSION}"
PASSES = tuple(step.name for step in material_handoff.PACKAGE_PASSES)
SLOTS = ("hull", "trim")
#: The colour of both slots in each paint, in the order of the paint numbers.
COLOURS = {"authored": [0.2, 0.4, 0.6], "variant": [0.1, 0.8, 0.1], "other": [0.7, 0.3, 0.1]}
#: ``variant`` has a material file of its own. ``other`` changes only colours.
SIDECARS = {"authored": "Data/ship.materials.json", "variant": "Data/paint.materials.json", "other": "Data/ship.materials.json"}


def write_json(path: Path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


def ready_mark(without: tuple[str, ...] = (), **more) -> str:
    """The mark of a finished package; the steps ``without`` are open."""
    passes = {step.name: step.version for step in material_handoff.PACKAGE_PASSES if step.name not in without}
    return json.dumps({"schema": material_handoff.READY_SCHEMA, "material_version": material_handoff.MATERIAL_WRITER_VERSION,
                       "materials": material_handoff.MATERIALS_STEP.version, "passes": passes, **more})


def record(index: int, name: str) -> dict:
    """The entry of a submaterial in a material file."""
    return {"index": index, "submaterial_name": name, "shader_family": "HardSurface", "activation_state": "active"}


def export(folder: Path) -> Path:
    bpy.ops.wm.read_homefile(app_template="")
    bpy.ops.mesh.primitive_cube_add()
    cube = bpy.context.object
    for _name in SLOTS:
        cube.data.materials.append(None)
    for face in cube.data.polygons:
        face.material_index = face.index % 2
    (folder / "Data").mkdir(parents=True)
    bpy.data.libraries.write(str(folder / "Data/ship.blend"), {cube})
    for sidecar in ("ship", "paint"):
        write_json(folder / f"Data/{sidecar}.materials.json", {
            "source_material_path": f"Data/{sidecar}.mtl",
            "submaterials": [record(index, name) for index, name in enumerate(SLOTS)]})
    scene = folder / "Packages/ship/scene.json"
    write_json(scene, {"package_rule": {"package_dir": "Packages/ship"}, "children": [],
                       "root_entity": {"entity_name": "ship", "mesh_asset": "Data/ship.blend",
                                       "material_sidecar": SIDECARS["authored"], "palette_id": "authored"}})
    write_json(scene.with_name("palettes.json"), {"palettes": [
        {"id": name, "primary": colour} for name, colour in COLOURS.items()]})
    write_json(scene.with_name("liveries.json"), {"liveries": [
        {"id": "exterior", "palette_id": "authored", "material_sidecars": [SIDECARS["authored"]]}]})
    write_json(scene.with_name("paints.json"), {"paint_variants": [
        {"palette_id": "variant", "exterior_material_sidecar": SIDECARS["variant"]}]})
    return scene


def new_material(name: str, colour: list[float], sidecar: str | None = None, submaterial: dict | None = None):
    """A finished material of the exporter."""
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    rgb, shader, output = (tree.nodes.new(kind) for kind in ("ShaderNodeRGB", "ShaderNodeBsdfPrincipled", "ShaderNodeOutputMaterial"))
    rgb.name = "colour"
    rgb.outputs[0].default_value = (*colour, 1.0)
    tree.links.new(rgb.outputs[0], shader.inputs["Base Color"])
    tree.links.new(shader.outputs[0], output.inputs["Surface"])
    material[WRITER] = FINISHED
    material[IDENTITY] = f"identity of {material.name}"
    material["starbreaker_material_source"] = "translated"
    if sidecar is not None:
        material[SIDECAR] = sidecar
    if submaterial is not None:
        material["starbreaker_shader_family"] = submaterial["shader_family"]
        material["starbreaker_submaterial_json"] = json.dumps(submaterial)
    return material


def paint_materials(paint: str) -> list:
    return [new_material(f"ship:{name}", COLOURS[paint], SIDECARS[paint], record(index, name))
            for index, name in enumerate(SLOTS)]


def set_slots(mesh, materials: list) -> None:
    for slot, material in zip(mesh.material_slots, materials, strict=True):
        slot.link = "OBJECT"
        slot.material = material


def empty_scene() -> None:
    bpy.ops.wm.read_homefile(app_template="")
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)


def package_root(scene_path: Path, name: str = "ship"):
    """The empty of a finished package, linked to the scene."""
    root = bpy.data.objects.new(f"StarBreaker {name}", None)
    bpy.context.scene.collection.objects.link(root)
    root["starbreaker_package_root"] = True
    root["starbreaker_scene_path"] = str(scene_path)
    root["starbreaker_export_root"] = str(scene_path.parents[2])
    root["starbreaker_package_name"] = name
    root["starbreaker_palette_id"] = "authored"
    root[READY] = ready_mark()
    return root


def ship(scene_path: Path) -> tuple:
    empty_scene()
    root = package_root(scene_path)
    with bpy.data.libraries.load(str(scene_path.parents[2] / "Data/ship.blend"), link=False) as (source, target):
        target.objects = list(source.objects)
    (mesh,) = target.objects
    bpy.context.scene.collection.objects.link(mesh)
    mesh.name = "hull mesh"
    mesh.parent = root
    entity = json.loads(scene_path.read_text(encoding="utf-8"))["root_entity"]
    mesh["starbreaker_instance_json"] = json.dumps(entity)
    for key in ("entity_name", "mesh_asset", "material_sidecar", "palette_id"):
        mesh[f"starbreaker_{key}"] = entity[key]
    set_slots(mesh, paint_materials("authored"))
    bpy.context.view_layer.update()
    return root, mesh


def add_anchor(root, interior, index: int):
    """The empty of ``interiors[index]`` below the package root, named as the exporter names it."""
    anchor = bpy.data.objects.new(writer_anchor_name(interior, index), None)
    root.users_collection[0].objects.link(anchor)
    anchor.parent = root
    return anchor


def registry_text(name: str, materials: dict):
    """The text that holds the materials of a table, as the exporter writes it: number as text -> material."""
    text = bpy.data.texts.new(name)
    text.use_fake_user = False
    for number, material in materials.items():
        text[number] = material
    return text


def write_table(root) -> None:
    """The paint table of ``runtime/paint_table.py`` for the ship; the authored paint shows."""
    mesh = package()[1]
    materials = [[slot.material for slot in mesh.material_slots], *(paint_materials(paint) for paint in list(COLOURS)[1:])]
    root["starbreaker_paint_registry"] = registry_text("SB Paint Materials", {str(number): m for number, m in enumerate(sum(materials, []))})
    for number in range(len(COLOURS)):
        mesh[f"starbreaker_paint_slots_{number}"] = [2 * number, 2 * number + 1]
    root["starbreaker_paints"] = json.dumps({
        "schema": 2, "objects": 1, "slots": 2, "hosts": True, "sheets": True, "blockers": True,
        "paints": [{"id": paint, "name": paint, "authored": paint == "authored"} for paint in COLOURS]})
    root["starbreaker_active_paint"] = "authored"
    root["starbreaker_paint_decals"] = 1


def package() -> tuple:
    root = next(obj for obj in bpy.data.objects if obj.get("starbreaker_package_root"))
    mesh = next(obj for obj in root.children_recursive if obj.type == "MESH" and obj.get(SIDECAR))
    return root, mesh


def colour(material) -> list[float]:
    return [round(value, 4) for value in material.node_tree.nodes["colour"].outputs[0].default_value[:3]]


def colours(mesh) -> list[list[float]]:
    return [colour(slot.material) for slot in mesh.material_slots]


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
