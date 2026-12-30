"""Every ship, the old way (the add-on builds all materials) against the new way (the exporter does). WOR-4017, WOR-3923

    uv run python blender_addon/scripts/fleet_compare.py <folder> --commit <sha> [--approved <sha>] \
        --ships <A,B or a file> [--parts own,paints,approved,new] [--paint-ships <file>] [--export-slot "<command> --"] [--slot "<command> --"] \
        [--p4k <Data.p4k>] [--blender <program>]
    uv run python blender_addon/scripts/fleet_compare.py <folder> --commit <sha> --table | --compare
    uv run python blender_addon/scripts/fleet_compare.py <folder> --commit <sha> --ships <A,B> --accept <other folder>

One ship after the other: export, finish in Blender, save what is in the files, compare, delete the export. The exports of
one commit share the pictures and meshes that do not change (``--skip-existing-assets``; ``--full-exports`` does not), but
``own`` and ``new`` are always full. The parts
(``--every-paint``: all paints of the ship in place of two, WOR-3919):

- ``own``: the old way of the ship as it is. - ``paints``: the old way of two test paints, each a fresh export with that
  paint on the ship: the first with its own ``.mtl`` and the first with colours only. - ``approved``: ``own`` with the
  exporter and add-on of ``--approved``. - ``new``: the new way, then a change to each paint and back, and the compare.

``<folder>/bin/starbreaker-<sha>`` is the exporter of a commit. The one of ``--commit`` is built with
``fleet_compare_placeholders.patch``: with ``SB_PLACEHOLDERS_ONLY`` set it leaves every material to the add-on. The add-on comes
from git: for the old way of a commit after WOR-3924, the last one with a material builder (the tag ``last-material-builder``). Results: ``<folder>/ships/<ship>/<part>.json.gz`` (``ready_file_check.py`` reads them) and ``state.json``
with the times, the reasons and what each snapshot was made from.

A part that is there is not made again, unless a file that makes the old way changed (``fleet_compare_sources.py``). When one
changed: make the old way of a few ships with the new commit in another folder, then ``--accept`` that folder. When they are
the same, all saved ones stay. A stopped run goes on where it was. When a rule of the compare
changed: ``--compare`` gives new verdicts from what is saved. Not compared: materials that the new way keeps in the file for another
lighting mode or paint and that no object uses now.

A name with ``.socpak`` in it is a room: the text that finds it in the archive (``<folder>\\<room>.socpak``). It has the
parts ``own``, ``approved`` and ``new``, and no paints. Another Blender version needs its own ``<folder>``.

``--export-slot`` and ``--slot`` are put before the two commands of each ship, its exports and its work in Blender, so that a
queue gives a turn for each. The next ship exports while this one is in Blender; at most two ships are on the disk.
Exit code: 0 every part is there and SAME, 1 not.
"""

from __future__ import annotations

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import threading
import time

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
from ready_file_check import Comparison, file_problems, read_snapshot, save_snapshot  # noqa: E402
from fleet_compare_sources import LAST_BUILDER, accept, accepted, addon_folder, builder_commit, codes, made_from, still_counts, without_layout_ids, without_relief_numbers  # noqa: E402

PARTS = ("own", "paints", "approved", "new")
PAINT_PORT = "hardpoint_paint"
NOT_CHOSEN = "not run, the owner's choice"


# -- the paints --------------------------------------------------------------------


def test_paints(variants: list[dict], every: bool = False) -> dict[str, dict]:
    """One paint with its own .mtl and one with colours only, where the ship has them. ``every``: the others after them."""
    others = [row for row in variants if not row.get("equipped") and row.get("palette_id") and row.get("subgeometry_tag")]
    found = {
        "paint_mtl": next((row for row in others if row.get("exterior_material_sidecar")), None),
        "paint_colours": next((row for row in others if not row.get("exterior_material_sidecar")), None),
    }
    found = {name: row for name, row in found.items() if row}
    if every:
        found |= {f"paint_{row['palette_id'].rpartition('/')[2]}": row for row in others if row not in found.values()}
    return found


def not_equipped(variants: list[dict]) -> list[str]:
    """The paints that no export can have on the ship: a proof of every paint must name them."""
    return [str(row.get("palette_id")) for row in variants if not row.get("equipped") and not (row.get("palette_id") and row.get("subgeometry_tag"))]


