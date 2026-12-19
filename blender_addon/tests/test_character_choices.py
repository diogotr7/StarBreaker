"""The `character.choices` block of a character's scene.json (bpy-free; WOR-1671).

Names are synthetic, not game values: `style_a`, `cut_cap`, `TexSlotT`."""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character import choices  # noqa: E402
from starbreaker_addon.character import choices_estimate as estimate  # noqa: E402

HEAD = "Characters/test/head.mtl"


def style(name: str, exported: bool = True) -> dict:
    if not exported:
        return {"id": name, "label": name, "exported": False}
    return {
        "id": name, "label": name, "exported": True,
        "objects": [f"m_{name}", "cut_cap", f"m_{name}_casual"],
        "linked": [{"port": "scalp_port", "objects": ["m_scalp"], "material_from": f"m_{name}"}],
    }


STYLES = {
    "id": "StyleSelect", "kind": "item", "label": "Style", "port": "style_port", "current": "style_a",
    "options": [style("style_a"), style("style_b"), style("style_c", exported=False)],
}
BROWS = {
    "id": "BrowSelect", "kind": "item", "label": "Brows", "port": "brow_port", "current": "brows_a",
    "options": [{"id": "", "label": "", "exported": True, "objects": []},
                {"id": "brows_a", "label": "brows_a", "exported": True, "objects": ["m_brows_a"]}],
}
LIPS = {
    "id": "LipsSelect", "kind": "pattern", "label": "Lips", "input": "TexSlotT",
    "targets": [{"material": HEAD, "submaterials": [0]}], "current": "",
    "options": [{"id": "", "exported": True, "image": None, "values": {}},
                {"id": "lips_a", "exported": True, "image": "Data/test/lips_a.png", "values": {"TilesU": 2}},
                {"id": "lips_b", "exported": False, "values": {}, "reason": "test reason"}],
}


def block(*slots):
    scene = {"root_entity": {"character": {"choices": {"set": "selected", "styles": ["style_b"], "slots": list(slots)}}}}
    return choices.parse_choices(scene)


