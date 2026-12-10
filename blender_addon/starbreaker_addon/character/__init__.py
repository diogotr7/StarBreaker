"""Character builder (plan WOR-1431, revision 6).

The link to StarBreaker (step X2a): `cli_command` (find the program, build the
argument list), `cli_job` (the child process, polled), `cli_result` (the JSON
result) are bpy-free; `operators` holds the Blender operators, the timer and
the job status. `register()` imports the bpy part only inside Blender.
"""

from __future__ import annotations


def register() -> None:
    from . import operators

    operators.register()


def unregister() -> None:
    from . import operators

    operators.unregister()