def paint_classes(query: str) -> dict[str, str]:
    """The tag that a paint gives its ship (``@<tag>`` in the tags of the item) -> the class of the item."""
    classes = {}
    for line in query.splitlines():
        name, _, tags = line.partition("\t")
        for tag in tags.split():
            if tag.startswith("@"):
                classes.setdefault(tag[1:].lower(), name.partition(".")[2])
    return classes


def named_children(variants: list[dict], paint: str) -> set[int]:
    """The numbers of the parts that ``paints.json`` names for this paint. A paint changes these and the hull."""
    row = next(row for row in variants if row["palette_id"] == paint)
    return {child for part in row.get("parts") or [] for child in part["children"]}


# -- the compare of two exports ----------------------------------------------------


def look(snapshot: dict) -> dict:
    """What the objects draw, with no names and no custom properties: two exports with another paint on the ship have other
    palettes, records and names for the same materials."""
    objects = {
        name: {"slots": [slot["material"] for slot in obj["slots"]], "data": obj["data"], "modifiers": obj["modifiers"],
               "hidden": [obj["settings"].get("hide_render"), obj["settings"].get("hide_viewport")]}
        for name, obj in snapshot["content"]["objects"].items() if obj["type"] == "MESH"
    }
    table = {ref: {key: value for key, value in block.items() if key not in {"name", "custom", "library"}} if isinstance(block, dict) else block
             for ref, block in snapshot["table"].items()}
    return {"blend": snapshot["blend"], "content": {"objects": objects}, "table": table}


# What the exporter notes in the file for a later change, and folders. The add-on's own way does not write them, and nothing
# in the file is drawn from them: the materials that they point to are used at a switch of the lighting mode or the paint.
NOTES = {"starbreaker_scene_child", "starbreaker_game_match_materials", "starbreaker_game_match_registry",
         "starbreaker_palette_scope_map", "starbreaker_export_root"}


def own_rows(old: dict, new: dict) -> list[dict]:
    """The differences between the two ways of a ship as it is: everything but the ``NOTES`` and the numbers
    of the relief copies."""
    def without_notes(snapshot: dict) -> dict:
        objects = {}
        for name, obj in snapshot["content"]["objects"].items():
            objects[name] = {**obj, "custom": {key: value for key, value in obj["custom"].items() if key not in NOTES}}
        return {**snapshot, "content": {**snapshot["content"], "objects": objects}}
    return Comparison(*(without_relief_numbers(without_notes(snapshot)) for snapshot in (old, new))).rows


def with_palette_names(fresh: dict, pairs: set[tuple[str, str]]) -> dict:
    """``fresh`` with the palette names of the other file. A paint on the ship has the name of its record, and in the paint
    table the name of its row. Only a name that always goes with one other name changes; the colours stay and are compared."""
    text = json.dumps(fresh)
    for a, b in pairs:
        if a != b and sum(a == x for x, _ in pairs) == sum(b == y for _, y in pairs) == 1 and f"<palette {b}>" not in text:
            text = text.replace(f"<palette {a}>", f"<palette {b}>")
    return json.loads(text)


def with_split_glows(fresh: dict, changed: dict, kept: set[str]) -> dict:
    """``changed`` with the light sampling of ``fresh`` for a glow that a part in ``kept`` shares there and not here.
    The add-on picks it from how evenly the glow is lit over all faces of the material (``emission_gate.py``). A fresh export has one
    material for the kept and the painted parts; after a change the kept parts have their own, so each is measured over fewer
    faces and both values are right. It changes the noise of a render and not the light (WOR-4045)."""
    def slots(snapshot: dict) -> dict[tuple[str, int], str]:
        return {(name, index): ref for name, obj in snapshot["content"]["objects"].items() for index, ref in enumerate(obj["slots"]) if ref}
    before, after, table = slots(fresh), slots(changed), dict(changed["table"])
    shared = {ref for (name, _), ref in before.items() if name in kept}
    split = set(after.values()) - {ref for (name, _), ref in after.items() if name in kept}
    for ref in split:
        old = {before.get(slot) for slot, shown in after.items() if shown == ref}
        cycles = [snapshot["table"][key].get("cycles") or {} for snapshot, key in ((changed, ref), *((fresh, key) for key in old & shared))]
        if len(old) == 1 and old <= shared and all("emission_sampling" in values for values in cycles):
            table[ref] = {**table[ref], "cycles": {**cycles[0], "emission_sampling": cycles[1]["emission_sampling"]}}
    return {**changed, "table": table}


