# What the add-on does with a package

The passes, the scene settings and the sliders. Paths are relative to `blender_addon/` unless they start with `../`.

**The exporter makes every material** (`../crates/starbreaker-nodes`, `../crates/starbreaker-3d/src/pipeline/blend_assembly/`).
The add-on has no code that makes a material, a shader group or a shader node; `tests/test_no_material_builder.py` fails when
someone adds it. A fault in a material needs a fix in the exporter and a new export. The last add-on that could make
them is at the tag `last-material-builder` (`git show last-material-builder:blender_addon/...`).

## Opening and appending

- `runtime/package_passes.py`, `complete_package(context, root)` runs after a file opens (`ui._loaded_file_timer`) and after
  an append (`ui._appended_timer`, `appended=True`). It runs only the passes that the mark `starbreaker_ready` on the
  root does not have for this scene (`runtime/material_handoff.py`). On a finished export in a new scene that is nothing, and no
  package file is read. Each package gets its passes in its own scene, also when the window shows another one
  (`ui._scene_of`, `work_in`; WOR-4588). A package in an excluded collection waits, with its passes open, for an open where it is
  included: Blender does not calculate `matrix_world` for excluded objects, and the lamp, probe and fog passes read it. A package that fails does not stop the others: a pop-up names it. Timers do not run in `blender -b`: a script calls `complete_package` itself.
- The passes that the add-on can run: engine glow, shared glow, the Game match state, probe boxes, fog, lamps, skin media, world
  and transparent depth. The exporter alone does the relief decals, projected decals, raised sheets and holograms: a file
  without one of them gets a message (`runtime/old_export.py`), and the add-on does not repair it.
- When you change what a pass writes, raise its version in `PACKAGE_PASSES`, and in the exporter when it does the same
  pass. A new pass of the add-on also goes in `package_passes._CALLS`.
- An append brings the node groups that the scene has too: `importer/shared_groups.py` (`merge_double_groups`) joins them.
- A change of the outfit or the hair calls `package_passes.after_a_change_of_parts`.

## Settings of the scene

A material reads these at render time, so a change shows at once and changes no node.

- `starbreaker_translated_parallax` (default on, `runtime/parallax.py`): off sets the depth input of each material of the
  file to 0 and keeps the depth on the node (`starbreaker_parallax_depth`).
- `starbreaker_season` (0..1) is the `view` input `season` of the shader graph contract.
- `starbreaker_adapted_luminance` / `starbreaker_mean_log_luminance` (defaults 0.18 / log2 0.18) are the `view` inputs
  `adapted_luminance` / `mean_log_luminance`: DBA_GLOBAL screens scale by `adapted / 0.18`. Auto Exposure and
  `render_shots.py` set them (`view_exposure.settle_exposure_state`, WOR-1547).
- The exporter writes these three into the scene of `scene.blend` as custom properties, and Blender reads a custom
  property before a registered setting. So the settings are views of the custom properties (`runtime/scene_values.py`,
  WOR-4100): never register a plain `FloatProperty` for a value that a View Layer Attribute node reads.
- `starbreaker_projected_decals` (default on) shows and hides the decal objects of the exporter
  (`runtime/projected_decal_control.py`, WOR-3918): code that hides an object uses its `set_hidden`.
- The nodes that only make the values of a material are in one group for all projected decals on it, `SB Receiver <material>`
  (WOR-4034, the exporter's `shared_receiver.rs`). So use `value_nodes(material)` (`runtime/receiver_groups.py`), not
  `material.node_tree.nodes`, to find an input, and `ReceiverOwners` before a write that is not for all of them.
- The lighting mode: see `light-pipeline.md`.

## Glow and wear

- The engine glow control writes the material input `Emission Strength` (linear glow) only while "Engines: Thrust" is on
  (`starbreaker_engine_glow_on`, WOR-1967). A package starts idle, targets keep their own glow, and turning it off writes each
  target's `static_glow` into its glow copy. The shared glow control writes `Glow + strength` into a hand-made material and
  `400 * (Glow + strength)^2` (linear glow) into a translated one.
- The panel asks for these controls while it draws, and Blender refuses each write there: one write empties the whole panel
  (WOR-4563). So `shared_glow_control_enabled` and the other questions write nothing. A load, an append and a paint change
  call `refresh_shared_glow_targets`. `blender -b` does not draw: test this with a window (`tests/panel_draw_screens.py`).
- A slider changes a copy of the finished material (`material_handoff.copy_for_addon`, with no mark of the exporter). A copy is
  used again only for the material with the same identity. No copy is made while its slider is at 0 or the engines are
  idle (WOR-3847). Each material has its own shared glow copy, also two paints of one glow decal.
- A package with a paint table keeps its glow and wear on its root (`runtime/package_settings.py`, WOR-3917). A glow copy
  points to the material that it stands for, and the slot gets that one back at 0. A paint change and the passes
  take the copies off first, so a new pass that copies or compares slot materials must run between the glow steps and
  `game_match`. The wear slider changes the materials of every paint.

## Modifiers that follow the materials

- `hide_nodraw_faces` (`importer/nodraw_faces.py`, WOR-3495): faces of a NoDraw slot leave the evaluated mesh by a first
  Geometry Nodes modifier. See-through is not enough: Cycles skips an opaque face that lies exactly on them.
- `separate_glass_panes` (`importer/glass_panes.py`, WOR-3667) runs right after it: faces of a `GlassPBR` slot
  with `cull_back` move 0.5 mm along their normal. The game models the outer and the inner pane of a canopy at the same
  place; Cycles then hits one and skips the other.
- `importer/skin_medium.py` (WOR-2292): the meshes of one armature whose material scatters by random walk join into the
  largest one (the host) by a last Geometry Nodes modifier, so skin scatters across the head-body cut. Each source is
  driven invisible while it is joined; a part hidden for render (`hide_render`, e.g. by an outfit) leaves the join, and a
  hidden host gives the sources back their own visibility.
- The exporter writes the same three (`face_modifiers.rs`, `skin_medium.rs` in `../crates/starbreaker-nodes/src/`). They run
  again after a paint or an outfit change. Change both sides together.
