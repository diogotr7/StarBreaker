"""Armour swap in the open scene (`character/armour_scene.py`, WOR-1444) in headless Blender.

`character_armour_blender_probe.py` (synthetic package, runs when `BLENDER_BIN`
names Blender): new bones at their rest, a garment bound by an Armature
modifier with its mesh still linked, a rigid item on its port bone at
`local_transform_sc` (`gear_scene`), a covered body zone hidden, and all of it gone again when the
outfit comes off. The exporter makes the same node group for the zones
(`crates/starbreaker-nodes/src/face_modifiers.rs`, `zones_group`): both sides must give
`tests/fixtures/zones_group.json` of that crate, but for the name and the places of the nodes. After a change
write it again with `python3 tests/test_character_armour_blender.py --write` and port the change.

`character_armour_swap_probe.py` (game data, runs when also
`STARBREAKER_ARMOUR_SWAP` names `<package A scene.blend>`, `<swap result json>`
and `<package B scene.blend>`, separated by `os.pathsep`): a swap from outfit A
to B equals a fresh export of B (faces, materials, vertex positions).

`character_armour_outfits_probe.py` (game data, runs when also
`STARBREAKER_ARMOUR_OUTFITS` names `<package scene.blend>` and then pairs of
`<swap result json>` `<armour export glb>`, separated by `os.pathsep`): each
outfit in turn in one scene, the visible triangles of each item equal the
meshes of a fresh `armour export` of that outfit (the plan's test: 5 outfits
for each sex).
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).parent
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))
SWAP = os.environ.get("STARBREAKER_ARMOUR_SWAP", "")
OUTFITS = os.environ.get("STARBREAKER_ARMOUR_OUTFITS", "")
ZONES_GROUP = HERE.parents[1] / "crates" / "starbreaker-nodes" / "tests" / "fixtures" / "zones_group.json"


def _run(probe: str, *args: str) -> dict:
    done = subprocess.run(
        [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(HERE / probe), "--", *args],
        capture_output=True, text=True, timeout=900,
    )
    line = next((r for r in done.stdout.splitlines() if r.startswith("RESULT ")), None)
    if line is None:
        raise AssertionError(done.stdout[-3000:] + done.stderr[-3000:])
    return json.loads(line[len("RESULT "):])


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterArmourBlenderTests(unittest.TestCase):
    def test_outfit_on_and_off_a_synthetic_character(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            out = _run("character_armour_blender_probe.py", folder)
        self.assertEqual(out["faces_before"], 2)
        self.assertEqual(out["added"], ["Data/suit.blend"])  # garments; the rigid pack is `gear_scene`'s
        self.assertEqual(out["strap"], [[0.0, 0.0, 1.2], [0.0, 0.0, 1.4], "Hips"])  # along the 2nd column
        self.assertEqual(out["suit"], {"modifiers": [["ARMATURE", "syn_armature"]], "mesh_linked": True,
                                       "sidecar": "Data/suit.json"})
        self.assertEqual(out["pack"]["parent"], ["syn_armature", "BONE", "Strap"])
        self.assertEqual(out["pack"]["origin"], [0.5, 0.0, 1.2])  # from the bone's head, not its tail
        self.assertTrue(out["pack"]["helper_kept"])
        self.assertEqual(out["faces_covered"], 1)  # the covered zone (above 2^31) is deleted
        # The covered head hides its own objects, not the armature and the items nested below it.
        self.assertEqual(out["hidden"], {"head": True, "armature": False, "pack": False, "suit": False})
        self.assertEqual(out["refreshed"], ["pack", "suit"])  # only the new meshes get materials
        self.assertEqual(out["linked_objects_left"], 0)
        self.assertEqual(out["after_undress"], {"assets": ["Data/body.blend", "Data/head.blend"], "faces": 2,
                                                "zone_modifier": False, "head_hidden": False,
                                                "stored": []})
        self.assertEqual(out["zone_group"], json.loads(ZONES_GROUP.read_text(encoding="utf-8")))

    @unittest.skipUnless(SWAP, "STARBREAKER_ARMOUR_SWAP is not set (game data)")
    def test_swap_equals_a_fresh_export(self) -> None:
        out = _run("character_armour_swap_probe.py", *SWAP.split(os.pathsep))
        self.assertEqual(out["faults"], [])
        self.assertEqual(out["faces_swap"], out["faces_fresh"])

    @unittest.skipUnless(OUTFITS, "STARBREAKER_ARMOUR_OUTFITS is not set (game data)")
    def test_outfits_equal_fresh_armour_exports(self) -> None:
        out = _run("character_armour_outfits_probe.py", *OUTFITS.split(os.pathsep))
        self.assertEqual(out["faults"], [])
        for outfit in out["outfits"]:
            self.assertEqual(outfit["triangles_swap"], outfit["triangles_glb"])


if __name__ == "__main__":
    if "--write" in sys.argv:
        with tempfile.TemporaryDirectory() as directory:
            made = _run("character_armour_blender_probe.py", directory)["zone_group"]
        ZONES_GROUP.write_text(json.dumps(made, indent=1) + "\n", encoding="utf-8", newline="\n")
    else:
        unittest.main()
