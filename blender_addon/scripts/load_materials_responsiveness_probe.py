"""Time the load-post material refresh and the longest UI freeze in it (WOR-2436).

Run a windowed Blender (a private Xvfb is fine) on a package ``scene.blend``:

    SB_ADDON_DIR=<repo>/blender_addon SB_PROBE_OUT=<file>.json \
        blender <package>/scene.blend --python <this file>

The probe registers the add-on, fires the load-post handler and records when the
progress overlay ends (then one more event-loop pass); a 20 ms timer ticks meanwhile. A timer only fires while Blender runs its
event loop, so the longest gap between two ticks is the longest freeze. The
result JSON holds the load time, the longest gap, the tick count, the number of
dirty objects before and after, and a digest of every material slot (compare
two runs for parity; ``.001``, ``#hash`` and relief-POM ``_hash`` name parts are
dropped, as they change between runs).

With ``SB_PROBE_ESC_AFTER=<seconds>`` (and ``blender --enable-event-simulate``)
the probe presses Esc that long after the start and records how long the load
takes to stop.

With ``SB_PROBE_PAINT=<palette id>`` (WOR-2490) the probe waits for the load to
end, then applies that paint with ``starbreaker.apply_paint`` and times the
paint instead (same fields; ``dirty_*`` are 0). A paint operator that blocks
(before WOR-2490) shows as one gap as long as the paint.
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
PAINT = os.environ.get("SB_PROBE_PAINT")


def _roots():
    return [obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT)]


def _dirty_count() -> int:
    return sum(len(dirty_package_material_objects(root)) for root in _roots())


def _base_name(name: str) -> str:
    # ".001" depends on creation order; "#1a2b3c4d" (anywhere in the name) and
    # the relief-POM host clone suffix "_1a2b3c4d" change on every run.
    return re.sub(r"(_[0-9a-f]{8})?(\.\d{3})?$", "", re.sub(r"#[0-9a-f]{8}", "", name))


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


def _depsgraph_pre(*_args):
    state["dg_start"] = time.perf_counter()


def _depsgraph_post(*_args):
    if state.get("dg_start") is not None:
        state["depsgraph_seconds"] = state.get("depsgraph_seconds", 0.0) + time.perf_counter() - state["dg_start"]
        state["depsgraph_updates"] = state.get("depsgraph_updates", 0) + 1
        state["dg_start"] = None


bpy.app.handlers.depsgraph_update_pre.append(_depsgraph_pre)
bpy.app.handlers.depsgraph_update_post.append(_depsgraph_post)

try:
    from starbreaker_addon import material_load

    _run_steps = material_load.run_steps

    def _record_batch(steps, budget, *args, **kwargs):
        start = time.perf_counter()
        batch = _run_steps(steps, budget, *args, **kwargs)
        state.setdefault("batches", []).append(
            [round(start - state["t0"], 2), round(time.perf_counter() - start, 2), round(budget, 2),
             batch.progress[1] if batch.progress else None]
        )
        return batch

    material_load.run_steps = _record_batch
except ImportError:  # an add-on from before WOR-2436
    pass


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
        # Time in depsgraph updates (pre to post handler), the rest of a pass is drawing.
        "depsgraph_seconds": state.get("depsgraph_seconds", 0.0),
        "depsgraph_updates": state.get("depsgraph_updates", 0),
        # [start, length] of each gap over 0.5 s; [start, length, budget, last step] of each batch.
        "long_gaps": [[round(a - state["t0"], 2), round(b - a, 2)] for a, b in zip(ticks, ticks[1:]) if b - a > 0.5],
        "batches": state.get("batches", []),
    }
    with open(OUT, "w", encoding="utf-8") as handle:
        json.dump(result, handle, indent=2)
    bpy.ops.wm.quit_blender()


def _start_paint() -> None:
    # The load is over: time the paint from here (one tick after the load end).
    state["t0"] = time.perf_counter()
    state["cpu0"] = time.process_time()
    state["ticks"] = [state["t0"]]
    state["end"] = None
    state["dirty_before"] = 0
    state["batches"] = []
    state["depsgraph_seconds"] = 0.0
    state["depsgraph_updates"] = 0
    state["painting"] = True
    root = _roots()[0]
    bpy.context.view_layer.objects.active = root
    window = bpy.context.window_manager.windows[0]
    with bpy.context.temp_override(window=window, area=window.screen.areas[0]):
        result = bpy.ops.starbreaker.apply_paint("EXEC_DEFAULT", paint_id=PAINT)
    if "RUNNING_MODAL" not in result:
        state["end"] = time.perf_counter()


def _monitor():
    now = time.perf_counter()
    state["ticks"].append(now)
    if state["end"] is not None and PAINT and not state.get("painting"):
        _start_paint()
        return 0.0
    if state["end"] is not None:
        if state.setdefault("ticks_after_end", 0) >= 1:
            _finish("done")
            return None
        state["ticks_after_end"] += 1
        return 0.0
    timing = state.get("painting") or not PAINT
    if ESC_AFTER and timing and "esc" not in state and now - state["t0"] >= float(ESC_AFTER):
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
