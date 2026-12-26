"""Every ship, the old way (the add-on builds all materials) against the new way (the exporter does). WOR-4017, WOR-3923

    uv run python blender_addon/scripts/fleet_compare.py <folder> --commit <sha> [--approved <sha>] \
        --ships <A,B or a file> [--parts own,paints,approved,new] [--slot "<command> --"] [--p4k <Data.p4k>] [--blender <program>]
    uv run python blender_addon/scripts/fleet_compare.py <folder> --commit <sha> --table

One ship after the other: export, finish in Blender, save what is in the files, compare, delete the export. The exports of
one commit share the pictures and meshes that do not change (``--skip-existing-assets``; ``--full-exports`` does not). The parts:

- ``own``: the old way of the ship as it is. - ``paints``: the old way of two test paints, each a fresh export with that
  paint on the ship: the first with its own ``.mtl`` and the first with colours only. - ``approved``: ``own`` with the
  exporter and add-on of ``--approved``. - ``new``: the new way, then a change to each paint and back, and the compare.

``<folder>/bin/starbreaker-<sha>`` is the exporter of a commit. The one of ``--commit`` is built with
``fleet_compare_placeholders.patch``: with ``SB_PLACEHOLDERS_ONLY`` set it leaves every material to the add-on. The add-on comes
from git. Results: ``<folder>/ships/<ship>/<part>.json.gz`` (``ready_file_check.py`` reads them) and ``state.json``
with the times, the reasons and what each snapshot was made from.

A part that is there is not made again, unless the add-on or the exporter code behind its records and meshes changed:
``made_from`` has a digest for each, and ``<folder>/sources/<sha>.json`` the files. A stopped run goes on where it was.
``--slot`` is put before the command of each ship, so that a queue gives one turn for each ship.
Exit code: 0 every part is there and SAME, 1 not.
"""

from __future__ import annotations

import argparse
from collections import Counter
import hashlib
import io
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import time

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
from ready_file_check import Comparison, file_problems, read_snapshot, save_snapshot  # noqa: E402

PARTS = ("own", "paints", "approved", "new")
PAINT_PORT = "hardpoint_paint"
#: The files that make the old way. ``writer`` has what only the finished materials need, and is not part of it.
SOURCES = {
    "addon": lambda path: path.startswith("blender_addon/starbreaker_addon/"),
    "writer": lambda path: path.startswith(("crates/starbreaker-nodes/", "crates/starbreaker-3d/src/pipeline/blend_assembly/")),
    "exporter": lambda path: path.startswith(("crates/", "cli/", "Cargo.lock")),
}


# -- what a snapshot was made from -------------------------------------------------


def source_groups(tree: str) -> dict[str, dict[str, str]]:
    """``git ls-tree -r`` as group -> file -> digest. A file is in the first group that takes it; tests are in none."""
    groups: dict[str, dict[str, str]] = {name: {} for name in SOURCES}
    for line in tree.splitlines():
        about, path = line.split("\t")
        if "/tests" in path or path.endswith((".md", "_tests.rs")):
            continue
        group = next((name for name, takes in SOURCES.items() if takes(path)), None)
        if group:
            groups[group][path] = about.split()[2]
    return groups


def made_from(folder: Path, commit: str) -> dict[str, str]:
    """The commit and a digest of each group of its files."""
    commit = git("rev-parse", commit).decode().strip()
    groups = source_groups(git("ls-tree", "-r", commit).decode())
    target = folder / "sources" / f"{commit}.json"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(groups, indent=1), encoding="utf-8")
    return {"commit": commit} | {name: hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()[:16]
                                 for name, files in groups.items()}


def still_counts(old: dict | None, now: dict, part: str) -> bool:
    """Is a snapshot made from ``old`` the same with the code of ``now``?"""
    if old is None or "why" in old:
        return False
    if part == "new":
        return old["made_from"]["commit"] == now["commit"]
    return all(old["made_from"][name] == now[name] for name in ("addon", "exporter"))


def git(*arguments: str) -> bytes:
    return subprocess.run(["git", "-C", str(SCRIPTS.parents[1]), *arguments], check=True, capture_output=True).stdout


