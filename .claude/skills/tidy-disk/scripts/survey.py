#!/usr/bin/env python3
"""tidy-disk survey: emits the whole survey as JSON on stdout.

Reports only. Never deletes, never writes outside stdout.

Protected-set rule (conservative — unknown means protected):
- every bare `starbreaker-<hash>` binary under target/release/deps (the ladder)
- every ships_perf_bench label declared current in the ledger's latest pass
  (missing, ambiguous or unresolved declaration => ALL labels protected)
- ships/ in its entirety (incl. dcb_canvas)
- graphify-out's live set (graph.json, cache/, cost.json, manifest.json)
"""
from collections import deque
import json
import os
import re
import stat
import subprocess
import sys
from pathlib import Path

# scripts/ -> tidy-disk/ -> skills/ -> .claude/ -> StarBreaker/
# argv preserves parent traversal that Python can normalize in __file__.
SCRIPT = Path(sys.argv[0] if __name__ == "__main__" else __file__)
if ".." in SCRIPT.parts:
    sys.exit(f"FAIL: parent traversal in invocation path: {SCRIPT}")
# Normalize the Linux root without resolving symlinks before the path checks.
SCRIPT = SCRIPT.absolute()
if SCRIPT.anchor == "//":
    SCRIPT = Path("/", *SCRIPT.parts[1:])
REPO = str(SCRIPT.parents[4])
WS = os.path.dirname(REPO)  # workspace root (scorg_tools)
LADDER_NAME = re.compile(r"starbreaker-[0-9a-f]{16}")
TARGET = Path(REPO) / "target"
DEPS = TARGET / "release/deps"
BENCH = Path(WS) / "ships_perf_bench"
SHIPS = Path(WS) / "ships"
GRAPH = Path(REPO) / "graphify-out"


def ladder_names():
    check_directories(DEPS)
    names = []
    with os.scandir(DEPS) as entries:
        for entry in entries:
            if LADDER_NAME.fullmatch(entry.name):
                if not entry.is_file(follow_symlinks=False):
                    sys.exit(f"FAIL: bisect ladder entry is not a direct file: {entry.path}")
                names.append(entry.name)
    return sorted(names)


def current_baselines():
    ledger = Path(REPO) / "docs/optimisation-ledger.md"
    try:
        contents = ledger.read_text(encoding="utf-8")
    except (OSError, UnicodeError):
        return None

    # The ledger uses ATX sections. Fences, HTML and underlined headings can
    # change which pass or bullet is active. A divider after a blank line is OK.
    if (
        re.search(r"^ {0,3}(?:`{3,}|~{3,}|<)|<!--", contents, re.MULTILINE)
        or re.search(r"^[^\n]*\S[^\n]*\n {0,3}(?:-+|=+)[ \t]*$", contents, re.MULTILINE)
    ):
        return None

    latest = re.split(r"\n(?= {0,3}#{1,2}[ \t])", contents)[-1]
    heading, _, body = latest.partition("\n")
    if not re.match(r"## Pass [0-9]{4}-[0-9]{2}-[0-9]{2}\b", heading):
        return None
    # Ignore inline emphasis and code markers only when counting mentions.
    plain_body = re.sub(r"[*_`]", "", body)
    if (len(re.findall(r"\boracle\s+baselines\b", plain_body, re.IGNORECASE)) != 1
            or body.count("ships_perf_bench/") != 1):
        return None
    declaration = re.search(
        r"^- Oracle baselines(?: unchanged)?: `ships_perf_bench/"
        r"\{(\w+(?:, *\w+)*)\}_(\w+)`\.[ \t]*$",
        body,
        re.MULTILINE | re.ASCII,
    )
    if declaration is None:
        return None
    ships, suffix = declaration.groups()
    return {f"{ship.strip()}_{suffix}" for ship in ships.split(",")}


def check_directories(path, *, optional=False):
    # lstat only checks the last component. Walk from the filesystem root
    # so a linked ancestor cannot hide protected data in a cleanup candidate.
    for component in (*reversed(path.parents), path):
        try:
            mode = component.lstat().st_mode
        except FileNotFoundError:
            if optional:
                return
            raise
        if not stat.S_ISDIR(mode):
            sys.exit(f"FAIL: path component is not a direct directory: {component}")