HULL = -1  # its ``starbreaker_scene_child``: ``paints.json`` has no number for it, and each paint changes it


def paint_rows(fresh: dict, changed: dict, named: set[int]) -> tuple[list[dict], int]:
    """The differences between a fresh export with a paint and a change to that paint, and how many are on objects that the
    paint does not name: these keep the look of the export after a change (the owner's ruling, WOR-3930). That holds for a
    part in no row and for the interior: an object of the package with no number. An object that a pass made is compared, but not
    the materials of a projected decal on a kept object with another look: they are copies of the materials of that object.
    Two exports can write the name of one picture in another case, so here only its size and content count (WOR-4111)."""
    named = named | {HULL}
    before, after = (snapshot["content"]["objects"] for snapshot in (fresh, changed))
    children = {name: obj["custom"].get("starbreaker_scene_child") for name, obj in after.items()}
    kept = {name for name, child in children.items()
            if child not in named and (child is not None or "starbreaker_instance_json" in after[name]["custom"])}
    pairs = {tuple(objects[name]["custom"].get("starbreaker_palette_id") for objects in (before, after)) for name, child in children.items() if child in named and name in before}
    old, new = with_palette_names(look(fresh), {pair for pair in pairs if all(pair)}), look(changed)
    rows = Comparison(old, with_split_glows(old, new, kept), any_case=True).rows
    receivers = kept & {row["where"].split("/")[1] for row in rows}
    copies = {name for name, obj in after.items() if obj["custom"].get("starbreaker_decal_projector") is not None
              and obj["parent"] and obj["parent"][0] in receivers}

    def is_kept(row: dict) -> bool:
        _, name, *path = row["where"].split("/")
        return name in kept or name in copies and (path[:1] == ["slots"] or path[:2] == ["data", "slots"])
    ours = [row for row in rows if not is_kept(row)]
    return ours, len(rows) - len(ours)


# -- one ship ----------------------------------------------------------------------


def folder_name(name: str) -> str:
    """The folder of a ship or a room. The path of a room has characters that a folder cannot have."""
    return re.sub(r"[^A-Za-z0-9_.-]+", "_", name)