def addon_folder(folder: Path, commit: str) -> Path:
    """The ``blender_addon`` folder of a commit."""
    target = folder / "addon" / commit
    if not target.is_dir():
        part = target.with_name(f"{commit}.{os.getpid()}.part")
        archive = git("archive", f"{commit}:blender_addon", "starbreaker_addon")
        tarfile.open(fileobj=io.BytesIO(archive)).extractall(part, filter="data")
        part.rename(target)
    return target


# -- the paints --------------------------------------------------------------------


def test_paints(variants: list[dict]) -> dict[str, dict]:
    """One paint with its own .mtl and one with colours only, where the ship has them."""
    others = [row for row in variants if not row.get("equipped") and row.get("palette_id") and row.get("subgeometry_tag")]
    found = {
        "paint_mtl": next((row for row in others if row.get("exterior_material_sidecar")), None),
        "paint_colours": next((row for row in others if not row.get("exterior_material_sidecar")), None),
    }
    return {name: row for name, row in found.items() if row}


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


def paint_rows(fresh: dict, changed: dict, named: set[int]) -> tuple[list[dict], int]:
    """The differences between a fresh export with a paint and a change to that paint, and how many are on objects that the
    paint does not name: these keep the look of the export after a change (the owner's ruling, WOR-3930)."""
    rows = Comparison(look(fresh), look(changed)).rows
    children = {name: obj["custom"].get("starbreaker_scene_child") for name, obj in changed["content"]["objects"].items()}
    kept = {name for name, child in children.items() if child is not None and child not in named}
    ours = [row for row in rows if row["where"].split("/")[1] not in kept]
    return ours, len(rows) - len(ours)


# -- one ship ----------------------------------------------------------------------


