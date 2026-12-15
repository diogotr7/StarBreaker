"""A take-off with no StarBreaker call gives the program's scene (WOR-1917), in headless Blender with game data.

Runs `character_take_off_probe.py` when `BLENDER_BIN` names Blender and
`STARBREAKER_TAKE_OFF_PROBE` names an export root with three results of
`character build --json --outfit` for one package (game data: never in the
repository):
- `fresh.json`: an outfit with an item on a carry port (a rifle with its magazine),
- `off_item.json`: the same request without that item,
- `off_piece.json`: the same request without a garment that owns the item's port.
`STARBREAKER_TAKE_OFF_ITEM` and `STARBREAKER_TAKE_OFF_PIECE` are the two row keys.
With `STARBREAKER_TAKE_OFF_PACK` (the row key of a worn backpack with empty
rows) and `off_pack.json` (the request without it), the X of the backpack
starts no call either and gives the scene and rows of `off_pack.json`: the
core's rows come back (WOR-1983).
The X of the item starts no call, takes under 1 s and leaves the scene, the
outfit block and the rows of `off_item.json`; the X of the garment starts the call;
the X of the item while a call that carries it runs starts a call too (WOR-1918).
"""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).with_name("character_take_off_probe.py")
BLENDER = Path(os.environ.get("BLENDER_BIN", ""))
ROOT = Path(os.environ.get("STARBREAKER_TAKE_OFF_PROBE", ""))
ITEM = os.environ.get("STARBREAKER_TAKE_OFF_ITEM", "")
PIECE = os.environ.get("STARBREAKER_TAKE_OFF_PIECE", "")
PACK = os.environ.get("STARBREAKER_TAKE_OFF_PACK", "")


def _rows(block: dict) -> dict:
    """The block, its rows by key (a given-back row takes the place of the item's rows, not
    the program's tree order) and without `given_back` (the fast path drops it)."""
    rows = {k: sorted(block.get(k) or [], key=lambda r: r["port"]) for k in ("slots", "ports")}
    return {**{k: v for k, v in block.items() if k != "given_back"}, **rows}


def _run(port: str, mode: str) -> dict:
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as folder:
        out = Path(folder) / "out.json"
        done = subprocess.run(
            [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--",
             str(ROOT), str(ROOT / "fresh.json"), port, mode, str(out)],
            capture_output=True, text=True, timeout=600,
        )
        if done.returncode != 0 or not out.is_file():
            raise AssertionError(done.stdout[-3000:] + done.stderr[-3000:])
        return json.loads(out.read_text())


@unittest.skipUnless(BLENDER.is_file() and (ROOT / "fresh.json").is_file() and ITEM and PIECE,
                     "needs BLENDER_BIN and a STARBREAKER_TAKE_OFF_PROBE export")
class CharacterTakeOffBlenderTests(unittest.TestCase):
    def test_an_item_comes_off_at_once_as_the_program_would_take_it_off(self) -> None:
        fast = _run(ITEM, "clear")
        program = _run(ITEM, f"rebuild:{ROOT / 'off_item.json'}")
        self.assertEqual(fast["calls"], [])
        self.assertLess(fast["seconds"], 1.0)
        self.assertEqual(fast["outfit"], program["outfit"])
        self.assertEqual(fast["block"], program["block"])
        self.assertEqual(fast["objects"], program["objects"])

    @unittest.skipUnless(PACK and (ROOT / "off_pack.json").is_file(), "needs STARBREAKER_TAKE_OFF_PACK and off_pack.json")
    def test_a_backpack_comes_off_at_once_and_gives_the_core_its_rows_back(self) -> None:
        fast = _run(PACK, "clear")
        program = _run(PACK, f"rebuild:{ROOT / 'off_pack.json'}")
        self.assertEqual(fast["calls"], [])
        self.assertLess(fast["seconds"], 1.0)
        self.assertEqual(fast["outfit"], program["outfit"])
        self.assertEqual(_rows(fast["block"]), _rows(program["block"]))
        self.assertEqual(fast["objects"], program["objects"])

    def test_a_garment_still_asks_the_program(self) -> None:
        self.assertEqual(len(_run(PIECE, "clear")["calls"]), 1)

    def test_an_item_asks_the_program_while_a_call_that_carries_it_runs(self) -> None:
        busy = _run(ITEM, f"busy:{PIECE}")
        fresh = json.loads((ROOT / "fresh.json").read_text())["outfit"]
        self.assertEqual(len(busy["calls"]), 1)  # the new desired outfit: without the garment and the item
        self.assertEqual(busy["outfit"]["rigid"], fresh["rigid"])  # the item stays until a result


if __name__ == "__main__":
    unittest.main()
