"""The ready-file check: do two saved .blend files hold the same materials? (WOR-3212)

    uv run python blender_addon/scripts/ready_file_check.py <a.blend> <b.blend> \
        [--require pom,skin] [--blender <program>] [--parallel] [--report <file.json>]
    uv run python blender_addon/scripts/ready_file_check.py <a.blend> --save <a.json.gz>

Opens each file in a new background Blender (``ready_file_snapshot.py``, which lists what
is read) and compares objects, slots in order, face-to-slot indices, node trees, links,
group sockets, images and the saved state of the package passes. Exit code: 0 the same
and ready, 1 not the same or not ready, 2 the check did not run.

The files must also be good, not only equal. These fail when both files have them: a
missing image or library, a material with no linked output, a slot that is not built yet,
a file with no built slot, and a feature of ``--require`` with a count of 0 (so a pass
that does nothing cannot pass on a scene that has nothing for it).

Numbers may differ by float32 rounding. Mesh attributes are compared exactly. Paths may
differ when the file behind them is the same, so a copied export tree still compares.

``--save`` writes what the check read, with a digest of each picture. Such a file can stand for
its .blend in a later check, also when the .blend and its export are gone (WOR-4017).
"""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import gzip
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

SNAPSHOT = Path(__file__).resolve().with_name("ready_file_snapshot.py")
REL_TOLERANCE = 1e-6
ABS_TOLERANCE = 1e-7
MISSING = "<absent>"
SAVED = ".json.gz"


def take_snapshot(blender: str, blend: Path, folder: Path, label: str) -> dict:
    if not blend.is_file():
        raise RuntimeError(f"no such file: {blend}")
    if blend.name.endswith(SAVED):
        return read_snapshot(blend)
    out = folder / f"{label}.json"
    run = subprocess.run(
        [blender, "-b", "--factory-startup", "--disable-autoexec", "--python-exit-code", "1",
         "--python", str(SNAPSHOT), "--", str(blend.resolve()), str(out)],
        capture_output=True, text=True, errors="replace",
    )
    if run.returncode or not out.is_file():
        raise RuntimeError(f"Blender could not read {blend} (exit {run.returncode}):\n"
                           f"{run.stdout[-2000:]}{run.stderr[-3000:]}")
    return json.loads(out.read_text(encoding="utf-8"))


