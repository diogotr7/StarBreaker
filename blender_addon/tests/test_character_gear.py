"""Section 5 rows from a `character build` result and the item catalogue (WOR-1447), without Blender.

The catalogue and result are synthetic (made-up class names, display names and
port names), in the form of `docs/decomposed-export-contract.md`, "Character build".
"""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character import gear, outfit_calls  # noqa: E402


BOTH = ("RightHand", "LeftHand")


def _item(cls, name, ty, sub, size, tags=(), grips=BOTH):
    return {"class": cls, "record": "0", "display_name": name, "type": ty, "sub_type": sub, "size": size,
            "tags": list(tags), "grips": list(grips)}


CATALOGUE = gear.ItemCatalogue.parse(json.dumps({
    "schema": gear.ITEMS_SCHEMA, "version": gear.ITEMS_VERSION, "archive_build_id": "synthetic", "types": [],
    "items": [
        _item("syn_rifle", "Zed Rifle", "WeaponPersonal", "Medium", 2, ["stocked"]),
        _item("syn_cannon", "Big Cannon", "WeaponPersonal", "Large", 6, ["stocked"]),
        _item("syn_pistol", "Alpha Pistol", "WeaponPersonal", "Small", 1, grips=["RightHand"]),
        _item("syn_lamp", "Gamma Lamp", "WeaponPersonal", "Small", 1, grips=[]),
        _item("syn_smg", "Beta SMG", "WeaponPersonal", "Medium", 2, ["stocked"]),
        _item("syn_rifle_mag", "Zed Magazine", "WeaponAttachment", "Magazine", 1, ["syn_rifle"]),
        _item("syn_smg_mag", "Beta Magazine", "WeaponAttachment", "Magazine", 1, ["syn_smg"]),
        _item("syn_sight", "Scope", "WeaponAttachment", "IronSight", 1),
    ],
}))
CORE = ["body_itemport", "Armor_Undersuit", "Armor_Torso"]
PACK = CORE + ["backpack"]


def _port(path, label, owner="", owner_name="", bone="b", types=(), size=(1, 4), tags=(), item=None, reason="",
          owner_rigid=False, hand=False, hand_mode=""):
    return {"port": path[-1], "port_path": path, "label": label, "owner": owner, "owner_name": owner_name,
            "bone": bone, "owner_rigid": owner_rigid, "hand": hand, "hand_mode": hand_mode,
            "types": [{"type": t, "sub_types": list(s)} for t, s in types],
            "min_size": size[0], "max_size": size[1], "required_tags": list(tags), "item": item, "reason": reason,
            "pendulum": None}


BACK = [("WeaponPersonal", ["Medium", "Large"])]
MAG = [("WeaponAttachment", ["Magazine"])]


class FitTests(unittest.TestCase):
    def test_type_sub_type_size_and_tags(self) -> None:
        back = _port(PACK + ["back_left"], "Back", types=BACK, size=(2, 4), tags=["$stocked"])
        self.assertEqual([i.key for i in CATALOGUE.choices(back)], ["syn_smg", "syn_rifle"])  # by name; cannon too big
        any_sub = _port(CORE + ["sling"], "Sling", types=[("WeaponPersonal", [])], size=(1, 5))
        self.assertEqual([i.key for i in CATALOGUE.choices(any_sub)],
                         ["syn_pistol", "syn_smg", "syn_lamp", "syn_rifle"])  # no grip needed off the hand

    def test_a_hand_takes_an_item_with_a_grip_for_that_hand(self) -> None:
        # The exporter refuses a held item with no grip for the port's hand (WOR-1658).
        def hand(mode):
            port = _port(CORE + [mode], mode, types=[("WeaponPersonal", [])], size=(1, 5), hand=True, hand_mode=mode)
            return gear.port_block({"ports": [port]})["ports"][0]
        self.assertEqual([i.key for i in CATALOGUE.choices(hand("RightHand"))], ["syn_pistol", "syn_smg", "syn_rifle"])
        self.assertEqual([i.key for i in CATALOGUE.choices(hand("LeftHand"))], ["syn_smg", "syn_rifle"])