class Ship:
    def __init__(self, args: argparse.Namespace, name: str) -> None:
        self.args, self.name = args, name
        self.not_chosen = {"paints", "approved"} if args.paint_ships is not None and name not in args.paint_ships else set()
        self.folder = args.folder / "ships" / folder_name(name)
        self.work = args.folder / "work" / folder_name(name)  # the exports and .blend files: deleted at the end
        self.logs = args.folder / "logs" / "ships" / folder_name(name)
        for folder in (self.folder, self.logs):
            folder.mkdir(parents=True, exist_ok=True)
        self.bases: dict[str, Path] = {}  # commit -> its first export
        self.exports: dict[str, tuple[Path, float]] = {}  # part -> scene.blend, seconds
        self.path = self.folder / "state.json"
        self.state = json.loads(self.path.read_text()) if self.path.is_file() else {"parts": {}, "compare": {}, "paints": None}

    def store(self) -> None:
        part = self.path.with_suffix(".part")
        part.write_text(json.dumps(self.state, indent=1), encoding="utf-8")
        part.replace(self.path)

    def missing(self) -> list[str]:
        """The parts that are still to do. ``paints`` is there when each test paint has its snapshot."""
        paints = self.state["paints"]
        names = {"own": ["own"], "approved": ["approved"], "new": ["new"], "paints": list(paints) if paints is not None else ["?"]}
        now = {part: self.args.approved_from if part == "approved" else self.args.commit_from for part in PARTS}
        return [part for part in self.args.parts
                if part not in self.not_chosen and not all(still_counts(self.state["parts"].get(name), now[part], name, self.args.same) for name in names[part])]

    def run(self, label: str, command: list, **environment: str) -> float:
        """Run a program, its output in a log. Returns the seconds."""
        start = time.time()
        log = self.logs / f"{label}.log"
        temporary = self.work / "tmp"
        temporary.mkdir(parents=True, exist_ok=True)
        with open(log, "w", encoding="utf-8") as handle:
            code = subprocess.run([str(part) for part in command], stdout=handle, stderr=subprocess.STDOUT, timeout=4 * 3600,
                                  env={**os.environ, "TMPDIR": str(temporary), **environment}).returncode
        if code:
            lines = [line.strip() for line in log.read_text(errors="replace").splitlines() if line.strip()]
            last = [line for line in lines if "Error" in line or line.startswith("error")] or lines
            raise RuntimeError(f"{label}: exit {code}: {' '.join(last[-1:])[:300]}")
        return round(time.time() - start, 1)

    def export(self, label: str, commit: str, paint: str | None = None, **environment: str) -> tuple[Path, float]:
        """Export the ship. Returns its scene.blend and the seconds."""
        root, base = self.work / label, self.bases.get(commit)
        made = self.args.made and self.args.made / folder_name(self.name) / label
        if made and made.is_dir():
            # Real copies: ``do_exports`` sets the times of the files, and others can use the ready export.
            shutil.copytree(made, root)
            self.bases.setdefault(commit, root)
            scene, = root.glob("Packages/*/scene.blend")
            return scene, 0.0
        command = [self.args.folder / "bin" / f"starbreaker-{commit}", "socpak" if ".socpak" in self.name else "entity", "export", self.name, root, "--p4k", self.args.p4k,
                   "--kind", "decomposed", "--lod", "0", "--mip", "4", "--materials", "all"]
        if paint:
            aliases = self.work / f"{label}.aliases.json"
            aliases.write_text(json.dumps({
                "entity": f"EntityClassDefinition.{self.name}", "archive_build_id": self.args.archive_id, "aliases": [],
                "additions": [{"port": PAINT_PORT, "class": paint, "evidence": "fleet_compare.py: the test paint is on the ship"}]}))
            command += ["--loadout-aliases", aliases]
            # The exporter does not take a paint for a port that the ship itself fills (300i). A test build that does can stand beside it.
            replaces = self.args.folder / "bin" / f"starbreaker-{commit}-replaces-paint"
            command[0] = replaces if replaces.is_file() else command[0]
        # ``own`` is the first export. An export that shares files names them as they are on the disk, and takes another picture for
        # some lights, so ``new`` is a full one too: the two ways of the ship are made in the same way.
        if base and label != "new" and not self.args.full_exports:
            # Hard links: the exporter puts a new file in place of an old one and never writes into it.
            shutil.copytree(base / "Data", root / "Data", copy_function=os.link)
            command += ["--skip-existing-assets"]
        seconds = self.run(f"export-{label}", command, **environment)
        self.bases.setdefault(commit, root)
        scene, = root.glob("Packages/*/scene.blend")
        return scene, seconds

    def blender(self, label: str, job: dict) -> float:
        return self.run(label, [self.args.blender, "-b", "-t", "4", "--factory-startup", "--python-exit-code", "1",
                                "--python", SCRIPTS / "fleet_compare_blender.py", "--", json.dumps(job)])

    def finish(self, label: str, scene: Path, source: dict, paints: dict[str, str] | None = None) -> dict[str, Path]:
        """The add-on finishes the scene. Returns the saved snapshot of each state. A big ship has only one in memory at a time."""
        out = self.work / f"{label}-out"
        out.mkdir()
        addon = source["commit"] if paints is not None else builder_commit(source["commit"], self.args.last_builder)
        build = self.blender(f"build-{label}", {"do": "build", "addon": str(addon_folder(self.args.folder, addon)), "scene": str(scene),
                                                "out": str(out), "finished": paints is not None, "paints": paints or {}, "every": self.args.every_paint,
                                                "named": {name: self.state["paints"][name]["named"] for name in paints or {}}})
        said = {word: json.loads(text) for line in (self.logs / f"build-{label}.log").read_text(errors="replace").splitlines()
                for word, _, text in [line.partition(" ")] if word in ("TIMES", "TABLE", "STRICT")}
        times, strict = said["TIMES"], said.get("STRICT")
        states = ["own", *paints, "back"] if paints else ["own"]
        states += ["old_glow"] if strict and strict["old_glow"] else []
        # One Blender for each state, one after the other: the memory of a state goes back to the PC before the next one.
        read = round(sum(self.blender(f"read-{label}-{s}", {"do": "read", "files": {str(out / f"{s}.blend"): str(out / f"{s}.json")}}) for s in states), 1)
        start, found = time.time(), {}
        for state in states:
            name = label if state == "own" else f"{label}-{state}"
            snapshot = json.loads((out / f"{state}.json").read_text(encoding="utf-8"))
            found[state] = self.folder / f"{name}.json.gz"
            save_snapshot(snapshot, found[state])
            if state == "own":
                features, problems = snapshot["features"], file_problems(snapshot, [])[:20]
        shutil.rmtree(out)
        self.state["parts"][label] = {
            "made_from": source, "seconds": {"export": self.exports[label][1], "build": build, "read": read, "save": round(time.time() - start, 1), "steps": times},
            "bytes": sum(file.stat().st_size for file in found.values()),
            "features": features, "not_in_sources": [] if paints is not None else self.not_in_sources(label, source), "problems": problems,
            **({"table": said["TABLE"]} if "TABLE" in said else {}), **({"strict": strict} if strict else {})}
        return found

    def not_in_sources(self, label: str, source: dict) -> list[str]:
        """The add-on files that ran in the build and are not in ``sources``: a change in one of them would go unseen."""
        ran = next(json.loads(line[4:]) for line in (self.logs / f"build-{label}.log").read_text(errors="replace").splitlines() if line.startswith("RAN "))
        listed = json.loads((self.args.folder / "sources" / f"{source['commit']}.json").read_text())["addon"]
        return sorted(name for name in ran if f"blender_addon/{name}" not in listed)

    def attempt(self, label: str, call) -> None:
        """Do one part. A part that fails has its reason in the state, and the others go on."""
        try:
            call()
        except Exception as error:  # noqa: BLE001  the reason is in the table, and the part is still to do
            self.state["parts"][label] = {"why": f"{type(error).__name__}: {error}"[:600]}
            print(f"{self.name} {label}: FAILED {error}", flush=True)
        self.store()

    def export_old(self, label: str, source: dict, paint: dict | None = None, **environment: str) -> None:
        scene, seconds = self.export(label, source["commit"], paint and paint["class"], **environment)
        rows = scene.with_name("paints.json")
        variants = json.loads(rows.read_text())["paint_variants"] if rows.is_file() else []
        if paint and [row["palette_id"] for row in variants if row.get("equipped")] != [paint["id"]]:
            raise RuntimeError(f"the paint {paint['class']} is not on the ship after the export")
        if label == "own":
            self.state["not_equipped"] = not_equipped(variants)
            self.state["paints"] = {name: {"id": row["palette_id"], "own_mtl": bool(row.get("exterior_material_sidecar")), "class": self.args.paint_classes.get(row["subgeometry_tag"].lower()),
                                           "named": sorted(named_children(variants, row["palette_id"]))}
                                    for name, row in test_paints(variants, self.args.every_paint).items()}
        self.exports[label] = scene, seconds

    def finish_old(self, label: str, source: dict) -> None:
        self.finish(label, self.exports[label][0], source)

    def new(self) -> None:
        paints = {} if self.not_chosen else self.state["paints"] or {}
        found = self.finish("new", self.exports["new"][0], self.args.commit_from, {name: paint["id"] for name, paint in paints.items()})
        start = time.time()
        self.compare(found, self.args.commit_from)
        self.state["parts"]["new"]["seconds"]["compare"] = round(time.time() - start, 1)

    def compare_saved(self) -> None:
        """The verdicts again, from the saved snapshots: after a change of the rules, with no export and no Blender."""
        if "made_from" in self.state["parts"].get("new", {}):
            files = {state: self.folder / f"new{'' if state == 'own' else f'-{state}'}.json.gz" for state in ("own", *(self.state["paints"] or {}), "back", "old_glow")}
            self.compare({state: file for state, file in files.items() if file.is_file()},
                         self.state["parts"]["new"]["made_from"])
            self.store()

    def compare(self, found: dict[str, Path], source: dict) -> None:
        """The verdict of each state of the new way against the old way. ``old_glow`` is the first paint with a fault."""
        paints = self.state["paints"] or {}
        for state, file in found.items():
            paint = next(iter(paints), None) if state == "old_glow" else state
            reference = self.folder / f"{'own' if state == 'back' else paint}.json.gz"
            if not reference.is_file():
                self.state["compare"][state] = {"verdict": "NO OLD WAY"}
                continue
            old, snapshot, kept = read_snapshot(reference), read_snapshot(file), 0
            if paint in paints:
                rows, kept = paint_rows(old, snapshot, set(paints[paint]["named"]))
            else:
                if codes(self.state["parts"]["own"]["made_from"]) != codes(source):  # a saved old way that ``accept`` lets count
                    old, snapshot = without_layout_ids(old), without_layout_ids(snapshot)
                rows = own_rows(old, snapshot)
            problems = file_problems(snapshot, [])
            (self.folder / f"differences-{state}.json").write_text(json.dumps(rows, indent=1), encoding="utf-8")
            if state == "old_glow":
                extra = [row for row in rows if row not in json.loads((self.folder / f"differences-{paint}.json").read_text(encoding="utf-8"))]
                left = self.state["parts"]["new"]["strict"]["old_glow"]
                hit = [row for row in extra if row["where"].split("/")[1] == left]
                self.state["old_glow"] = {"object": left, "found": bool(hit), "row": hit[:1], "extra": len(extra)}
                continue
            self.state["compare"][state] = {
                "verdict": "NOT THE SAME" if rows else "SAME, BUT NOT READY" if problems else "SAME", "differences": len(rows),
                "kept_by_ruling": kept, "problems": problems[:20], "commit": source["commit"],
                "materials": sum(ref.startswith("@Material:") for ref in snapshot["table"]),
                "nodes": sum(ref.startswith("@Node:") for ref in snapshot["table"])}

    def do_exports(self) -> None:
        """All exports of the ship. ``exports.json`` in its work folder says what the Blender turn has to do."""
        shutil.rmtree(self.work, ignore_errors=True)  # what a stopped run left
        self.work.mkdir(parents=True)
        todo, start = self.missing(), time.time()
        if "paints" in todo and self.state["paints"] is None and "own" not in todo:
            todo.insert(0, "own")  # the old way of the ship says which paints it has
        release, bare = self.args.commit_from, {"SB_PLACEHOLDERS_ONLY": "1"}
        # All exports first: the time of a file tells the exporter that it can stay.
        if "own" in todo:
            self.attempt("own", lambda: self.export_old("own", release, **bare))
        paints = {name: paint for name, paint in (self.state["paints"] or {}).items()
                  if "paints" in todo and not still_counts(self.state["parts"].get(name), release, name, self.args.same)}
        for name, paint in paints.items():
            self.attempt(name, lambda: self.export_old(name, release, paint, **bare))
        if "new" in todo:
            self.attempt("new", lambda: self.exports.update(new=self.export("new", release["commit"])))
        if "approved" in todo:
            self.attempt("approved", lambda: self.export_old("approved", self.args.approved_from))
        # The add-on writes the time of a picture into the material file. An export at another moment must give the same.
        for file in self.work.glob("*/Data/**/*"):
            os.utime(file, (0, 0))
        (self.work / "exports.json").write_text(json.dumps({label: [str(scene), seconds] for label, (scene, seconds) in self.exports.items()}))
        print(f"{self.name}: exports {', '.join(self.exports) or 'none'} in {time.time() - start:.0f} s", flush=True)

    def do_blender(self) -> None:
        start = time.time()
        self.exports = {label: (Path(scene), seconds) for label, (scene, seconds) in json.loads((self.work / "exports.json").read_text()).items()}
        for label in self.exports:
            source = self.args.approved_from if label == "approved" else self.args.commit_from
            if label != "new":
                self.attempt(label, lambda: self.finish_old(label, source))
        if "new" in self.exports:
            self.attempt("new", self.new)
        print(f"{self.name}: Blender {time.time() - start:.0f} s; {json.dumps({k: v['verdict'] for k, v in self.state['compare'].items()})}", flush=True)