class Ship:
    def __init__(self, args: argparse.Namespace, name: str) -> None:
        self.args, self.name = args, name
        self.folder = args.folder / "ships" / name
        self.work = args.folder / "work" / name  # the exports and .blend files: deleted at the end
        self.logs = args.folder / "logs" / "ships" / name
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
                if not all(still_counts(self.state["parts"].get(name), now[part], part) for name in names[part])]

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
        command = [self.args.folder / "bin" / f"starbreaker-{commit}", "entity", "export", self.name, root, "--p4k", self.args.p4k,
                   "--kind", "decomposed", "--lod", "0", "--mip", "4", "--materials", "all"]
        if paint:
            aliases = self.work / f"{label}.aliases.json"
            aliases.write_text(json.dumps({
                "entity": f"EntityClassDefinition.{self.name}", "archive_build_id": self.args.archive_id, "aliases": [],
                "additions": [{"port": PAINT_PORT, "class": paint, "evidence": "fleet_compare.py: the test paint is on the ship"}]}))
            command += ["--loadout-aliases", aliases]
        if base and not self.args.full_exports:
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

    def finish(self, label: str, scene: Path, source: dict, paints: dict[str, str] | None = None) -> dict[str, dict]:
        """The add-on finishes the scene. Returns the row and the snapshot of each state, the snapshots saved."""
        out = self.work / f"{label}-out"
        out.mkdir()
        states = ["own", *paints, "back"] if paints else ["own"]
        build = self.blender(f"build-{label}", {"do": "build", "addon": str(addon_folder(self.args.folder, source["commit"])), "scene": str(scene),
                                                "out": str(out), "finished": paints is not None, "paints": paints or {}})
        times = next(json.loads(line[6:]) for line in reversed((self.logs / f"build-{label}.log").read_text(errors="replace").splitlines())
                     if line.startswith("TIMES "))
        read = self.blender(f"read-{label}", {"do": "read", "files": {str(out / f"{s}.blend"): str(out / f"{s}.json") for s in states}})
        start, found = time.time(), {}
        for state in states:
            name = label if state == "own" else f"{label}-{state}"
            snapshot = json.loads((out / f"{state}.json").read_text(encoding="utf-8"))
            save_snapshot(snapshot, self.folder / f"{name}.json.gz")
            found[state] = snapshot
        shutil.rmtree(out)
        self.state["parts"][label] = {
            "made_from": source, "seconds": {"export": self.exports[label][1], "build": build, "read": read, "save": round(time.time() - start, 1), "steps": times},
            "bytes": sum((self.folder / f"{label if s == 'own' else f'{label}-{s}'}.json.gz").stat().st_size for s in states),
            "features": found["own"]["features"], "problems": file_problems(found["own"], [])[:20]}
        return found

    def attempt(self, label: str, call) -> None:
        """Do one part. A part that fails has its reason in the state, and the others go on."""
        try:
            call()
        except (RuntimeError, ValueError, OSError, subprocess.TimeoutExpired) as error:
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
            self.state["paints"] = {name: {"id": row["palette_id"], "class": self.args.paint_classes.get(row["subgeometry_tag"].lower()),
                                           "named": sorted(named_children(variants, row["palette_id"]))}
                                    for name, row in test_paints(variants).items()}
        self.exports[label] = scene, seconds

    def finish_old(self, label: str, source: dict) -> None:
        self.finish(label, self.exports[label][0], source)

    def new(self) -> None:
        paints = self.state["paints"] or {}
        found = self.finish("new", self.exports["new"][0], self.args.commit_from, {name: paint["id"] for name, paint in paints.items()})
        start = time.time()
        for state, snapshot in found.items():
            reference = self.folder / f"{'own' if state == 'back' else state}.json.gz"
            if not reference.is_file():
                self.state["compare"][state] = {"verdict": "NO OLD WAY"}
                continue
            old, kept = read_snapshot(reference), 0
            if state in paints:
                rows, kept = paint_rows(old, snapshot, set(paints[state]["named"]))
            else:
                rows = Comparison(old, snapshot).rows
            problems = file_problems(snapshot, [])
            (self.folder / f"differences-{state}.json").write_text(json.dumps(rows, indent=1), encoding="utf-8")
            self.state["compare"][state] = {
                "verdict": "NOT THE SAME" if rows else "SAME, BUT NOT READY" if problems else "SAME", "differences": len(rows),
                "kept_by_ruling": kept, "problems": problems[:20], "commit": self.args.commit_from["commit"],
                "materials": sum(ref.startswith("@Material:") for ref in snapshot["table"]),
                "nodes": sum(ref.startswith("@Node:") for ref in snapshot["table"])}
        self.state["parts"]["new"]["seconds"]["compare"] = round(time.time() - start, 1)

    def do(self) -> None:
        shutil.rmtree(self.work, ignore_errors=True)  # what a stopped run left
        self.work.mkdir(parents=True)
        todo, start = self.missing(), time.time()
        if "paints" in todo and self.state["paints"] is None and "own" not in todo:
            todo.insert(0, "own")  # the old way of the ship says which paints it has
        release, bare = self.args.commit_from, {"SB_PLACEHOLDERS_ONLY": "1"}
        try:
            # All exports first: the time of a file tells the exporter that it can stay.
            if "own" in todo:
                self.attempt("own", lambda: self.export_old("own", release, **bare))
            paints = {name: paint for name, paint in (self.state["paints"] or {}).items()
                      if "paints" in todo and not still_counts(self.state["parts"].get(name), release, "paints")}
            for name, paint in paints.items():
                self.attempt(name, lambda: self.export_old(name, release, paint, **bare))
            if "new" in todo:
                self.attempt("new", lambda: self.exports.update(new=self.export("new", release["commit"])))
            if "approved" in todo:
                self.attempt("approved", lambda: self.export_old("approved", self.args.approved_from))
            # The add-on writes the time of a picture into the material file. An export at another moment must give the same.
            for file in self.work.glob("*/Data/**/*"):
                os.utime(file, (0, 0))
            for label in self.exports:
                source = self.args.approved_from if label == "approved" else release
                if label != "new":
                    self.attempt(label, lambda: self.finish_old(label, source))
            if "new" in self.exports:
                self.attempt("new", self.new)
        finally:
            shutil.rmtree(self.work, ignore_errors=True)
        print(f"{self.name}: {time.time() - start:.0f} s; {json.dumps({k: v['verdict'] for k, v in self.state['compare'].items()})}", flush=True)


# -- the fleet ---------------------------------------------------------------------


