"""Headless Blender probe of the link to StarBreaker (`character/operators.py`).

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- <program> <export root> [real]
`<program>` is a fake `starbreaker` (tests/test_character_cli_blender.py), or the real
one with `real`. Prints `RESULT <json>`. In `-b` Blender runs no timers, so the probe
calls the timer function `_tick` itself, as Blender would, after checking that the
operator registered it.
"""

import json
import sys
import time
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
program, export_root = argv[0], argv[1]
real = len(argv) > 2 and argv[2] == "real"

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import operators  # noqa: E402

prefs = bpy.context.preferences.addons["starbreaker_addon"].preferences
wm = bpy.context.window_manager
out = {}


def run_to_end(timeout: float) -> dict:
    assert bpy.app.timers.is_registered(operators._tick), "no timer"
    bpy.app.timers.unregister(operators._tick)
    statuses = []
    deadline = time.monotonic() + timeout
    while operators._tick() is not None:
        statuses.append(wm.starbreaker_character_job_status)
        assert time.monotonic() < deadline, "timeout"
        time.sleep(0.05)
    return {
        "running": wm.starbreaker_character_job_running,
        "status": wm.starbreaker_character_job_status,
        "result": json.loads(wm.starbreaker_character_job_result or "null"),
        "statuses": statuses[-3:],
    }


def build(**kwargs) -> str:
    try:
        return sorted(bpy.ops.starbreaker.character_build(export_root=export_root, **kwargs))[0]
    except RuntimeError as exc:  # an operator ERROR report, in background mode
        return f"ERROR {exc}"


prefs.starbreaker_program = program
if real:
    started = time.monotonic()
    out["start"] = build(package="Me", gender="male")
    out["running_after_start"] = wm.starbreaker_character_job_running
    out["real"] = run_to_end(1200)
    out["real"]["seconds"] = round(time.monotonic() - started, 1)
    out["again_start"] = build(package="Me", gender="male")
    out["again"] = run_to_end(600)
    out["conflict_start"] = build(package="Me", gender="female")
    out["conflict"] = run_to_end(600)
else:
    out["start"] = build(package="Me", gender="male")
    out["running_after_start"] = wm.starbreaker_character_job_running
    out["second_while_running"] = build(package="Me", gender="male")
    out["done"] = run_to_end(60)

    out["slow_start"] = build(package="Slow", gender="male")
    operators._tick()
    bpy.ops.starbreaker.character_build_cancel()
    out["cancelled"] = run_to_end(30)

    out["bad_name"] = build(package="Me Two", gender="male")
    prefs.starbreaker_program = program + ".missing"
    out["missing_program"] = build(package="Me", gender="male")
    out["missing_status"] = wm.starbreaker_character_job_status

bpy.ops.preferences.addon_disable(module="starbreaker_addon")
print("RESULT " + json.dumps(out))