class PortBlockTests(unittest.TestCase):
    RESULT = {
        "outfit": {"rigid": [{"class": "syn_pack", "bone": "pack_bone"}]},
        "ports": [
            _port(PACK + ["wep_2"], "Back left", owner="syn_pack", owner_name="Syn Pack", bone="pack_node_2",
                  owner_rigid=True, types=BACK, item={"class": "syn_rifle", "name": "Zed Rifle"}),
            _port(CORE + ["mag_1"], "Magazine", owner="syn_core", owner_name="Syn Core", bone="mag_bone_1", types=MAG),
            _port(CORE + ["mag_2"], "Magazine", owner="syn_core", owner_name="Syn Core", bone="mag_bone_2", types=MAG),
            _port(["body_itemport", "hand"], "Hand", bone="hand_bone", reason="The outfit has no bone hand_bone"),
        ],
        "not_attached": [{"port": "knife", "class": "syn_knife", "cause": "the outfit has no such carry port"}],
    }

    def test_rows_take_the_result_and_a_rigid_owner_anchors_on_its_bone(self) -> None:
        block = gear.port_block(self.RESULT)
        rows = block["ports"]
        self.assertEqual([r["port"] for r in rows],
                         ["/".join(PACK + ["wep_2"]), "/".join(CORE + ["mag_1"]), "/".join(CORE + ["mag_2"]),
                          "body_itemport/hand"])
        self.assertEqual(rows[0]["anchor"], "pack_bone")  # its port bone is a node of the pack's mesh
        self.assertEqual(rows[1]["anchor"], "mag_bone_1")
        self.assertEqual(rows[0]["current"], {"class": "syn_rifle", "name": "Zed Rifle"})
        self.assertEqual(rows[0]["owner"], "Syn Pack")
        self.assertEqual(rows[3]["reason"], "The outfit has no bone hand_bone")

    def test_the_rows_an_item_gives_back_are_rows_by_its_key(self) -> None:
        # WOR-1983: the core's port that the backpack took over comes back when it comes off.
        back = _port(CORE + ["wep_2"], "Back left", owner="syn_core", owner_name="Syn Core", bone="core_bone_2", types=BACK)
        result = dict(self.RESULT, ports_given_back=[{"port_path": PACK, "ports": [dict(back, index=2)]}])
        block = gear.port_block(result)
        self.assertEqual(block["given_back"],
                         {"/".join(PACK): [{"index": 2, "row": gear.port_block({"ports": [back]})["ports"][0]}]})
        self.assertNotIn("given_back", gear.port_block(self.RESULT))  # an older program names none

    def test_a_request_the_new_outfit_cannot_keep_is_listed_as_removed(self) -> None:
        previous = [{"port": "a/knife", "current": {"class": "syn_knife", "name": "Kay Knife"}}]
        block = gear.port_block(self.RESULT, previous)
        self.assertEqual(block["removed"], ["Kay Knife: the outfit has no such carry port"])

    def test_attach_names_a_port_by_name_when_it_is_the_only_one(self) -> None:
        rows = gear.port_block(self.RESULT)["ports"]
        self.assertEqual(gear.attach_list(rows), ["wep_2=syn_rifle"])
        after = outfit_calls.port_after({"ports": rows}, "/".join(CORE + ["mag_2"]), "syn_rifle_mag")
        self.assertEqual(gear.attach_list(after["ports"]), ["wep_2=syn_rifle", "mag_2=syn_rifle_mag"])
        self.assertEqual(gear.attach_list(outfit_calls.port_after({"ports": rows}, rows[0]["port"], None)["ports"]), [])

    def test_attach_uses_the_path_when_two_ports_share_a_name(self) -> None:
        rows = gear.port_block({"ports": [
            _port(CORE + ["mag"], "M", types=MAG, item={"class": "a", "name": "A"}),
            _port(PACK + ["mag"], "M", types=MAG, item={"class": "b", "name": "B"}),
        ]})["ports"]
        self.assertEqual(gear.attach_list(rows), ["/".join(CORE + ["mag"]) + "=a", "/".join(PACK + ["mag"]) + "=b"])


