"""Headless Blender probe for lighting type ``hair_lobes`` (run by ``test_translated_hair_lobes.py``).

Usage: ``blender -b --factory-startup --python translated_hair_lobes_blender_probe.py -- <directory>``.

A synthetic package with one plane whose material record names the contract
fixture ``valid/hair_lobes.json``. The probe imports it through the real
importer, refreshes the materials twice, saves the file, opens it again,
registers the add-on, and refreshes again. After each step it writes the
structure of ``SB To Principled Hair_Lobes`` (each Hair BSDF and what feeds its
sockets) and counts the materials and groups. Last, it renders the longitudinal
roughness of each lobe as an emission into one Cycles pixel (no denoising), so
the test compares Blender's value with ``sqrt(2 / (exponent + 2))``.
Writes ``<directory>/result.json``.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
from starbreaker_addon import register, unregister  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import package_ops  # noqa: E402
from starbreaker_addon.runtime import shader_graph_plan as planning  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    MATERIAL_BUILT_TRANSLATED,
    PROP_IMPORTED_SLOT_MAP,
    PROP_MATERIAL_SOURCE,
    PROP_PACKAGE_ROOT,
    PROP_TRANSLATED_CLASS,
)
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import to_principled_name  # noqa: E402

FIXTURE = TESTS.parents[1] / "crates" / "starbreaker-shadergraph" / "tests" / "fixtures" / "contract_v13" / "valid" / "hair_lobes.json"
GROUP = to_principled_name("hair_lobes")


def write_json(path: Path, value: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value), encoding="utf-8")


def fixture(root: Path) -> Path:
    """A package with one synthetic plane and the hair_lobes graph."""
    bpy.ops.wm.read_homefile(app_template="")
    bpy.ops.mesh.primitive_plane_add()
    plane = bpy.context.object
    plane.name = "synthetic hair"
    plane.data[PROP_IMPORTED_SLOT_MAP] = "[0]"
    plane.data.materials.append(bpy.data.materials.new("synthetic:hair"))
    mesh = root / "Data/synthetic.blend"
    mesh.parent.mkdir(parents=True, exist_ok=True)
    bpy.data.libraries.write(str(mesh), {plane})
    document = json.loads(FIXTURE.read_text(encoding="utf-8"))
    key = document["variant_key"]
    write_json(root / planning.graph_relative_path(key), document)
    record = {"index": 0, "submaterial_name": "hair", "shader_family": "Hair", "activation_state": "active",
              planning.SIDECAR_FIELD: {"variant_key": key, "values": {}, "textures": {}}}
    sidecar = "Data/hair.materials.json"
    write_json(root / sidecar, {"source_material_path": "Data/hair.mtl", "submaterials": [record]})
    instance = {"entity_name": "hair", "mesh_asset": "Data/synthetic.blend", "material_sidecar": sidecar}
    scene = root / "Packages/synthetic/scene.json"
    write_json(scene, {"package_rule": {"package_dir": "Packages/synthetic"}, "root_entity": instance, "children": []})
    write_json(scene.with_name("palettes.json"), {"palettes": []})
    write_json(scene.with_name("liveries.json"), {"liveries": []})
    return scene


def package_root() -> bpy.types.Object:
    return next(obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT))


def materials(root: bpy.types.Object) -> list:
    return [slot.material for obj in [root, *root.children_recursive] if obj.type == "MESH"
            for slot in obj.material_slots if slot.material]


def feed(socket) -> str | None:
    """The name of the group input that feeds ``socket`` (directly), else ``None``."""
    if not socket.is_linked:
        return None
    source = socket.links[0].from_socket
    return source.name if source.node.bl_idname == "NodeGroupInput" else source.node.bl_idname


def emission_feed(emission) -> dict:
    """The emission colour's gate (WOR-1973: a node between the group input and the Emission) and its source."""
    gate = emission.inputs["Color"].links[0].from_node
    return {"gate": gate.label, "source": feed(gate.inputs[0])}


def structure(tree) -> dict:
    lobes = []
    for node in tree.nodes:
        if node.bl_idname != "ShaderNodeBsdfHair":
            continue
        chain, socket = [], node.inputs["RoughnessU"]
        while socket.is_linked and socket.links[0].from_node.bl_idname == "ShaderNodeMath":
            math_node = socket.links[0].from_node
            chain.append(math_node.operation)
            socket = next(s for s in math_node.inputs if s.is_linked)
        lobes.append({
            "component": node.component,
            "offset": node.inputs["Offset"].default_value if not node.inputs["Offset"].is_linked else None,
            "roughness_v": node.inputs["RoughnessV"].default_value if not node.inputs["RoughnessV"].is_linked else None,
            "roughness_u_chain": chain,
            "exponent": feed(socket),
            "tangent": feed(node.inputs["Tangent"]),
            "colour": feed(node.inputs["Color"]),
        })
    diffuse = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfDiffuse")
    behind = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfTransparent" and n.inputs["Color"].is_linked)
    emission = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeEmission")
    return {
        "lobes": sorted(lobes, key=lambda lobe: lobe["tangent"] or ""),
        "diffuse": {name: feed(diffuse.inputs[name]) for name in ("Color", "Normal")},
        "behind": feed(behind.inputs["Color"]),
        "emission": emission_feed(emission),
        "nodes": sorted(n.bl_idname for n in tree.nodes),
    }


