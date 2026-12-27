"""``runtime/holo_volume_utils``: which bindings get a Sphere3D card, its frame and its quad (WOR-2208)."""

from __future__ import annotations

import importlib.util
import math
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

_PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon" / "runtime" / "holo_volume_utils.py"
_SPEC = importlib.util.spec_from_file_location("sb_holo_volume_utils", _PATH)
hvu = importlib.util.module_from_spec(_SPEC)
sys.modules[_SPEC.name] = hvu
_SPEC.loader.exec_module(hvu)

# Synthetic values in the shape of the contract row, not copied from any one item.
_HOLO = {"frame_type": "Sphere3D", "radius": 0.2, "orientation_deg": [-90.0, 0.0, 180.0], "position": [0.0, 0.0, 0.5]}


def _binding(**overrides):
    binding = {"helper_name": "Helper_A", "generated_image_path": "Data/UI/x.png", "holo_volume": dict(_HOLO)}
    binding.update(overrides)
    return binding


def _apply(frame, point):
    return [sum(frame[row][col] * value for col, value in enumerate((*point, 1.0))) for row in range(3)]


class Sphere3DBindingsTests(unittest.TestCase):
    def test_takes_only_complete_sphere3d_bindings(self):
        record = SimpleNamespace(entity_name="item", ui_bindings=[
            _binding(),
            _binding(holo_volume=None),
            _binding(holo_volume={**_HOLO, "frame_type": "Ellipse2DRTT"}),
            _binding(generated_image_path=None),
            _binding(helper_name=None),
            _binding(holo_volume={**_HOLO, "radius": None}),
        ])
        self.assertEqual(hvu.sphere3d_bindings([record]), [("item", record.ui_bindings[0])])

    def test_record_without_bindings(self):
        self.assertEqual(hvu.sphere3d_bindings([SimpleNamespace(entity_name="x", ui_bindings=[])]), [])


class CardFrameTests(unittest.TestCase):
    def test_rotation_is_z_y_x_then_position(self):
        frame = hvu.card_frame(_HOLO)
        # Rx(-90) takes +Y to -Z, then Rz(180) keeps Z; then + position.
        for got, want in zip(_apply(frame, (0.0, 1.0, 0.0)), (0.0, 0.0, -0.5)):
            self.assertAlmostEqual(got, want)
        # +X: Rx keeps it, Rz(180) flips it.
        for got, want in zip(_apply(frame, (1.0, 0.0, 0.0)), (-1.0, 0.0, 0.5)):
            self.assertAlmostEqual(got, want)

    def test_order_matters(self):
        frame = hvu.card_frame({"orientation_deg": [90.0, 0.0, 90.0]})
        # +Z: Rx(90) -> -Y, then Rz(90) -> +X. Rx after Rz would give -Y.
        for got, want in zip(_apply(frame, (0.0, 0.0, 1.0)), (1.0, 0.0, 0.0)):
            self.assertAlmostEqual(got, want)

    def test_missing_values_are_identity(self):
        self.assertEqual(hvu.card_frame({}), [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]])


class CardVerticesTests(unittest.TestCase):
    def test_size_from_radius_and_aspect(self):
        corners = hvu.card_vertices(0.2, 2.0)
        xs = [xyz[0] for xyz, _ in corners]
        ys = [xyz[1] for xyz, _ in corners]
        self.assertAlmostEqual(max(xs) - min(xs), 0.4)
        self.assertAlmostEqual(max(ys) - min(ys), 0.2)
        self.assertTrue(all(xyz[2] == 0.0 for xyz, _ in corners))

    def test_canvas_right_on_minus_x_and_top_on_minus_y(self):
        uv = {xyz[:2]: uv for xyz, uv in hvu.card_vertices(1.0, 1.0)}
        self.assertEqual(uv[(-1.0, -1.0)], (1.0, 1.0))  # canvas top right
        self.assertEqual(uv[(1.0, 1.0)], (0.0, 0.0))  # canvas bottom left

    def test_counter_clockwise_about_plus_z(self):
        (a, _), (b, _), (c, _), _ = hvu.card_vertices(1.0, 1.0)
        cross_z = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        self.assertGreater(cross_z, 0.0)


class HelperObjectTests(unittest.TestCase):
    def test_scene_blend_source_empty_name(self):
        self.assertTrue(hvu.is_helper_object("Dash_5_Helper_A", None, "Helper_A"))
        self.assertTrue(hvu.is_helper_object("Dash_5_Helper_A_001", None, "Helper_A"))
        self.assertTrue(hvu.is_helper_object("Dash_5_Helper_A.002", None, "Helper_A"))
        self.assertTrue(hvu.is_helper_object("Helper_A", None, "Helper_A"))

    def test_other_nodes(self):
        self.assertFalse(hvu.is_helper_object("Dash_5_Other_Helper_A_x", None, "Helper_A"))
        self.assertFalse(hvu.is_helper_object("DashHelper_A", None, "Helper_A"))
        self.assertFalse(hvu.is_helper_object("Dash_Helper_A", None, "Helper_A"))

    def test_source_node_name_wins(self):
        self.assertTrue(hvu.is_helper_object("anything", "Helper_A.001", "Helper_A"))
        self.assertFalse(hvu.is_helper_object("Dash_5_Helper_A", "Other", "Helper_A"))


class CardMaterialTests(unittest.TestCase):
    """The card's glow goes through the emission gate: in Game match it lights nothing (WOR-1973)."""

    def setUp(self):
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes
        self.fake_nodes = fake_nodes
        self.bpy = fake_nodes.install(self)
        before = getattr(self.bpy.data, "materials", None)
        self.bpy.data.materials = SimpleNamespace(new=fake_nodes.Material)
        self.addCleanup(lambda: setattr(self.bpy.data, "materials", before))
        from starbreaker_addon.runtime.importer import emission_gate, holo_volumes
        self.gate, self.holo = emission_gate, holo_volumes

    def _strength(self, material, **context):
        emission = next(node for node in material.node_tree.nodes if node.bl_idname == "ShaderNodeEmission")
        socket = emission.inputs["Strength"]
        if not socket.links:
            return socket.default_value
        return self.fake_nodes.evaluate(socket.links[0].from_socket, self.fake_nodes.FakeContext(**context))

    def test_card_material_holds_the_gate(self):
        material = self.holo._card_material("holo_card", image=None)
        # What ``_has_label`` matches, so ``sync_emission_sampling`` reaches this material.
        self.assertTrue(any(node.label == self.gate.GATE_LABEL for node in material.node_tree.nodes))

    def test_card_glow_reaches_camera_rays_only_in_game_match(self):
        material = self.holo._card_material("holo_card", image=None)
        flag = self.gate.SCENE_GAME_MATCH_FLAG_PROP
        self.assertEqual(self._strength(material, ray="camera", scene={flag: 1.0}), 1.0)
        self.assertEqual(self._strength(material, ray="diffuse", scene={flag: 1.0}), 0.0)
        self.assertEqual(self._strength(material, ray="diffuse", scene={flag: 0.0}), 1.0)


if __name__ == "__main__":
    unittest.main()


class CardSubmaterialTests(unittest.TestCase):
    def test_takes_the_only_submaterial(self):
        only = SimpleNamespace(index=0)
        self.assertIs(hvu.card_submaterial(SimpleNamespace(submaterials=[only])), only)

    def test_no_rule_to_pick_one_of_several_or_none(self):
        self.assertIsNone(hvu.card_submaterial(SimpleNamespace(submaterials=[])))
        self.assertIsNone(hvu.card_submaterial(SimpleNamespace(submaterials=[SimpleNamespace(), SimpleNamespace()])))
