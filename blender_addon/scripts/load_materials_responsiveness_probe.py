"""Time the load-post material refresh and the longest UI freeze in it (WOR-2436).

Run a windowed Blender (a private Xvfb is fine) on a package ``scene.blend``:

    SB_ADDON_DIR=<repo>/blender_addon SB_PROBE_OUT=<file>.json \
        blender <package>/scene.blend --python <this file>

The probe registers the add-on, fires the load-post handler and records when the
progress overlay ends (then one more event-loop pass); a 20 ms timer ticks meanwhile. A timer only fires while Blender runs its
event loop, so the longest gap between two ticks is the longest freeze. The
result JSON holds the load time, the longest gap, the tick count, the number of
dirty objects before and after, and a digest of every material slot (compare
two runs for parity; ``.001`` and ``#hash`` name suffixes are dropped, as they
change between runs).

With ``SB_PROBE_ESC_AFTER=<seconds>`` (and ``blender --enable-event-simulate``)
the probe presses Esc that long after the start and records how long the load
takes to stop.
"""

import hashlib
import json
import os
from pathlib import Path
import re
import sys
import time

import bpy

sys.path.insert(0, os.environ["SB_ADDON_DIR"])
import starbreaker_addon  # noqa: E402
from starbreaker_addon import ui  # noqa: E402
from starbreaker_addon.runtime import dirty_package_material_objects  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT  # noqa: E402

OUT = os.environ["SB_PROBE_OUT"]
TIMEOUT_SECONDS = float(os.environ.get("SB_PROBE_TIMEOUT", "900"))
ESC_AFTER = os.environ.get("SB_PROBE_ESC_AFTER")


def _roots():
    return [obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT)]


def _dirty_count() -> int:
    return sum(len(dirty_package_material_objects(root)) for root in _roots())


def _base_name(name: str) -> str:
    # ".001" depends on creation order; "#1a2b3c4d" changes on every run.
    return re.sub(r"(#[0-9a-f]{8})?(\.\d{3})?$", "", name)


def _slot_digest() -> str:
    lines = sorted(
        f"{_base_name(obj.name)}|{slot.link}|{_base_name(slot.material.name) if slot.material else ''}"
        for obj in bpy.data.objects
        for slot in obj.material_slots
    )
    if os.environ.get("SB_PROBE_SLOTS"):
        Path(os.environ["SB_PROBE_SLOTS"]).write_text("\n".join(lines), encoding="utf-8")
    return hashlib.sha256("\n".join(lines).encode()).hexdigest()


starbreaker_addon.register()
state = {"ticks": [], "end": None, "dirty_before": _dirty_count()}
_end_import_progress = ui._end_import_progress


def _record_end(*args, **kwargs):
    _end_import_progress(*args, **kwargs)
    state["end"] = time.perf_counter()


ui._end_import_progress = _record_end


def _finish(reason: str) -> None:
    ticks = state["ticks"]
    gaps = [b - a for a, b in zip(ticks, ticks[1:])]
    result = {
        "reason": reason,
        # Until the first tick after one full event-loop pass (depsgraph update
        # and redraw) that follows the end: the old one-call load paid that
        # pass after its end mark.
        "load_seconds": ticks[-1] - state["t0"],
        "cpu_seconds": time.process_time() - state["cpu0"],
        "end_mark_seconds": (state["end"] or ticks[-1]) - state["t0"],
        "max_gap_seconds": max(gaps) if gaps else None,
        "ticks": len(ticks),
        "dirty_before": state["dirty_before"],
        "dirty_after": _dirty_count(),
        "materials": len(bpy.data.materials),
        "slot_digest": _slot_digest(),
        "esc_to_end_seconds": state["end"] - state["esc"] if state.get("esc") and state["end"] else None,
    }
    with open(OUT, "w", encoding="utf-8") as handle:
        json.dump(result, handle, indent=2)
    bpy.ops.wm.quit_blender()


def _monitor():
    now = time.perf_counter()
    state["ticks"].append(now)
    if state["end"] is not None:
        if state.setdefault("ticks_after_end", 0) >= 1:
            _finish("done")
            return None
        state["ticks_after_end"] += 1
        return 0.0
    if ESC_AFTER and "esc" not in state and now - state["t0"] >= float(ESC_AFTER):
        state["esc"] = now
        bpy.context.window_manager.windows[0].event_simulate("ESC", "PRESS")
    if now - state["t0"] > TIMEOUT_SECONDS:
        _finish("timeout")
        return None
    return 0.02


state["t0"] = time.perf_counter()
state["cpu0"] = time.process_time()
state["ticks"].append(state["t0"])
ui._starbreaker_load_post(None)
bpy.app.timers.register(_monitor, first_interval=0.0)
