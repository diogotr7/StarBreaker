"""Section 4 rows from a `character build` result and the catalogue (WOR-1444), without Blender.

The catalogue and result here are synthetic (made-up class names and display
names), in the form of `docs/decomposed-export-contract.md`, "Character build".
"""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character import armour, outfit, outfit_calls  # noqa: E402

BODY = ["body_itemport"]
SUIT = BODY + ["Armor_Undersuit"]
SUIT_KEY = "/".join(SUIT)


def _piece(cls, name, ty, set_=None, sexes=("Male", "Female")):
    category = "clothes" if ty.startswith("Char_Clothing_") else "armour"
    return {"class": cls, "record": "0", "display_name": name, "type": ty, "category": category, "sub_type": "",
            "sexes": list(sexes), "mesh_assets": {s: f"Data/Syn/{s[0]}_{cls}_LOD0.blend" for s in sexes},
            "rigid": False, "set": set_}


CATALOGUE = armour.Catalogue.parse(json.dumps({
    "schema": armour.CATALOGUE_SCHEMA, "version": armour.CATALOGUE_VERSION, "archive_build_id": "synthetic",
    "slot_words": {"Char_Armor_Undersuit": "undersuit", "Char_Armor_Arms": "arms", "Char_Armor_Helmet": "helmet",
                   "Char_Armor_Torso": "core", "Char_Clothing_Torso_0": "shirt"},
    "pieces": [
        _piece("syn_suit", "Zeta Undersuit", "Char_Armor_Undersuit"),
        _piece("syn_arms_a", "Alpha Arms Red", "Char_Armor_Arms", "Alpha Red"),
        _piece("syn_core_a", "Alpha Core Red", "Char_Armor_Torso", "Alpha Red"),
        _piece("syn_arms_b", "Beta Arms", "Char_Armor_Arms", sexes=("Male",)),
        _piece("syn_helmet", "Gamma Helmet", "Char_Armor_Helmet"),
        _piece("syn_shirt", "Delta Shirt", "Char_Clothing_Torso_0"),
        _piece("syn_hat", "Epsilon Cap", "Char_Clothing_Hat"),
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
        {"port_path": BODY + ["Clothing_Torso_0"], "owner": "", "types": ["Char_Clothing_Torso_0"],
         "hidden_by": "syn_suit"},
        {"port_path": BODY + ["syn_eyes"], "owner": "", "types": ["Char_Head_Eyes"]},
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
        # The CHF port takes no catalogue type: no row.
        self.assertEqual([r.label for r in self.rows], ["Undersuit", "Shirt", "Core", "Arms", "Helmet"])
        self.assertEqual(self.rows[3].port, "body_itemport/Armor_Undersuit/Armor_Arms")

    def test_worn_pieces_fill_their_rows_with_display_names(self) -> None:
        self.assertEqual([r.current for r in self.rows], ["Zeta Undersuit", "", "", "Alpha Arms Red", ""])
        self.assertEqual(self.rows[2].owner, "Zeta Undersuit")
        self.assertEqual(armour.worn_classes(self.block), ["syn_suit", "syn_arms_a"])

    def test_anchor_is_the_worn_piece_bone_and_an_empty_slot_keeps_its_last(self) -> None:
        suit, arms = SUIT_KEY, SUIT_KEY + "/Armor_Arms"
        first = armour.slot_block(RESULT, CATALOGUE, {suit: "syn_hips", arms: "syn_upperarm"})
        self.assertEqual([r["anchor"] for r in first["slots"]], ["syn_hips", "", "", "syn_upperarm", ""])
        # The arms come off: the empty row keeps its bone, so it stays in its place.
        bare = dict(RESULT, outfit={"pieces": RESULT["outfit"]["pieces"][:1]})
        after = armour.slot_block(bare, CATALOGUE, {suit: "syn_hips"}, first)
        self.assertEqual([r["anchor"] for r in after["slots"]], ["syn_hips", "", "", "syn_upperarm", ""])
        self.assertIsNone(after["slots"][3]["current"])

    def test_two_ports_of_one_type_name_their_port(self) -> None:
        hook = {"port_path": SUIT + ["syn_hook"], "owner": "syn_suit", "types": ["Char_Armor_Helmet"]}
        block = armour.slot_block(dict(RESULT, slots=RESULT["slots"] + [hook]), CATALOGUE)
        self.assertEqual([r["label"] for r in block["slots"]],
                         ["Undersuit", "Shirt", "Core", "Arms", "Helmet (Armor_Helmet)", "Helmet (syn_hook)"])

    def test_two_ports_of_one_type_take_the_port_name_of_the_data(self) -> None:
        # The data names the helmet port ("display_name"), not the hook: the hook keeps its port name.
        slots = [dict(s, display_name="Syn Head Port") if s["port_path"][-1] == "Armor_Helmet" else s
                 for s in RESULT["slots"]]
        hook = {"port_path": SUIT + ["syn_hook"], "owner": "syn_suit", "types": ["Char_Armor_Helmet"],
                "display_name": None}
        block = armour.slot_block(dict(RESULT, slots=slots + [hook]), CATALOGUE)
        self.assertEqual([r["label"] for r in block["slots"]],
                         ["Undersuit", "Shirt", "Core", "Arms", "Syn Head Port", "Helmet (syn_hook)"])
        # A row whose word is its own keeps the word, even with a name in the data.
        self.assertEqual(block["slots"][0]["label"], "Undersuit")

    def test_choices_are_the_slot_types_for_the_gender(self) -> None:
        arms = self.block["slots"][3]
        self.assertEqual([p.key for p in CATALOGUE.choices(arms["types"], "Female")], ["syn_arms_a"])
        self.assertEqual([p.key for p in CATALOGUE.choices(arms["types"], "Male")], ["syn_arms_a", "syn_arms_b"])

    def test_pick_replaces_the_slot(self) -> None:
        port = self.block["slots"][3]["port"]
        self.assertEqual(outfit_calls.wear_list(outfit_calls.slot_after(self.block, port, "syn_arms_b")), ["syn_suit", "syn_arms_b"])

    def test_clear_takes_the_pieces_below_off_too(self) -> None:
        suit = self.block["slots"][0]["port"]
        self.assertEqual(outfit_calls.wear_list(outfit_calls.slot_after(self.block, suit, None)), [])
        arms = self.block["slots"][3]["port"]
        self.assertEqual(outfit_calls.wear_list(outfit_calls.slot_after(self.block, arms, None)), ["syn_suit"])

    def test_set_fills_its_slots_and_keeps_the_others(self) -> None:
        sets = CATALOGUE.sets("Female")
        self.assertEqual(list(sets), ["Alpha Red"])
        self.assertEqual(outfit_calls.wear_list(outfit_calls.set_after(self.block, [(p.key, p.name, p.type) for p in sets["Alpha Red"]])), ["syn_suit", "syn_core_a", "syn_arms_a"])

    def test_each_row_has_the_category_of_its_types(self) -> None:
        self.assertEqual([r.category for r in self.rows], ["armour", "clothes", "armour", "armour", "armour"])
        clothes = outfit.Outfit(self.block).rows(outfit.SLOTS, "clothes")
        self.assertEqual([r.label for r in clothes], ["Shirt"])
        self.assertEqual(len(outfit.Outfit(self.block).rows(outfit.SLOTS, "armour")), 4)

    def test_a_slot_a_worn_item_hides_is_blocked_with_its_name(self) -> None:
        shirt = self.rows[1]
        self.assertFalse(shirt.usable)
        self.assertEqual(shirt.reason, "Hidden by Zeta Undersuit")
        self.assertTrue(all(r.usable for r in self.rows if r is not shirt))

    def test_a_head_wear_slot_with_no_helmet_can_be_used_with_an_undersuit(self) -> None:
        hat = {"port_path": BODY + ["Head", "Hat_Port"], "owner": "", "types": ["Char_Clothing_Hat"]}
        block = armour.slot_block(dict(RESULT, slots=RESULT["slots"] + [hat]), CATALOGUE)
        row = outfit.Outfit(block).rows(outfit.SLOTS)[-1]
        self.assertEqual((row.category, row.reason), ("clothes", ""))
        # A helmet that hides it (the build's `hidden_by`): blocked.
        helmet = armour.slot_block(dict(RESULT, slots=RESULT["slots"] + [dict(hat, hidden_by="syn_helmet")]), CATALOGUE)
        self.assertEqual(outfit.Outfit(helmet).rows(outfit.SLOTS)[-1].reason, "Hidden by Gamma Helmet")

    def test_a_type_with_no_slot_word_takes_the_port_name_of_the_data(self) -> None:
        hat = {"port_path": BODY + ["Head", "Hat_Port"], "owner": "", "types": ["Char_Clothing_Hat"],
               "display_name": "Syn Hat Port"}
        block = armour.slot_block(dict(RESULT, slots=RESULT["slots"] + [hat]), CATALOGUE)
        self.assertEqual(block["slots"][-1]["label"], "Syn Hat Port")
        bare = armour.slot_block(dict(RESULT, slots=RESULT["slots"] + [dict(hat, display_name=None)]), CATALOGUE)
        self.assertEqual(bare["slots"][-1]["label"], "Hat_Port")

    def test_sets_are_of_armour_only(self) -> None:
        self.assertTrue(all(p.category == "armour" for pieces in CATALOGUE.sets("Male").values() for p in pieces))

    def test_other_catalogue_version_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            armour.Catalogue.parse(json.dumps({"schema": armour.CATALOGUE_SCHEMA, "version": 99, "pieces": []}))


def _item(asset, sidecar="s.json", obj=None, zones=()):
    return {"mesh_asset": asset, "material_sidecar": sidecar, "object": obj or asset, "covered_zones": list(zones)}


class NotExportedTests(unittest.TestCase):
    def test_a_piece_is_new_when_its_mesh_for_the_sex_is_missing_in_any_case(self) -> None:
        arms = CATALOGUE.choices(["Char_Armor_Arms"], "Male")
        self.assertEqual(arms[0].mesh_asset("Male"), "Data/Syn/M_syn_arms_a_LOD0.blend")
        with tempfile.TemporaryDirectory() as root:
            self.assertEqual(armour.not_exported(arms, "Male", root), {"syn_arms_a", "syn_arms_b"})
            # The writer can store a folder in another case than the catalogue names it.
            folder = Path(root, "data", "SYN")
            folder.mkdir(parents=True)
            (folder / "m_syn_arms_a_lod0.blend").write_bytes(b"")
            (folder / "F_syn_arms_b_LOD0.blend").write_bytes(b"")  # the other sex's file
            self.assertEqual(armour.not_exported(arms, "Male", root), {"syn_arms_b"})

    def test_the_old_catalogue_version_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            armour.Catalogue.parse(json.dumps({"schema": armour.CATALOGUE_SCHEMA, "version": 1, "pieces": []}))


class OutfitChangeTests(unittest.TestCase):
    """From the outfit in the scene to a result's outfit, by mesh asset (armour_scene)."""

    OLD = {"body": _item("body"), "pieces": [_item("suit"), _item("arms")], "rigid": [_item("pack")]}

    def test_swap_removes_old_adds_new_and_restyles_a_shared_mesh(self) -> None:
        new = {"body": _item("body"), "pieces": [_item("suit", "red.json"), _item("legs")], "rigid": []}
        present = {"body": "s.json", "suit": "s.json", "arms": "s.json", "pack": "s.json", "head": "h.json"}
        change = armour.plan_change(self.OLD, new, present)
        # The head is not an outfit item: it stays. The rigid pack is `gear_scene`'s (by object name).
        self.assertEqual(change.remove, ["arms"])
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

    def test_head_wear_swaps_the_hair_for_its_cap(self) -> None:
        # WOR-1601: the package has the hair and its cap; the exporter names
        # the one the worn head wear does not draw in `covered_objects`.
        scene = {"root_entity": {"entity_name": "pkg", "mesh_asset": "head"},
                 "children": [{"entity_name": "m_hair_31", "mesh_asset": "hair"},
                              {"entity_name": "m_rsi_snoopy_cap_01", "mesh_asset": "cap"}]}
        hat = dict(self.OLD, covered_objects=["m_hair_31"])
        bare = dict(self.OLD, covered_objects=["m_rsi_snoopy_cap_01"])
        self.assertEqual(armour.covered_assets(hat, scene), {"hair"})
        self.assertEqual(armour.covered_assets(bare, scene), {"cap"})


if __name__ == "__main__":
    unittest.main()