def table(args: argparse.Namespace) -> int:
    """A row for each ship. Returns how many are not good."""
    bad, verdicts, seconds, size = 0, Counter(), Counter(), 0
    print("| Ship | " + " | ".join(("Old way", "Paints", "Approved", "New: open", "New: .mtl paint", "New: colour paint", "New: back")) + " |\n|" + "---|" * 8)
    for name in args.ships:
        ship = Ship(args, name)
        parts, compare = ship.state["parts"], ship.state["compare"]
        cell = lambda part: "-" if part not in parts else parts[part].get("why") or "saved"
        paints = ship.state["paints"]
        result = [compare[s]["verdict"] + (f" ({compare[s]['differences']})" if compare[s].get("differences") else "") if s in compare
                  else "no such paint" if paints is not None and s.startswith("paint_") and s not in paints else parts.get("new", {}).get("why", "-")
                  for s in ("own", "paint_mtl", "paint_colours", "back")]
        good = not ship.missing() and all(row["verdict"] == "SAME" for row in compare.values())
        bad += not good
        verdicts.update(row["verdict"] for row in compare.values())
        for part, row in parts.items():
            size += row.get("bytes", 0)
            for step, took in row.get("seconds", {}).items():
                if step != "steps":
                    seconds[f"{part} {step}"] += took
        print(f"| {name} | {cell('own')} | " + ("-" if paints is None else ", ".join(cell(p) for p in paints) or "none") + f" | {cell('approved')} | " + " | ".join(result) + " |")
    print(f"\n{len(args.ships) - bad} of {len(args.ships)} ships good; {dict(verdicts)}; snapshots {size / 1e6:.0f} MB; hours: "
          + ", ".join(f"{step} {took / 3600:.2f}" for step, took in seconds.most_common()))
    return bad


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--approved", help="the commit of the approved renders, for the part of that name")
    parser.add_argument("--ships", required=True, help="entity names, comma separated, or a file with one on each line")
    parser.add_argument("--parts", default=",".join(PARTS))
    parser.add_argument("--slot", default="", help="put before the command of each ship")
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)  # this call has the turn
    parser.add_argument("--p4k", type=Path)
    parser.add_argument("--blender", default=os.environ.get("BLENDER_BIN") or shutil.which("blender"))
    parser.add_argument("--full-exports", action="store_true", help="share no file between the exports of a ship")
    parser.add_argument("--free", type=int, default=75, help="GiB that the disk must have free before a ship")
    parser.add_argument("--table", action="store_true", help="only print the table")
    arguments = sys.argv[1:] if argv is None else argv
    args = parser.parse_args(arguments)
    args.folder, args.parts = args.folder.resolve(), args.parts.split(",")
    listed = Path(args.ships)
    args.ships = listed.read_text().split() if listed.is_file() else args.ships.split(",")
    if set(args.parts) - set(PARTS) or "approved" in args.parts and not args.approved:
        parser.error(f"--parts takes {', '.join(PARTS)}; 'approved' needs --approved")
    args.commit_from = made_from(args.folder, args.commit)
    args.approved_from = made_from(args.folder, args.approved) if args.approved else None
    if args.table:
        return bool(table(args))
    if not args.blender or not args.p4k:
        parser.error("give --blender and --p4k")
    if not args.inside:
        for name in args.ships:
            if not Ship(args, name).missing():
                continue
            # The last --ships counts.
            subprocess.run([*shlex.split(args.slot), sys.executable, str(Path(__file__).resolve()), *arguments, "--ships", name, "--inside"], check=False)
        return bool(table(args))
    if shutil.disk_usage(args.folder).free < args.free * 2**30:
        print(f"{args.ships[0]}: not started, less than {args.free} GiB free", flush=True)
        return 1
    exporter = args.folder / "bin" / f"starbreaker-{args.commit_from['commit']}"
    query = subprocess.run([exporter, "dcb", "query", "--p4k", args.p4k, "--filter", "*Paint_*",
                            "EntityClassDefinition.Components[SAttachableComponentParams].AttachDef.Tags"], check=True, capture_output=True, text=True)
    args.paint_classes = paint_classes(query.stdout)
    args.archive_id = (args.folder / "archive-id").read_text().strip()
    for name in args.ships:
        Ship(args, name).do()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
