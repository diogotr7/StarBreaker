#!/usr/bin/env python3
"""Compare two or more exporters on a list of ships: the files, and the time of each stage.

    uv run python scripts/perf_compare.py --out DIR --exporter base=PATH --exporter joined=PATH ORIG_m50 DRAK_Cutter
        [--runs 3] [--mip 0] [--threads N] [--exr-python PATH] [--dry-run]

The first exporter is the base. Each round runs every exporter once (A, B, A, B), so a slow change of the PC touches
all of them. The first run of a ship reads the archive from the disk; with 3 runs or more the median leaves it out.

- One export is ``perf_bench.sh --runs 1`` into an empty folder. The archive is found as always (``SC_DATA_P4K`` for another one).
- The files: ``perf_oracle.sh`` against the first export of the base. If that finds differences, each file gets a class:
  ``exporter id`` (equal but for the hash of the exporter's source), ``repacked`` (equal after zstd is unpacked), ``pixels`` (an EXR
  with equal pixels in another packing), ``different``, ``missing`` or ``extra``. The last three make the exit code 1.
  Copies of both files are in ``<ship>/differences``. The EXR check needs a Python with OpenImageIO, such as the one of
  Blender (``--exr-python <blender>/5.1/python/bin/python3.13``); without it such a file counts as different.
- The later runs of the base are compared with its first run. If they differ, no other verdict on that ship counts.
- ``other work`` is how many cores other programs used during the run. On a quiet PC it is near 0.
- Exports are deleted after the compare. The logs, ``runs.json`` and ``table.md`` stay in ``--out``.
- A stopped run goes on: start it again with the same options. Finished runs are kept; an export that was cut off is made again.
  Other exporters or options in the same ``--out`` are refused.
"""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import sys
import time

SCRIPTS = Path(__file__).resolve().parent
ZSTD = b"\x28\xb5\x2f\xfd"
EXR = b"\x76\x2f\x31\x01"
GOOD = {"exporter id", "repacked", "pixels"}
# Reads pairs of paths, one JSON list per line, and answers "true" when size, channels, type and pixels are equal.
EXR_CHECK = """
import json, sys
import OpenImageIO as oiio
def read(path):
    image = oiio.ImageInput.open(path)
    if image is None: raise SystemExit(oiio.geterror())
    spec = image.spec()
    pixels = image.read_image(spec.format)
    if pixels is None: raise SystemExit(image.geterror())
    return (spec.width, spec.height, tuple(spec.channelnames), str(spec.format), pixels.tobytes())
for line in sys.stdin:
    a, b = json.loads(line)
    print(json.dumps(read(a) == read(b)))
"""


def stages(log):
    """Seconds of each stage in an export log. A stage that is logged more than once is added up.

    Stages with no group (no "/") follow each other; the others are parts of them.
    """
    found = {}

    def add(name, seconds):
        found[name] = round(found.get(name, 0) + float(seconds), 3)

    for line in log.splitlines():
        if "[blend] relief over other objects: " in line:
            group, text = "relief/", line.split("[blend] relief over other objects: ")[1]
            if whole := re.search(r"([\d.]+) s;", text):
                add("relief/total", whole[1])
        elif match := re.search(r"\[timing\](?:\[(\w+)\])? (.*)", line):
            group, text = match[1] + "/" if match[1] else "", match[2]
        else:
            continue
        if plain := re.match(r"([^:=]+?)(?: \([^)]*\))?: ([\d.]+)s\b", text):
            add(group + plain[1], plain[2])
        elif named := re.match(r"(\S+): .*? ([\d.]+)s(?: rss_kib|$)", text):
            add(group + named[1], named[2])
        else:
            if prefix := re.match(r"([^:=]+): ", text):
                group += "" if group == "relief/" else prefix[1] + "/"
            for key, seconds in re.findall(r"(\w+)=([\d.]+)s\b", text):
                add(group + key, seconds)
    return found


