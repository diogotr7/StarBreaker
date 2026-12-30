"""The shared glow slider and an appended package, in Blender (WOR-3847).

``blender -b --factory-startup --python-exit-code 1 --python shared_glow_and_append_blender_probe.py -- <folder>``

Glow: the synthetic ship of ``probe_package.py``, with two glow slots and no paint table. The slider goes up and
down, and the file is saved and opened between the steps. Append: a file is appended to a scene that has the same shared groups.
``<folder>/result.json`` gets what was found. Nothing is rendered. All data is synthetic.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import probe_package as ship  # noqa: E402
import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime.importer.emission_gate import GATE_LABEL  # noqa: E402
from starbreaker_addon.runtime.importer.shared_groups import merge_double_groups  # noqa: E402
from starbreaker_addon.runtime.package_passes import complete_package  # noqa: E402

SLIDER = "starbreaker_shared_glow_strength"
SHARED, CULL = "SB To Principled Standard", "StarBreaker Runtime Backface Cull"


def group(name: str, stamp: dict, nodes: tuple[str, ...] = ()) -> bpy.types.NodeTree:
    tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
    for key, value in stamp.items():
        tree[key] = value
    for node in nodes:
        tree.nodes.new(node)
    return tree


def add_glow_node(material) -> None:
    """A group node with the input that the slider sets, as the materials of the game's glow decals have, and the gate."""
    tree = bpy.data.node_groups.get("Probe Glow")
    if tree is None:
        tree = group("Probe Glow", {})
        tree.interface.new_socket(name="Emission Strength", in_out="INPUT", socket_type="NodeSocketFloat")
    node = material.node_tree.nodes.new("ShaderNodeGroup")
    node.node_tree, node.name = tree, "probe glow"
    node.inputs["Emission Strength"].default_value = 400.0 * 0.1 * 0.1  # the authored Glow of a translated material
    material.node_tree.nodes.new("ShaderNodeMath").label = GATE_LABEL


def glow_state() -> dict:
    root, mesh = ship.package()
    return {
        "slots": [slot.material.name for slot in mesh.material_slots],
        "glow": [round(slot.material.node_tree.nodes["probe glow"].inputs["Emission Strength"].default_value, 3)
                 for slot in mesh.material_slots],
        "sampling": [slot.material.cycles.emission_sampling for slot in mesh.material_slots],
        "copies": sorted(m.name for m in bpy.data.materials if "__shared_glow" in m.name),
    }


def glow(folder: Path) -> dict:
    scene_path = ship.export(folder / "export")
    sidecar = scene_path.parents[2] / "Data/ship.materials.json"
    data = json.loads(sidecar.read_text(encoding="utf-8"))
    for record in data["submaterials"]:
        record["authored_attributes"] = [{"name": "Glow", "value": "0.1"}]
    ship.write_json(sidecar, data)
    starbreaker_addon.register()
    root, mesh = ship.ship(scene_path)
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
            root = ship.package()[0]
            root[ship.READY] = ship.ready_mark(("shared_glow",), lighting_mode="GAME_MATCH")  # so the pass runs
            assert "shared_glow" in complete_package(bpy.context, root)
        return glow_state()

    def slide(value: float) -> dict:
        bpy.context.view_layer.objects.active = ship.package()[0]
        setattr(bpy.context.scene, SLIDER, value)  # runs the update of the slider in the panel
        return glow_state()

    return {"fresh": reopened(), "up": slide(2.0), "up_reopened": reopened(), "higher": slide(3.0),
            "down": slide(0.0), "down_reopened": reopened(), "up_again": slide(2.0)}