class FillMagazinesTests(unittest.TestCase):
    def test_free_magazine_ports_take_each_weapons_magazine_in_turn(self) -> None:
        ports = [_port(PACK + ["wep_2"], "Back", types=BACK, item={"class": "syn_rifle", "name": "Zed Rifle"}),
                 _port(PACK + ["wep_3"], "Back", types=BACK, item={"class": "syn_smg", "name": "Beta SMG"})]
        ports += [_port(CORE + [f"mag_{i}"], "Magazine", types=MAG) for i in range(1, 4)]
        ports += [_port(CORE + ["mag_4"], "Magazine", types=MAG, reason="blocked")]
        rows = gear.port_block({"ports": ports})["ports"]
        worn = {"rigid": [
            {"class": "syn_rifle", "loadout": [{"class": "syn_rifle_mag"}, {"class": "syn_sight"}]},
            {"class": "syn_smg", "loadout": [{"class": "syn_smg_mag"}]},
        ]}
        self.assertEqual(gear.attach_list(gear.fill_magazine_rows(rows, worn, CATALOGUE)), [
            "wep_2=syn_rifle", "wep_3=syn_smg",
            "mag_1=syn_rifle_mag", "mag_2=syn_smg_mag", "mag_3=syn_rifle_mag",
        ])

    HAND_ANY = [("WeaponPersonal", []), ("WeaponAttachment", [])]

    def test_a_free_hand_takes_no_magazine(self) -> None:
        # The hand rows come first in `ports[]` and accept attachments, as in game data (WOR-1447 review).
        ports = [_port(CORE + ["hand_left"], "Left hand", types=self.HAND_ANY, hand=True),
                 _port(CORE + ["hand_right"], "Right hand", types=self.HAND_ANY, hand=True),
                 _port(PACK + ["wep_2"], "Back", types=BACK, item={"class": "syn_rifle", "name": "Zed Rifle"}),
                 _port(CORE + ["mag_1"], "Magazine", types=MAG)]
        rows = gear.port_block({"ports": ports})["ports"]
        worn = {"rigid": [{"class": "syn_rifle", "loadout": [{"class": "syn_rifle_mag"}]}]}
        self.assertEqual(gear.attach_list(gear.fill_magazine_rows(rows, worn, CATALOGUE)), ["wep_2=syn_rifle", "mag_1=syn_rifle_mag"])

    def test_only_free_hands_left_fills_nothing(self) -> None:
        # The operator reports "No free port takes a magazine" when the list does not change.
        ports = [_port(CORE + ["hand_left"], "Left hand", types=self.HAND_ANY, hand=True),
                 _port(PACK + ["wep_2"], "Back", types=BACK, item={"class": "syn_rifle", "name": "Zed Rifle"}),
                 _port(CORE + ["mag_1"], "Magazine", types=MAG,
                       item={"class": "syn_rifle_mag", "name": "Zed Magazine"})]
        rows = gear.port_block({"ports": ports})["ports"]
        worn = {"rigid": [{"class": "syn_rifle", "loadout": [{"class": "syn_rifle_mag"}]}]}
        self.assertEqual(gear.attach_list(gear.fill_magazine_rows(rows, worn, CATALOGUE)), gear.attach_list(rows))

    def test_no_carried_item_fills_nothing(self) -> None:
        rows = gear.port_block({"ports": [_port(CORE + ["mag_1"], "Magazine", types=MAG)]})["ports"]
        self.assertEqual(gear.attach_list(gear.fill_magazine_rows(rows, {"rigid": []}, CATALOGUE)), [])


class CatalogueTests(unittest.TestCase):
    def test_another_version_is_refused(self) -> None:
        with self.assertRaises(ValueError):
            gear.ItemCatalogue.parse(json.dumps({"schema": gear.ITEMS_SCHEMA, "version": 1, "items": []}))


if __name__ == "__main__":
    unittest.main()
