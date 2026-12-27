"""The ready-file check: do two saved .blend files hold the same materials? (WOR-3212)

    uv run python blender_addon/scripts/ready_file_check.py <a.blend> <b.blend> \
        [--require pom,skin] [--blender <program>] [--parallel] [--report <file.json>]
    uv run python blender_addon/scripts/ready_file_check.py <a.blend> --save <a.json.gz>
    uv run python blender_addon/scripts/ready_file_check.py <a1> <b1> <a2> <b2> ... --cache <folder> --slot "<command> --"

Opens each file in a new background Blender (``ready_file_snapshot.py``, which lists what
is read) and compares objects, slots in order, face-to-slot indices, node trees, links,
group sockets, images and the saved state of the package passes. Exit code: 0 the same
and ready, 1 not the same or not ready, 2 the check did not run.

The files must also be good, not only equal. These fail when both files have them: a
missing image or library, a material with no linked output, a slot that is not built yet,
a file with no built slot, and a feature of ``--require`` with a count of 0 (so a pass
that does nothing cannot pass on a scene that has nothing for it).

Numbers may differ by float32 rounding; in a matrix that is measured against the length of
the axis. Mesh attributes are compared exactly. Paths may
differ when the file behind them is the same, so a copied export tree still compares.

``--save`` writes what the check read, with a digest of each picture. Such a file can stand for
its .blend in a later check, also when the .blend and its export are gone (WOR-4017).

``--cache`` (or ``READY_CHECK_CACHE``) keeps what was read of each file, so that a file in more than
one compare, or in a second round, is opened once (WOR-4008). An entry counts only for the same
content at the same path, read by the same Blender and the same scripts, while each picture and
library behind it is untouched. ``--slot`` is put before the one command that opens files, so that a
queue gives one turn for all of them, and none when nothing has to be opened.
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
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

SNAPSHOT = Path(__file__).resolve().with_name("ready_file_snapshot.py")
REL_TOLERANCE = 1e-6
ABS_TOLERANCE = 1e-7
MATRICES = {"matrix_basis", "matrix_parent_inverse"}  # of an object: 4 rows, its axes are the first 3 columns
MISSING = "<absent>"
SAVED = ".json.gz"
CACHE_DAYS = 3  # an entry that nobody used for so long is deleted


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
        handle.write(json.dumps(snapshot))
    partial.replace(path)


def read_snapshot(path: Path) -> dict:
    with gzip.open(path, "rt", encoding="utf-8") as handle:
        return json.load(handle)


# -- the cache ---------------------------------------------------------------------


def _identity(path) -> list[int] | None:
    """Changes when a file is written, replaced or touched, also when its size and time are set back."""
    try:
        stat = os.stat(path)
    except OSError:
        return None
    return [stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns]


def _program(blender: str) -> list:
    path = Path(shutil.which(blender) or blender).resolve()
    if path.name == "snap":  # every snap is a link to one launcher: take the version behind it
        path = Path("/snap", Path(blender).name, "current").resolve()
    return [str(path), _identity(path)]


class Cache:
    """What was read of each .blend, one file for each content, path, Blender and version of the scripts."""

    def __init__(self, folder: Path, blender: str) -> None:
        self.folder, self.blender = folder, blender
        folder.mkdir(parents=True, exist_ok=True)
        for entry in folder.iterdir():
            if time.time() - entry.stat().st_mtime > CACHE_DAYS * 86400:
                entry.unlink(missing_ok=True)
        scripts = sorted(SNAPSHOT.parent.glob("ready_file_*.py"))
        self.reader = [_program(blender), [_file_digest(str(script)) for script in scripts if script != Path(__file__).resolve()]]

    def entry(self, blend: Path) -> Path:
        if not blend.is_file():
            raise RuntimeError(f"no such file: {blend}")
        key = json.dumps([str(blend.resolve()), _file_digest(str(blend)), self.reader])
        return self.folder / f"{hashlib.sha256(key.encode()).hexdigest()[:32]}{SAVED}"

    def get(self, blend: Path, only_look: bool = False):
        """The snapshot, or None. ``only_look``: True when it is there."""
        entry = self.entry(blend)
        if not entry.is_file():
            return None
        with gzip.open(entry, "rt", encoding="utf-8") as handle:  # two lines, so that a look is cheap
            if any(_identity(path) != identity for path, identity in json.loads(handle.readline())):
                return None
            os.utime(entry)
            return True if only_look else json.loads(handle.readline())

    def read(self, blend: Path, folder: Path, label: str) -> dict:
        """What is in ``blend``, from the cache or from Blender."""
        if blend.name.endswith(SAVED):
            return read_snapshot(blend)
        found = self.get(blend)
        if found is not None:
            return found
        entry, before, start = self.entry(blend), _identity(blend), time.time_ns()
        snapshot = take_snapshot(self.blender, blend, folder, label)
        paths = {file["path"] for file in _files([snapshot["table"], snapshot["content"]])} | set(snapshot["libraries"])
        files = [[path, _identity(path)] for path in sorted(paths)]
        # Not when something changed while Blender read it.
        if _identity(blend) == before and all(identity is None or identity[4] < start for _, identity in files):
            partial = entry.with_name(f"{entry.name}.{os.getpid()}.{label}.part")
            with gzip.open(partial, "wt", encoding="utf-8", compresslevel=1) as handle:
                handle.write(json.dumps(files) + "\n")
                handle.write(json.dumps(snapshot))
            partial.replace(entry)
        return snapshot


def _without_axis_rounding(a: list, b: list) -> list:
    """``b`` with the cell of ``a`` where the two differ by the rounding of an axis: a turned axis has cells near 0 with an
    error as large as that of its longest cell. The place of the object (the last column) is compared as any number."""
    longest = [max(abs(row[column]) for row in a[:3]) for column in range(3)]
    return [[x if column < 3 and abs(x - y) <= REL_TOLERANCE * longest[column] else y for column, (x, y) in enumerate(zip(*rows))]
            for rows in zip(a, b)]


class Comparison:
    """The differences between two snapshots, one row for each place that differs. With ``any_case``, the file name of a
    picture may differ in upper and lower case when its size and content are the same."""

    def __init__(self, a: dict, b: dict, any_case: bool = False) -> None:
        self.a, self.b, self.any_case = a, b, any_case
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
        if path.rpartition("/")[2] in MATRICES and isinstance(a, list) and isinstance(b, list):
            b = _without_axis_rounding(a, b)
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
        names = [os.path.basename(file["path"]) for file in (a, b)]
        if self.any_case:
            names = [name.lower() for name in names]
        if a["bytes"] == b["bytes"] is not None and names[0] == names[1]:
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


def compare(a: dict, b: dict, required: list[str], limit: int, report: Path | None) -> bool:
    """Print what differs. True when both are the same and ready."""
    rows = Comparison(a, b).rows
    problems = {"A": file_problems(a, required), "B": file_problems(b, required)}
    print_report(a, b, rows, problems, limit)
    if report:
        report.write_text(json.dumps({"differences": rows, "problems": problems,
                                      "features": {"A": a["features"], "B": b["features"]}}, indent=1), encoding="utf-8")
    bad = sum(map(len, problems.values()))
    verdict = "NOT THE SAME" if rows else "SAME, BUT NOT READY" if bad else "SAME"
    print(f"{verdict}: {len(rows)} differences, {bad} problems", flush=True)
    return not rows and not bad


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("files", type=Path, nargs="+", metavar="a b", help="two files, or more pairs of files")
    parser.add_argument("--save", type=Path, metavar="FILE.json.gz", help="write what is in <a> to this file, and compare nothing")
    parser.add_argument("--require", default="", help="features that both files must have, comma separated")
    parser.add_argument("--blender", default=os.environ.get("BLENDER_BIN") or shutil.which("blender"))
    parser.add_argument("--parallel", action="store_true", help="read both files at once (twice the memory)")
    parser.add_argument("--report", type=Path, help="write every difference to this JSON file (one pair)")
    parser.add_argument("--limit", type=int, default=40, help="rows to print for each pair")
    parser.add_argument("--cache", type=Path, default=os.environ.get("READY_CHECK_CACHE") or None, help="keep what was read here")
    parser.add_argument("--slot", help="command to put before the one that opens files (needs --cache)")
    parser.add_argument("--read", action="store_true", help="only read the files into the cache")
    args = parser.parse_args(argv)
    if not args.blender:
        parser.error("no Blender found: give --blender or set BLENDER_BIN")
    if args.save and len(args.files) != 1:
        parser.error("--save takes one file")
    if args.save and not args.save.name.endswith(SAVED):
        parser.error(f"--save needs a name that ends in {SAVED}")
    if not args.save and not args.read and len(args.files) % 2:
        parser.error("give a second file, or --save")
    if args.report and len(args.files) != 2:
        parser.error("--report takes one pair")
    if (args.slot or args.read) and not args.cache:
        parser.error("--slot and --read need --cache")
    required = [name for name in args.require.split(",") if name]
    # TMPDIR decides the folder: a snap Blender cannot see the host's /tmp.
    with tempfile.TemporaryDirectory(prefix="ready_file_check_") as folder:
        try:
            cache = Cache(args.cache, args.blender) if args.cache else None

            def read(job) -> dict:
                path, label = job
                return cache.read(path, Path(folder), label) if cache else take_snapshot(args.blender, path, Path(folder), label)

            if args.slot:
                missing = [path for path in dict.fromkeys(args.files) if not path.name.endswith(SAVED) and not cache.get(path, only_look=True)]
                if missing:
                    run = subprocess.run([*shlex.split(args.slot), sys.executable, __file__, *map(str, missing), "--read",
                                          "--cache", str(args.cache), "--blender", args.blender, *["--parallel"] * args.parallel])
                    if run.returncode:
                        raise RuntimeError(f"the command that opens the files ended with {run.returncode}")
            if args.save:
                save_snapshot(read((args.files[0], "a")), args.save)
                print(f"SAVED {args.save}")
                return 0
            same = True
            with ThreadPoolExecutor(2 if args.parallel else 1) as pool:
                if args.read:
                    for path, _ in zip(args.files, pool.map(read, [(path, str(n)) for n, path in enumerate(args.files)])):
                        print(f"READ {path}", flush=True)
                    return 0
                for index in range(0, len(args.files), 2):
                    a, b = pool.map(read, zip(args.files[index:index + 2], "ab"))
                    same &= compare(a, b, required, args.limit, args.report)
        except RuntimeError as error:
            print(f"NOT CHECKED: {error}", file=sys.stderr)
            return 2
    return 0 if same else 1


if __name__ == "__main__":
    raise SystemExit(main())
