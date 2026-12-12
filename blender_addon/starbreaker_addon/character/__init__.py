"""Character builder (plan WOR-1431, revision 6).

The link to StarBreaker (step X2a): `cli_command` (find the program, build the
argument list), `cli_job` (the child process, polled), `cli_result` (the JSON
result) are bpy-free; `operators` holds the Blender operators, the timer and
the job status. The panel (step X2b): `source` (bpy-free: package name, source
line), `state` (saved in the `.blend`), `scene_import` (the package into the
open scene), `panel` (the five sections and section 1).
The layout prototype (WOR-1511): `outfit` (bpy-free: the slot and port rows),
`picture` (the front picture of the character), `slot_map` (sections 4 and 5,
the pick and clear operators), `hotspots` (buttons on the model).
Section 4 on game data (WOR-1444): `armour` (bpy-free: catalogue, slot rows,
the next `--wear` list), `armour_ops` (a pick, clear or set asks StarBreaker
for the outfit; the "Set" pop-up), `armour_scene` (the outfit on the
character in the scene).
`register()` imports the bpy part only inside Blender.
"""

from __future__ import annotations


def register() -> None:
    from . import armour_ops, face_panel, hotspots, operators, panel, picture, slot_map, state

    state.register()
    face_panel.register()
    operators.register()
    picture.register()
    slot_map.register()
    armour_ops.register()
    hotspots.register()
    panel.register()


def unregister() -> None:
    from . import armour_ops, face_panel, hotspots, operators, panel, picture, slot_map, state

    panel.unregister()
    hotspots.unregister()
    armour_ops.unregister()
    slot_map.unregister()
    picture.unregister()
    operators.unregister()
    face_panel.unregister()
    state.unregister()