def every_paint_table(args: argparse.Namespace) -> None:
    """A row for each paint: its cheap check, its change and its compare."""
    print("\n| Ship | Paint | Kind | Slots | Hides | Other pictures | Builder | Change (s) | Compare | Rows left out by ruling |\n|" + "---|" * 10)
    for name in args.ships:
        state = Ship(args, name).state
        new = state["parts"].get("new", {})
        checked, strict, times = new.get("table", {}), new.get("strict") or {}, new.get("seconds", {}).get("steps", {})
        own = next((row for row in checked.get("paints", {}).values() if row["authored"]), None)
        for label, paint in (("own", {"id": "own"}), *(state["paints"] or {}).items(), ("back", {"id": "back to own"})):
            row = checked.get("paints", {}).get(paint["id"], own if label in ("own", "back") else None)
            result = state["compare"].get(label, {})
            kind = "own" if "own_mtl" not in paint else "own .mtl" if paint["own_mtl"] else "colours"
            cells = [row["slots"], len(row["hidden"]), len(set(row["images"]) - set(own["images"] if own else []))] if row else ["not in the table" if checked else "?"] * 3
            builder = "load" if label == "own" else strict.get("builders", {}).get(label, "none" if label in times and strict else "?")
            verdict = result.get("verdict", state["parts"].get(label, {}).get("why") or new.get("why") or "not run")
            count = f" ({result['differences']})" if result.get("differences") else ""
            print("| " + " | ".join(str(cell) for cell in (name, paint["id"], kind, *cells, builder, times.get(label, "?"), verdict + count, result.get("kept_by_ruling", ""))) + " |")
        glow = state.get("old_glow")
        print(f"\n{name}: old glow copy: {glow and (glow['object'], 'FOUND' if glow['found'] else 'NOT FOUND')}; cannot be on the ship: {state.get('not_equipped')}; "
              f"cheap check: {checked.get('problems', 'not run') or 'good'}\n")


