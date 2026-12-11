"""Section 4 rows from a `character build` result and the catalogue (WOR-1444), without Blender.

The catalogue and result here are synthetic (made-up class names and display
names), in the form of `docs/decomposed-export-contract.md`, "Character build".
"""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character import armour, outfit  # noqa: E402

BODY = ["body_itemport"]
SUIT = BODY + ["Armor_Undersuit"]
SUIT_KEY = "/".join(SUIT)


def _piece(cls, name, ty, set_=None, sexes=("Male", "Female")):
    return {"class": cls, "record": "0", "display_name": name, "type": ty, "sub_type": "",
            "sexes": list(sexes), "rigid": False, "set": set_}


CATALOGUE = armour.Catalogue.parse(json.dumps({
    "schema": armour.CATALOGUE_SCHEMA, "version": armour.CATALOGUE_VERSION, "archive_build_id": "synthetic",
    "slot_words": {"Char_Armor_Undersuit": "undersuit", "Char_Armor_Arms": "arms", "Char_Armor_Helmet": "helmet",
                   "Char_Armor_Torso": "core"},
    "pieces": [
        _piece("syn_suit", "Zeta Undersuit", "Char_Armor_Undersuit"),
        _piece("syn_arms_a", "Alpha Arms Red", "Char_Armor_Arms", "Alpha Red"),
        _piece("syn_core_a", "Alpha Core Red", "Char_Armor_Torso", "Alpha Red"),
        _piece("syn_arms_b", "Beta Arms", "Char_Armor_Arms", sexes=("Male",)),
        _piece("syn_helmet", "Gamma Helmet", "Char_Armor_Helmet"),
    ],
}))

RESULT = {
    "package": "Me", "build": {"gender": "Female"},
    "outfit": {"pieces": [
        {"object": "suit_obj", "class": "syn_suit", "port_path": SUIT},
        {"object": "arms_obj", "class": "syn_arms_a", "port_path": SUIT + ["Armor_Arms"]},
    ]},
    "slots": [
        {"port_path": SUIT, "owner": "", "types": ["Char_Armor_Undersuit"]},
        {"port_path": BODY + ["Clothing_Torso_0"], "owner": "", "types": ["Char_Clothing_Torso_0"]},
        {"port_path": SUIT + ["Armor_Torso"], "owner": "syn_suit", "types": ["Char_Armor_Torso"]},
        {"port_path": SUIT + ["Armor_Arms"], "owner": "syn_suit", "types": ["Char_Armor_Arms"]},
        {"port_path": SUIT + ["Armor_Helmet"], "owner": "syn_suit", "types": ["Char_Armor_Helmet"]},
    ],
}


