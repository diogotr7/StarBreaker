# PackageImporter detail

What each importer mixin does and the scene settings it reads. Moved from `blender_addon/AGENTS.md` (WOR-2068); paths are relative to `blender_addon/` unless they start with `../`.

`TranslatedMixin` (`importer/translated.py`) builds a material from the shader
graph of its variant (`docs/shader-graph-contract.md`): plan in the bpy-free
`runtime/shader_graph_plan.py`, shared groups in `importer/graph_emit.py`,
`SB To Principled <type>` in `importer/to_principled.py`. A material with no
graph gets `SB_MissingData` (`importer/missing_data.py`); only a family in
`EXCLUDED_FAMILIES` (sky, water, planet, beams, particles, clouds, Ping, debug/tool shaders)
still gets the hand-made `_build_principled_material` (`importer/builders.py`), or
`importer/glow_surfaces.py` for `Ping` and `VFX_Transparent`. The exporter has a port of both and of the
family list (`blend_assembly/hand_made.rs`, `starbreaker-nodes/src/surface.rs`, `glow_surface.rs`): change both
sides, then compare them with `scripts/ready_file_check.py`.
The scene setting `starbreaker_translated_parallax` (default on, `runtime/parallax.py`): off sets the depth
input of each material of the file to 0 and keeps the depth on the node; nothing is built. The picture is that
of the exporter's `without_parallax` graph, which the add-on does not use. A copy of a node needs
`starbreaker_parallax_depth` too (`relief_pom_host_material._copy_node`), or the copy stays flat.
The `view` input `time` gives seconds since the scene's first frame. Exported
`CB_PER_VIEW_COMMON.g_Time` inputs that only feed Separate X use the same clock.
The scene setting `starbreaker_season` (0..1, user-set) is the `view` input `season`:
an Attribute node of type View Layer reads it at render time, so no refresh is needed.
The scene settings `starbreaker_adapted_luminance` / `starbreaker_mean_log_luminance`
(defaults 0.18 / log2 0.18) are the `view` inputs `adapted_luminance` / `mean_log_luminance`,
read the same way: DBA_GLOBAL screens scale by `adapted / 0.18`. Auto Exposure and
`render_shots.py` set them (`view_exposure.settle_exposure_state`, WOR-1547).
The exporter writes these three into the scene of `scene.blend` as custom properties, and Blender reads a custom
property before a registered setting. So the settings are views of the custom properties (`runtime/scene_values.py`,
WOR-4100): never register a plain `FloatProperty` for a value that a View Layer Attribute node reads.
The engine glow control writes the graph input `Emission Strength` (linear
glow) only while "Engines: Thrust" is on (`starbreaker_engine_glow_on`, WOR-1967): a
package starts idle (`default_state`), targets keep their own glow, and turning it off
writes each target's `static_glow` into its glow copy. The shared glow control writes `Glow + strength` into a hand-port
group and `400 * (Glow + strength)^2` (linear glow) into a translated one.
A glow copy of a material follows the build of that material. No glow copy is made while its slider is at 0
or the engines are idle (WOR-3847); each material has its own shared glow copy, also two paints of one glow decal.
A package with a paint table keeps its glow and wear on its root (`runtime/package_settings.py`, WOR-3917). A glow copy
points to the material that it stands for, and the slot gets that one back at 0. A paint change and the closing passes
take the copies off first, so a new pass that copies or compares slot materials must run between the glow steps and
`game_match`. The wear slider works with no refresh there, in the materials of every paint.
A material refresh first merges the node groups that an appended package brought a second time
(`importer/shared_groups.py`, `merge_double_groups`): the builders look for a shared group by its exact name.
`ProjectedDecalsMixin` (`importer/projected_decals.py`) runs after an import and each
material refresh: an Empty (CUBE = the box) per `interiors[].projectors[]` record under
its container anchor, and (the owner's compatibility rule, WOR-1078) decal meshes (WOR-1630): the receiver faces
cut to the box (`importer/projected_decal_meshes.py`, bpy-free cut and draw layers in
`runtime/projected_decal_geometry.py`), parented to the receiver and lifted by draw layer, with a
copy of the receiver material that has `SB Projected Decal` (`importer/projected_decal_nodes.py`)
in front of `SB To Principled`. The nodes of the receiver that only make values are in one group for all its decals,
`SB Receiver <material>` (WOR-4034). So use `value_nodes(material)` (`runtime/receiver_groups.py`), not
`material.node_tree.nodes`, to find an input, a palette or a stage group, and `ReceiverOwners` before a write that is
not for all of them. The scene setting `starbreaker_projected_decals` (default on) only shows and
hides them (`runtime/projected_decal_control.py`, WOR-3918): code that hides an object uses its `set_hidden`. Receiver materials are not changed. Composed decals carry named assumptions; their count is the package root's
`starbreaker_projector_report`, apart from the translation report. Math, refusals and the
reference composition: bpy-free `runtime/projected_decal_utils.py` / `_blend.py`
(rules: `../docs/retirement/projector-composition.md`).
`apply_raised_sheet_shadows` (`importer/raised_sheets.py`, WOR-3324) runs after an import and each
material refresh, in both lighting modes: a material slot that lies 0.5 to 12 mm above another opaque
slot of its mesh (paint stripes built as sheets) draws a copy of its material that casts no shadow.
The exporter does this pass in `scene.blend` when it also did the two passes before it (`raised_sheets.rs`,
WOR-3850), and then the first load keeps those slots (`material_handoff.kept_passes`).
`SkinMediumMixin` (`importer/skin_medium.py`, WOR-2292) runs after an import and each material
refresh: the meshes of one armature whose material scatters by random walk join into the largest
one (the host) by a last Geometry Nodes modifier, so skin scatters across the head-body cut. Each
source is driven invisible while it is joined; a part hidden for render (`hide_render`, e.g. by an
outfit) leaves the join, and a hidden host gives the sources back their own visibility.
`hide_nodraw_faces` (`importer/nodraw_faces.py`, WOR-3495) runs in `rebuild_object_materials`, so after
an import, a refresh and a paint switch: faces of a NoDraw slot leave the evaluated mesh by a first
Geometry Nodes modifier. See-through is not enough: Cycles skips an opaque face that lies exactly on them.
`separate_glass_panes` (`importer/glass_panes.py`, WOR-3667) runs right after it: faces of a `GlassPBR` slot
with `cull_back` move 0.5 mm along their normal, also by a Geometry Nodes modifier. The game models the outer
and the inner pane of a canopy at the same place; Cycles then hits one and skips the other.
Tests that stub mixin modules by name
(`test_scene_instances.py`) must list every mixin module.

Orchestration owns `create_light`, interior placement, and the
top-level import loop. When adding a new per-entity behaviour, add it
as its own mixin rather than bloating orchestration.

`HoloVolumesMixin` (`importer/holo_volumes.py`, WOR-2208) builds the hologram of a
`Sphere3D` map/radar display (`ui_bindings[].holo_volume`, WOR-2200), which has no mesh:
one emissive, see-through card of the binding's canvas at the helper empty, sized by
`radius` and placed by `position` / `orientation_deg` (`runtime/holo_volume_utils.py`
holds the axis convention, fitted on the Gladius cockpit capture). It runs at the end of an
import and of each material refresh, before the pilot-view sync, in both lighting modes. Any new glow material must
go through `emission_gate` (the card does): a plain Emission node lights the room in Game
match and `sync_emission_sampling` cannot find it.
The card is drawn with its own material, `holo_volume.card_material_sidecar` (`UIPlane`,
WOR-2220), built from its translated graph (WOR-2223). That variant samples no texture: the
engine draws each canvas primitive as geometry with its colour in the vertex colour. So
`importer/holo_card_material.py` reads the canvas where the material reads the `Color`
attribute, in card-local copies of the shared graph groups (removed with the card). No
sidecar (older exports) or no translation: the Emission-over-Transparent card above.
The exporter writes the translated card itself (WOR-3712): `blend_assembly/holo_volumes.rs` and
`crates/starbreaker-nodes/src/card.rs`. Change both sides, and raise the version of `holo_volumes` in
`PACKAGE_PASSES`. The meshes of the card and the fog come from `scripts/dump_node_data.py`: run it
again when `_card_mesh` or `_fog_mesh` changes.
The exporter also writes the skybox world, the transparent depth and the Realistic state of
`sync_game_match_flag` (WOR-3846): `blend_assembly/scene_world.rs`, `TRANSPARENT_DEPTH` in
`blend_assembly.rs`, `glow_sampling.rs`. The same rule holds: change both sides and raise the version.