class ChoicesTests(unittest.TestCase):
    def test_the_block_reads_both_kinds(self) -> None:
        parsed = block(STYLES, BROWS, LIPS)
        self.assertEqual(parsed.set, "selected")
        self.assertEqual([s.kind for s in parsed.slots], [choices.ITEM, choices.ITEM, choices.PATTERN])
        self.assertEqual(parsed.slot("StyleSelect").option("style_b").linked[0].material_from, "m_style_b")
        self.assertEqual(parsed.slot("LipsSelect").targets[0].submaterials, (0,))
        self.assertFalse(parsed.slot("StyleSelect").allows_none)
        self.assertTrue(parsed.slot("BrowSelect").allows_none)
        self.assertEqual(parsed.slot("BrowSelect").option("").title, choices.NONE_LABEL)

    def test_a_package_without_the_block_has_no_choices(self) -> None:
        self.assertIsNone(choices.parse_choices({"root_entity": {"character": {}}}))
        self.assertIsNone(choices.parse_choices(None))
        self.assertEqual(choices.chosen_options(None, "{}"), {})

    def test_the_default_is_the_files_option(self) -> None:
        parsed = block(STYLES, BROWS, LIPS)
        self.assertEqual(choices.chosen_options(parsed, ""), {"StyleSelect": "style_a", "BrowSelect": "brows_a", "LipsSelect": ""})

    def test_a_stored_choice_wins_when_the_slot_still_offers_it(self) -> None:
        parsed = block(STYLES, BROWS, LIPS)
        stored = json.dumps({"StyleSelect": "style_b", "BrowSelect": "", "LipsSelect": "lips_b", "Gone": "x"})
        self.assertEqual(choices.chosen_options(parsed, stored),
                         {"StyleSelect": "style_b", "BrowSelect": "", "LipsSelect": ""})
        self.assertEqual(choices.chosen_options(parsed, "not json")["StyleSelect"], "style_a")

    def test_only_the_chosen_style_shows(self) -> None:
        parsed = block(STYLES, BROWS)
        chosen = {"StyleSelect": "style_b", "BrowSelect": "brows_a"}
        hidden = choices.hidden_names(parsed, chosen, set())
        self.assertEqual(hidden, {"m_style_a", "m_style_a_casual"})

    def test_the_outfit_cover_wins_over_the_choice(self) -> None:
        parsed = block(STYLES)
        # Bare head: the cuts are covered, the style shows. A helmet: the style is covered, the cap shows.
        bare = choices.hidden_names(parsed, {"StyleSelect": "style_b"}, {"cut_cap", "m_style_a_casual", "m_style_b_casual"})
        self.assertNotIn("m_style_b", bare)
        self.assertTrue({"cut_cap", "m_style_b_casual", "m_style_a"} <= bare)
        helmet = choices.hidden_names(parsed, {"StyleSelect": "style_b"}, {"m_style_a", "m_style_b"})
        self.assertIn("m_style_b", helmet)
        self.assertNotIn("cut_cap", helmet)

    def test_none_hides_every_option_object_of_the_slot(self) -> None:
        parsed = block(BROWS)
        self.assertEqual(choices.hidden_names(parsed, {"BrowSelect": ""}, set()), {"m_brows_a"})

    def test_the_linked_objects_take_the_styles_material(self) -> None:
        slot = block(STYLES).slot("StyleSelect")
        self.assertEqual(choices.linked_swaps(slot, "style_b"), [("m_scalp", "m_style_b")])
        self.assertEqual(choices.linked_swaps(slot, "missing"), [])

    def test_a_pattern_option_gives_its_image_or_the_default(self) -> None:
        slot = block(LIPS).slot("LipsSelect")
        self.assertEqual(choices.pattern_image(slot, "lips_a"), "Data/test/lips_a.png")
        self.assertIsNone(choices.pattern_image(slot, ""))
        record = {"shader_graph": {"slot_defaults": {"LipsMap": {"slot": "TexSlotT", "image": "Data/test/empty.png"}}}}
        self.assertEqual(choices.slot_default(record, "texslott"), "Data/test/empty.png")
        self.assertIsNone(choices.slot_default(record, "TexSlotU"))
        self.assertEqual(choices.slot_textures(record), {"LipsMap": "TexSlotT"})

    def test_the_stored_pattern_reaches_only_its_target(self) -> None:
        parsed = block(LIPS)
        chosen = {"LipsSelect": "lips_a"}
        found = choices.stored_pattern(parsed, chosen, "Data/Characters/test/head.mtl", 0, "TexSlotT")
        self.assertEqual((found[0].id, found[1]), ("LipsSelect", "lips_a"))
        self.assertIsNone(choices.stored_pattern(parsed, chosen, HEAD, 1, "TexSlotT"))
        self.assertIsNone(choices.stored_pattern(parsed, chosen, "Characters/test/body.mtl", 0, "TexSlotT"))
        self.assertIsNone(choices.stored_pattern(parsed, {"LipsSelect": ""}, HEAD, 0, "TexSlotT"))

    def test_a_not_exported_option_says_how_to_get_it(self) -> None:
        slot = block(LIPS).slot("LipsSelect")
        message = choices.not_exported_message(slot, slot.option("lips_b"))
        self.assertIn("lips_b is not in this package", message)
        self.assertIn("'All for this sex' or 'Selected styles'", message)
        self.assertIn("test reason", message)

    def test_rows_go_into_the_fold_out_of_their_group(self) -> None:
        # The lips slot names the group of its colour controls (a sub-feature); the others none.
        parsed = block(STYLES, BROWS, dict(LIPS, group="LipsEdit"), dict(STYLES, id="LoneSelect", group="LoneSelect"))
        inside, alone = choices.panel_sections(parsed, ["Other", "BrowSelect", "LipsEdit"])
        self.assertEqual([s.id for s in inside["BrowSelect"]], ["BrowSelect"])
        self.assertEqual([s.id for s in inside["LipsEdit"]], ["LipsSelect"])
        self.assertEqual([s.id for s in alone], ["StyleSelect", "LoneSelect"])

    def test_fold_outs_follow_the_customizer_order(self) -> None:
        # WOR-1703: a style fold-out (place 1) comes before the dye controls (place 4), whatever the
        # block order; a group with no place (a pattern group) comes last.
        from starbreaker_addon.character.face_controls import parse_controls

        def control(id_: str, group: str, order: int | None) -> dict:
            record = {"id": id_, "group": group, "input": "Test", "type": "float", "value": 0.5, "targets": []}
            return record if order is None else dict(record, order=order)

        scene = {"root_entity": {"character": {"controls": [
            control("Lips/Amount", "LipsEdit", 3), control("Dye/Amount", "Dye", 4), control("Pat", "pattern/Test", None),
        ]}}}
        controls = parse_controls(scene)
        groups = [(c.group, c.group, [c]) for c in controls]
        parsed = block(dict(LIPS, group="LipsEdit", order=3), dict(STYLES, group="StyleSelect", order=1))
        folds = choices.panel_folds(groups, parsed)
        self.assertEqual([f[0] for f in folds], ["choice/StyleSelect", "LipsEdit", "Dye", "pattern/Test"])
        self.assertEqual([s.id for s in folds[1][2]], ["LipsSelect"])
        # An older export (no order anywhere): the block order.
        old = choices.panel_folds([("A", "A", []), ("B", "B", [])], block(STYLES))
        self.assertEqual([f[0] for f in old], ["A", "B", "choice/StyleSelect"])


