"""The palette colour that each part reads after each paint switch (WOR-3588).

Run in Blender with ``-- <result.json>``. Two parts share one synthetic material file and
have different authored palettes. Each has a hull surface and a POM decal with a surface of
its own, which keeps its material (no ``__host_primary`` clone, WOR-3904). One part also has a
projected-decal mesh, whose material has the nodes of the hull's in a group. ``synthetic-c`` and ``synthetic-d`` are colour-only paints
(no material file of their own). ``foreign_host_steps``: the wing has its own material file,
which no paint rebuilds, and its decal lies on the hull. Test: ``test_paint_back_blender.py``.
"""
from __future__ import annotations

import json
from pathlib import Path
import sys
from types import SimpleNamespace

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import shader_graph_samples as samples
from starbreaker_addon import register
from starbreaker_addon.manifest import PackageBundle
from starbreaker_addon.runtime import package_ops
from starbreaker_addon.runtime import shader_graph_plan as planning
from starbreaker_addon.runtime.constants import (
    PROP_DECAL_HOST_MATERIAL_NAME,
    PROP_IMPORTED_SLOT_MAP,
    PROP_PALETTE_ID,
)
from starbreaker_addon.runtime.importer import PackageImporter
from starbreaker_addon.runtime.importer import relief_pom_host_binding as binding
from starbreaker_addon.runtime.importer.projected_decal_meshes import decal_object
from starbreaker_addon.runtime.importer.projected_decal_nodes import ensure_projected_decal_chain_group
from starbreaker_addon.runtime.importer.projected_decals import _decal_material
from starbreaker_addon.runtime.receiver_groups import value_nodes

PALETTES = {"a": [0.25, 0.5, 0.75], "b": [0.5, 0.25, 0.125], "c": [0.75, 0.0, 0.25], "d": [0.0, 0.75, 0.5]}
SIDECAR = "Data/ship.materials.json"


def write_json(path: Path, value: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


def fixture(root: Path, wing_sidecar: str = SIDECAR) -> Path:
    bpy.ops.wm.read_homefile(app_template="")
    bpy.ops.mesh.primitive_plane_add()
    plane = bpy.context.object
    plane.data[PROP_IMPORTED_SLOT_MAP] = "[0, 1]"
    for name in ("surface", "decal"):
        plane.data.materials.append(bpy.data.materials.new(f"synthetic:{name}"))
    mesh = root / "Data/synthetic.blend"
    mesh.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(mesh), {plane})

    tint = {"name": "Tint", "class": "palette_entry", "type": "vector", "entry": 1, "part": "diffuse"}
    submaterials = []
    for index, (name, family) in enumerate((("surface", "HardSurface"), ("decal", "MeshDecal"))):
        key = f"synthetic-paint-back-{name}"
        document = samples.document(key, [tint], [], {
            "albedo": {"input": "Tint"}, "smoothness": 0.5, "emission": [0.0, 0.0, 0.0], "lighting_type": "standard"})
        document["family"] = family
        write_json(root / planning.graph_relative_path(key), document)
        submaterials.append({
            "index": index, "submaterial_name": name, "shader_family": family, "activation_state": "active",
            "palette_routing": {"material_channel": {"index": 1, "name": "primary"}},
            "decoded_feature_flags": {"has_parallax_occlusion_mapping": name == "decal", "has_decal": name == "decal"},
            planning.SIDECAR_FIELD: {"variant_key": key, "values": {}, "textures": {}}})
    for sidecar in {SIDECAR, wing_sidecar}:
        write_json(root / sidecar, {"source_material_path": sidecar.replace(".materials.json", ".mtl"),
                                    "submaterials": submaterials})
    parts = [{"entity_name": name, "mesh_asset": "Data/synthetic.blend", "material_sidecar": sidecar,
              "palette_id": palette} for name, sidecar, palette in (
                  ("hull", SIDECAR, "synthetic-a"), ("wing", wing_sidecar, "synthetic-b"))]
    scene = root / "Packages/synthetic/scene.json"
    write_json(scene, {"package_rule": {"package_dir": "Packages/synthetic"},
                       "root_entity": parts[0], "children": parts[1:]})
    write_json(scene.with_name("palettes.json"), {"palettes": [
        {"id": f"synthetic-{name}", "primary": color} for name, color in PALETTES.items()]})
    write_json(scene.with_name("liveries.json"), {"liveries": [
        {"id": "exterior", "palette_id": "synthetic-a", "material_sidecars": [SIDECAR]}]})
    return scene


def color(material: bpy.types.Material) -> str:
    """The name of the palette whose primary colour ``material`` reads."""
    group = next(node.node_tree for node in value_nodes(material)
                 if node.bl_idname == "ShaderNodeGroup" and node.node_tree.name.startswith("StarBreaker Palette "))
    value = next(node.outputs[0].default_value for node in group.nodes
                 if node.bl_idname == "ShaderNodeRGB" and node.label == "Primary")
    return next(name for name, rgb in PALETTES.items() if list(value)[:3] == rgb)