def check_workspace_paths():
    try:
        check_directories(SCRIPT.parent)
        for path in (
            BENCH, TARGET / "debug", TARGET / "tmp", TARGET / "perf",
            SHIPS / "dcb_canvas", GRAPH / "cache",
        ):
            check_directories(path, optional=True)
        for path in (GRAPH / "graph.json", GRAPH / "cost.json", GRAPH / "manifest.json"):
            try:
                mode = path.lstat().st_mode
            except FileNotFoundError:
                continue
            if not stat.S_ISREG(mode):
                sys.exit(f"FAIL: graphify live file is not a direct file: {path}")
    except OSError as error:
        raise SystemExit(f"FAIL: could not inspect workspace paths: {error}") from error


def is_direct_directory(path):
    # Inspect the entry itself even when the path resolves to a directory.
    try:
        return stat.S_ISDIR(path.lstat().st_mode)
    except OSError:
        return False


def snapshot_paths():
    if not GRAPH.is_dir():
        return []
    return sorted(
        path for path in GRAPH.iterdir()
        if re.fullmatch(r"20[0-9-]+", path.name) and is_direct_directory(path)
    )


def linked_bench_labels():
    if not BENCH.is_dir():
        return []
    return [path for path in BENCH.iterdir() if path.is_symlink()]


def protected_roots(baselines, ladder, retained_snapshots):
    return [
        SHIPS, SHIPS / "Data", SHIPS / "dcb_canvas",
        GRAPH / "graph.json", GRAPH / "cache", GRAPH / "cost.json", GRAPH / "manifest.json",
        *(BENCH / label for label in baselines),
        *(DEPS / name for name in ladder),
        *retained_snapshots,
    ]


def link_destination(link, protected_paths):
    destination = link.resolve(strict=True)
    # Keep intermediate links and directories needed to resolve parent steps.
    pending = deque(link.readlink().parts)
    parent = link.parent
    while pending:
        part = pending.popleft()
        # Linux resolves both absolute anchors to the same root.
        if part in ("/", "//"):
            parent = Path("/")
            continue
        if part == "..":
            protected_paths.setdefault(parent, False)
            parent = parent.parent
            continue
        path = parent / part
        if path.is_symlink():
            protected_paths.setdefault(path, False)
            pending.extendleft(reversed(path.readlink().parts))
        else:
            parent = path
    protected_paths[destination] = True
    return destination


def protected_inventory(roots):
    inventory = {}
    # True marks a destination whose entire subtree is protected.
    linked_paths = {}
    pending = list(roots)
    try:
        while pending:
            root = pending.pop()
            key = str(root)
            if key in inventory:
                continue
            try:
                root_info = root.lstat()
            except FileNotFoundError:
                if linked_paths.get(root):
                    raise
                inventory[key] = None
                continue

            files = size = 0
            entries = [(root, root_info)]
            while entries:
                path, info = entries.pop()
                if stat.S_ISDIR(info.st_mode):
                    with os.scandir(path) as children:
                        entries.extend(
                            (Path(child.path), child.stat(follow_symlinks=False))
                            for child in children
                        )
                    continue
                files += 1
                size += info.st_size
                if stat.S_ISLNK(info.st_mode):
                    destination = link_destination(path, linked_paths)
                    pending.append(destination)
            inventory[key] = {"files": files, "bytes": size}
    except (OSError, RuntimeError) as error:
        sys.exit(f"FAIL: could not read protected inventory: {error}")
    return inventory, linked_paths


def overlaps_protected_link(candidate, linked_paths):
    return any(
        path.is_relative_to(candidate) or (is_destination and candidate.is_relative_to(path))
        for path, is_destination in linked_paths.items()
    )


def verify_inventory(before, after, required_paths):
    for path, expected in sorted(before.items()):
        if expected is not None and (
            not isinstance(expected, dict)
            or any(type(expected.get(key)) is not int or expected[key] < 0
                   for key in ("files", "bytes"))
        ):
            sys.exit(f"FAIL: invalid pre-cleanup survey inventory: {path}")
        actual = after.get(path)
        if actual is None:
            if expected is not None or path in required_paths:
                sys.exit(f"FAIL: protected item missing: {path}")
            print(f"  absent at survey and verification: {path}")
        elif expected is None:
            print(f"  absent at survey, now present: {path}")
        elif any(actual[key] < expected[key] for key in ("files", "bytes")):
            sys.exit(f"FAIL: protected item has fewer files or bytes: {path}")