class AnyCaseTests(unittest.TestCase):
    def test_an_image_path_is_found_in_any_case(self) -> None:
        import tempfile

        from starbreaker_addon.character.armour import resolve_any_case

        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "Data" / "objects").mkdir(parents=True)
            (Path(folder) / "Data" / "objects" / "Test_A.png").write_bytes(b"")
            found = resolve_any_case(folder, "Data/Objects/test_a.png")
            self.assertEqual(found, Path(folder) / "Data" / "objects" / "Test_A.png")
            self.assertIsNone(resolve_any_case(folder, "Data/Objects/test_b.png"))


class EstimateTests(unittest.TestCase):
    """`character choices` JSON (the counts and bytes are synthetic)."""

    @staticmethod
    def _text(**overrides) -> str:
        value = {"schema": estimate.ESTIMATE_SCHEMA, "version": estimate.ESTIMATE_VERSION, "ok": True,
                 "estimate": {"set": {"set": "all"}, "slots": [], "written": 12, "bytes": 3_400_000}, "errors": []}
        value.update(overrides)
        return json.dumps(value)

    def test_the_line_gives_the_count_and_the_size(self) -> None:
        result = estimate.parse_estimate(self._text(), 0)
        self.assertTrue(result.ok)
        self.assertEqual(result.message, "12 extra options, about 3.4 MB")
        self.assertEqual(estimate.estimate_line(1, 2_400_000_000), "1 extra option, about 2.4 GB")
        self.assertEqual(estimate.estimate_line(0, 0), "No extra options")

    def test_an_error_gives_its_message(self) -> None:
        result = estimate.parse_estimate(self._text(ok=False, estimate=None,
                                                    errors=[{"code": "game_data", "message": "No archive."}]), 1)
        self.assertFalse(result.ok)
        self.assertEqual(result.message, "StarBreaker could not read the game data: No archive.")

    def test_other_output_is_refused(self) -> None:
        self.assertFalse(estimate.parse_estimate("not json", 2, "error: unexpected argument").ok)
        self.assertIn("version 9", estimate.parse_estimate(self._text(version=9), 0).message)


if __name__ == "__main__":
    unittest.main()