class SlotBlockTests(unittest.TestCase):
    def setUp(self) -> None:
        self.block = armour.slot_block(RESULT, CATALOGUE)
        self.rows = outfit.Outfit(self.block).rows(outfit.SLOTS)

    def test_rows_are_the_slots_that_take_catalogue_types(self) -> None:
        # The clothing port takes no catalogue type: no row.
        self.assertEqual([r.label for r in self.rows], ["Undersuit", "Core", "Arms", "Helmet"])
        self.assertEqual(self.rows[2].port, "body_itemport/Armor_Undersuit/Armor_Arms")

    def test_worn_pieces_fill_their_rows_with_display_names(self) -> None:
        self.assertEqual([r.current for r in self.rows], ["Zeta Undersuit", "", "Alpha Arms Red", ""])
        self.assertEqual(self.rows[1].owner, "Zeta Undersuit")
        self.assertEqual(armour.worn_classes(self.block), ["syn_suit", "syn_arms_a"])

    def test_anchor_is_the_worn_piece_bone_and_an_empty_slot_keeps_its_last(self) -> None:
        suit, arms = SUIT_KEY, SUIT_KEY + "/Armor_Arms"
        first = armour.slot_block(RESULT, CATALOGUE, {suit: "syn_hips", arms: "syn_upperarm"})
        self.assertEqual([r["anchor"] for r in first["slots"]], ["syn_hips", "", "syn_upperarm", ""])
        # The arms come off: the empty row keeps its bone, so it stays in its place.
        bare = dict(RESULT, outfit={"pieces": RESULT["outfit"]["pieces"][:1]})
        after = armour.slot_block(bare, CATALOGUE, {suit: "syn_hips"}, first)
        self.assertEqual([r["anchor"] for r in after["slots"]], ["syn_hips", "", "syn_upperarm", ""])
        self.assertIsNone(after["slots"][2]["current"])

    def test_two_ports_of_one_type_name_their_port(self) -> None:
        hook = {"port_path": SUIT + ["syn_hook"], "owner": "syn_suit", "types": ["Char_Armor_Helmet"]}
        block = armour.slot_block(dict(RESULT, slots=RESULT["slots"] + [hook]), CATALOGUE)
        self.assertEqual([r["label"] for r in block["slots"]],
                         ["Undersuit", "Core", "Arms", "Helmet (Armor_Helmet)", "Helmet (syn_hook)"])

    def test_choices_are_the_slot_types_for_the_gender(self) -> None:
        arms = self.block["slots"][2]
        self.assertEqual([p.key for p in CATALOGUE.choices(arms["types"], "Female")], ["syn_arms_a"])
        self.assertEqual([p.key for p in CATALOGUE.choices(arms["types"], "Male")], ["syn_arms_a", "syn_arms_b"])

    def test_pick_replaces_the_slot(self) -> None:
        port = self.block["slots"][2]["port"]
        self.assertEqual(armour.wear_after(self.block, port, "syn_arms_b"), ["syn_suit", "syn_arms_b"])

    def test_clear_takes_the_pieces_below_off_too(self) -> None:
        suit = self.block["slots"][0]["port"]
        self.assertEqual(armour.wear_after(self.block, suit, None), [])
        arms = self.block["slots"][2]["port"]
        self.assertEqual(armour.wear_after(self.block, arms, None), ["syn_suit"])

    def test_set_fills_its_slots_and_keeps_the_others(self) -> None:
        sets = CATALOGUE.sets("Female")
        self.assertEqual(list(sets), ["Alpha Red"])
        self.assertEqual(armour.wear_with_set(self.block, sets["Alpha Red"]), ["syn_suit", "syn_arms_a", "syn_core_a"])

    def test_other_catalogue_version_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            armour.Catalogue.parse(json.dumps({"schema": armour.CATALOGUE_SCHEMA, "version": 99, "pieces": []}))


def _item(asset, sidecar="s.json", obj=None, zones=()):
    return {"mesh_asset": asset, "material_sidecar": sidecar, "object": obj or asset, "covered_zones": list(zones)}


class OutfitChangeTests(unittest.TestCase):
    """From the outfit in the scene to a result's outfit, by mesh asset (armour_scene)."""

    OLD = {"body": _item("body"), "pieces": [_item("suit"), _item("arms")], "rigid": [_item("pack")]}

    def test_swap_removes_old_adds_new_and_restyles_a_shared_mesh(self) -> None:
        new = {"body": _item("body"), "pieces": [_item("suit", "red.json"), _item("legs")], "rigid": []}
        present = {"body": "s.json", "suit": "s.json", "arms": "s.json", "pack": "s.json", "head": "h.json"}
        change = armour.plan_change(self.OLD, new, present)
        self.assertEqual(change.remove, ["arms", "pack"])  # the head is not an outfit item: it stays
        self.assertEqual(change.add, ["legs"])
        self.assertEqual(change.restyle, ["suit"])

    def test_scene_already_in_the_outfit_changes_nothing(self) -> None:
        present = {"body": "s.json", "suit": "s.json", "arms": "s.json", "pack": "s.json"}
        change = armour.plan_change(self.OLD, self.OLD, present)
        self.assertEqual((change.remove, change.add, change.restyle), ([], [], []))

    def test_zone_hashes_become_the_signed_face_values(self) -> None:
        self.assertEqual(armour.zone_values([5, 0x7FFFFFFF, 0x80000000, 0xFFFFFFFF]), [5, 0x7FFFFFFF, -(1 << 31), -1])

    def test_covered_objects_map_to_mesh_assets(self) -> None:
        scene = {"root_entity": {"entity_name": "pkg", "mesh_asset": "head"},
                 "children": [{"entity_name": "hair", "mesh_asset": "hair_asset"}]}
        outfit_block = dict(self.OLD, covered_objects=["pkg", "hair", "arms", "unknown"])
        self.assertEqual(armour.covered_assets(outfit_block, scene), {"head", "hair_asset", "arms"})


if __name__ == "__main__":
    unittest.main()
