"""Load-post material load in main-thread batches (WOR-2436).

The material refresh after a package ``.blend`` opens used to run in one call
and froze Blender until it ended. :class:`STARBREAKER_OT_load_materials` is a
modal operator that runs the refresh generator
(``iter_refresh_materials_for_package_root``) in time-boxed batches on timer
events, so Blender redraws, shows progress and reads Esc between them. bpy is
not thread-safe, so all work stays on the main thread. Esc skips the objects
not loaded yet: they stay dirty for Refresh Materials.
"""

from __future__ import annotations

import time
import traceback

import bpy
from bpy.types import Operator

from .runtime import iter_refresh_materials_for_package_root
from .runtime.step_budget import next_budget, run_steps

# Events that keep the viewport navigable during the load. All other events
# (edits, undo, operators) wait until the load ends.
_NAVIGATION_EVENTS = {
    "MOUSEMOVE",
    "INBETWEEN_MOUSEMOVE",
    "MIDDLEMOUSE",
    "WHEELUPMOUSE",
    "WHEELDOWNMOUSE",
    "TRACKPADPAN",
    "TRACKPADZOOM",
    "MOUSEROTATE",
    "MOUSESMARTZOOM",
    "NDOF_MOTION",
}
_TIMER_INTERVAL_SECONDS = 0.01
_DESCRIPTION = "Loading materials, Esc to stop"

# (package_root, palette_id, dirty_objects, package_name) for the next invoke.
_PENDING_LOAD: tuple | None = None


def start_material_load(context, package_root, palette_id, dirty_objects, package_name) -> None:
    """Start the batched load of ``dirty_objects``; with no window, load in one call."""
    global _PENDING_LOAD
    _PENDING_LOAD = (package_root, palette_id, dirty_objects, package_name)
    window = context.window or next(iter(context.window_manager.windows), None)
    if window is not None:
        with context.temp_override(window=window):
            result = bpy.ops.starbreaker.load_materials("INVOKE_DEFAULT")
        if "RUNNING_MODAL" in result:
            return
    _PENDING_LOAD = None
    steps = iter_refresh_materials_for_package_root(
        context, package_root, palette_id, only_unloaded=True, target_objects=dirty_objects
    )
    run_steps(steps, float("inf"))


class STARBREAKER_OT_load_materials(Operator):
    bl_idname = "starbreaker.load_materials"
    bl_label = "Load StarBreaker Materials"
    bl_description = "Load the package materials in batches (runs after a package file opens)"
    bl_options = {"INTERNAL"}

    def invoke(self, context, _event):
        global _PENDING_LOAD
        from . import ui

        if _PENDING_LOAD is None:
            return {"CANCELLED"}
        package_root, palette_id, dirty_objects, self._package_name = _PENDING_LOAD
        _PENDING_LOAD = None
        self._stop = False
        self._fraction = 0.0
        # bpy.context, not the operator context: the steps outlive this call.
        self._steps = iter_refresh_materials_for_package_root(
            bpy.context,
            package_root,
            palette_id,
            only_unloaded=True,
            target_objects=dirty_objects,
            should_stop=lambda: self._stop,
        )
        ui._begin_import_progress(context, _DESCRIPTION)
        self._timer = context.window_manager.event_timer_add(_TIMER_INTERVAL_SECONDS, window=context.window)
        self._batch_end = time.monotonic()
        context.window_manager.modal_handler_add(self)
        return {"RUNNING_MODAL"}

    def modal(self, context, event):
        from . import ui

        if event.type == "ESC" and event.value == "PRESS":
            self._stop = True
            ui._update_import_progress(context, self._fraction, "Stopping, please wait", force=True, redraw=False)
            return {"RUNNING_MODAL"}
        if event.type in _NAVIGATION_EVENTS:
            return {"PASS_THROUGH"}
        if event.type != "TIMER":
            return {"RUNNING_MODAL"}
        try:
            batch = run_steps(self._steps, next_budget(time.monotonic() - self._batch_end))
        except Exception as error:
            traceback.print_exc()
            self._finish(context, f"Material load failed: {error}")
            self.report({"ERROR"}, f"StarBreaker material load failed: {error}")
            return {"CANCELLED"}
        self._batch_end = time.monotonic()
        if not batch.done:
            if batch.progress is not None and not self._stop:
                fraction, description = batch.progress
                self._fraction = fraction
                ui._update_import_progress(
                    context, fraction, f"{description}, Esc to stop", force=True, redraw=False
                )
            return {"RUNNING_MODAL"}
        message = f"Refreshed {batch.result} material slots for {self._package_name}"
        if self._stop:
            message = f"Stopped: {message}. Use Refresh Materials to load the rest"
        self._finish(context, message)
        return {"FINISHED"}

    def cancel(self, context):
        # Blender ends the operator (a file load or quit): undo the load's
        # temporary viewport and mode changes, if their data is still there.
        try:
            self._steps.close()
        except Exception:
            traceback.print_exc()
        self._finish(context, "Material load stopped")

    def _finish(self, context, message: str) -> None:
        from . import ui

        context.window_manager.event_timer_remove(self._timer)
        ui._end_import_progress(context, message)
