"""The shared glow slider and an appended package, in Blender (WOR-3847).

``blender -b --factory-startup --python-exit-code 1 --python shared_glow_and_append_blender_probe.py -- <folder>``

Glow: a synthetic ship with two glow slots is loaded, the slider goes up and down, and the file is saved and
opened between the steps. Append: a file is appended to a scene that has the same shared groups.
``<folder>/result.json`` gets what was found. Nothing is rendered. All data is synthetic.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import material_handoff_blender_probe as handoff  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.manifest import PackageBundle  # noqa: E402
from starbreaker_addon.runtime import package_ops  # noqa: E402
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer.decals import BACKFACE_CULL_GROUP, DecalsMixin  # noqa: E402
from starbreaker_addon.runtime.importer.shared_groups import merge_double_groups  # noqa: E402

SLIDER = "starbreaker_shared_glow_strength"
SHARED = "SB To Principled Standard"


def group(name: str, stamp: dict, nodes: tuple[str, ...] = ()) -> bpy.types.NodeTree:
    tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
    for key, value in stamp.items():
        tree[key] = value
    for node in nodes:
        tree.nodes.new(node)
    return tree


def add_glow_node(material) -> None:
    """A group node with the input that the slider sets, as the materials of the game's glow decals have."""
    tree = bpy.data.node_groups.get("Probe Glow")
    if tree is None:
        tree = group("Probe Glow", {})
        tree.interface.new_socket(name="Emission Strength", in_out="INPUT", socket_type="NodeSocketFloat")
    node = material.node_tree.nodes.new("ShaderNodeGroup")
    node.node_tree, node.name = tree, "probe glow"
    node.inputs["Emission Strength"].default_value = 400.0 * 0.1 * 0.1  # the authored Glow of a translated material


def glow_state() -> dict:
    root, mesh = handoff.package()
    return {
        "slots": [slot.material.name for slot in mesh.material_slots],
        "glow": [round(slot.material.node_tree.nodes["probe glow"].inputs["Emission Strength"].default_value, 3)
                 for slot in mesh.material_slots],
        "sampling": [slot.material.cycles.emission_sampling for slot in mesh.material_slots],
        "copies": sorted(m.name for m in bpy.data.materials if "__shared_glow" in m.name),
    }


def glow(folder: Path) -> dict:
    scene_path = handoff.fixture(folder / "export")
    sidecar = scene_path.parents[2] / "Data/ship.materials.json"
    data = json.loads(sidecar.read_text(encoding="utf-8"))
    for record in data["submaterials"]:
        record["authored_attributes"] = [{"name": "Glow", "value": "0.1"}]
    handoff.write_json(sidecar, data)
    bpy.ops.wm.read_homefile(app_template="")
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    starbreaker_addon.register()
    PackageImporter(bpy.context, PackageBundle.load(scene_path)).import_scene()
    root, mesh = handoff.package()
    root["starbreaker_shared_glow_control"] = json.dumps({"targets": [
        {"material_sidecar": "Data/ship.materials.json", "source_material_index": index} for index in (0, 1)]})
    for slot in mesh.material_slots:
        add_glow_node(slot.material)
    bpy.context.scene.starbreaker_lighting_mode = "GAME_MATCH"  # there a glow has no light sampling
    path = str(scene_path.with_name("scene.blend"))

    def reopened(load: bool = True) -> dict:
        bpy.ops.wm.save_as_mainfile(filepath=path)
        bpy.ops.wm.open_mainfile(filepath=path)
        if load:
            package_ops.refresh_materials_for_package_root(bpy.context, handoff.package()[0], only_unloaded=True)
        return glow_state()

    def slide(value: float) -> dict:
        bpy.context.view_layer.objects.active = handoff.package()[0]
        setattr(bpy.context.scene, SLIDER, value)  # runs the update of the slider in the panel
        return glow_state()

    return {"fresh": reopened(), "up": slide(2.0), "up_reopened": reopened(), "higher": slide(3.0),
            "down": slide(0.0), "down_reopened": reopened(), "up_again": slide(2.0)}


def append(folder: Path) -> dict:
    """The groups of the scene and of the appended file; each name says what must happen to the double."""
    def fill(material_name: str) -> None:
        inner = group("Inner", {})
        shared = group(SHARED, {"starbreaker_graph_emitter_version": 7})
        shared.nodes.new("ShaderNodeGroup").node_tree = inner
        cull = group(BACKFACE_CULL_GROUP, {"starbreaker_runtime_built_signature": "backface_cull_v3"}, ("ShaderNodeMath",))
        outer = group("SB Outer", {"starbreaker_graph_emitter_version": 7})
        outer.nodes.new("ShaderNodeGroup").node_tree = shared
        older = group("SB Other Version", {"starbreaker_graph_emitter_version": 6 if material_name == "scene" else 7})
        box = bpy.data.objects.new("Box", None)
        chain = group("SB Decal Box", {"starbreaker_graph_emitter_version": 1})
        chain.nodes.new("ShaderNodeTexCoord").object = box  # of one package only
        others = []
        for name, path in (("SB One Texture", f"/{material_name}/Data/noise.png"), ("SB Other Texture", f"/Data/{material_name}.png")):
            tree = group(name, {"starbreaker_graph_emitter_version": 7})
            image = bpy.data.images.new(name, 1, 1)
            image.source, image.filepath = "FILE", path
            tree.nodes.new("ShaderNodeTexImage").image = image
            others.append(tree)
        others.append(group("SB_Tint_Decal_Adaptor", {}, ("ShaderNodeMapRange",)))
        users = group("User Group", {}, ("ShaderNodeMath",))
        material = bpy.data.materials.new(material_name)
        if material.node_tree is None:
            material.use_nodes = True
        for tree in (shared, cull, outer, older, chain, *others, users):
            material.node_tree.nodes.new("ShaderNodeGroup").node_tree = tree
        mesh = bpy.data.meshes.new(material_name)
        mesh.materials.append(material)
        for obj in (bpy.data.objects.new(material_name, mesh), box):
            bpy.context.scene.collection.objects.link(obj)

    def backface(material) -> bool:
        DecalsMixin._sync_eevee_backface_shadow_culling(material)
        return material.use_backface_culling_shadow

    path = str(folder / "appended.blend")
    bpy.ops.wm.read_homefile(app_template="")
    fill("appended")
    bpy.ops.wm.save_as_mainfile(filepath=path)
    bpy.ops.wm.read_homefile(app_template="")
    fill("scene")
    with bpy.data.libraries.load(path, link=False) as (_src, dst):
        dst.objects = ["appended"]
    material = bpy.data.materials["appended"]
    before = {"groups": sorted(g.name for g in bpy.data.node_groups), "backface": backface(material)}
    removed = merge_double_groups()
    return {"before": before, "removed": removed, "groups": sorted(g.name for g in bpy.data.node_groups),
            "backface": backface(material), "again": merge_double_groups(),
            "appended_uses": [n.node_tree.name for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeGroup"]}


if __name__ == "__main__":
    out = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
    report = {"blender": bpy.app.version_string, "append": append(out), "glow": glow(out)}
    (out / "result.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
