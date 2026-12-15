"""A take-off with no StarBreaker call (`character.take_off.plan`, WOR-1917), without Blender.

The outfit and rows are synthetic (made-up classes and ports), in the form of
`docs/decomposed-export-contract.md` ("Character build", "Character pieces").
A take-off is local only when the outfit less the item is the whole change: a
rigid item that hides no port, publishes no head tags, and owns no row or owns
rows whose given-back rows the program named (WOR-1983).
"""

from __future__ import annotations

import copy
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character import take_off  # noqa: E402

SUIT = ["body_itemport", "Syn_Undersuit"]
CORE = [*SUIT, "Syn_Torso"]
BACK = [*CORE, "syn_back_1"]
PACK = [*CORE, "syn_backpack"]


def _rigid(cls, path, **extra):
    item = {"object": f"{cls}@{path[-1]}", "class": cls, "port_path": path, "mesh_asset": f"Data/{cls}.blend",
            "hidden_ports": [], "head_tags": [], "loadout": []}
    item.update(extra)
    return item


def _row(path, cls=None):
    return {"port": "/".join(path), "label": path[-1], "anchor": "Spine",
            "current": {"class": cls, "name": cls} if cls else None}


def _outfit(*rigid):
    return {
        "body": {"object": "body", "mesh_asset": "Data/body.blend", "covered_zones": [7]},
        "pieces": [
            {"object": "suit", "class": "syn_suit", "port_path": SUIT, "mesh_asset": "Data/suit.blend",
             "covered_zones": [7], "hidden_ports": ["Syn_Clothes"], "head_tags": []},
            {"object": "core", "class": "syn_core", "port_path": CORE, "mesh_asset": "Data/core.blend",
             "covered_zones": [], "hidden_ports": [], "head_tags": []},
        ],
        "rigid": list(rigid),
        "covered_ports": [], "head_covered": False, "covered_objects": [], "bones": [],
    }


RIFLE = _rigid("syn_rifle", BACK, loadout=[{"object": "syn_mag@syn_back_1", "class": "syn_mag",
                                            "mesh_asset": "Data/syn_mag.blend"}])


def _block(outfit, removed=()):
    slots = [_row(SUIT, "syn_suit"), _row(CORE, "syn_core")]
    for item in outfit["rigid"]:
        if item["port_path"] == PACK:
            slots.append(_row(PACK, item["class"]))
    ports = [_row(BACK, "syn_rifle" if any(r["port_path"] == BACK for r in outfit["rigid"]) else None)]
    return {"slots": slots, "ports": ports, "removed": list(removed), "package": "syn", "gender": "Female"}


