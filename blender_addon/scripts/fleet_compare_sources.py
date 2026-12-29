"""What a snapshot of ``fleet_compare.py`` was made from, and when a saved one still counts (WOR-4017).

The old way of a ship comes from two groups of files:

- ``addon``: the modules that the material build can reach (``BUILD``, then each import, also one inside a function) and every
  file that is not Python, such as a node library. The panels are not in it, so a change in ``ui.py`` keeps a snapshot.
  An add-on with no material builder (WOR-3924) cannot make the old way: the one of ``LAST_BUILDER`` does (``builder_commit``).
- ``exporter``: all Rust code. The code for finished materials is in files that the old way uses too
  (``blend_assembly.rs``), so no file is known to be for the new way only.

When a file of a group changed, the snapshots made before do not count. They count again when ``accept`` has seen that the
new code makes the same old way of some ships: ``<folder>/same.json`` has the two codes, the names of these ships and the
parts that were the same.
"""

from __future__ import annotations

import ast
import hashlib
import io
import json
import os
import re
from pathlib import Path
import subprocess
import tarfile

from ready_file_check import Comparison, read_snapshot

SCRIPTS = Path(__file__).resolve().parent
ADDON = "blender_addon/starbreaker_addon/"
BUILD = "runtime/package_ops.py"
GROUPS = ("addon", "exporter")
#: The tag on the last commit whose add-on has the material builder, and a file of it.
LAST_BUILDER = "last-material-builder"
BUILDER = "runtime/importer/builders.py"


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


def builder_commit(commit: str, last: str = LAST_BUILDER) -> str:
    """The commit whose add-on makes the old way of ``commit``: ``last`` when it has no builder of its own."""
    return commit if git("ls-tree", commit, ADDON + BUILDER) else git("rev-parse", f"{last}^{{commit}}").decode().strip()


def build_modules(addon: Path) -> set[str]:
    """The files that ``BUILD`` can reach by the relative imports of the add-on, with ``/`` from the add-on folder."""
    found, todo = set(), [addon / BUILD]
    while todo:
        path = todo.pop()
        name = path.relative_to(addon).as_posix()
        if name in found:
            continue
        found.add(name)
        for node in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
            if isinstance(node, ast.ImportFrom) and node.level:
                base = path.parents[node.level - 1].joinpath(*(node.module or "").split("."))
                modules = [_module(base / alias.name) for alias in node.names]
                todo += [module or _module(base) for module in modules if module or _module(base)]
    return found


def _module(path: Path) -> Path | None:
    return next((file for file in (path.with_name(f"{path.name}.py"), path / "__init__.py") if file.is_file()), None)


def source_groups(tree: str, modules: set[str]) -> dict[str, dict[str, str]]:
    """``git ls-tree -r`` as group -> file -> digest, with only the files that make the old way."""
    groups: dict[str, dict[str, str]] = {name: {} for name in GROUPS}
    for line in tree.splitlines():
        about, path = line.split("\t")
        if path.startswith(ADDON):
            group = "addon" if not path.endswith((".py", ".md")) or path.removeprefix(ADDON) in modules else None
        elif "/tests" in path or "/examples/" in path or path.endswith((".md", "_tests.rs")):
            group = None
        else:
            group = "exporter" if path.startswith(("crates/", "cli/", "Cargo.lock")) else None
        if group:
            groups[group][path] = about.split()[2]
    return groups


def made_from(folder: Path, commit: str, last_builder: str = LAST_BUILDER) -> dict[str, str]:
    """The commit and a digest of each group of its files. ``<folder>/sources/<sha>.json`` gets the files."""
    commit = git("rev-parse", commit).decode().strip()
    builder = builder_commit(commit, last_builder)
    modules = build_modules(addon_folder(folder, builder) / "starbreaker_addon")
    groups = {"addon": source_groups(git("ls-tree", "-r", builder).decode(), modules)["addon"],
              "exporter": source_groups(git("ls-tree", "-r", commit).decode(), set())["exporter"]}
    target = folder / "sources" / f"{commit}.json"
    target.parent.mkdir(parents=True, exist_ok=True)
    part = target.with_suffix(f".{os.getpid()}.part")  # two turns of the queue can write it at the same time
    part.write_text(json.dumps(groups, indent=1), encoding="utf-8")
    part.replace(target)
    return {"commit": commit} | {name: hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()[:16]
                                 for name, files in groups.items()}