def outside(log, wall, started, ended):
    """The time that no stage covers: in total, before the first log line and after the last one (to about 1 s)."""
    parts = [seconds for name, seconds in stages(log).items() if "/" not in name and not name.startswith("TOTAL")]
    found = {"no stage": round(wall - sum(parts), 2)}
    if times := re.findall(r"^\[(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)Z ", log, re.M):
        first, last = (datetime.fromisoformat(t).replace(tzinfo=timezone.utc).timestamp() for t in (times[0], times[-1]))
        found |= {"no stage/before the first log line": round(max(first - started, 0), 1),
                  "no stage/after the last log line": round(max(ended - last, 0), 1)}
    return found


def measured(log):
    """The numbers of ``/usr/bin/time -v`` in a log."""
    def value(name):
        return re.search(re.escape(name) + r".*: ([\d.:]+)", log)[1]
    wall = 0.0
    for part in value("Elapsed (wall clock) time").split(":"):
        wall = wall * 60 + float(part)
    return {"wall": round(wall, 2), "cpu": float(value("User time")) + float(value("System time")),
            "ram_kib": int(value("Maximum resident set size"))}


def busy_seconds():
    """CPU seconds that the whole PC has worked since it started."""
    user, nice, system, _idle, _iowait, irq, softirq, steal = map(int, Path("/proc/stat").read_text().split("\n")[0].split()[1:9])
    return (user + nice + system + irq + softirq + steal) / os.sysconf("SC_CLK_TCK")


def files_of(folder):
    return {str(p.relative_to(folder)): p for p in folder.rglob("*") if p.is_file() and "export_stamp" not in p.name}


def digest(path, unpack):
    """SHA-256 of a file, or of what is in it when it is packed with zstd."""
    if not unpack:
        with path.open("rb") as file:
            return hashlib.file_digest(file, "sha256").digest()
    with subprocess.Popen(["zstd", "-dc", path], stdout=subprocess.PIPE) as source:
        result = hashlib.file_digest(source.stdout, "sha256").digest()
    if source.returncode:
        raise RuntimeError(f"zstd cannot read {path}")
    return result


def exporter_ids(folder):
    ids = {json.loads(p.read_text())["exporter"]["source_sha256"].encode() for p in folder.rglob("*export_stamp.json")}
    # A room (``socpak export``) has no stamp. Its graph index names the exporter too.
    return ids | {json.loads(p.read_text())["exporter"].encode() for p in folder.glob("Data/ShaderGraphs/index.json")}


def same_but_for_ids(old, new, ids):
    """Equal when the hash of each exporter's source is taken out of its own file."""
    texts = []
    for path, own in zip((old, new), ids):
        text = path.read_bytes()
        for name in own:
            text = text.replace(name, b"<exporter>")
        texts.append(text)
    return texts[0] == texts[1]


def compare(base, new, exr_python=None):
    """The files of ``new`` that are not byte-identical to ``base``: {class: [path]}."""
    old_files, new_files = files_of(base), files_of(new)
    ids = exporter_ids(base), exporter_ids(new)
    found = {"missing": sorted(old_files.keys() - new_files.keys()), "extra": sorted(new_files.keys() - old_files.keys())}
    images = []
    for name in sorted(old_files.keys() & new_files.keys()):
        a, b = old_files[name], new_files[name]
        if a.stat().st_size == b.stat().st_size and digest(a, False) == digest(b, False):
            continue
        with a.open("rb") as one, b.open("rb") as two:
            magic = {one.read(4), two.read(4)}
        if magic == {EXR}:
            images.append(name)
            continue
        if ZSTD in magic:
            kind = "repacked" if magic == {ZSTD} and digest(a, True) == digest(b, True) else "different"
        else:
            kind = "exporter id" if name.endswith(".json") and same_but_for_ids(a, b, ids) else "different"
        found.setdefault(kind, []).append(name)
    if images and exr_python:
        pairs = "".join(json.dumps([str(old_files[n]), str(new_files[n])]) + "\n" for n in images)
        answers = subprocess.run([exr_python, "-I", "-c", EXR_CHECK], input=pairs, text=True, stdout=subprocess.PIPE, check=True).stdout.split()
        for name, answer in zip(images, answers, strict=True):
            found.setdefault("pixels" if answer == "true" else "different", []).append(name)
    elif images:
        found.setdefault("different", []).extend(images)
    return {kind: names for kind, names in found.items() if names}


