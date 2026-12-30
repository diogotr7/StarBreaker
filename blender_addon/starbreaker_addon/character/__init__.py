"""Character builder (plan WOR-1431, revision 6).

The link to StarBreaker (step X2a): `cli_command` (find the program, build the
argument list), `cli_job` (the child process, polled), `cli_result` (the JSON
result) are bpy-free; `operators` holds the Blender operators, the timer and
the job status; `progress` (WOR-1912) shows each running call in the status
bar of every window. The panel (step X2b): `source` (bpy-free: package name, source
line), `state` (saved in the `.blend`), `scene_import` (the package into the
open scene), `panel` (the six sections and section 1).
The layout prototype (WOR-1511): `outfit` (bpy-free: the slot and port rows),
`picture` (the front picture of the character), `slot_map` (sections 4 and 5,
the pick and clear operators), `hotspots` (buttons on the model).
Section 4 on game data (WOR-1444): `armour` (bpy-free: catalogue, slot rows,
the next `--wear` list), `armour_ops` (a pick, clear or set asks StarBreaker
for the outfit; the "Set" pop-up), `armour_scene` (the outfit on the
character in the scene).
Face (WOR-1670, WOR-1671): `face_controls` / `choices` / `choices_estimate`
(bpy-free), `face_nodes`, `face_panel`, `choices_scene` (a choice on the
character), `choices_ops` (rows and operators), `choices_export` (section 1 set
and its size). Face shape (WOR-1672): `face_shape` (bpy-free maths),
`face_shape_scene` (on the objects), `face_shape_ops` (rows, buttons), `face_hotspots`.
Poses and animations (WOR-2076, section 6): `clips` (bpy-free: catalogue, clip
assets, sampling, pose space), `clips_scene` (on the armature), `clips_ops`.
A character of an old export (WOR-4574): `export_again` exports it again and puts it in the place of the old one.
`hand_over` moves what the user hung on it.
`register()` imports the bpy part only inside Blender.
"""

from __future__ import annotations


def register() -> None:
    from . import armour_ops, body_shape_ops, choices_export, choices_ops, clips_ops, export_again, face_hotspots, face_panel, face_shape_ops, hotspots, operators, panel, picture, progress, slot_map, state

    state.register()
    progress.register()
    face_shape_ops.register()
    body_shape_ops.register()
    face_panel.register()
    choices_ops.register()
    choices_export.register()
    clips_ops.register()
    operators.register()
    picture.register()
    slot_map.register()
    armour_ops.register()
    hotspots.register()
    face_hotspots.register()
    panel.register()
    export_again.register()


def unregister() -> None:
    from . import armour_ops, body_shape_ops, choices_export, choices_ops, clips_ops, export_again, face_hotspots, face_panel, face_shape_ops, hotspots, operators, panel, picture, progress, slot_map, state

    export_again.unregister()
    panel.unregister()
    face_hotspots.unregister()
    hotspots.unregister()
    armour_ops.unregister()
    slot_map.unregister()
    picture.unregister()
    operators.unregister()
    clips_ops.unregister()
    choices_export.unregister()
    choices_ops.unregister()
    face_panel.unregister()
    body_shape_ops.unregister()
    face_shape_ops.unregister()
    progress.unregister()
    state.unregister()
