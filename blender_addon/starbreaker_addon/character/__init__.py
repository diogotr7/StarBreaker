"""Character builder (plan WOR-1431, revision 6).

The link to StarBreaker (step X2a): `cli_command` (find the program, build the
argument list), `cli_job` (the child process, polled), `cli_result` (the JSON
result) are bpy-free; `operators` holds the Blender operators, the timer and
the job status. The panel (step X2b): `source` (bpy-free: package name, source
line), `state` (saved in the `.blend`), `scene_import` (the package into the
open scene), `panel` (the five sections and section 1).
`register()` imports the bpy part only inside Blender.
"""

from __future__ import annotations


def register() -> None:
    from . import operators, panel, state

    state.register()
    operators.register()
    panel.register()


def unregister() -> None:
    from . import operators, panel, state

    panel.unregister()
    operators.unregister()
    state.unregister()