# -- the fleet ---------------------------------------------------------------------


def table(args: argparse.Namespace) -> int:
    """A row for each ship. Returns how many are not good."""
    bad, verdicts, seconds, size = 0, Counter(), Counter(), 0
    print("| Ship | " + " | ".join(("Old way", "Paints", "Approved", "New: open", "New: .mtl paint", "New: colour paint", "New: back")) + " |\n|" + "---|" * 8)
    for name in args.ships:
        ship = Ship(args, name)
        parts, compare = ship.state["parts"], ship.state["compare"]
        not_run = NOT_CHOSEN if ship.not_chosen else "not run"  # for what only the ships of --paint-ships do
        cell = lambda part, absent=not_run: absent if part not in parts else parts[part].get("why") or "saved"
        paints = ship.state["paints"]
        result = [compare[s]["verdict"] + (f" ({compare[s]['differences']})" if compare[s].get("differences") else "") if s in compare
                  else "no such paint" if paints is not None and not ship.not_chosen and s.startswith("paint_") and s not in paints else parts.get("new", {}).get("why", "not run" if s == "own" else not_run)
                  for s in ("own", "paint_mtl", "paint_colours", "back")]
        good = not ship.missing() and all(row["verdict"] == "SAME" for row in compare.values())
        bad += not good
        verdicts.update(row["verdict"] for row in compare.values())
        for part, row in parts.items():
            size += row.get("bytes", 0)
            for step, took in row.get("seconds", {}).items():
                if step != "steps":
                    seconds[f"{part} {step}"] += took
        print(f"| {name} | {cell('own', 'not run')} | " + (not_run if paints is None or ship.not_chosen and not set(paints) & set(parts) else ", ".join(cell(p) for p in paints) or "no such paint") + f" | {cell('approved')} | " + " | ".join(result) + " |")
    print(f"\n{len(args.ships) - bad} of {len(args.ships)} ships good; {dict(verdicts)}; snapshots {size / 1e6:.0f} MB; hours: "
          + ", ".join(f"{step} {took / 3600:.2f}" for step, took in seconds.most_common()))
    return bad


