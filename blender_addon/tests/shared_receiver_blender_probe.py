"""Glow and wear in projected decals, whose nodes are in one group for each material (WOR-4034).

``blender -b --factory-startup --python-exit-code 1 --python shared_receiver_blender_probe.py -- <folder>``

A unittest of its own. ``Hull`` has two projected decals on a synthetic package, with the shared group as the
exporter makes it (``shared_receiver.rs``). The stage group of ``Hull`` has the glow and the wear input.
``test_shared_receiver_blender.py`` runs this file.
"""
from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]
import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime import package_ops, package_settings, parallax  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PARALLAX_DEPTH_INPUTS, PROP_DECAL_RECEIVER, PROP_PACKAGE_ROOT, SCENE_TRANSLATED_PARALLAX_PROP,
)
from starbreaker_addon.runtime.importer.shared_groups import load_shared, merge_double_groups  # noqa: E402
from starbreaker_addon.runtime.receiver_groups import ReceiverOwners, value_nodes  # noqa: E402

FOLDER = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
GLOW, WEAR = "starbreaker_shared_glow_strength", "starbreaker_wear_strength"
OWN = 4.0
RECORD = {"submaterial_name": "hull", "shader_family": "MeshDecal", "authored_attributes": [{"name": "Glow", "value": "0.1"}],
          "texture_slots": [{"slot": "TexSlot1", "export_path": "Data/textures/glows/strip.png"}]}


def lit(strength: float) -> float:
    return round(400.0 * (0.1 + strength) ** 2, 3)


def stage_group():
    tree = bpy.data.node_groups.new("SB Probe", "ShaderNodeTree")
    for name in ("Emission Strength", "Instance Wear"):
        tree.interface.new_socket(name=name, in_out="INPUT", socket_type="NodeSocketFloat")
    tree.interface.new_socket(name="Value", in_out="OUTPUT", socket_type="NodeSocketFloat")
    return tree


def lighting_group():
    tree = bpy.data.node_groups.get("SB Probe Lighting")
    if tree is None:
        tree = bpy.data.node_groups.new("SB Probe Lighting", "ShaderNodeTree")
        tree.interface.new_socket(name="Smoothness", in_out="INPUT", socket_type="NodeSocketFloat")
        tree.interface.new_socket(name="BSDF", in_out="OUTPUT", socket_type="NodeSocketShader")
    return tree


def receiver(name: str, stage):
    material = bpy.data.materials.new(name)
    if material.node_tree is None:
        material.use_nodes = True
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    lighting, values = nodes.new("ShaderNodeGroup"), nodes.new("ShaderNodeGroup")
    lighting.node_tree, values.node_tree = lighting_group(), stage
    values.inputs["Emission Strength"].default_value = OWN
    links.new(values.outputs[0], lighting.inputs["Smoothness"])
    links.new(lighting.outputs[0], nodes.new("ShaderNodeOutputMaterial").inputs["Surface"])
    material["starbreaker_submaterial_json"] = json.dumps(RECORD)
    material["starbreaker_material_source"] = "translated"
    material["starbreaker_translated_wear"] = 0.0
    return material


def decals(material, *projectors: str) -> list:
    """The materials of the decals on ``material``: its values come from one group that all of them share."""
    group = bpy.data.node_groups.new(f"SB Receiver {material.name}", "ShaderNodeTree")
    group[PROP_DECAL_RECEIVER] = material.name
    group.interface.new_socket(name="Smoothness", in_out="OUTPUT", socket_type="NodeSocketFloat")
    source = next(node for node in material.node_tree.nodes if "Instance Wear" in node.inputs)
    stage = group.nodes.new("ShaderNodeGroup")
    stage.node_tree = source.node_tree
    for socket in source.inputs:
        stage.inputs[socket.name].default_value = socket.default_value
    group.links.new(stage.outputs[0], group.nodes.new("NodeGroupOutput").inputs[0])
    made = []
    for projector in projectors:
        copy = material.copy()
        copy.name = f"{material.name} + {projector}"
        nodes = copy.node_tree.nodes
        nodes.remove(next(node for node in nodes if "Instance Wear" in node.inputs))
        shared = nodes.new("ShaderNodeGroup")
        shared.node_tree, shared.label = group, "Receiver"
        lighting = next(node for node in nodes if "Smoothness" in node.inputs)
        copy.node_tree.links.new(shared.outputs[0], lighting.inputs["Smoothness"])
        made.append(copy)
    return made


