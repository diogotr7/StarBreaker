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
REPO = str(SCRIPT.absolute().parents[4])
WS = os.path.dirname(REPO)  # workspace root (scorg_tools)
LADDER_NAME = re.compile(r"starbreaker-[0-9a-f]{16}")


def ladder_names():
    deps = Path(REPO) / "target/release/deps"
    check_directories(deps, "bisect ladder")
    with os.scandir(deps) as entries:
        return sorted(
            entry.name for entry in entries
            if LADDER_NAME.fullmatch(entry.name) and entry.is_file(follow_symlinks=False)
        )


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


def check_directories(path, description, *, allow_missing_leaf=False):
    # lstat only checks the last component. Walk from the filesystem root
    # so a linked ancestor cannot hide protected data in a cleanup candidate.
    for component in (*reversed(path.parents), path):
        try:
            mode = component.lstat().st_mode
        except FileNotFoundError:
            if allow_missing_leaf and component == path:
                return
            raise
        if not stat.S_ISDIR(mode):
            sys.exit(f"FAIL: {description} path component is not a direct directory: {component}")


def checked_bench_root():
    bench = Path(WS) / "ships_perf_bench"
    try:
        check_directories(bench, "bench", allow_missing_leaf=True)
        check_directories(SCRIPT.absolute().parent, "invocation")
    except OSError as error:
        raise SystemExit(f"FAIL: could not inspect protected paths: {error}") from error
    return bench


def is_baseline_directory(path):
    # A symlink can depend on another label that would be offered for cleanup.
    try:
        return stat.S_ISDIR(path.lstat().st_mode)
    except OSError:
        return False


def verify_preservation(survey_path):
    bench = checked_bench_root()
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
        baseline = bench / label
        if not is_baseline_directory(baseline):
            sys.exit(f"FAIL: current baseline missing, unreadable or not a direct directory: {baseline}")
        print(f"  ok  {baseline}")
    if sorted(current) != expected_baselines:
        sys.exit("FAIL: baseline set changed or unresolved in pre-cleanup survey; take a fresh survey")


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
    bench = checked_bench_root()
    out = {"repo": REPO, "workspace": WS}
    out["df"] = sh(["df", "-h", REPO])

    # Busy checks — any hit blocks related candidates.
    procs = sh(["ps", "-eo", "comm="]) or ""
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
    t = os.path.join(REPO, "target")
    out["target"] = {
        "debug": du(os.path.join(t, "debug")),
        "release": du(os.path.join(t, "release")),
        "perf": du(os.path.join(t, "perf")),
        "tmp_total": du(os.path.join(t, "tmp")),
    }

    # target/tmp: dirs (candidates) vs logs (keep — ledger cites them)
    tmp = os.path.join(t, "tmp")
    dirs, logs = [], []
    if os.path.isdir(tmp):
        for e in sorted(os.listdir(tmp)):
            p = os.path.join(tmp, e)
            if os.path.isdir(p):
                dirs.append({"path": p, "size": du(p)})
            else:
                logs.append(e)
    out["target_tmp"] = {"dirs": dirs, "log_files_keep": logs}

    # Bisect ladder inventory (protected) + stale generations estimate
    deps = os.path.join(t, "release", "deps")
    try:
        ladder = ladder_names()
    except OSError:
        ladder = None
    out["release_deps"] = {
        "ladder_count": len(ladder) if ladder is not None else None,
        "ladder_names": ladder,
        "ladder_protected": True,
        "size": du(deps),
        "note": "stale .rlib/.rmeta/.so generations proposable (keep newest per crate); NEVER cargo-sweep this dir",
    }

    # ships_perf_bench labels + which the ledger currently names
    current = current_baselines()
    label_names = []
    if bench.is_dir():
        label_names = sorted(entry.name for entry in bench.iterdir() if entry.is_dir())
    if current is None:
        ledger_current = "UNPARSED — treat all as protected"
    else:
        unresolved = sorted(
            label for label in current if not is_baseline_directory(bench / label)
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
                "label": label,
                "size": du(bench / label),
                "protected": current is None or label in current,
            }
            for label in label_names
        ],
    }

    # ships/ — never a candidate; report size + dcb_canvas presence only
    ships = os.path.join(WS, "ships")
    out["ships"] = {
        "size": du(ships),
        "protected": True,
        "dcb_canvas_present": os.path.isdir(os.path.join(ships, "dcb_canvas")),
    }

    # graphify snapshots: live set protected; dated dirs beyond 3 newest proposable
    g = os.path.join(REPO, "graphify-out")
    snaps = []
    if os.path.isdir(g):
        dated = sorted(e for e in os.listdir(g) if re.fullmatch(r"20[0-9-]+", e))
        for i, e in enumerate(dated):
            snaps.append({"snapshot": e, "size": du(os.path.join(g, e)),
                          "protected": i >= len(dated) - 3})
    out["graphify_snapshots"] = snaps
    out["graphify_live_set_present"] = os.path.isfile(os.path.join(g, "graph.json"))

    scratch = sys.argv[1] if len(sys.argv) > 1 else None
    if scratch:
        out["session_scratchpad"] = {"path": scratch, "size": du(scratch)}
    return out


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--verify":
        verify_preservation(sys.argv[2])
        sys.exit(0)
    json.dump(survey(), sys.stdout, indent=2)
    print()