def verdict(differences):
    if differences is None:
        return "the base"
    bad = {k: v for k, v in differences.items() if k not in GOOD}
    counts = ", ".join(f"{len(names)} {kind}" for kind, names in (bad or differences).items() if kind != "exporter id")
    if bad:
        return "DIFFERENT: " + counts
    return f"same content ({counts})" if counts else "byte-identical"


def bench(args, exporter, ship, label):
    """One export through perf_bench.sh. Returns its folder and its numbers."""
    folder = args.out / ship
    command = [SCRIPTS / "perf_bench.sh", ship, label, "--runs", "1", "--outdir", folder, "--mip", str(args.mip)]
    if args.threads:
        command += ["--threads", str(args.threads)]
    folder.mkdir(parents=True, exist_ok=True)
    busy, started = busy_seconds(), time.time()
    with (folder / f"{label}.bench.log").open("w") as out:
        code = subprocess.run(command, env=os.environ | {"SB_BENCH_BIN": str(exporter)}, stdout=out, stderr=subprocess.STDOUT).returncode
    ended, busy = time.time(), busy_seconds() - busy
    log = folder / f"bench_{label}_1.log"
    if code:
        raise RuntimeError(f"the export failed, see {log if log.exists() else out.name}")
    text = log.read_text(errors="replace")
    run = measured(text)
    export = folder / f"bench_{label}_1"
    run["stages"] = stages(text) | outside(text, run["wall"], started, ended)
    run["size"] = sum(p.stat().st_size for p in files_of(export).values())
    run["other"] = round(max(busy - run.pop("cpu"), 0) / (ended - started), 2)
    return export, run