def fleet(args: argparse.Namespace, arguments: list[str]) -> None:
    """Two turns of the queue for each ship that has work: its exports, then Blender beside the exports of the next ship."""
    room = threading.Semaphore(2)  # ships on the disk

    def turn(name: str, inside: str, slot: str) -> int:
        # The last --ships counts.
        return subprocess.run([*shlex.split(slot), sys.executable, str(Path(__file__).resolve()), *arguments, "--ships", name, "--inside", inside], check=False).returncode

    def in_blender(name: str) -> None:
        try:
            turn(name, "blender", args.slot)
        finally:
            shutil.rmtree(args.folder / "work" / folder_name(name), ignore_errors=True)
            room.release()

    with ThreadPoolExecutor(1) as pool:
        for name in args.ships:
            if not Ship(args, name).missing():
                continue
            room.acquire()
            while shutil.disk_usage(args.folder).free < args.free * 2**30:
                print(f"{name}: waits, less than {args.free} GiB free", flush=True)
                time.sleep(600)
            if turn(name, "exports", args.export_slot):
                print(f"{name}: the exports did not run", flush=True)
                shutil.rmtree(args.folder / "work" / folder_name(name), ignore_errors=True)
                room.release()
            else:
                pool.submit(in_blender, name)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--approved", help="the commit of the approved renders, for the part of that name")
    parser.add_argument("--last-builder", default=LAST_BUILDER, help="the commit whose add-on makes the old way of a commit with no material builder")
    parser.add_argument("--ships", required=True, help="entity names, comma separated, or a file with one on each line")
    parser.add_argument("--parts", default=",".join(PARTS))
    parser.add_argument("--paint-ships", type=Path, help="a file with the only ships that do 'paints' and 'approved'; without it all do")
    parser.add_argument("--export-slot", default="", help="put before the command that exports a ship")
    parser.add_argument("--slot", default="", help="put before the command that does the Blender work of a ship")
    parser.add_argument("--inside", choices=("exports", "blender"), help=argparse.SUPPRESS)  # this call has the turn
    parser.add_argument("--p4k", type=Path)
    parser.add_argument("--blender", default=os.environ.get("BLENDER_BIN") or shutil.which("blender"))
    parser.add_argument("--full-exports", action="store_true", help="share no file between the exports of a ship")
    parser.add_argument("--every-paint", action="store_true", help="every paint of the ship, with no builder and an old glow copy that the compare must find (WOR-3919)")
    parser.add_argument("--made", type=Path, help="a folder with ready exports, <ship>/<part>, made with the same code and options: they are copied and not made again")
    parser.add_argument("--free", type=int, default=75, help="GiB that the disk must have free before a ship")
    parser.add_argument("--table", action="store_true", help="only print the table")
    parser.add_argument("--compare", action="store_true", help="the verdicts again from what is saved, then the table")
    parser.add_argument("--accept", type=Path, help="a folder with the old way of --ships from new code: each part that is the same as here counts for all ships")
    arguments = sys.argv[1:] if argv is None else argv
    args = parser.parse_args(arguments)
    args.folder, args.parts = args.folder.resolve(), args.parts.split(",")
    listed = Path(args.ships)
    args.ships = listed.read_text().split() if listed.is_file() else args.ships.split(",")
    args.paint_ships = set(args.paint_ships.read_text().split()) if args.paint_ships else None
    if set(args.parts) - set(PARTS) or "approved" in args.parts and not args.approved:
        parser.error(f"--parts takes {', '.join(PARTS)}; 'approved' needs --approved")
    if args.accept:
        return not accept(args.folder, args.accept.resolve(), args.ships)
    args.same = accepted(args.folder)
    args.commit_from = made_from(args.folder, args.commit, args.last_builder)
    args.approved_from = made_from(args.folder, args.approved, args.last_builder) if args.approved else None
    if args.compare:
        for name in args.ships:
            Ship(args, name).compare_saved()
    if args.table or args.compare:
        bad = table(args)
        if args.every_paint:
            every_paint_table(args)
        return bool(bad)
    if not args.blender or not args.p4k:
        parser.error("give --blender and --p4k")
    if not args.inside:
        fleet(args, arguments)
        return bool(table(args))
    if args.inside == "blender":
        for name in args.ships:
            Ship(args, name).do_blender()
        return 0
    exporter = args.folder / "bin" / f"starbreaker-{args.commit_from['commit']}"
    query = subprocess.run([exporter, "dcb", "query", "--p4k", args.p4k, "--filter", "*Paint_*",
                            "EntityClassDefinition.Components[SAttachableComponentParams].AttachDef.Tags"], check=True, capture_output=True, text=True)
    args.paint_classes = paint_classes(query.stdout)
    args.archive_id = (args.folder / "archive-id").read_text().strip()
    for name in args.ships:
        Ship(args, name).do_exports()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