def snapshot(stage: str) -> dict:
    root = package_root()
    mats = materials(root)
    assert all(m.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_TRANSLATED for m in mats), (stage, [m.get(PROP_MATERIAL_SOURCE) for m in mats])
    lighting = [n for m in mats for n in m.node_tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree.name.startswith("SB To Principled")]
    assert len(lighting) == 1, (stage, len(lighting))
    group = lighting[0].node_tree
    assert group.name == GROUP, group.name
    return {
        "stage": stage,
        "materials": len({m.name for m in mats}),
        "lighting_groups": len([g for g in bpy.data.node_groups if g.name.startswith(GROUP)]),
        "provenance": mats[0].get(PROP_TRANSLATED_CLASS),
        "label": lighting[0].label,
        "material_nodes": sorted(n.bl_idname for n in mats[0].node_tree.nodes),
        "structure": structure(group),
    }


def render_roughness(directory: Path) -> tuple[list[float], list[float]]:
    """Each lobe's RoughnessU source, rendered as an emission in one pixel."""
    root = package_root()
    material = materials(root)[0]
    lighting = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree.name == GROUP)
    exponents = [lighting.inputs["Hair Exponent"].default_value, lighting.inputs["Hair Exponent Secondary"].default_value]
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 1
    scene.cycles.use_denoising = False
    scene.render.resolution_x = scene.render.resolution_y = 1
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_depth = "32"
    for obj in list(bpy.data.objects):
        obj.hide_render = True
    bpy.ops.mesh.primitive_plane_add(size=2)
    plane = bpy.context.object
    camera = bpy.data.objects.new("probe camera", bpy.data.cameras.new("probe camera"))
    camera.location = (0.0, 0.0, 3.0)
    camera.data.type, camera.data.ortho_scale = "ORTHO", 0.5
    scene.collection.objects.link(camera)
    scene.camera = camera
    values = []
    for tangent in ("Hair Tangent", "Hair Tangent Secondary"):
        copy = lighting.node_tree.copy()
        lobe = next(n for n in copy.nodes if n.bl_idname == "ShaderNodeBsdfHair" and feed(n.inputs["Tangent"]) == tangent)
        emission = copy.nodes.new("ShaderNodeEmission")
        emission.inputs["Strength"].default_value = 1.0
        copy.links.new(lobe.inputs["RoughnessU"].links[0].from_socket, emission.inputs["Color"])
        output = next(n for n in copy.nodes if n.bl_idname == "NodeGroupOutput")
        copy.links.new(emission.outputs[0], output.inputs[0])
        probe = bpy.data.materials.new(f"probe {tangent}")
        tree = probe.node_tree
        tree.nodes.clear()
        group = tree.nodes.new("ShaderNodeGroup")
        group.node_tree = copy
        for socket in lighting.inputs:
            if not socket.is_linked and hasattr(socket, "default_value"):
                group.inputs[socket.name].default_value = socket.default_value
        tree.links.new(group.outputs[0], tree.nodes.new("ShaderNodeOutputMaterial").inputs[0])
        plane.data.materials.clear()
        plane.data.materials.append(probe)
        scene.render.filepath = str(directory / f"roughness {len(values)}.exr")
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(scene.render.filepath, check_existing=False)
        values.append(image.pixels[0])
        bpy.data.images.remove(image)
    return exponents, values


def main(out: Path) -> None:
    scene_path = fixture(out / "fixture")
    bpy.ops.wm.read_homefile(app_template="")
    cube = bpy.data.objects.get("Cube")
    if cube is not None:
        bpy.data.objects.remove(cube, do_unlink=True)
    register()
    root = PackageImporter(bpy.context, PackageBundle.load(scene_path)).import_scene()
    stages = [snapshot("import")]
    for repeat in range(2):
        package_ops.refresh_materials_for_package_root(bpy.context, root)
        stages.append(snapshot(f"refresh {repeat + 1}"))
    saved = out / "saved.blend"
    bpy.ops.wm.save_as_mainfile(filepath=str(saved))
    # As a new session: the file opens with the add-on off, then the add-on registers
    # (blender_addon/AGENTS.md, headless validation).
    unregister()
    bpy.ops.wm.open_mainfile(filepath=str(saved))
    register()
    stages.append(snapshot("reopen"))
    package_ops.refresh_materials_for_package_root(bpy.context, package_root())
    stages.append(snapshot("reopen refresh"))
    exponents, roughness = render_roughness(out)
    write_json(out / "result.json", {"blender": bpy.app.version_string, "stages": stages,
                                     "exponents": exponents, "roughness_u": roughness})


if __name__ == "__main__":
    main(Path(sys.argv[sys.argv.index("--") + 1]))