def values(obj) -> tuple[float, float]:
    """The glow and the wear that the material of ``obj`` shows."""
    found = [node for node in value_nodes(obj.material_slots[0].material) if "Instance Wear" in node.inputs]
    assert len(found) == 1, found
    return tuple(round(found[0].inputs[name].default_value, 3) for name in ("Emission Strength", "Instance Wear"))


def groups() -> list[str]:
    return sorted(tree.name for tree in bpy.data.node_groups if tree.get(PROP_DECAL_RECEIVER))


class SharedReceiverTests(unittest.TestCase):
    def setUp(self) -> None:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        try:
            starbreaker_addon.unregister()
        except Exception:  # noqa: BLE001 - not registered in the first test
            pass
        starbreaker_addon.register()
        self.hull = receiver("Hull", stage_group())
        self.decals = decals(self.hull, "one", "two")
        self.root, (self.part, self.one, self.two) = self.package(self.hull, *self.decals)

    def package(self, *materials):
        root = bpy.data.objects.new("StarBreaker probe", None)
        root[PROP_PACKAGE_ROOT] = True
        root["starbreaker_paint_registry"] = {}  # a package with a paint table
        bpy.context.scene.collection.objects.link(root)
        objects = []
        for material in materials:
            obj = bpy.data.objects.new(material.name, bpy.data.meshes.new(material.name))
            obj.data.materials.append(material)
            obj.parent = root
            bpy.context.scene.collection.objects.link(obj)
            objects.append(obj)
        return root, objects

    def shown(self) -> list:
        return [values(obj) for obj in (self.part, self.one, self.two)]

    def glow(self, strength: float, root=None) -> None:
        root = root or self.root
        root[GLOW] = strength
        package_settings.sync_glow(root)

    def wear(self, wear: float, root=None) -> None:
        root = root or self.root
        root[WEAR] = wear
        package_settings.sync_wear(root)

    def test_the_decals_share_one_group_also_in_a_saved_file(self) -> None:
        path = str(FOLDER / "shared.blend")
        bpy.ops.wm.save_as_mainfile(filepath=path)
        bpy.ops.wm.open_mainfile(filepath=path)
        self.assertEqual(groups(), ["SB Receiver Hull"])
        for name in ("Hull", "Hull + one", "Hull + two"):
            self.assertEqual(values(bpy.data.objects[name]), (OWN, 0.0))

    def test_wear_reaches_a_decal(self) -> None:
        for wear in (0.5, 0.0):
            self.wear(wear)
            self.assertEqual(self.shown(), [(OWN, wear)] * 3)
        self.assertEqual((groups(), self.one.material_slots[0].material), (["SB Receiver Hull"], self.decals[0]))

    def test_glow_reaches_a_decal_and_not_its_original(self) -> None:
        self.glow(2.0)
        self.assertEqual(self.shown(), [(lit(2.0), 0.0)] * 3)
        self.assertEqual(groups(), ["SB Receiver Hull", "SB Receiver Hull.001"], "the two glow copies share one")
        self.one.material_slots[0].material, copy = self.decals[0], self.one.material_slots[0].material
        self.assertEqual(self.shown(), [(lit(2.0), 0.0), (OWN, 0.0), (lit(2.0), 0.0)])
        self.one.material_slots[0].material = copy
        self.wear(0.5)
        self.assertEqual(self.shown(), [(lit(2.0), 0.5)] * 3)
        self.glow(0.0)
        self.assertEqual(self.shown(), [(OWN, 0.5)] * 3)
        self.assertEqual(groups(), ["SB Receiver Hull"])

    def test_the_wear_and_the_glow_of_one_ship_stay_on_it(self) -> None:
        """A duplicate shows the same materials. One that lost a decal must not change the group of the other."""
        other, (part, one) = self.package(self.hull, self.decals[0])
        self.wear(0.25)
        self.assertEqual((self.shown(), [values(part), values(one)]), ([(OWN, 0.25)] * 3, [(OWN, 0.0)] * 2))
        self.wear(0.75, other)
        self.glow(1.0)
        self.assertEqual((self.shown(), [values(part), values(one)]), ([(lit(1.0), 0.25)] * 3, [(OWN, 0.75)] * 2))
        for obj, twin in ((part, self.part), (one, self.one)):  # a duplicate that is made with the glow on
            obj.data = twin.data
            obj.material_slots[0].material = twin.material_slots[0].material
        self.glow(3.0)
        self.assertEqual((self.shown(), [values(part), values(one)]), ([(lit(3.0), 0.25)] * 3, [(lit(1.0), 0.25)] * 2))

    def test_the_glow_copies_of_a_package_with_no_paint_table(self) -> None:
        cache, owners = {}, ReceiverOwners()
        shared = [package_ops._material_for_shared_glow_slot(decal, cache, owners) for decal in self.decals]
        engine = package_ops._material_for_engine_glow_slot(self.decals[0], "ship", 0, {}, ReceiverOwners())
        self.assertTrue(package_settings.write_input(shared[0], "Emission Strength", 9.0))
        self.assertTrue(package_ops._write_engine_glow_strength(engine, 7.0))
        for obj, material in ((self.part, shared[0]), (self.one, shared[1]), (self.two, engine)):
            obj.material_slots[0].material = material
        self.assertEqual(self.shown(), [(9.0, 0.0), (9.0, 0.0), (7.0, 0.0)])
        self.part.material_slots[0].material = self.decals[0]
        self.assertEqual(values(self.part), (OWN, 0.0))

    def test_two_receiver_groups_are_not_merged(self) -> None:
        """They can differ only in the value of a socket, which the merge does not compare."""
        twin = receiver("Hull", bpy.data.node_groups["SB Probe"])  # Hull.001
        decal, = decals(twin, "three")
        self.assertEqual(groups(), ["SB Receiver Hull", "SB Receiver Hull.001"])
        for tree in bpy.data.node_groups:
            if tree.get(PROP_DECAL_RECEIVER):
                tree[PROP_DECAL_RECEIVER] = "Hull"  # as after an append of the same ship
        merge_double_groups()
        self.assertEqual(groups(), ["SB Receiver Hull", "SB Receiver Hull.001"])
        self.assertNotEqual({n.node_tree for n in decal.node_tree.nodes if n.label == "Receiver"},
                            {n.node_tree for n in self.decals[0].node_tree.nodes if n.label == "Receiver"})

    def test_a_load_keeps_the_receiver_groups_apart(self) -> None:
        """``load_shared`` uses a group again by its name without .001, and does not compare the values."""
        twin = receiver("Hull", bpy.data.node_groups["SB Probe"])  # Hull.001
        decal, = decals(twin, "three")
        self.assertTrue(package_settings.write_input(decal, "Emission Strength", 9.0))
        names = [self.decals[0].name, self.decals[1].name, decal.name]
        path = str(FOLDER / "paint.blend")
        bpy.data.libraries.write(path, {*self.decals, decal})
        bpy.ops.wm.read_factory_settings(use_empty=True)
        loaded = load_shared({path: names})
        shown = [next(node.inputs["Emission Strength"].default_value for node in value_nodes(loaded[name])
                      if "Instance Wear" in node.inputs) for name in names]
        self.assertEqual(shown, [OWN, OWN, 9.0])
        self.assertEqual(groups(), ["SB Receiver Hull", "SB Receiver Hull.001"])

    def test_parallax_reaches_the_decals(self) -> None:
        name = PARALLAX_DEPTH_INPUTS[0]
        bpy.data.node_groups["SB Probe"].interface.new_socket(name=name, in_out="INPUT", socket_type="NodeSocketFloat")
        materials = [self.hull, *self.decals]

        def depths() -> list[float]:
            return [node.inputs[name].default_value for material in materials for node in value_nodes(material) if name in node.inputs]

        for material in materials:
            package_settings.write_input(material, name, 0.5)
        self.assertEqual(depths(), [0.5] * 3)
        for is_on, depth in ((False, 0.0), (True, 0.5), (False, 0.0), (True, 0.5)):
            setattr(bpy.context.scene, SCENE_TRANSLATED_PARALLAX_PROP, is_on)
            parallax.sync_parallax(bpy.context.scene)
            self.assertEqual(depths(), [depth] * 3)


if __name__ == "__main__":
    result = unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(SharedReceiverTests))
    (FOLDER / "result.json").write_text(json.dumps({"good": result.wasSuccessful(), "run": result.testsRun}), encoding="utf-8")