def verify_preservation(survey_path):
    check_workspace_paths()
    try:
        before = json.loads(Path(survey_path).read_text(encoding="utf-8"))
        if before["repo"] != REPO:
            raise ValueError("survey is from a different checkout")
        deps = before["release_deps"]
        expected = deps["ladder_names"]
        expected_baselines = before["ships_perf_bench"]["ledger_current"]
        if (
            not isinstance(expected, list) or not expected
            or not all(isinstance(name, str) and LADDER_NAME.fullmatch(name) for name in expected)
            or len(set(expected)) != len(expected)
            or deps["ladder_count"] != len(expected)
        ):
            raise ValueError("expected a non-empty bisect ladder inventory")
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f"FAIL: invalid pre-cleanup survey: {error}")

    try:
        missing = set(expected).difference(ladder_names())
    except OSError as error:
        sys.exit(f"FAIL: could not read current bisect ladder: {error}")
    if missing:
        sys.exit(f"FAIL: bisect ladder missing: {', '.join(sorted(missing))}")
    print(f"  all {len(expected)} pre-cleanup ladder files present")

    print("== current oracle baselines")
    current = current_baselines()
    if current is None:
        sys.exit("FAIL: could not parse current baselines from docs/optimisation-ledger.md")
    for label in sorted(current):
        baseline = BENCH / label
        if not is_direct_directory(baseline):
            sys.exit(f"FAIL: current baseline missing, unreadable or not a direct directory: {baseline}")
        print(f"  ok  {baseline}")
    if sorted(current) != expected_baselines:
        sys.exit("FAIL: baseline set changed or unresolved in pre-cleanup survey; take a fresh survey")

    fixed_roots = protected_roots(current, expected, [])
    saved = before.get("protected_inventory")
    try:
        snapshot_names = [entry["snapshot"] for entry in before["graphify_snapshots"]]
        if not all(re.fullmatch(r"20[0-9-]+", name) for name in snapshot_names):
            raise ValueError("invalid graphify snapshot name")
    except (KeyError, TypeError, ValueError) as error:
        sys.exit(f"FAIL: invalid pre-cleanup survey: {error}")
    retained = [GRAPH / name for name in sorted(snapshot_names)[-3:]]
    roots = [*fixed_roots, *retained]
    if not isinstance(saved, dict) or any(str(path) not in saved for path in roots):
        sys.exit("FAIL: invalid pre-cleanup survey: incomplete protected inventory")
    inventory, _ = protected_inventory([*roots, *linked_bench_labels()])
    required = {str(path) for path in (
        SHIPS / "dcb_canvas", GRAPH / "graph.json", GRAPH / "manifest.json",
        *(BENCH / label for label in current), *(DEPS / name for name in expected), *retained,
    )}
    print("== protected file counts and sizes")
    verify_inventory(saved, inventory, required)


def sh(cmd, timeout=120):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return p.stdout.strip() if p.returncode == 0 else None
    except Exception:
        return None


def du(path):
    if not os.path.exists(path):
        return None
    out = sh(["du", "-sh", "--", path])
    return out.split("\t")[0] if out else None