class TakeOffTests(unittest.TestCase):
    def test_a_carried_item_comes_off_with_its_parts_and_nothing_else(self) -> None:
        outfit = _outfit(RIFLE)
        block = _block(outfit, removed=["Old Gun: no such carry port"])
        before = copy.deepcopy((outfit, block))
        change = take_off.plan(block, outfit, "/".join(BACK))
        self.assertIsNotNone(change)
        self.assertEqual(change.outfit, _outfit())  # the rifle entry (and its magazine) is gone; zones as they were
        expected = _block(_outfit())
        self.assertEqual(change.block, expected)  # the row is empty; the last change's "removed" lines go
        self.assertEqual((outfit, block), before)  # the inputs are not changed

    def test_a_garment_needs_the_program(self) -> None:
        outfit = _outfit(RIFLE)
        # The core: the suit's zones and the suit's transferable ports change.
        self.assertIsNone(take_off.plan(_block(outfit), outfit, "/".join(CORE)))

    def test_an_item_that_hides_a_port_needs_the_program(self) -> None:
        outfit = _outfit(_rigid("syn_rifle", BACK, hidden_ports=["Syn_Hat"]))
        self.assertIsNone(take_off.plan(_block(outfit), outfit, "/".join(BACK)))

    def test_an_item_that_publishes_head_tags_needs_the_program(self) -> None:
        outfit = _outfit(_rigid("syn_rifle", BACK, head_tags=["hatHair_mask"]))
        self.assertIsNone(take_off.plan(_block(outfit), outfit, "/".join(BACK)))

    def test_an_outfit_from_an_older_program_needs_the_program(self) -> None:
        rifle = _rigid("syn_rifle", BACK)
        del rifle["hidden_ports"]
        outfit = _outfit(rifle)
        self.assertIsNone(take_off.plan(_block(outfit), outfit, "/".join(BACK)))

    def _pack_block(self, on_pack=None, back_item=None):
        # A backpack owns a carry port that took the core's port of the same
        # name over; the program names the core's row that comes back (WOR-1983).
        outfit = _outfit(_rigid("syn_pack", PACK), *([_rigid(on_pack, [*PACK, "syn_back_1"])] if on_pack else []))
        block = _block(outfit)
        # The core's grenade row sits between the hand and the backpack's row; the
        # program's list without the backpack has the core's back row before it.
        block["ports"] = [_row(SUIT[:1] + ["syn_hand"]), _row([*CORE, "syn_grenade_1"]), _row([*PACK, "syn_back_1"], on_pack)]
        block["given_back"] = {"/".join(PACK): [{"index": 1, "row": _row(BACK, back_item)}]}
        return outfit, block

    def test_a_backpack_gives_back_the_rows_it_took_over(self) -> None:
        outfit, block = self._pack_block()
        before = copy.deepcopy((outfit, block))
        change = take_off.plan(block, outfit, "/".join(PACK))
        self.assertIsNotNone(change)
        self.assertEqual(change.outfit["rigid"], [])
        self.assertIsNone(next(r for r in change.block["slots"] if r["port"] == "/".join(PACK))["current"])
        # Its own row goes; the core's row comes back at its place in the program's list.
        self.assertEqual(change.block["ports"], [_row(SUIT[:1] + ["syn_hand"]), _row(BACK), _row([*CORE, "syn_grenade_1"])])
        # The rows other items give back were made with the backpack on: not known now.
        self.assertNotIn("given_back", change.block)
        self.assertEqual((outfit, block), before)

    def test_a_row_owner_from_an_older_program_needs_the_program(self) -> None:
        outfit, block = self._pack_block()
        del block["given_back"]
        self.assertIsNone(take_off.plan(block, outfit, "/".join(PACK)))

    def test_an_item_on_the_backpack_needs_the_program(self) -> None:
        # The program asks for it by port name: it moves to the core's row.
        outfit, block = self._pack_block(on_pack="syn_rifle")
        self.assertIsNone(take_off.plan(block, outfit, "/".join(PACK)))

    def test_a_row_that_comes_back_with_an_item_needs_the_program(self) -> None:
        outfit, block = self._pack_block(back_item="syn_knife")  # its objects are not in the scene
        self.assertIsNone(take_off.plan(block, outfit, "/".join(PACK)))

    def test_a_slot_below_the_item_needs_the_program(self) -> None:
        outfit, block = self._pack_block()
        block["slots"].append(_row([*PACK, "syn_pouch"]))
        self.assertIsNone(take_off.plan(block, outfit, "/".join(PACK)))

    def test_an_item_that_owns_no_row_keeps_the_rows_others_give_back(self) -> None:
        outfit = _outfit(RIFLE, _rigid("syn_pack", PACK))
        block = _block(outfit)
        block["given_back"] = {"/".join(PACK): [{"index": 0, "row": _row([*CORE, "syn_back_2"])}]}
        change = take_off.plan(block, outfit, "/".join(BACK))
        self.assertEqual(change.block["given_back"], block["given_back"])

    def test_a_rigid_armour_piece_that_owns_nothing_comes_off(self) -> None:
        outfit = _outfit(_rigid("syn_pack", PACK))
        change = take_off.plan(_block(outfit), outfit, "/".join(PACK))
        self.assertIsNotNone(change)
        self.assertEqual(change.outfit["rigid"], [])
        self.assertIsNone(next(r for r in change.block["slots"] if r["port"] == "/".join(PACK))["current"])

    def test_an_empty_row_has_nothing_to_take_off(self) -> None:
        outfit = _outfit()
        self.assertIsNone(take_off.plan(_block(outfit), outfit, "/".join(BACK)))


if __name__ == "__main__":
    unittest.main()
