"""Shader family census on LIVE game data, sharded, cached, with a base diff.

One command for the per-family census that the retirement tasks ran by hand
(`shader_variants --families` in N background shards, summed with awk):

    uv run python scripts/shader_census.py [FAMILY ...] [--base REF] [--p4k PATH]

- No family: every family that has a binding table (`data/*.json`).
- Builds the `shader_variants` example (debug, foreground), runs one shard
  per CPU, waits, and prints graph / shared missing-data / refused for each
  family, with the refusal reasons and the shared-graph causes.
- The result is cached under `<target>/shader-census/<key>/`. The key is the
  git tree of `crates/` (working copy, uncommitted changes included), the
  `Cargo.lock`, the family list and the p4k (size, mtime). A squash merge
  keeps the tree, so the head census of one task is the base census of the
  next one: it is not run again.
- `--base REF` (e.g. `feature/shader-graph`): the same census at REF (cached,
  or built once in a temporary detached worktree that shares `target/`),
  then the per-family change and the rows that changed class.
- `--baseline [FILE]`: compare the archive with a stored baseline (default
  `docs/retirement/shader-census-baseline.json`) and list each class of
  refusal that the baseline does not have: family, reason, number of
  materials, an example, and the refused shader. It stops at once if the
  archive is the one of the baseline (size, mtime). It counts every shader of
  the material files, also one with no binding table. The exit code is 3 if
  there is a new class. The refused shaders are game content: they stay in the
  cached result (`spirv/`), never commit them.
- `--write-baseline [FILE]`: store the refusal classes of the archive as the
  baseline. To compare two archives: `--p4k OLD --write-baseline old.json`,
  then `--p4k NEW --baseline old.json`.
- `--p4k`: default `SC_DATA_P4K`, else the standard install root under the
  account's home directory (the session `HOME` of an agent run is a
  temporary folder, so the real one is read from the password database).

Exit code 0 when the census ran. Only `--write-baseline` changes a file.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import pwd
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
FAMILY_TABLES = "crates/starbreaker-shadergraph/data"
LINUX_ROOT = "Games/star-citizen/drive_c/Program Files/Roberts Space Industries/StarCitizen"
BASELINE = REPO / "docs/retirement/shader-census-baseline.json"
NEW_REFUSALS = 3  # exit code
# The parts of a reason that change with each compile of a shader and say
# nothing about its cause: SPIR-V ids, and counts of vertex shaders and trials.
# Every other number stays (`lighting model 3`, `GLSL.std.450 77`): a class too
# many is only noise, a class that hides another one is a missed refusal.
VOLATILE = (
    (re.compile(r"%\d+"), "%#"),
    (re.compile(r"\b(elem|column|pointee): \d+"), r"\1: #"),
    (re.compile(r"\bmembers: \[[\d, ]*\]"), "members: [#]"),
    (re.compile(r"\bthe \d+ vertex shaders\b"), "the # vertex shaders"),
    (re.compile(r"\bonly \d+ valid proof trials of \d+ \(\d+ set aside\)"), "too few valid proof trials"),
    (re.compile(r"\bseed \d+: (surface scalar \d+ \([^)]*\)) is .*"), r"\1"),
)
CHANNELS = ("LIVE", "PTU", "EPTU", "TECH-PREVIEW")


def git(*args: str, cwd: Path = REPO, env: dict | None = None) -> str:
    return subprocess.run(["git", *args], cwd=cwd, env=env, check=True, capture_output=True, text=True).stdout.strip()


def target_dir() -> Path:
    meta = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"], cwd=REPO,
                          check=True, capture_output=True, text=True).stdout
    return Path(json.loads(meta)["target_directory"])


def find_p4k(arg: str | None) -> Path:
    for candidate in (arg, os.environ.get("SC_DATA_P4K")):
        if candidate:
            return Path(candidate)
    home = Path(pwd.getpwuid(os.getuid()).pw_dir)
    for channel in CHANNELS:
        path = home / LINUX_ROOT / channel / "Data.p4k"
        if path.is_file():
            return path
    sys.exit(f"no Data.p4k: pass --p4k, or link the install under {home / LINUX_ROOT}/LIVE")


def working_tree() -> str:
    """Tree of the working copy, untracked files included; the real index is not touched."""
    with tempfile.TemporaryDirectory() as tmp:
        index = Path(tmp) / "index"
        shutil.copy(REPO / git("rev-parse", "--git-path", "index"), index)  # `/` keeps an absolute path
        env = {**os.environ, "GIT_INDEX_FILE": str(index)}
        git("add", "-A", "crates", "Cargo.lock", env=env)
        return git("write-tree", env=env)


def cache_key(tree: str, families: list[str], p4k: Path) -> str:
    stat = p4k.stat()
    parts = [git("rev-parse", f"{tree}:crates"), git("rev-parse", f"{tree}:Cargo.lock"),
             ",".join(families), str(p4k.resolve()), str(stat.st_size), str(int(stat.st_mtime))]
    return hashlib.sha256("\n".join(parts).encode()).hexdigest()[:20]


def build(source: Path, target: Path) -> Path:
    print(f"building shader_variants in {source} ...", flush=True)
    subprocess.run(["cargo", "build", "-q", "-p", "starbreaker-3d", "--example", "shader_variants",
                    "--target-dir", str(target)], cwd=source, check=True)
    return target / "debug" / "examples" / "shader_variants"


def run_census(binary: Path, p4k: Path, families: list[str], out: Path, shards: int) -> None:
    tmp = out.with_name(out.name + ".partial")
    shutil.rmtree(tmp, ignore_errors=True)
    (tmp / "spirv").mkdir(parents=True)
    # Run a copy: another build in the shared target/ may replace the binary meanwhile.
    binary = Path(shutil.copy(binary, tmp / "shader_variants"))
    names = ",".join(families)
    print(f"census: {len(families)} families, {shards} shards ...", flush=True)
    procs = []
    for k in range(shards):
        env = {**os.environ, "CENSUS_SHARD": f"{k}/{shards}", "CENSUS_SPIRV_DIR": str(tmp / "spirv")}
        procs.append(subprocess.Popen([str(binary), str(p4k), "--families", names], env=env,
                                      stdout=open(tmp / f"out-{k}.txt", "w"), stderr=open(tmp / f"err-{k}.txt", "w")))
    failed = [k for k, p in enumerate(procs) if p.wait() != 0]
    if failed:
        sys.exit(f"census shards {failed} failed: see {tmp}/err-*.txt")
    (tmp / "shader_variants").unlink()
    tmp.rename(out)


def census(tree: str, source: Path, families: list[str], p4k: Path, target: Path, shards: int, label: str) -> Path:
    out = target / "shader-census" / cache_key(tree, families, p4k)
    if out.is_dir():
        print(f"{label}: cached result {out}")
        return out
    run_census(build(source, target), p4k, families, out, shards)
    print(f"{label}: result {out}")
    return out


def read(result: Path) -> tuple[dict, dict]:
    """Per family totals, and the class of each non-graph row: (family, path, sub) -> class."""
    totals: dict[str, Counter] = defaultdict(Counter)
    rows: dict[tuple, str] = {}
    for err in result.glob("err-*.txt"):
        for line in err.read_text(errors="replace").splitlines():
            head, _, rest = line.partition("\t")
            kind, _, tail = head.partition(" ")
            if kind == "file":
                family = tail.split(" ", 1)[0]
                totals[family]["files"] += 1
            elif kind in ("fail", "shared", "stencil"):
                family, path, sub = (tail.split(" ", 2) + ["", ""])[:3]
                rows[(family, path, sub)] = {"fail": f"refused: {rest.split(chr(9))[0]}", "stencil": "stencil_only"}.get(
                    kind, f"shared: {rest.split(chr(9))[0]}")
    for out in result.glob("out-*.txt"):
        for line in out.read_text(errors="replace").splitlines():
            if "submaterials have a graph" not in line or line.startswith(" "):
                continue
            family, _, text = line.partition(": ")
            words = text.replace(",", "").split()
            totals[family]["graph"] += int(words[0])
            totals[family]["total"] += int(words[2])
            totals[family]["shared"] += int(words[7])
            totals[family]["refused"] += int(words[-2])
            # Since WOR-1272; an older binary has no such clause.
            stencil = re.search(r"(\d+) only mark the stencil buffer", text)
            totals[family]["stencil"] += int(stencil.group(1)) if stencil else 0
    return totals, rows


def report(totals: dict, rows: dict, top: int) -> None:
    print(f"\n{'family':28} {'total':>8} {'graph':>8} {'shared':>7} {'stencil':>8} {'refused':>8}")
    for family in sorted(totals):
        t = totals[family]
        print(f"{family:28} {t['total']:8} {t['graph']:8} {t['shared']:7} {t['stencil']:8} {t['refused']:8}")
    classes: dict[str, Counter] = defaultdict(Counter)
    for (family, _, _), cls in rows.items():
        classes[family][cls[:160]] += 1
    for family in sorted(classes):
        print(f"\n{family}:")
        for cls, n in classes[family].most_common(top):
            print(f"  {n:6} {cls}")


def diff(base: tuple, head: tuple, top: int) -> None:
    (bt, br), (ht, hr) = base, head
    print(f"\nchange base -> head\n{'family':28} {'graph':>12} {'shared':>12} {'stencil':>12} {'refused':>12}")
    for family in sorted(set(bt) | set(ht)):
        b, h = bt.get(family, Counter()), ht.get(family, Counter())
        if any(b[k] != h[k] for k in ("total", "graph", "shared", "stencil", "refused")):
            cells = " ".join(f"{b[k]:>5}->{h[k]:<5}" for k in ("graph", "shared", "stencil", "refused"))
            print(f"{family:28} {cells}")
    moves: Counter = Counter()
    examples: dict = {}
    for key in set(br) | set(hr):
        before, after = br.get(key, "graph"), hr.get(key, "graph")
        if before != after:
            move = (key[0], before[:100], after[:100])
            moves[move] += 1
            examples.setdefault(move, f"{key[1]} {key[2]}")
    if not moves:
        print("no row changed class")
    for (family, before, after), n in moves.most_common(top):
        print(f"  {n:6} {family}: {before}  ->  {after}\n         e.g. {examples[(family, before, after)]}")


def archive(p4k: Path) -> dict:
    stat = p4k.stat()
    return {"size": stat.st_size, "mtime": int(stat.st_mtime)}


def refusals(result: Path) -> dict[tuple[str, str], dict]:
    """The refusal classes of a census: (family, reason) -> count, example, shader files."""
    classes: dict[tuple[str, str], dict] = {}
    for err in sorted(result.glob("err-*.txt")):
        for line in err.read_text(errors="replace").splitlines():
            if not line.startswith("fail "):
                continue
            head, reason, files = (line.split("\t") + [""])[:3]
            _, family, material = head.split(" ", 2)
            for volatile, fixed in VOLATILE:
                reason = volatile.sub(fixed, reason)
            # The materials spell one shader name with different case.
            reason = re.sub(rf"\bfamily {re.escape(family)}\b", f"family {family}", reason, flags=re.IGNORECASE)
            row = classes.setdefault((family, reason), {"count": 0, "example": material, "spirv": set()})
            row["count"] += 1
            row["spirv"].update(str(result / "spirv" / name) for name in files.split(",") if name)
    return classes


def write_baseline(path: Path, p4k: Path, classes: dict) -> None:
    rows = [{"family": f, "reason": why, "count": row["count"]} for (f, why), row in sorted(classes.items())]
    path.write_text(json.dumps({"archive": archive(p4k), "refused": rows}, indent=1) + "\n")
    print(f"\nbaseline: {len(rows)} refusal classes -> {path}")


def compare_baseline(baseline: dict, classes: dict) -> int:
    """Print each class that is refused now and not in the baseline; the exit code."""
    known = {(row["family"], row["reason"]): row["count"] for row in baseline["refused"]}
    new = sorted(classes.keys() - known.keys())
    print(f"\n{len(new)} new refusal classes ({len(classes)} now, {len(known)} in the baseline)")
    for family, why in new:
        row = classes[(family, why)]
        print(f"\nNEW {family}: {why}\n  materials: {row['count']}, e.g. {row['example']}")
        for path in sorted(row["spirv"]):
            print(f"  shader: {path}")
        if not row["spirv"]:
            print("  shader: none selected")
    for key in sorted(classes.keys() & known.keys()):
        if classes[key]["count"] > known[key]:
            print(f"known class, more materials: {known[key]} -> {classes[key]['count']} {key[0]}: {key[1][:160]}")
    return NEW_REFUSALS if new else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("families", nargs="*", help="families (default: every binding table)")
    parser.add_argument("--base", help="git ref to compare with, e.g. feature/shader-graph")
    parser.add_argument("--p4k", help="Data.p4k (default: SC_DATA_P4K, then the standard install)")
    parser.add_argument("--baseline", nargs="?", type=Path, const=BASELINE, metavar="FILE",
                        help="list the refusal classes that this baseline does not have")
    parser.add_argument("--write-baseline", nargs="?", type=Path, const=BASELINE, metavar="FILE",
                        help="store the refusal classes of the archive")
    parser.add_argument("--shards", type=int, default=os.cpu_count() or 4)
    parser.add_argument("--top", type=int, default=15, help="lines of reasons / changes to print")
    args = parser.parse_args()
    stored = args.baseline or args.write_baseline
    if stored and args.families:
        parser.error("a baseline holds every family: name none")

    p4k = find_p4k(args.p4k)
    baseline = json.loads(args.baseline.read_text()) if args.baseline else None
    if baseline and baseline["archive"] == archive(p4k):
        print(f"{p4k} did not change since the baseline")
        return 0
    families = sorted(args.families or [p.stem for p in (REPO / FAMILY_TABLES).glob("*.json")])
    if stored:
        families.append("*")  # also the shaders with no binding table
    target = target_dir()
    result = census(working_tree(), REPO, families, p4k, target, args.shards, "head")
    head = read(result)
    report(*head, args.top)
    code = compare_baseline(baseline, refusals(result)) if baseline else 0
    if args.write_baseline:
        write_baseline(args.write_baseline, p4k, refusals(result))
    if not args.base:
        return code
    base_tree = git("rev-parse", f"{args.base}^{{tree}}")
    out = target / "shader-census" / cache_key(base_tree, families, p4k)
    if not out.is_dir():
        # Inside the checkout, so the base builds with the same cargo config
        # (toolchain pin, shared target) as the head; /tmp has none.
        with tempfile.TemporaryDirectory(prefix=".census-base-", dir=REPO) as tmp:
            git("worktree", "add", "-q", "--detach", tmp, args.base)
            try:
                census(base_tree, Path(tmp), families, p4k, target, args.shards, "base")
            finally:
                git("worktree", "remove", "--force", tmp)
    diff(read(out), head, args.top)
    return code


if __name__ == "__main__":
    sys.exit(main())