def _file_digest(path: str) -> str:
    with open(path, "rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def _is_file(value) -> bool:
    return isinstance(value, dict) and value.keys() - {"sha256"} == {"path", "bytes"}


def _files(value):
    """Each picture file in a snapshot."""
    if _is_file(value):
        yield value
    elif isinstance(value, (dict, list)):
        for item in value.values() if isinstance(value, dict) else value:
            yield from _files(item)


def save_snapshot(snapshot: dict, path: Path) -> None:
    """Write ``snapshot`` with the digest of each picture in it, so that it needs no other file."""
    files = [file for file in _files([snapshot["table"], snapshot["content"]]) if file["bytes"] is not None]
    paths = sorted({file["path"] for file in files if "sha256" not in file})
    with ThreadPoolExecutor() as pool:
        digests = dict(zip(paths, pool.map(_file_digest, paths)))
    for file in files:
        file.setdefault("sha256", digests.get(file["path"]))
    partial = path.with_name(path.name + ".part")  # a stopped run leaves no half file under the real name
    with gzip.open(partial, "wt", encoding="utf-8", compresslevel=6) as handle:
        json.dump(snapshot, handle)
    partial.replace(path)


def read_snapshot(path: Path) -> dict:
    with gzip.open(path, "rt", encoding="utf-8") as handle:
        return json.load(handle)


class Comparison:
    """The differences between two snapshots, one row for each place that differs."""

    def __init__(self, a: dict, b: dict) -> None:
        self.a, self.b = a, b
        self.rows: list[dict] = []
        self.seen: dict[tuple[str, str], bool] = {}  # pair of references -> do they differ
        # A reference holds the path and size of a picture, not its content. The pictures of a saved
        # snapshot can have changed since, so then an equal reference is opened too.
        self.saved = any("sha256" in file for snapshot in (a, b) for file in _files(snapshot["table"]))
        self._compare(a["content"], b["content"], "")

    def _row(self, path: str, a, b) -> bool:
        self.rows.append({"where": path.strip("/"), "a": a, "b": b})
        return True

    def _compare(self, a, b, path: str) -> bool:
        """Add a row for each difference below ``path``; True when there is one."""
        # Not for a container: Python calls [True] and [1] equal.
        same = type(a) is type(b) and not isinstance(a, (dict, list)) and a == b
        if same and not self.saved:
            return False
        if self._is_reference(a, self.a) and self._is_reference(b, self.b):
            return self._compare_references(a, b, path)
        if same:
            return False
        if isinstance(a, dict) and isinstance(b, dict):
            if _is_file(a) and _is_file(b):
                return self._compare_files(a, b, path)
            found = [self._compare(a.get(key, MISSING), b.get(key, MISSING), f"{path}/{key}")
                     for key in sorted(a.keys() | b.keys())]
            return any(found)
        if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
            found = [self._compare(x, y, f"{path}/{index}") for index, (x, y) in enumerate(zip(a, b))]
            return any(found)
        numbers = all(isinstance(v, (int, float)) and not isinstance(v, bool) for v in (a, b))
        if numbers and float in (type(a), type(b)):
            if math.isclose(a, b, rel_tol=REL_TOLERANCE, abs_tol=ABS_TOLERANCE) or (a != a and b != b):
                return False
        if isinstance(a, str) and isinstance(b, str) and self._local(a, self.a) == self._local(b, self.b):
            return False
        return self._row(path, a, b)

    @staticmethod
    def _is_reference(value, snapshot: dict) -> bool:
        return isinstance(value, str) and value.startswith("@") and value in snapshot["table"]

    def _compare_references(self, a: str, b: str, path: str) -> bool:
        if (a, b) in self.seen:
            # Its details are in the first row; name this place too.
            return self.seen[a, b] and self._row(path, a, b)
        x, y = self.a["table"][a], self.b["table"][b]
        names = [v.get("name") if isinstance(v, dict) else None for v in (x, y)]
        self.seen[a, b] = False
        if names[0] != names[1]:  # another block: its inner differences say nothing more
            self.seen[a, b] = self._row(path, names[0], names[1])
        else:
            self.seen[a, b] = self._compare(x, y, f"{path}<{names[0]}>" if names[0] else path)
        return self.seen[a, b]

    @staticmethod
    def _local(text: str, snapshot: dict) -> str:
        """``text`` with the package and export folders of its own file made neutral."""
        package = os.path.dirname(snapshot["blend"])
        export = os.path.dirname(os.path.dirname(package))
        text = text.replace(package, "<package>")
        return text.replace(export, "<export>") if len(export) > 1 else text

    def _compare_files(self, a: dict, b: dict, path: str) -> bool:
        if a["bytes"] == b["bytes"] is not None and os.path.basename(a["path"]) == os.path.basename(b["path"]):
            saved = "sha256" in a or "sha256" in b  # the file at that path can have changed since
            if a["path"] == b["path"] and not saved:
                return False
            if len({file.get("sha256") or _file_digest(file["path"]) for file in (a, b)}) == 1:
                return False
        return self._row(path, *(v["path"] if v["bytes"] is not None else f"{v['path']} (missing)" for v in (a, b)))


def file_problems(snapshot: dict, required: list[str]) -> list[str]:
    """Why this file is not a ready file, whatever the other file holds."""
    features = snapshot["features"]
    problems = list(snapshot["problems"])
    if features.get("unbuilt_slots"):
        problems.append(f"{features['unbuilt_slots']} material slots are not built yet")
    if not features.get("built_slots"):
        problems.append("no object has a built material: nothing was checked")
    problems += [f"required feature {name!r} is not in the file" for name in required if not features.get(name)]
    return problems


def _short(value) -> str:
    text = value if isinstance(value, str) else json.dumps(value)
    return text if len(text) <= 160 else text[:157] + "..."


def print_report(a: dict, b: dict, rows: list[dict], problems: dict[str, list[str]], limit: int) -> None:
    for label, snapshot in (("A", a), ("B", b)):
        counts = ", ".join(f"{k} {v}" for k, v in sorted(snapshot["features"].items()) if v)
        print(f"{label}: {snapshot['blend']}\n   saved by Blender {snapshot['saved_by']}, read by {snapshot['blender']}; "
              f"{len(snapshot['content']['objects'])} objects; {counts}")
        for problem in problems[label][:limit]:
            print(f"   BAD {problem}")
        if len(problems[label]) > limit:
            print(f"   ... {len(problems[label]) - limit} more")
    for row in rows[:limit]:
        print(f"DIFFERENT {row['where']}\n   A: {_short(row['a'])}\n   B: {_short(row['b'])}")
    if len(rows) > limit:
        print(f"... {len(rows) - limit} more (--report writes all)")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("a", type=Path)
    parser.add_argument("b", type=Path, nargs="?")
    parser.add_argument("--save", type=Path, metavar="FILE.json.gz", help="write what is in <a> to this file, and compare nothing")
    parser.add_argument("--require", default="", help="features that both files must have, comma separated")
    parser.add_argument("--blender", default=os.environ.get("BLENDER_BIN") or shutil.which("blender"))
    parser.add_argument("--parallel", action="store_true", help="read both files at once (twice the memory)")
    parser.add_argument("--report", type=Path, help="write every difference to this JSON file")
    parser.add_argument("--limit", type=int, default=40, help="rows to print")
    args = parser.parse_args(argv)
    if not args.blender:
        parser.error("no Blender found: give --blender or set BLENDER_BIN")
    if (args.b is None) == (args.save is None):
        parser.error("give a second file, or --save")
    if args.save and not args.save.name.endswith(SAVED):
        parser.error(f"--save needs a name that ends in {SAVED}")
    required = [name for name in args.require.split(",") if name]
    # TMPDIR decides the folder: a snap Blender cannot see the host's /tmp.
    with tempfile.TemporaryDirectory(prefix="ready_file_check_") as folder:
        try:
            if args.save:
                save_snapshot(take_snapshot(args.blender, args.a, Path(folder), "a"), args.save)
                print(f"SAVED {args.save}")
                return 0
            with ThreadPoolExecutor(2 if args.parallel else 1) as pool:
                a, b = pool.map(lambda job: take_snapshot(args.blender, job[0], Path(folder), job[1]),
                                ((args.a, "a"), (args.b, "b")))
        except RuntimeError as error:
            print(f"NOT CHECKED: {error}", file=sys.stderr)
            return 2
    rows = Comparison(a, b).rows
    problems = {"A": file_problems(a, required), "B": file_problems(b, required)}
    print_report(a, b, rows, problems, args.limit)
    if args.report:
        args.report.write_text(json.dumps({"differences": rows, "problems": problems,
                                           "features": {"A": a["features"], "B": b["features"]}}, indent=1), encoding="utf-8")
    bad = sum(map(len, problems.values()))
    verdict = "NOT THE SAME" if rows else "SAME, BUT NOT READY" if bad else "SAME"
    print(f"{verdict}: {len(rows)} differences, {bad} problems")
    return 1 if rows or bad else 0


if __name__ == "__main__":
    raise SystemExit(main())