def colors(package_root: bpy.types.Object) -> list[str]:
    """The palette name of each slot's material."""
    return sorted(color(slot.material) for obj in package_root.children_recursive if obj.type == "MESH"
                  for slot in obj.material_slots)


def part(package_root: bpy.types.Object, palette: str) -> bpy.types.Object:
    return next(obj for obj in package_root.children_recursive
                if obj.type == "MESH" and obj.get(PROP_PALETTE_ID) == f"synthetic-{palette}")


def add_projected_decal(receiver: bpy.types.Object, slot: int = 0) -> bpy.types.Object:
    """The mesh and the material copy that ``apply_projected_decals`` gives a receiver."""
    mesh = receiver.data.copy()
    mesh.materials.clear()
    projector = SimpleNamespace(key="synthetic-projector", empty=SimpleNamespace(name="projector"))
    mesh.materials.append(_decal_material(receiver.material_slots[slot].material, projector, ensure_projected_decal_chain_group()))
    return decal_object(mesh, receiver, "synthetic-projector")


def foreign_host_steps(root_path: Path) -> dict[str, list]:
    """The palettes of the hull, the wing's own surface, the wing's relief decal on the hull
    (a copy of the hull's material) and a projected decal on that relief decal."""
    scene = fixture(root_path, wing_sidecar="Data/wing.materials.json")
    bpy.ops.wm.read_homefile(app_template="")
    package = PackageBundle.load(scene)
    root = PackageImporter(bpy.context, package).import_scene()
    hull, wing = part(root, "a"), part(root, "b")
    importer = PackageImporter(bpy.context, package, package_root=root, create_template_collection=False)
    # The real copy and its records, without the relief nodes: the synthetic decal has none.
    importer._cut_relief_decal_at_hull_edge = lambda clone: None
    build, binding.build_relief_pom_host_material = binding.build_relief_pom_host_material, lambda clone, decal: True
    try:
        clone = binding.ensure_relief_pom_host_clone(
            importer, wing.material_slots[1].material, hull.material_slots[0].material)
    finally:
        binding.build_relief_pom_host_material = build
    wing.data = wing.data.copy()
    wing.data.materials.append(clone)
    slot = len(wing.data.materials) - 1
    projected = add_projected_decal(wing, slot)
    steps = {}

    def record(step: str) -> None:
        steps[step] = [color(material) for material in (
            hull.material_slots[0].material, wing.material_slots[0].material,
            wing.material_slots[slot].material, projected.material_slots[0].material)]

    record("import")
    for step, name in (("authored again", "a"), ("paint c", "c"), ("authored after c", "a")):
        package_ops.apply_paint_to_package_root(bpy.context, root, f"synthetic-{name}")
        record(step)
    # A refresh under a paint gives the hull another material, and the binder copies that one.
    # The parts do not overlap here, so the binder finds no face: the probe records the host.
    bpy.data.objects.remove(projected)
    package_ops.apply_paint_to_package_root(bpy.context, root, "synthetic-c")
    package_ops.refresh_materials_for_package_root(bpy.context, root, target_objects=[hull])
    clone[PROP_DECAL_HOST_MATERIAL_NAME] = hull.material_slots[0].material.name
    for _ in range(2):  # the second time, the copy must know the hull's material of the first
        package_ops.apply_paint_to_package_root(bpy.context, root, "synthetic-a")
    steps["authored after refresh"] = [color(hull.material_slots[0].material), color(clone)]
    steps["host after refresh"] = [clone[PROP_DECAL_HOST_MATERIAL_NAME] == hull.material_slots[0].material.name]
    return steps


def main(result: Path) -> None:
    scene = fixture(result.parent / "fixture")
    bpy.ops.wm.read_homefile(app_template="")
    register()
    root = PackageImporter(bpy.context, PackageBundle.load(scene)).import_scene()
    add_projected_decal(part(root, "a"))
    steps = {"import": colors(root)}

    def paint(step: str, name: str) -> None:
        package_ops.apply_paint_to_package_root(bpy.context, root, f"synthetic-{name}")
        steps[step] = colors(root)

    paint("paint c", "c")
    paint("authored after c", "a")
    materials = len(bpy.data.materials)
    paint("paint c again", "c")
    paint("paint d", "d")
    paint("back to c", "c")
    paint("authored after c, d, c", "a")
    materials = [materials, len(bpy.data.materials)]
    paint("paint d", "d")
    # The refresh removes the projected decal: this package has no projector record for it.
    package_ops.refresh_materials_for_package_root(bpy.context, root)
    steps["refresh under d"] = colors(root)
    paint("authored after refresh", "a")
    clones = sum("__host_" in slot.material.name for obj in root.children_recursive for slot in obj.material_slots)
    write_json(result, {"blender": bpy.app.version_string, "steps": steps, "clones": clones,
                        "materials": materials, "foreign_host": foreign_host_steps(result.parent / "foreign")})


if __name__ == "__main__":
    main(Path(sys.argv[sys.argv.index("--") + 1]))
