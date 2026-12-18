"""Material work in main-thread batches (WOR-2436, WOR-2490).

A material rebuild over a whole package used to run in one call and froze
Blender until it ended. :class:`BatchedStepsMixin` runs a step generator
(``iter_refresh_materials_for_package_root``,
``iter_apply_paint_to_package_root``) in time-boxed batches on timer events
of a modal operator, so Blender redraws, shows progress and reads Esc between
them. bpy is not thread-safe, so all work stays on the main thread. Users:
:class:`STARBREAKER_OT_load_materials` (load-post; Esc leaves the rest dirty
for Refresh Materials) and ``ui.STARBREAKER_OT_apply_paint``.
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


class BatchedStepsMixin:
    """Modal-operator half that drives a step generator in timed batches.

    The operator calls :meth:`_start_batches` with a factory that takes a
    ``should_stop`` callable and returns the generator, and implements
    :meth:`_finished_message`. Esc sets the stop flag: the generator skips the
    rest of its objects and runs its closing passes.
    """

    def _start_batches(self, context, make_steps, description: str) -> set[str]:
        from . import ui

        self._stop = False
        self._fraction = 0.0
        self._steps = make_steps(lambda: self._stop)
        ui._begin_import_progress(context, description)
        self._timer = context.window_manager.event_timer_add(_TIMER_INTERVAL_SECONDS, window=context.window)
        self._batch_end = time.monotonic()
        context.window_manager.modal_handler_add(self)
        return {"RUNNING_MODAL"}

    def _finished_message(self, result) -> str:
        raise NotImplementedError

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
            self._finish(context, f"{self.bl_label} failed: {error}")
            self.report({"ERROR"}, f"StarBreaker: {self.bl_label} failed: {error}")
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
        message = self._finished_message(batch.result)
        self._finish(context, message)
        self.report({"INFO"}, message)
        return {"FINISHED"}

    def cancel(self, context):
        # Blender ends the operator (a file load or quit): undo the work's
        # temporary viewport and mode changes, if their data is still there.
        try:
            self._steps.close()
        except Exception:
            traceback.print_exc()
        self._finish(context, f"{self.bl_label} stopped")

    def _finish(self, context, message: str) -> None:
        from . import ui

        context.window_manager.event_timer_remove(self._timer)
        ui._end_import_progress(context, message)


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


class STARBREAKER_OT_load_materials(BatchedStepsMixin, Operator):
    bl_idname = "starbreaker.load_materials"
    bl_label = "Load StarBreaker Materials"
    bl_description = "Load the package materials in batches (runs after a package file opens)"
    bl_options = {"INTERNAL"}

    def invoke(self, context, _event):
        global _PENDING_LOAD

        if _PENDING_LOAD is None:
            return {"CANCELLED"}
        package_root, palette_id, dirty_objects, self._package_name = _PENDING_LOAD
        _PENDING_LOAD = None
        # bpy.context, not the operator context: the steps outlive this call.
        return self._start_batches(
            context,
            lambda should_stop: iter_refresh_materials_for_package_root(
                bpy.context,
                package_root,
                palette_id,
                only_unloaded=True,
                target_objects=dirty_objects,
                should_stop=should_stop,
            ),
            _DESCRIPTION,
        )

    def _finished_message(self, result) -> str:
        message = f"Refreshed {result} material slots for {self._package_name}"
        if self._stop:
            message = f"Stopped: {message}. Use Refresh Materials to load the rest"
        return message
