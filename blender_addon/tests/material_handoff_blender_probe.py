"""Open package files with finished and empty slots in Blender and load them (WOR-3217).

``blender -b --factory-startup --python-exit-code 1 --python material_handoff_blender_probe.py -- <folder>``

The add-on builds a synthetic ship with two slots (``source.blend``). The finished slot of each
case is that material, marked as the exporter marks it, with an identity that the add-on would
not give it. Each case is saved, opened again and loaded as the load timer does it, and
``<folder>/result.json`` gets what was found. Nothing is rendered. All data is synthetic.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import shader_graph_samples as samples  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import package_ops, shader_graph_plan as planning  # noqa: E402
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402

WRITER, READY = "starbreaker_material_writer", "starbreaker_ready"
IDENTITY, SIDECAR = "starbreaker_material_identity", "starbreaker_material_sidecar"
SHARED, VERSION = "SB To Principled ", "starbreaker_graph_emitter_version"
PASSES = ("engine_glow", "shared_glow", "pom_foreign_hosts", "projected_decals", "raised_sheets",
          "holo_volumes", "game_match",
          "environment_probes", "fog_volumes", "area_lights", "skin_media", "world", "transparent_depth")


def write_json(path: Path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


def fixture(root: Path) -> Path:
    bpy.ops.wm.read_homefile(app_template="")
    bpy.ops.mesh.primitive_cube_add()
    cube = bpy.context.object
    for name in ("hull", "trim"):
        cube.data.materials.append(bpy.data.materials.new(f"ship:{name}"))
    for face in cube.data.polygons:
        face.material_index = face.index % 2
    (root / "Data").mkdir(parents=True)
    bpy.data.libraries.write(str(root / "Data/ship.blend"), {cube})
    tint = {"name": "Tint", "class": "palette_entry", "type": "vector", "entry": 1, "part": "diffuse"}
    write_json(root / planning.graph_relative_path("synthetic-handoff"), {
        **samples.document("synthetic-handoff", [tint], [], {"albedo": {"input": "Tint"}, "lighting_type": "standard"}),
        "family": "HardSurface"})
    record = {"shader_family": "HardSurface", "activation_state": "active",
              planning.SIDECAR_FIELD: {"variant_key": "synthetic-handoff", "values": {}, "textures": {}}}
    for sidecar in ("ship", "paint"):
        write_json(root / f"Data/{sidecar}.materials.json", {
            "source_material_path": f"Data/{sidecar}.mtl",
            "submaterials": [{**record, "index": i, "submaterial_name": n} for i, n in enumerate(("hull", "trim"))]})
    scene = root / "Packages/ship/scene.json"
    write_json(scene, {"package_rule": {"package_dir": "Packages/ship"}, "children": [],
                       "root_entity": {"entity_name": "ship", "mesh_asset": "Data/ship.blend",
                                       "material_sidecar": "Data/ship.materials.json", "palette_id": "authored"}})
    write_json(scene.with_name("palettes.json"), {"palettes": [
        {"id": "authored", "primary": [0.2, 0.4, 0.6]}, {"id": "other", "primary": [0.7, 0.3, 0.1]},
        {"id": "variant", "primary": [0.1, 0.8, 0.1]}]})
    write_json(scene.with_name("liveries.json"), {"liveries": [
        {"id": "exterior", "palette_id": "authored", "material_sidecars": ["Data/ship.materials.json"]}]})
    write_json(scene.with_name("paints.json"), {"paint_variants": [
        {"palette_id": "variant", "exterior_material_sidecar": "Data/paint.materials.json"}]})
    return scene


def package():
    root = next(obj for obj in bpy.data.objects if obj.get("starbreaker_package_root"))
    mesh = next(obj for obj in root.children_recursive if obj.type == "MESH" and obj.get(SIDECAR))
    return root, mesh


def slots(mesh) -> list[dict]:
    rows = []
    for slot in mesh.material_slots:
        material = slot.material
        groups = [node.node_tree for node in material.node_tree.nodes if node.bl_idname == "ShaderNodeGroup"]
        palettes = [group.name for group in groups if group.name.startswith("StarBreaker Palette ")]
        rows.append({
            "name": material.name, "nodes": len(material.node_tree.nodes), "writer": material.get(WRITER),
            "source": material.get("starbreaker_material_source"), "identity": material.get(IDENTITY),
            "kept_node": material.node_tree.nodes.get("exporter node") is not None, "palettes": palettes,
            "colour": palette_colour(material), "shader_links": shader_links(material)})
    return rows


def shader_links(material) -> list[str]:
    """The linked sockets of the ``SB To Principled`` node, and ``Surface`` when it is the shader."""
    node = next(n for n in material.node_tree.nodes if getattr(n, "node_tree", None) and n.node_tree.name.startswith(SHARED))
    output = material.node_tree.get_output_node("ALL")
    shader = [link.from_node for link in output.inputs["Surface"].links]
    return sorted(s.name for s in node.inputs if s.is_linked) + (["Surface"] if node in shader else [])


def filled_slots(obj) -> list[dict]:
    """``slots``, or nothing for an object that a stopped load did not reach (an empty slot is left)."""
    return slots(obj) if all(len(slot.material.node_tree.nodes) for slot in obj.material_slots) else []


def palette_colour(material) -> list[float]:
    """The Primary colour that the palette group of the material gives."""
    for node in material.node_tree.nodes:
        if node.bl_idname == "ShaderNodeGroup" and node.node_tree.name.startswith("StarBreaker Palette "):
            output = next(n for n in node.node_tree.nodes if n.bl_idname == "NodeGroupOutput")
            socket = output.inputs["Primary"]
            while socket.is_linked:
                source = socket.links[0].from_socket
                if source.node.bl_idname != "ShaderNodeRGB":
                    break
                return [round(c, 4) for c in source.default_value[:3]]
            return [round(c, 4) for c in socket.default_value[:3]]
    return []


def main(folder: Path) -> None:
    scene_path = fixture(folder / "export")
    source = scene_path.with_name("scene.blend")
    bpy.ops.wm.read_homefile(app_template="")
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    starbreaker_addon.register()
    PackageImporter(bpy.context, PackageBundle.load(scene_path)).import_scene()
    bpy.context.scene.cycles.transparent_max_bounces = 8
    bpy.ops.wm.save_as_mainfile(filepath=str(source))

    def case(finished: tuple[int, ...], ready: dict | None, prepare=None, **options):
        """Save a file with these finished slots and this mark, open it and load it."""
        bpy.ops.wm.open_mainfile(filepath=str(source))
        root, mesh = package()
        for index, slot in enumerate(mesh.material_slots):
            if index in finished:
                slot.material[WRITER] = "exporter:1"
                slot.material[IDENTITY] = f"exporter identity {index}"
                slot.material.node_tree.nodes.new("NodeFrame").name = "exporter node"
            else:
                slot.link = "OBJECT"
                slot.material = bpy.data.materials.new(f"ship:{('hull', 'trim')[index]}")
                slot.material.node_tree.nodes.clear()
        if ready is not None:
            root[READY] = json.dumps(ready)
        if prepare is not None:
            prepare(mesh)
        path = source.with_name("case.blend")
        bpy.ops.wm.save_as_mainfile(filepath=str(path))
        bpy.ops.wm.open_mainfile(filepath=str(path))
        return load(**options)

    def old_shared_group(mesh) -> None:
        """The group that both materials use, as an older version with another socket list made it."""
        groups = {node.node_tree for slot in mesh.material_slots for node in slot.material.node_tree.nodes
                  if getattr(node, "node_tree", None) and node.node_tree.name.startswith(SHARED)}
        assert len(groups) == 1, groups
        group = groups.pop()
        group[VERSION] -= 1
        group.interface.new_socket(name="Old Input", in_out="INPUT", socket_type="NodeSocketFloat")

    def old_on_two_objects(mesh) -> None:
        """As above, with one of the two materials on each object and an empty slot beside it."""
        old_shared_group(mesh)
        other = mesh.copy()
        other.data = mesh.data.copy()
        mesh.users_collection[0].objects.link(other)
        for obj, index in ((mesh, 1), (other, 0)):
            slot = obj.material_slots[index]
            slot.link = "OBJECT"
            slot.material = bpy.data.materials.new(f"ship:{('hull', 'trim')[index]}")
            slot.material.node_tree.nodes.clear()

    def load(stop_after: int | None = None):
        root, mesh = package()
        needed = package_ops.package_root_needs_material_refresh(root)
        dirty = package_ops.dirty_package_material_objects(root)
        if stop_after is None:
            count = package_ops.refresh_materials_for_package_root(
                bpy.context, root, only_unloaded=True, target_objects=dirty) if needed else 0
        else:  # Esc
            count, asked = None, iter(range(len(dirty) + 1))
            for _step in package_ops.iter_refresh_materials_for_package_root(
                    bpy.context, root, only_unloaded=True, target_objects=dirty,
                    should_stop=lambda: next(asked) >= stop_after):
                pass
        meshes = [obj for obj in root.children_recursive if obj.type == "MESH" and obj.get(SIDECAR)]
        return {"needed": needed, "dirty": len(dirty), "built": count, "slots": slots(mesh),
                "other_slots": [row for obj in meshes if obj != mesh for row in filled_slots(obj)],
                "depth": bpy.context.scene.cycles.transparent_max_bounces,
                "ready": json.loads(root[READY]) if READY in root else None}

    def reopened():
        bpy.ops.wm.save_mainfile()
        bpy.ops.wm.open_mainfile(filepath=bpy.data.filepath)
        return load()

    done = {name: 1 for name in PASSES if name != "transparent_depth"}
    result = {"blender": bpy.app.version_string}
    result["mixed"] = case((0,), None)
    result["mixed_marked"] = case((0,), {"schema": 1, "materials": 1, "passes": done})
    result["mixed_marked_reopened"] = reopened()
    result["empty"] = case((), None)
    result["all_finished_open_pass"] = case((0, 1), {"schema": 1, "materials": 1, "passes": done})
    result["all_finished_reopened"] = reopened()
    paint = {}
    for name in ("other", "authored", "variant", "authored again"):
        root, mesh = package()
        package_ops.apply_paint_to_package_root(bpy.context, root, name.split()[0])
        paint[name] = {"slots": slots(mesh), "sidecar": mesh[SIDECAR]}
    result["paint"] = paint

    result["old_group"] = case((0, 1), None, old_shared_group)
    result["old_group_reopened"] = reopened()
    result["old_group_two_objects"] = case((0, 1), None, old_on_two_objects)
    result["old_group_stopped"] = case((0, 1), None, old_on_two_objects, stop_after=1)
    result["old_group_stopped_reopened"] = reopened()
    (folder / "result.json").write_text(json.dumps(result, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main(Path(sys.argv[sys.argv.index("--") + 1]).resolve())