def check(args, ship, label, base, export):
    """The differences of an export to the first one of the base."""
    done = subprocess.run([SCRIPTS / "perf_oracle.sh", base, export], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if done.returncode == 0 and "ORACLE: BYTE-IDENTICAL" in done.stdout:
        return {}
    differences = compare(base, export, args.exr_python)
    if not differences:  # diff saw something that is not a file with other bytes
        return {"different": done.stdout.splitlines()[:20]}
    for kind in ("different", "missing", "extra"):
        for name in differences.get(kind, []):
            for side, root in (("base", base), (label, export)):
                if (root / name).exists():
                    target = args.out / ship / "differences" / side / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(root / name, target)
    return differences


def table(state, names):
    """The results as Markdown."""
    lines = []
    for ship, runs in state["ships"].items():
        by = {name: [r for label, r in runs.items() if label.rsplit("-", 1)[0] == name] for name in names}
        done = [name for name in names if by[name]]
        if names[0] not in done:
            continue
        lines += [f"## {ship}", ""]
        if any(verdict(r["differences"]).startswith("DIFF") for r in by[names[0]]):
            lines += ["**The base is not equal to itself. The other file verdicts on this ship do not count.**", ""]
        lines += ["| Exporter | Files against the base | Whole time (median) | All runs | RAM peak | Size | Other work |", "|---|---|---|---|---|---|---|"]
        for name in done:
            verdicts = list(dict.fromkeys(verdict(r["differences"]) for r in by[name] if r["differences"] is not None))
            lines.append(f"| {name} | {'; '.join(verdicts)} | {median(r['wall'] for r in by[name]):.1f} s | "
                         f"{', '.join(format(r['wall'], '.1f') for r in by[name])} | {max(r['ram_kib'] for r in by[name]) / 2**20:.1f} GiB | "
                         f"{median(r['size'] for r in by[name]) / 1e6:.1f} MB | {max(r['other'] for r in by[name]):.1f} cores |")
        times = {name: {s: median(r["stages"].get(s, 0) for r in by[name]) for s in {s for r in by[name] for s in r["stages"]}} for name in done}
        floor = 0.01 * median(r["wall"] for r in by[names[0]])
        shown = sorted({s for t in times.values() for s, seconds in t.items() if seconds >= floor}, key=lambda s: -times[names[0]].get(s, 0))
        lines += ["", "| Stage (median, 1 % of the whole time or more) | " + " | ".join(done) + " |", "|---|" + "---|" * len(done)]
        lines += [f"| {stage} | " + " | ".join(f"{times[name].get(stage, 0):.2f} s" for name in done) + " |" for stage in shown]
        lines.append("")
    return "\n".join(lines)


def arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ships", nargs="+", help="entity names")
    parser.add_argument("--exporter", action="append", required=True, metavar="NAME=PATH", help="two or more; the first is the base")
    parser.add_argument("--out", type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--mip", type=int, default=0)
    parser.add_argument("--threads", type=int)
    parser.add_argument("--exr-python", type=Path)
    parser.add_argument("--dry-run", action="store_true", help="check the inputs and show the order of the runs")
    args = parser.parse_args(argv)
    args.exporters = {}
    for item in args.exporter:
        name, _, path = item.partition("=")
        if not re.fullmatch(r"[\w.-]+", name) or name in args.exporters or not os.access(path, os.X_OK) or not Path(path).is_file():
            parser.error(f"--exporter {item}: give NAME=PATH, with a new name and a program")
        args.exporters[name] = Path(path).resolve()
    if args.runs < 1:
        parser.error("--runs must be 1 or more")
    args.ships = list(dict.fromkeys(args.ships))
    return args


def main(argv=None):
    args = arguments(argv)
    names = list(args.exporters)
    identity = {name: digest(path, False).hex() for name, path in args.exporters.items()}
    if len(set(identity.values())) < len(names):
        print("WARNING: two exporters are the same program, so this measures only the noise")
    setup = {"exporters": identity, "mip": args.mip, "threads": args.threads}
    order = [(ship, name, f"{name}-{r}") for ship in args.ships for r in range(1, args.runs + 1) for name in names]
    results = args.out / "runs.json"
    state = json.loads(results.read_text()) if results.exists() else {"setup": setup, "ships": {}}
    if state["setup"] != setup:
        sys.exit(f"{results} is from other exporters or options: use another --out")
    if args.dry_run:
        print(json.dumps(setup, indent=1))
        for ship, name, label in order:
            print("done " if label in state["ships"].get(ship, {}) else "run  ", ship, label, args.exporters[name])
        return 0
    args.out.mkdir(parents=True, exist_ok=True)
    failed = []

    def save():
        for path, text in ((results, json.dumps(state, indent=1)), (args.out / "table.md", table(state, names))):
            part = path.with_suffix(".part")
            part.write_text(text)
            part.replace(path)

    for ship in args.ships:
        runs = state["ships"].setdefault(ship, {})
        base = args.out / ship / f"bench_{names[0]}-1_1"
        for _, name, label in (step for step in order if step[0] == ship):
            if label in runs:
                continue
            try:
                if label != f"{names[0]}-1" and not base.is_dir():
                    raise RuntimeError("there is no first export of the base to compare with")
                export, run = bench(args, args.exporters[name], ship, label)
                run["differences"] = None if export == base else check(args, ship, label, base, export)
            except (RuntimeError, subprocess.CalledProcessError) as error:
                failed.append(f"{ship} {label}: {error}")
                print("FAILED", failed[-1], flush=True)
                shutil.rmtree(args.out / ship / f"bench_{label}_1", ignore_errors=True)
                continue
            runs[label] = run
            save()
            print(f"{ship} {label}: {run['wall']:.1f} s, {verdict(run['differences'])}", flush=True)
            if export != base:
                shutil.rmtree(export)
        if all(label in runs for s, _, label in order if s == ship):
            shutil.rmtree(base, ignore_errors=True)
    save()
    different = [f"{ship} {label}" for ship, runs in state["ships"].items() for label, r in runs.items() if r["differences"] and set(r["differences"]) - GOOD]
    print(f"table: {args.out / 'table.md'}\nfailed: {failed or 'none'}\ndifferent: {different or 'none'}")
    return 1 if failed or different else 0


if __name__ == "__main__":
    sys.exit(main())
