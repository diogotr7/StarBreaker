"""Lighting settings: the "Export System Skies" button (WOR-2494).

`STARBREAKER_OT_export_system_skies` runs `starbreaker skybox export` on the
package's export root as a child process (`character.cli_job.CliJob`) and
polls it from a modal timer, as the load-post material load does (WOR-2436):
Blender stays responsive, the import progress bar shows the program's
progress lines (`skybox_export_command.parse_progress`) and Esc cancels.
At the end the System Sky choice reads the new `Data/skyboxes.json`.
"""

from __future__ import annotations

import bpy
from bpy.types import Operator

from .character import operators
from .character.cli_command import InvalidRequest, ProgramNotFound, find_program
from .character.cli_job import CliJob
from .skybox_export_command import parse_progress, parse_skybox_export, skybox_export_arguments

_TIMER_INTERVAL_SECONDS = 0.2
_DESCRIPTION = "Exporting the system skies, Esc to cancel"


class STARBREAKER_OT_export_system_skies(Operator):
    bl_idname = "starbreaker.export_system_skies"
    bl_label = "Export System Skies"
    bl_description = (
        "Bake every star system sky and its star light from the game data into this "
        "export folder (Data/skyboxes.json). Esc cancels"
    )

    def invoke(self, context, _event):
        from . import ui

        package = ui._selected_package(context)
        if package is None:
            self.report({"ERROR"}, "Import a StarBreaker package first")
            return {"CANCELLED"}
        prefs = operators._prefs()  # with the app's link paths in the empty ones, as the character builder
        try:
            program = find_program(operators._abspath(prefs.starbreaker_program))
            args = skybox_export_arguments(program, str(package.export_root), operators._abspath(prefs.data_p4k))
            self._job = CliJob.start(args, parse_skybox_export)
        except (ProgramNotFound, InvalidRequest) as error:
            self.report({"ERROR"}, str(error))
            return {"CANCELLED"}
        except OSError as error:
            self.report({"ERROR"}, f"StarBreaker could not start: {error.strerror or error}")
            return {"CANCELLED"}
        self._fraction = 0.0
        ui._begin_import_progress(context, _DESCRIPTION)
        self._timer = context.window_manager.event_timer_add(_TIMER_INTERVAL_SECONDS, window=context.window)
        context.window_manager.modal_handler_add(self)
        return {"RUNNING_MODAL"}

    def modal(self, context, event):
        from . import ui

        if event.type == "ESC" and event.value == "PRESS":
            self._job.cancel()
            ui._update_import_progress(context, self._fraction, "Cancelling the sky export", force=True)
            return {"RUNNING_MODAL"}
        if event.type != "TIMER":
            return {"PASS_THROUGH"}
        result = self._job.poll()
        if result is None:
            if not self._job.cancelling:
                self._show_progress(context)
            return {"RUNNING_MODAL"}
        context.window_manager.event_timer_remove(self._timer)
        ui._end_import_progress(context, result.message)
        for area in context.screen.areas:
            area.tag_redraw()
        if result.cancelled:
            self.report({"WARNING"}, "System sky export cancelled")
            return {"CANCELLED"}
        if not result.ok:
            print(self._job.log)
            self.report({"ERROR"}, result.message)
            return {"CANCELLED"}
        self.report({"INFO"}, result.message)
        return {"FINISHED"}

    def _show_progress(self, context) -> None:
        from . import ui

        for line in reversed(self._job.log.splitlines()):
            found = parse_progress(line)
            if found is not None:
                fraction, text = found
                if fraction is not None:
                    self._fraction = fraction
                ui._update_import_progress(
                    context, self._fraction, f"{text} ({self._job.elapsed:.0f} s), Esc to cancel", force=True,
                    redraw=False,
                )
                return

    def cancel(self, context):
        # Blender ends the operator (a file load or quit): stop the program too.
        from . import ui

        self._job.cancel()
        context.window_manager.event_timer_remove(self._timer)
        ui._end_import_progress(context, "System sky export stopped")


def register() -> None:
    bpy.utils.register_class(STARBREAKER_OT_export_system_skies)


def unregister() -> None:
    bpy.utils.unregister_class(STARBREAKER_OT_export_system_skies)