def texture(path: Path) -> bpy.types.Image:
    """The image of a new 4 x 4 file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    image = bpy.data.images.new("made", 4, 4)
    image.filepath_raw, image.file_format = str(path), "PNG"
    image.save()
    bpy.data.images.remove(image)
    return bpy.data.images.load(str(path))


def mip_group(image) -> bpy.types.NodeTree:
    """The mip group of an image as the exporter writes it, with one level."""
    tree = next((g for g in bpy.data.node_groups if g.get("starbreaker_mip_source") == image.name), None)
    if tree is None:
        size = list(image.size)
        tree = group(f"SB Mip {image.name}", {
            "starbreaker_mip_source": image.name, "starbreaker_mip_size": size, "starbreaker_mip_version": 1})
        level = bpy.data.images.new(f"{image.name} mip1", 2, 2)
        level.pack()
        level["starbreaker_mip_source"], level["starbreaker_mip_level"], level["starbreaker_mip_size"] = image.name, 1, size
        for picture in (image, level):
            tree.nodes.new("ShaderNodeTexImage").image = picture
    return tree


def level_0(tree) -> str:
    """The file that a mip or relief group reads."""
    for node in tree.nodes:
        if node.bl_idname == "ShaderNodeTexImage" and node.image.filepath:
            return node.image.filepath.replace("\\", "/")
        if node.bl_idname == "ShaderNodeGroup" and level_0(node.node_tree):
            return level_0(node.node_tree)
    return ""


def append_textures(folder: Path) -> dict:
    """Mip and relief groups of two exports. ``shared`` is one texture in both. ``own`` has one file name in
    two folders. The scene also has the ``own`` texture of the appended file, after its own one: that image and
    its groups have a Blender suffix in the scene and none in the appended file."""
    def fill(package: str, folders: tuple[str, ...]) -> None:
        material = bpy.data.materials.new(package)
        if material.node_tree is None:
            material.use_nodes = True
        for name in folders:
            image = texture(folder / package / "Data" / name / "panel_displ.png")
            mip = mip_group(image)
            outer = group(f"SB Reads {name}", {"starbreaker_graph_emitter_version": 7})
            outer.nodes.new("ShaderNodeGroup").node_tree = mip
            # As an older add-on made it (removed in WOR-3992): a saved file can still have one.
            relief = group(f"StarBreaker POM [{image.name}] [REPEAT]",
                           {"starbreaker_pom_sampler_signature": f"{image.name}|REPEAT"})
            relief.nodes.new("ShaderNodeTexImage").image = image
            for kind, tree in (("mip", mip), ("outer", outer), ("relief", relief)):
                node = material.node_tree.nodes.new("ShaderNodeGroup")
                node.node_tree, node.name = tree, f"{kind} {name}"
        # The last file again, for values that are no colour: an image and a mip group of its own.
        stored = bpy.data.images.load(image.filepath)
        stored.colorspace_settings.name = "Non-Color"
        node = material.node_tree.nodes.new("ShaderNodeGroup")
        node.node_tree, node.name = mip_group(stored), "stored"
        material.use_fake_user = True

    def reads(package: str) -> dict:
        nodes = bpy.data.materials[package].node_tree.nodes
        return {node.name: [node.node_tree.name, level_0(node.node_tree).split("/Data/")[-1]]
                for node in nodes if node.bl_idname == "ShaderNodeGroup"}

    path = str(folder / "textures.blend")
    bpy.ops.wm.read_homefile(app_template="")
    fill("two", ("ship_two", "shared", "ship_three"))
    bpy.ops.wm.save_as_mainfile(filepath=path)
    bpy.ops.wm.read_homefile(app_template="")
    fill("one", ("ship_one", "shared", "ship_two"))
    with bpy.data.libraries.load(path, link=False) as (_src, dst):
        dst.materials = ["two"]
    before = reads("two")
    removed = merge_double_groups()
    return {"before": before, "removed": removed, "again": merge_double_groups(), "one": reads("one"), "two": reads("two")}


def append(folder: Path) -> dict:
    """The groups of the scene and of the appended file; each name says what must happen to the double."""
    def fill(material_name: str) -> None:
        inner = group("Inner", {})
        shared = group(SHARED, {"starbreaker_graph_emitter_version": 7})
        shared.nodes.new("ShaderNodeGroup").node_tree = inner
        cull = group(CULL, {"starbreaker_runtime_built_signature": "backface_cull_v3"}, ("ShaderNodeMath",))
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

    path = str(folder / "appended.blend")
    bpy.ops.wm.read_homefile(app_template="")
    fill("appended")
    bpy.ops.wm.save_as_mainfile(filepath=path)
    bpy.ops.wm.read_homefile(app_template="")
    fill("scene")
    with bpy.data.libraries.load(path, link=False) as (_src, dst):
        dst.objects = ["appended"]
    material = bpy.data.materials["appended"]
    before = sorted(g.name for g in bpy.data.node_groups)
    removed = merge_double_groups()
    return {"before": before, "removed": removed, "groups": sorted(g.name for g in bpy.data.node_groups),
            "again": merge_double_groups(),
            "appended_uses": [n.node_tree.name for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeGroup"]}


if __name__ == "__main__":
    out = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
    report = {"blender": bpy.app.version_string, "append": append(out), "textures": append_textures(out), "glow": glow(out)}
    (out / "result.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
