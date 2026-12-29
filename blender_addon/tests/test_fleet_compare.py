"""The parts of ``scripts/fleet_compare.py`` (WOR-4017) that need no Blender and no exporter."""

from __future__ import annotations

import argparse
import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))
from fleet_compare import named_children, own_rows, paint_classes, paint_rows, test_paints  # noqa: E402
import fleet_compare  # noqa: E402
import fleet_compare_other_paint as other_paint  # noqa: E402
import fleet_compare_sources as sources  # noqa: E402
from fleet_compare_sources import still_counts  # noqa: E402
from ready_file_check import save_snapshot  # noqa: E402

test_paints.__test__ = False  # not a test

ADDON = Path(sources.__file__).resolve().parents[1] / "starbreaker_addon"
VARIANTS = [
    {"palette_id": "palette/a", "subgeometry_tag": "Paint_A", "equipped": True, "exterior_material_sidecar": "a.json"},
    {"palette_id": "palette/b", "subgeometry_tag": "Paint_B", "equipped": False, "exterior_material_sidecar": None, "parts": [{"children": [1, 2]}, {"children": [5]}]},
    {"palette_id": "palette/c", "subgeometry_tag": "Paint_C", "equipped": False, "exterior_material_sidecar": "c.json"},
]

EXPORTER = """#!{python}
import json, os, pathlib, sys
folder, words = pathlib.Path("{folder}"), sys.argv
if "query" in words:
    print("EntityClassDefinition.Class_B\\tx @Paint_B\\nEntityClassDefinition.Class_C\\tx @Paint_C"); sys.exit()
print(words[3], pathlib.Path(words[4]).name, bool(os.environ.get("SB_PLACEHOLDERS_ONLY")), "--skip-existing-assets" in words, file=open(folder / "ran", "a"))
rows, root = json.loads((folder / "variants.json").read_text()), pathlib.Path(words[4])
if "--loadout-aliases" in words:
    paint = json.loads(pathlib.Path(words[words.index("--loadout-aliases") + 1]).read_text())["additions"][0]["class"]
    for row in rows: row["equipped"] = row["palette_id"] == "palette/" + paint[-1].lower()
for file, text in (("Packages/x/scene.blend", ""), ("Packages/x/paints.json", json.dumps({{"paint_variants": rows}})), ("Data/a.png", "")):
    if (root / file).exists(): continue
    (root / file).parent.mkdir(parents=True, exist_ok=True); (root / file).write_text(text)
"""
BLENDER = """#!{python}
import json, pathlib, sys
job = json.loads(sys.argv[-1])
if job["do"] == "build":
    assert pathlib.Path(job["scene"]).is_file()
    print('RAN ["starbreaker_addon/ui.py", "starbreaker_addon/manifest.py"]'); print("TIMES {{}}")
else:
    for target in job["files"].values(): pathlib.Path(target).write_text(pathlib.Path("{folder}/snapshot.json").read_text())
"""


def snapshot(colour: float, material: str, palette: str) -> dict:
    """The hull, part 1, which the paint names, part 3, which it does not name, and an object of the interior."""
    ref = f"@Material:{colour}{material}{palette}"  # a reference is a digest of the content

    def obj(child):
        custom = {"starbreaker_palette_id": palette, "starbreaker_instance_json": "{}"} | ({} if child is None else {"starbreaker_scene_child": child})
        return {"type": "MESH", "data": None, "modifiers": [], "settings": {}, "custom": custom, "slots": [{"material": ref}]}
    return {"blend": "/x/Packages/Ship/scene.blend", "content": {"objects": {"hull": obj(-1), "wing": obj(1), "seat": obj(3), "bed": obj(None)}},
            "table": {ref: {"name": material, "custom": {"palette": palette}, "tree": {"colour": colour}}}}


class FleetCompareTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.modules = sources.build_modules(ADDON)

    def test_one_paint_with_its_own_mtl_and_one_with_colours_only(self) -> None:
        self.assertEqual({name: row["palette_id"] for name, row in test_paints(VARIANTS).items()},
                         {"paint_mtl": "palette/c", "paint_colours": "palette/b"})
        self.assertEqual(test_paints(VARIANTS[:1]), {})
        self.assertEqual(named_children(VARIANTS, "palette/b"), {1, 2, 5})

    def test_the_class_of_a_paint_comes_from_the_tag_that_it_gives(self) -> None:
        query = "2 record(s) matched.\nEntityClassDefinition.Paint_100i_Fleetweek_Blue\tPaint_100i @Paint_100i_FW_Blue\n"
        self.assertEqual(paint_classes(query), {"paint_100i_fw_blue": "Paint_100i_Fleetweek_Blue"})

    def test_a_paint_compares_what_is_drawn_and_not_names(self) -> None:
        fresh = snapshot(0.1, "Paint", "palette/a")
        self.assertEqual(paint_rows(fresh, snapshot(0.1, "Paint of the table", "palette/b"), {1}), ([], 0))
        rows, kept = paint_rows(fresh, snapshot(0.2, "Paint", "palette/a"), {1})
        self.assertEqual(([row["where"].split("/")[1] for row in rows], kept), (["hull", "wing"], 2))

    def test_the_case_of_a_picture_name_counts_for_the_ship_and_not_for_a_paint(self) -> None:
        def ship(name: str, digest: str = "1") -> dict:
            made = snapshot(0.1, "Paint", "palette/a")
            for block in made["table"].values():
                block["file"] = {"path": f"/x/Data/{name}.png", "bytes": 4, "sha256": digest}
            return made
        self.assertEqual(paint_rows(ship("genericGrime"), ship("genericgrime"), {1}), ([], 0))
        self.assertTrue(paint_rows(ship("genericGrime"), ship("genericgrime", "2"), {1})[0], "another picture")
        self.assertTrue(own_rows(ship("genericGrime"), ship("genericgrime")), "the ship as it is stays strict")

    def test_a_paint_compares_what_a_pass_made_and_not_the_interior(self) -> None:
        fresh, changed = snapshot(0.1, "Paint", "palette/a"), snapshot(0.2, "Paint", "palette/a")
        for row in (fresh, changed):  # a projected decal: no object of the package, so it can be on the hull
            row["content"]["objects"]["decal"] = {**row["content"]["objects"]["bed"], "custom": {}}
        rows, kept = paint_rows(fresh, changed, {1})
        self.assertEqual(([row["where"].split("/")[1] for row in rows], kept), (["decal", "hull", "wing"], 2))

    def test_a_projected_decal_on_a_kept_object_keeps_its_material_too(self) -> None:
        """A decal draws a copy of the material of its receiver, so it cannot have the paint when the receiver keeps its look."""
        def ship(colour: float, receiver: str, shape: str = "a", bed: float | None = None) -> dict:
            row = snapshot(colour, "Paint", "palette/a")
            (ref, block), = row["table"].items()
            mesh, own = f"@Mesh:{shape}{ref}", f"@Material:bed{bed or colour}"
            row["table"] |= {mesh: {"slots": [ref], "shape": shape}, own: {**block, "tree": {"colour": bed or colour}}}
            objects = row["content"]["objects"]
            objects["bed"]["slots"] = [{"material": own}]
            objects["decal"] = {**objects["bed"], "custom": {"starbreaker_decal_projector": "1.2"}, "slots": [], "data": mesh,
                                "parent": [receiver, "OBJECT", ""]}
            return row

        def decal_rows(fresh: dict, changed: dict) -> int:
            return sum(row["where"].startswith("objects/decal") for row in paint_rows(fresh, changed, {1})[0])
        self.assertEqual(decal_rows(ship(0.1, "bed"), ship(0.2, "bed")), 0)
        self.assertTrue(decal_rows(ship(0.1, "wing"), ship(0.2, "wing")), "the paint names the receiver")
        self.assertTrue(decal_rows(ship(0.1, "bed", bed=0.5), ship(0.2, "bed", bed=0.5)), "the receiver is the same in both")
        self.assertTrue(decal_rows(ship(0.1, "bed"), ship(0.2, "bed", "b")), "another shape")
        without = ship(0.2, "bed")
        del without["content"]["objects"]["decal"]
        self.assertTrue(decal_rows(ship(0.1, "bed"), without), "the decal is missing")

    def test_the_number_in_the_name_of_a_relief_copy_is_not_compared(self) -> None:
        def ship(name: str, receivers: list[str]) -> dict:
            row = snapshot(0.1, name, "palette/a")
            for obj in row["content"]["objects"].values():
                obj["custom"]["starbreaker_projector_receivers"] = {"json": [[receiver, 1] for receiver in receivers]}
            return row
        old = ship("pom__host_relief_1abde558 + projector_o1", ["a__host_relief_00000001", "b__host_relief_00000002"])
        new = ship("pom__host_relief_22f7d561 + projector_o1", ["a__host_relief_00000004", "b__host_relief_00000003"])
        self.assertEqual(own_rows(old, new), [])
        self.assertTrue(own_rows(old, ship("pom__host_relief_22f7d561 + projector_o2", ["a__host_relief_00000004", "b__host_relief_00000003"])))
        self.assertTrue(own_rows(old, ship("pom__host_relief_22f7d561 + projector_o1", ["a__host_relief_00000004"])))

    def test_the_light_sampling_of_a_glow_that_a_kept_part_shares_is_not_compared(self) -> None:
        def glow(sampling: str, seat: str, colour: float = 0.1) -> dict:
            row = snapshot(colour, "Glow", "palette/a")
            (ref, block), = row["table"].items()
            row["table"] = {f"{ref}{kind}": {**block, "cycles": {"emission_sampling": kind, "other": 1}} for kind in {sampling, seat}}
            for name, obj in row["content"]["objects"].items():
                obj["slots"] = [{"material": f"{ref}{seat if name in ('seat', 'bed') else sampling}"}]
            return row
        fresh, changed = glow("AUTO", "AUTO"), glow("NONE", "AUTO")
        self.assertEqual(paint_rows(fresh, changed, {1}), ([], 0))
        self.assertTrue(paint_rows(glow("AUTO", "NONE"), changed, {1})[0], "no kept part shared it")
        self.assertTrue(paint_rows(fresh, glow("NONE", "NONE"), {1})[0], "the material was not split")
        self.assertTrue(paint_rows(fresh, glow("NONE", "AUTO", 0.2), {1})[0], "another colour")
        for block in changed["table"].values():
            block["cycles"]["other"] = 2
        self.assertTrue(paint_rows(fresh, changed, {1})[0], "another setting")

    def test_a_paint_has_another_palette_name_on_the_ship_than_in_the_table(self) -> None:
        def named(colour: float, palette: str, seat: str) -> dict:
            row = snapshot(colour, "Paint", palette)
            for part in ("bed", "seat"):  # the interior, and a part that the paint does not name
                row["content"]["objects"][part]["custom"]["starbreaker_palette_id"] = seat
            tree, = (block["tree"] for block in row["table"].values())
            tree["links"] = {f"PALETTE_<palette {palette}> [Color]": [f"PALETTE_<palette {palette}> [UV]"]}
            return row
        fresh = named(0.1, "palette/paint_b", "palette/paint_b")
        self.assertEqual(paint_rows(fresh, named(0.1, "palette/b", "palette/a"), {1}), ([], 0))
        self.assertTrue(paint_rows(fresh, named(0.2, "palette/b", "palette/a"), {1})[0], "other colours under the other name")
        both = named(0.1, "palette/b", "palette/a")
        both["content"]["objects"]["wing"]["custom"]["starbreaker_palette_id"] = "palette/c"
        self.assertTrue(paint_rows(fresh, both, {1, 3})[0], "one palette there is two palettes here")

    def test_the_ship_as_it_is_compares_all_but_the_notes_of_the_new_way(self) -> None:
        old, new = snapshot(0.1, "Paint", "palette/a"), snapshot(0.1, "Paint", "palette/a")
        for obj in old["content"]["objects"].values():
            obj["custom"].pop("starbreaker_scene_child", None)
        new["content"]["objects"]["hull"]["custom"] |= {"starbreaker_export_root": "/x/new", "starbreaker_game_match_materials": "{}"}
        self.assertEqual(own_rows(old, new), [])
        self.assertIn("starbreaker_scene_child", new["content"]["objects"]["wing"]["custom"], "the snapshot stays as it was")
        new["content"]["objects"]["hull"]["custom"]["starbreaker_other"] = 1
        self.assertEqual([row["where"] for row in own_rows(old, new)], ["objects/hull/custom/starbreaker_other"])

    def test_a_glow_list_that_is_gone_or_wrong_is_a_difference(self) -> None:
        old, new = snapshot(0.1, "Paint", "palette/a"), snapshot(0.1, "Paint", "palette/a")
        old["content"]["objects"]["hull"]["custom"]["starbreaker_shared_glow_control"] = "a"
        self.assertTrue(own_rows(old, new))
        new["content"]["objects"]["hull"]["custom"]["starbreaker_shared_glow_control"] = "b"
        self.assertTrue(own_rows(old, new))
        new["content"]["objects"]["hull"]["custom"]["starbreaker_shared_glow_control"] = "a"
        self.assertEqual(own_rows(old, new), [])

    def test_only_what_the_table_keeps_for_another_paint_is_left_out(self) -> None:
        paints, active = json.dumps({"paints": [{"id": "a"}, {"id": "b"}]}), "b"
        shown = {"hide_render": False, "hide_viewport": False}
        hidden = {"hide_render": True, "hide_viewport": True}
        kept = lambda custom, **state: other_paint.kept_for_another_paint(custom, other_paint.paint_number(paints, active), **state)
        decal = {"starbreaker_decal_projector": "x", "starbreaker_paint_hidden": [0, 1]}
        self.assertEqual(kept(decal, **hidden), "decal")
        self.assertIsNone(kept(decal, **shown), "a decal that another paint draws and that shows now is a fault")
        self.assertIsNone(kept(decal | {"starbreaker_paint_hidden": [1, 0]}, **hidden), "a decal of this paint that is hidden is a fault")
        self.assertIsNone(kept({"starbreaker_paint_hidden": [0, 1]}, **hidden), "only the decals of a projector: the old way has every other object")
        lift = lambda number, group, on: other_paint.lift_kept({"starbreaker_paint_lifts": [0, number]}, 1, group, on)
        self.assertEqual(lift(-1, "starbreaker_decal_offset", False), "off")
        self.assertIsNone(lift(-1, "starbreaker_decal_offset", True), "this paint has no decal there, and the modifier is on")
        self.assertEqual(lift(3, "starbreaker_decal_offset_3", True), "group")
        self.assertIsNone(lift(3, "starbreaker_decal_offset_2", True), "the group of another paint")
        self.assertIsNone(lift(3, "starbreaker_decal_offset_3", False))
        self.assertIsNone(lift(0, "starbreaker_decal_offset", True))
        self.assertIsNone(other_paint.paint_number(None, None), "a file with no table")

    def test_the_offset_of_another_paint_goes_and_the_group_of_this_one_has_the_plain_name(self) -> None:
        offset = {"name": "StarBreaker Decal Offset", "vertex_group": "starbreaker_decal_offset_3", "strength": 1.0}
        objects = {name: {"custom": {other_paint.NOTE: note} if note else {}, "modifiers": [{"name": "Other"}, dict(offset)]}
                   for name, note in (("off", "off"), ("group", "group"), ("plain", None))}
        other_paint.plain_offsets({"content": {"objects": objects}})
        self.assertEqual(objects["off"], {"custom": {}, "modifiers": [{"name": "Other"}]})
        self.assertEqual(objects["group"], {"custom": {}, "modifiers": [{"name": "Other"}, offset | {"vertex_group": "starbreaker_decal_offset"}]})
        self.assertEqual(objects["plain"]["modifiers"][1], offset)

    def digests(self, **changed: str) -> dict[str, str]:
        """``made_from`` of the add-on in this checkout, with one file changed for each name in ``changed``."""
        files = {sources.ADDON + path.relative_to(ADDON).as_posix(): "0" for path in ADDON.rglob("*.*") if "__pycache__" not in path.parts}
        files |= {f"crates/{name}": "0" for name in ("starbreaker-3d/src/pipeline/blend_assembly/rig.rs", "a/tests/b.rs")}
        for path in changed.values():
            self.assertIn(path, files)
            files[path] = "1"
        groups = sources.source_groups("\n".join(f"100644 blob {digest}\t{path}" for path, digest in sorted(files.items())), self.modules)
        return {"commit": json.dumps(changed)} | {name: json.dumps(group) for name, group in groups.items()}

    def test_only_a_file_that_makes_the_old_way_drops_a_snapshot(self) -> None:
        old = {"made_from": self.digests()}
        for path in ("ui.py", "preferences.py", "character/operators.py", "character/finished_items.py"):
            self.assertTrue(still_counts(old, self.digests(file=sources.ADDON + path), "own"), path)
        for path in ("runtime/importer/emission_gate.py", "runtime/paint_table.py", "runtime/constants.py", "manifest.py"):
            self.assertFalse(still_counts(old, self.digests(file=sources.ADDON + path), "own"), path)
        self.assertTrue(still_counts(old, self.digests(file="crates/a/tests/b.rs"), "own"))
        self.assertFalse(still_counts(old, self.digests(file="crates/starbreaker-3d/src/pipeline/blend_assembly/rig.rs"), "paints"))
        self.assertFalse(still_counts(old, self.digests(file=sources.ADDON + "ui.py"), "new"))
        self.assertFalse(still_counts(old | {"why": "the export failed"}, self.digests(), "own"))
        self.assertFalse(still_counts(None, self.digests(), "own"))

    def test_the_old_way_of_a_commit_with_no_builder_is_made_by_the_last_one_that_has_it(self) -> None:
        def git(*arguments: str) -> bytes:
            asked.append(arguments)
            return b"100644 blob" if arguments[:2] == ("ls-tree", "old") else b"" if arguments[0] == "ls-tree" else b"last\n"
        asked: list[tuple[str, ...]] = []
        with mock.patch.object(sources, "git", git):
            self.assertEqual((sources.builder_commit("old"), sources.builder_commit("new")), ("old", "last"))
        self.assertEqual(asked[-1], ("rev-parse", "last-material-builder^{commit}"))

    def test_new_code_is_accepted_only_when_the_old_way_of_the_seen_ships_is_the_same(self) -> None:
        def write(root: Path, code: str, colour: float) -> None:
            folder = root / "ships" / "A"
            folder.mkdir(parents=True, exist_ok=True)
            (folder / "state.json").write_text(json.dumps({"parts": {"own": {"made_from": {"commit": code, "addon": code, "exporter": code}}}}))
            save_snapshot(snapshot(colour, "Paint", "palette/a"), folder / "own.json.gz")
        with tempfile.TemporaryDirectory() as folder:
            saved, fresh = Path(folder, "saved"), Path(folder, "fresh")
            write(saved, "1", 0.1)
            old, now = {"made_from": {"commit": "1", "addon": "1", "exporter": "1"}}, {"commit": "2", "addon": "2", "exporter": "2"}
            write(fresh, "2", 0.2)
            self.assertFalse(sources.accept(saved, fresh, ["A"]))
            self.assertFalse(still_counts(old, now, "own", sources.accepted(saved)))
            write(fresh, "2", 0.1)
            with mock.patch.object(sources, "without_relief_numbers", lambda snapshot: snapshot | {"blend": "random"}):
                seen = []
                with mock.patch.object(sources, "Comparison", lambda old, new: seen.append((old["blend"], new["blend"])) or argparse.Namespace(rows=[])):
                    self.assertTrue(sources.accept(saved, fresh, ["A"]))
            self.assertEqual(seen, [("random", "random")], "the random number of a relief copy is no new code")
            self.assertTrue(still_counts(old, now, "own", sources.accepted(saved)))
            self.assertFalse(still_counts(old, now | {"addon": "3"}, "own", sources.accepted(saved)))

    def test_a_saved_old_way_counts_only_for_the_parts_that_were_the_same(self) -> None:
        def write(root: Path, code: str, layout: str, glow: str) -> None:
            folder = root / "ships" / "A"
            folder.mkdir(parents=True)
            made = {"made_from": {"commit": code, "addon": code, "exporter": code}}
            (folder / "state.json").write_text(json.dumps({"parts": {"own": made, "paint_mtl": made}}))
            row = snapshot(0.1, "Paint", "palette/a")
            row["content"]["objects"]["hull"]["custom"]["starbreaker_instance_json"] = f"Data/hull__m1-{layout * 24}_LOD0.blend"
            save_snapshot(row, folder / "own.json.gz")
            row["content"]["objects"]["hull"]["custom"]["glow"] = glow
            save_snapshot(row, folder / "paint_mtl.json.gz")
        with tempfile.TemporaryDirectory() as folder:
            saved, fresh = Path(folder, "saved"), Path(folder, "fresh")
            write(saved, "1", "a", "hull.mtl")
            write(fresh, "2", "b", "paint.mtl")
            self.assertTrue(sources.accept(saved, fresh, ["A"]))
            old, now = {"made_from": {"commit": "1", "addon": "1", "exporter": "1"}}, {"commit": "2", "addon": "2", "exporter": "2"}
            self.assertTrue(still_counts(old, now, "own", sources.accepted(saved)))
            self.assertFalse(still_counts(old, now, "paint_mtl", sources.accepted(saved)))
            self.assertFalse(still_counts(old, now, "paint_colours", sources.accepted(saved)), "no ship had this part")

    def test_the_layout_id_of_a_mesh_file_is_compared_unless_the_old_way_is_from_other_code(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            args = argparse.Namespace(folder=Path(folder), paint_ships=None)
            ship = fleet_compare.Ship(args, "A")
            for file, layout in (("own", "a"), ("new", "b")):
                row = snapshot(0.1, "Paint", "palette/a")
                row["content"]["objects"]["hull"]["custom"]["starbreaker_instance_json"] = f"Data/hull__m1-{layout * 24}_LOD0.blend"
                save_snapshot(row, ship.folder / f"{file}.json.gz")
            for code, verdict in (("1", "SAME"), ("2", "NOT THE SAME")):
                ship.state["parts"]["own"] = {"made_from": {"commit": code, "addon": code, "exporter": code}}
                with mock.patch.object(fleet_compare, "file_problems", lambda *_: []):
                    ship.compare({"own": ship.folder / "new.json.gz"}, {"commit": "2", "addon": "2", "exporter": "2"})
                self.assertEqual(ship.state["compare"]["own"]["verdict"], verdict)

    def test_the_next_ship_exports_while_one_is_in_blender_and_two_are_on_the_disk(self) -> None:
        log, lock, on_disk, most = [], threading.Lock(), set(), []

        def run(command, check):
            name, inside = command[command.index("--ships", command.index("last")) + 1], command[-1]
            with lock:
                log.append((command[0], inside, name, "start"))
                on_disk.add(name)
                most.append(len(on_disk))
            time.sleep(0.02 if inside == "exports" else 0.1)
            with lock:
                log.append((command[0], inside, name, "end"))
                if inside == "blender" or name == "B":
                    on_disk.discard(name)
            return argparse.Namespace(returncode=int(name == "B"))  # the exports of B fail
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(fleet_compare.subprocess, "run", run), \
                mock.patch.object(fleet_compare, "Ship", lambda args, name: argparse.Namespace(missing=lambda: name != "done")):
            args = argparse.Namespace(folder=Path(folder), ships=["A", "B", "C", "done", "D", "E"], free=0, slot="blender-slot --", export_slot="cargo-slot --")
            fleet_compare.fleet(args, ["last"])
        self.assertEqual([row[2] for row in log if row[1:2] + row[3:] == ("exports", "end")], ["A", "B", "C", "D", "E"])
        self.assertEqual([row[2] for row in log if row[1:2] + row[3:] == ("blender", "end")], ["A", "C", "D", "E"])
        self.assertEqual({(row[0], row[1]) for row in log}, {("cargo-slot", "exports"), ("blender-slot", "blender")})
        self.assertEqual(max(most), 2)
        self.assertLess(log.index(("cargo-slot", "exports", "C", "start")), log.index(("blender-slot", "blender", "A", "end")))

    @unittest.skipIf(os.name == "nt", "the stand-in programs are scripts with a #! line, which Windows does not start")
    def test_a_ship_goes_through_both_turns_with_a_stand_in_exporter_and_blender(self) -> None:
        commit = sources.git("rev-parse", "HEAD").decode().strip()
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            (folder / "bin").mkdir()
            (folder / "archive-id").write_text("x")
            (folder / "variants.json").write_text(json.dumps(VARIANTS))
            (folder / "snapshot.json").write_text(json.dumps(snapshot(0.1, "Paint", "palette/a") | {"features": {"built_slots": 3}, "problems": []}))
            exporter, blender = folder / "bin" / f"starbreaker-{commit}", folder / "blender"
            exporter.write_text(EXPORTER.format(python=sys.executable, folder=folder))
            blender.write_text(BLENDER.format(python=sys.executable, folder=folder))
            for program in (exporter, blender):
                program.chmod(0o755)
            command = [str(folder), "--commit", commit, "--last-builder", commit, "--ships", "A,B", "--parts", "own,paints,new", "--p4k", "x", "--blender", str(blender), "--free", "0"]
            fleet_compare.main(command)
            for ship in ("A", "B"):
                state = json.loads((folder / "ships" / ship / "state.json").read_text())
                self.assertEqual({part: row.get("why") for part, row in state["parts"].items()}, dict.fromkeys(("own", "paint_mtl", "paint_colours", "new")))
                self.assertEqual(state["parts"]["own"]["not_in_sources"], ["starbreaker_addon/ui.py"])
                self.assertEqual({name: row["differences"] for name, row in state["compare"].items()}, dict.fromkeys(("own", "paint_mtl", "paint_colours", "back"), 0))
                self.assertFalse((folder / "work" / ship).exists())
            before = (folder / "ran").read_text()
            self.assertEqual([line for line in before.splitlines() if line.startswith("A ")],
                             ["A own True False", "A paint_mtl True True", "A paint_colours True True", "A new False False"],
                             "the two ways of the ship as it is are both full exports")
            fleet_compare.main(command)
            self.assertEqual((folder / "ran").read_text(), before, "a ship that is done is not done twice")
            path = folder / "ships" / "A" / "state.json"
            state = json.loads(path.read_text())
            verdicts = state["compare"]
            path.write_text(json.dumps(state | {"compare": {}}))
            fleet_compare.main([*command, "--compare"])
            self.assertEqual(json.loads(path.read_text())["compare"], verdicts, "the same verdicts from what is saved")
            self.assertEqual((folder / "ran").read_text(), before, "with no export and no Blender")
            for part in ("own", "new"):  # ready exports
                subprocess.run([exporter, "entity", "export", "C", folder / "made" / "C" / part], check=True)
            pictures = [folder / "made" / "C" / part / "Data" / "a.png" for part in ("own", "new")]
            times = [picture.stat().st_mtime_ns for picture in pictures]
            (folder / "ran").unlink()
            fleet_compare.main([*command, "--ships", "C", "--made", str(folder / "made")])
            self.assertEqual((folder / "ran").read_text().splitlines(), ["C paint_mtl True True", "C paint_colours True True"], "only what is not ready is exported")
            self.assertEqual([picture.stat().st_mtime_ns for picture in pictures], times, "the ready exports stay as they are")
            state = json.loads((folder / "ships" / "C" / "state.json").read_text())
            self.assertEqual({row["verdict"] for row in state["compare"].values()}, {"SAME"})
            replaces = exporter.with_name(f"{exporter.name}-replaces-paint")
            replaces.write_text(EXPORTER.format(python=sys.executable, folder=folder).replace("print(words[3]", 'print("replaces", words[3]'))
            replaces.chmod(0o755)
            (folder / "ran").unlink()
            fleet_compare.main([*command, "--ships", "D"])
            self.assertEqual([line.split(" ")[:3] for line in (folder / "ran").read_text().splitlines()],
                             [["D", "own", "True"], ["replaces", "D", "paint_mtl"], ["replaces", "D", "paint_colours"], ["D", "new", "False"]],
                             "only a paint is exported with the build that replaces the paint of the ship")

    def test_every_paint_is_in_the_proof_or_named(self) -> None:
        more = [*VARIANTS, {"palette_id": "palette/d", "subgeometry_tag": "Paint_D"}, {"palette_id": "palette/e", "subgeometry_tag": None}]
        self.assertEqual({name: row["palette_id"] for name, row in test_paints(more, every=True).items()},
                         {"paint_mtl": "palette/c", "paint_colours": "palette/b", "paint_d": "palette/d"})
        self.assertEqual(fleet_compare.not_equipped(more), ["palette/e"])

    def test_the_paint_on_the_ship_is_in_the_table_under_the_id_of_its_palette(self) -> None:
        with mock.patch.dict(sys.modules, {"bpy": mock.MagicMock()}):
            from fleet_compare_table import not_in_both
        own, b, c = (argparse.Namespace(id=f"palette/{name}", authored=name == "paint_a") for name in ("paint_a", "b", "c"))
        self.assertEqual(not_in_both(VARIANTS, [own, b, c]), [])
        self.assertEqual(not_in_both(VARIANTS, [own, b]), ["palette/c is in paints.json and not in the table"])
        self.assertEqual(not_in_both(VARIANTS[:2], [own, b, c]), ["palette/c is in the table and not in paints.json"])

    def test_an_old_glow_copy_must_be_found_on_its_own_object(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            args = argparse.Namespace(folder=Path(temporary), paint_ships=None, every_paint=True)
            ship = fleet_compare.Ship(args, "A")
            ship.state |= {"paints": {"paint_mtl": {"id": "palette/c", "named": [1]}}, "parts": {"new": {"strict": {"old_glow": "wing", "builders": {}}}}}
            good, bad = (snapshot(0.1, "Paint", "palette/c") | {"features": {"built_slots": 4}, "problems": []} for _ in range(2))
            bad["table"]["@Material:old"] = {"name": "Paint__shared_glow", "custom": {}, "tree": {"colour": 0.9}}
            bad["content"]["objects"]["wing"]["slots"] = [{"material": "@Material:old"}]
            files = {name: ship.folder / f"{name}.json.gz" for name in ("paint_mtl", "new-paint_mtl", "new-old_glow")}
            for (name, file), content in zip(files.items(), (good, good, bad)):
                save_snapshot(content, file)
            for left, found in ((files["new-old_glow"], True), (files["new-paint_mtl"], False)):
                ship.compare({"paint_mtl": files["new-paint_mtl"], "old_glow": left}, {"commit": "c"})
                self.assertEqual(ship.state["compare"]["paint_mtl"]["verdict"], "SAME")
                self.assertEqual(ship.state["old_glow"]["found"], found)
                self.assertNotIn("old_glow", ship.state["compare"])

    def test_the_paint_table_says_why_the_new_way_failed(self) -> None:
        for new, why in (({}, "not run"), ({"new": {"why": "no memory"}}, "no memory")):
            with self.subTest(why), tempfile.TemporaryDirectory() as temporary:
                args = argparse.Namespace(folder=Path(temporary), paint_ships=None, every_paint=True, ships=["A"])
                ship = fleet_compare.Ship(args, "A")
                ship.state |= {"paints": {"paint_mtl": {"id": "palette/c", "own_mtl": True}}, "parts": new}
                ship.store()
                output = io.StringIO()
                with contextlib.redirect_stdout(output):
                    fleet_compare.every_paint_table(args)
                rows = [line.strip("| ").split(" | ") for line in output.getvalue().splitlines() if line.startswith("| A ")]
                self.assertEqual([(row[1], row[3], row[8].rstrip(" |")) for row in rows], [(paint, "?", why) for paint in ("own", "palette/c", "back to own")])

    def test_a_room_has_no_paints_and_its_path_is_no_folder(self) -> None:
        with tempfile.TemporaryDirectory() as name:
            args = argparse.Namespace(folder=Path(name), p4k="data", archive_id="1", full_exports=False, paint_ships=None, every_paint=False, made=None)
            ship = fleet_compare.Ship(args, "pu\\hab\\room_a.socpak")
            self.assertEqual(ship.folder, Path(name, "ships", "pu_hab_room_a.socpak"))
            commands = []

            def run(_label, command, **_environment):
                commands.append([str(part) for part in command])
                scene = Path(command[4], "Packages", "room_a", "scene.blend")
                scene.parent.mkdir(parents=True)
                scene.touch()
                return 1.0
            with mock.patch.object(ship, "run", run):
                ship.export_old("own", {"commit": "c"})
            self.assertEqual(commands[0][1:4], ["socpak", "export", "pu\\hab\\room_a.socpak"])
            self.assertEqual(ship.state["paints"], {})  # asked and none: the paint parts are not missing

    def test_paint_parts_that_were_not_chosen_are_not_missing_and_never_read_same(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            (folder / "paint-ships").write_text("A\n")
            commit = sources.git("rev-parse", "HEAD").decode().strip()
            (folder / "ships" / "B").mkdir(parents=True)  # the part 'own' wrote which paints the ship has
            (folder / "ships" / "B" / "state.json").write_text(json.dumps({"parts": {}, "compare": {}, "paints": {"paint_mtl": {"id": "palette/c", "named": []}}}))
            command = [str(folder), "--commit", commit, "--last-builder", commit, "--approved", commit, "--ships", "A,B", "--paint-ships", str(folder / "paint-ships"), "--table"]
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                fleet_compare.main(command)
            rows = {line.split(" | ")[0].strip("| "): line.strip("| ").split(" | ") for line in output.getvalue().splitlines() if line.startswith(("| A ", "| B "))}
            choice = "not run, the owner's choice"
            self.assertEqual(rows["A"], ["A"] + ["not run"] * 7)
            self.assertEqual(rows["B"], ["B", "not run", choice, choice, "not run", choice, choice, choice])
            args = argparse.Namespace(folder=folder, parts=list(fleet_compare.PARTS), paint_ships={"A"}, same={}, commit_from={}, approved_from={})
            self.assertEqual(fleet_compare.Ship(args, "A").missing(), ["own", "paints", "approved", "new"])
            ship = fleet_compare.Ship(args, "B")
            self.assertEqual(ship.missing(), ["own", "new"])
            ship.exports["new"] = (folder / "scene.blend", 0.0)
            with mock.patch.object(ship, "finish", return_value={}) as finish:
                ship.state["parts"]["new"] = {"seconds": {}}
                ship.new()
            self.assertEqual(finish.call_args.args[-1], {}, "the new way changes to no paint")


if __name__ == "__main__":
    unittest.main()