def codes(source: dict) -> list[str]:
    return [source[name] for name in GROUPS]


def accepted(folder: Path) -> list[dict]:
    path = folder / "same.json"
    return json.loads(path.read_text(encoding="utf-8")) if path.is_file() else []


def still_counts(old: dict | None, now: dict, part: str, same: list[dict] = ()) -> bool:
    """Is a snapshot made from ``old`` the same with the code of ``now``? ``part``: its name in the state, so a paint by its
    own name. ``same``: what ``accept`` wrote."""
    if old is None or "why" in old:
        return False
    if part == "new":
        return old["made_from"]["commit"] == now["commit"]
    before, after = codes(old["made_from"]), codes(now)
    return before == after or any([row["from"], row["to"]] == [before, after] and part in row["parts"] for row in same)


def without_relief_numbers(snapshot: dict) -> dict:
    """``snapshot`` without the number in the name of a relief decal's copy (``pom__host_relief_1abde558 + projector_o1``). It is a
    hash of the identity of the host, which is random on each load (``PER_RUN_PROPS``). A snapshot has no such number at the
    end of a name, but it has the ones in the middle and in the list of a projector. The copy itself is compared (WOR-4045)."""
    return json.loads(re.sub(r"(__host_relief)_[0-9a-f]{8}(?![0-9a-zA-Z_])", r"\1", json.dumps(snapshot)))


def without_layout_ids(snapshot: dict) -> dict:
    """``snapshot`` without the layout ID in the name of a mesh file (``hull__m1-<24 digits>_LOD0.blend``). Only for two files from
    different code: a new exporter can make the ID from more inputs (WOR-4052). The mesh and its slots are compared."""
    return json.loads(re.sub(r"__m1-[0-9a-f]{24}(?=_LOD)", "__m1", json.dumps(snapshot)))


def accept(folder: Path, fresh: Path, ships: list[str]) -> bool:
    """Compare the old way of ``ships`` in the folder ``fresh``, made with new code, with the saved one. A part that is the
    same on each ship that has it (``own``, or one of the paints) counts for the new code too, on every ship. The random number
    of a relief copy and the layout ID of a mesh file are not compared. False when ``own`` does not count."""
    pairs, seen, bad = set(), set(), set()
    for ship in ships:
        old, new = (json.loads((root / "ships" / ship / "state.json").read_text())["parts"] for root in (folder, fresh))
        parts = [part for part in new if part not in ("new", "approved")]
        for part in parts:
            why = new[part].get("why") or old.get(part, {"why": "not saved"}).get("why")
            rows = [] if why else Comparison(*(without_layout_ids(without_relief_numbers(read_snapshot(root / "ships" / ship / f"{part}.json.gz"))) for root in (folder, fresh))).rows
            seen.add(part)
            bad |= {part} if why or rows else set()
            print(f"{ship} {part}: {why or (f'{len(rows)} differences, first {rows[0]}' if rows else 'the same')}", flush=True)
            if not why:
                pairs.add((*codes(old[part]["made_from"]), *codes(new[part]["made_from"])))
        bad |= set() if "own" in parts else {"own"}
    good = sorted(seen - bad)
    if "own" not in good or len(pairs) != 1:
        print(f"not accepted: not the same: {', '.join(sorted(bad))}; {len(pairs)} pairs of codes")
        return False
    pair, = pairs
    rows = accepted(folder) + [{"from": list(pair[:2]), "to": list(pair[2:]), "ships": ships, "parts": good}]
    (folder / "same.json").write_text(json.dumps(rows, indent=1), encoding="utf-8")
    print(f"accepted for {pair[2:]}: {', '.join(good)}, seen on {', '.join(ships)}; to make again: {', '.join(sorted(bad)) or 'none'}")
    return True