def survey():
    check_workspace_paths()
    out = {"repo": REPO, "workspace": WS}
    out["df"] = sh(["df", "-h", REPO])

    # Busy checks — any hit blocks related candidates.
    procs = sh(["ps", "-eo", "comm="])
    if not procs:
        sys.exit("FAIL: ps failed or returned no process names")
    names = set(procs.split())
    out["busy"] = {
        "cargo_or_rustc": bool(names & {"cargo", "rustc"}),
        # starbreaker-mcp is the always-on MCP server; it holds no export dirs.
        "starbreaker_cli": any(
            n.startswith("starbreaker") and n != "starbreaker-mcp" for n in names
        ),
        "blender": "blender" in names,
        "load_1min": float((open("/proc/loadavg").read().split()[0])),
    }

    # target trees
    out["target"] = {
        "debug": du(TARGET / "debug"),
        "release": du(DEPS.parent),
        "perf": du(TARGET / "perf"),
        "tmp_total": du(TARGET / "tmp"),
    }

    # target/tmp: dirs (candidates) vs logs (keep — ledger cites them)
    tmp = TARGET / "tmp"
    dirs, logs = [], []
    if tmp.is_dir():
        for path in sorted(tmp.iterdir()):
            if is_direct_directory(path):
                dirs.append({"path": str(path), "size": du(path)})
            elif path.is_file() and not path.is_symlink():
                logs.append(path.name)
    out["target_tmp"] = {"dirs": dirs, "log_files_keep": logs}

    # Bisect ladder inventory (protected) + stale generations estimate
    try:
        ladder = ladder_names()
    except OSError:
        ladder = None
    out["release_deps"] = {
        "ladder_count": len(ladder) if ladder is not None else None,
        "ladder_names": ladder,
        "ladder_protected": True,
        "size": du(DEPS),
        "note": "stale .rlib/.rmeta/.so generations proposable (keep newest per crate); NEVER cargo-sweep this dir",
    }

    # ships_perf_bench labels + which the ledger currently names
    current = current_baselines()
    labels = []
    if BENCH.is_dir():
        labels = sorted(entry for entry in BENCH.iterdir() if entry.is_dir() or entry.is_symlink())
    if current is None:
        ledger_current = "UNPARSED — treat all as protected"
    else:
        unresolved = sorted(
            label for label in current if not is_direct_directory(BENCH / label)
        )
        if unresolved:
            ledger_current = f"UNRESOLVED — {', '.join(unresolved)}; treat all as protected"
            current = None
        else:
            ledger_current = sorted(current)
    out["ships_perf_bench"] = {
        "ledger_current": ledger_current,
        "labels": [
            {
                "label": path.name,
                "size": du(path),
                "protected": current is None or path.name in current or not is_direct_directory(path),
            }
            for path in labels
        ],
    }

    # ships/ — never a candidate; report size + dcb_canvas presence only
    out["ships"] = {
        "size": du(SHIPS),
        "protected": True,
        "dcb_canvas_present": (SHIPS / "dcb_canvas").is_dir(),
    }

    # graphify snapshots: live set protected; dated dirs beyond 3 newest proposable
    dated = snapshot_paths()
    retained = dated[-3:]
    inventory, linked_paths = protected_inventory(
        [*protected_roots(current or [], ladder or [], retained), *linked_bench_labels()]
    )
    out["protected_inventory"] = inventory
    out["target_tmp"]["dirs"] = [
        entry for entry in dirs
        if not overlaps_protected_link(Path(entry["path"]), linked_paths)
    ]
    for path, label in zip(labels, out["ships_perf_bench"]["labels"]):
        label["protected"] |= overlaps_protected_link(path, linked_paths)

    out["target"]["protected"] = [
        name for name in ("debug", "perf")
        if overlaps_protected_link(TARGET / name, linked_paths)
    ]
    out["release_deps"]["sweep_blocked_by_protected_link"] = overlaps_protected_link(
        DEPS, linked_paths
    )
    snaps = [
        {"snapshot": path.name, "size": du(path),
         "protected": path in retained or overlaps_protected_link(path, linked_paths)}
        for path in dated
    ]
    out["graphify_snapshots"] = snaps
    out["graphify_live_set_present"] = (GRAPH / "graph.json").is_file()

    scratch = sys.argv[1] if len(sys.argv) > 1 else None
    if scratch:
        out["session_scratchpad"] = {"path": scratch, "size": du(scratch), "protected": True}
    return out


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--verify":
        verify_preservation(sys.argv[2])
        sys.exit(0)
    report = survey()
    json.dump(report, sys.stdout, indent=2)
    print()
    baselines = report["ships_perf_bench"]["ledger_current"]
    if not isinstance(baselines, list) or not baselines:
        sys.exit(f"FAIL: current oracle baselines must be resolved before cleanup: {baselines}")
    if not report["release_deps"]["ladder_count"]:
        sys.exit("FAIL: bisect ladder is empty or unreadable")
