"""The `character.controls` block of a character's scene.json (bpy-free; WOR-1670).

Names and numbers are synthetic, not game values."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character.face_controls import (  # noqa: E402
    COLOUR,
    FLOAT,
    PATTERN,
    control_label,
    controls_for,
    panel_groups,
    parse_controls,
    signature,
)

HEAD = "Characters/test/head.mtl"
BODY = "Characters/test/body.mtl"


def scene(controls):
    return {"root_entity": {"character": {"controls": controls}}}


TONE = {
    "id": "TestSkin/Tone", "group": "TestSkin", "group_name": "Test skin", "input": "Tone", "type": "colour",
    "value": [0.5, 0.25, 0.125],
    "targets": [{"material": HEAD, "submaterials": [0]}, {"material": BODY, "submaterials": [0, 1]}],
}
AMOUNT = {
    "id": "TestSkin/Amount", "group": "TestSkin", "group_name": "Test skin", "input": "Amount", "type": "float",
    "value": 0.5, "range": [0.25, 0.75], "targets": [{"material": HEAD, "submaterials": [0]}],
}
DYE = {
    "id": "TestDye_A/Dye", "group": "TestDye", "group_name": "Test dye", "input": "Dye", "type": "float",
    "item": "TestDye_A", "value": 1, "targets": [{"material": HEAD, "submaterials": [1]}],
}
PATTERN_RECORD = {
    "id": "Test Material/TexSlot9", "group": "pattern/Test Material", "group_name": "Test Material",
    "label": "TestPattern",
    "input": "TexSlot9", "type": "pattern", "value": True, "targets": [{"material": HEAD, "submaterials": [0]}],
}


class FaceControlsTests(unittest.TestCase):
    def test_the_block_reads_each_kind(self) -> None:
        controls = parse_controls(scene([TONE, AMOUNT, DYE, PATTERN_RECORD]))
        self.assertEqual([c.kind for c in controls], [COLOUR, FLOAT, FLOAT, PATTERN])
        self.assertEqual(controls[0].value, (0.5, 0.25, 0.125))
        self.assertEqual(controls[1].range, (0.25, 0.75))
        self.assertEqual(controls[2].value, 1.0)
        self.assertIs(controls[3].value, True)

    def test_a_package_without_the_block_has_no_controls(self) -> None:
        self.assertEqual(parse_controls({"root_entity": {}}), [])
        self.assertEqual(parse_controls(None), [])

    def test_a_control_with_a_bad_value_is_left_out(self) -> None:
        bad = dict(TONE, value=[0.5, 0.5])
        self.assertEqual(parse_controls(scene([bad, AMOUNT]))[0].id, "TestSkin/Amount")

    def test_one_control_reaches_each_material_that_it_names(self) -> None:
        controls = parse_controls(scene([TONE, AMOUNT, DYE]))
        # The sidecar writes the material path from the export root (`Data/...`).
        head = controls_for(controls, "Data/Characters/test/head.mtl", 0)
        self.assertEqual(sorted(head), ["Amount", "Tone"])
        body = controls_for(controls, "data/characters/TEST/body.mtl", 1)
        self.assertEqual(list(body), ["Tone"])
        self.assertIs(head["Tone"], body["Tone"])
        self.assertEqual(list(controls_for(controls, HEAD, 1)), ["Dye"])
        self.assertEqual(controls_for(controls, "Characters/test/other.mtl", 0), {})
        self.assertEqual(controls_for(controls, None, 0), {})

    def test_groups_keep_the_order_of_the_block(self) -> None:
        groups = panel_groups(parse_controls(scene([TONE, DYE, AMOUNT, PATTERN_RECORD])))
        self.assertEqual([(g, n, [c.id for c in m]) for g, n, m in groups], [
            ("TestSkin", "Test skin", ["TestSkin/Tone", "TestSkin/Amount"]),
            ("TestDye", "Test dye", ["TestDye_A/Dye"]),
            ("pattern/Test Material", "Test Material", ["Test Material/TexSlot9"]),
        ])

    def test_labels_name_the_item_of_a_per_item_control(self) -> None:
        tone, dye, pattern = parse_controls(scene([TONE, DYE, PATTERN_RECORD]))
        self.assertEqual(control_label(tone), "Tone")
        self.assertEqual(control_label(dye), "TestDye_A: Dye")
        self.assertEqual(control_label(pattern), "TestPattern")

    def test_the_signature_follows_the_values_of_the_file(self) -> None:
        one = signature(parse_controls(scene([AMOUNT])))
        two = signature(parse_controls(scene([dict(AMOUNT, value=0.625)])))
        self.assertNotEqual(one, two)


class FaceControlsGroupTests(unittest.TestCase):
    """The group gives the file's value of each control (live = baked), with the stub node API."""

    def test_the_group_gives_the_value_of_the_file_also_out_of_its_range(self) -> None:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        from starbreaker_addon.character import face_nodes

        # The file's value can be outside the customizer range (a value of 1.0 over the range 0.1 to 0.8).
        outside = dict(AMOUNT, id="TestSkin/Outside", input="Outside", value=0.875, range=[0.125, 0.75])
        controls = parse_controls(scene([TONE, AMOUNT, outside, DYE]))
        tree = face_nodes.ensure_group("Test package", controls)
        material = fake_nodes.Tree("material")
        for control in controls:
            socket = face_nodes.control_socket(material.nodes, tree, control)
            value = fake_nodes.evaluate(socket, fake_nodes.FakeContext())
            self.assertEqual(tuple(value) if control.kind == COLOUR else value, control.value, control.id)


if __name__ == "__main__":
    unittest.main()
