"""Top-level constants used across the StarBreaker runtime.

``runtime/__init__.py`` re-exports the ones that ``ui.py`` and the scripts use.
"""

from __future__ import annotations

import math

from mathutils import Matrix


PROP_PACKAGE_ROOT = "starbreaker_package_root"
PROP_SCENE_PATH = "starbreaker_scene_path"
PROP_EXPORT_ROOT = "starbreaker_export_root"
PROP_EXPORT_ROOT_FROM_APPEND = "starbreaker_export_root_from_append"  # the root came from another file than the open one
PROP_PACKAGE_NAME = "starbreaker_package_name"
PROP_ENTITY_NAME = "starbreaker_entity_name"
PROP_ATTACHMENT_OWNER = "starbreaker_attachment_owner"
PROP_ATTACHMENT_NODE = "starbreaker_attachment_node"
PROP_LANDING_GEAR_INDEX = "starbreaker_landing_gear_index"
PROP_STOWED_HIDDEN = "starbreaker_stowed_hidden"  # on a mesh the gear stow hid
PROP_ATTACHMENT_INSTANCE = "starbreaker_attachment_instance"
PROP_DECAL_OFFSET_EXTERNAL = "starbreaker_decal_offset_external"
PROP_DECAL_OFFSET_INTERNAL = "starbreaker_decal_offset_internal"
PROP_INSTANCE_JSON = "starbreaker_instance_json"
PROP_MESH_ASSET = "starbreaker_mesh_asset"
PROP_MATERIAL_SIDECAR = "starbreaker_material_sidecar"
PROP_PALETTE_ID = "starbreaker_palette_id"
PROP_SHADER_FAMILY = "starbreaker_shader_family"
PROP_TEMPLATE_KEY = "starbreaker_template_key"
PROP_SUBMATERIAL_JSON = "starbreaker_submaterial_json"
PROP_MATERIAL_IDENTITY = "starbreaker_material_identity"
PROP_IMPORTED_SLOT_MAP = "starbreaker_imported_slot_map"
PROP_TEMPLATE_PATH = "starbreaker_template_path"
PROP_SOURCE_NODE_NAME = "starbreaker_source_node_name"
PROP_SURFACE_SHADER_MODE = "starbreaker_surface_shader_mode"
# Mesh property the exporter writes: the slots that its pass for relief decals over another object added
# (``crates/starbreaker-blend/src/relief_hosts.rs``, WOR-2528).
PROP_DECAL_FOREIGN_HOST_SLOTS = "starbreaker_decal_foreign_host_slots"
# Mesh properties the exporter writes with them (``source_mesh.py``): the mesh
# before that pass changed it, and a digest of all that the pass left and a user can edit.
PROP_SOURCE_MESH = "starbreaker_source_mesh"
PROP_SOURCE_MESH_SHAPE = "starbreaker_source_mesh_shape"
# Phase 28: per-light state switching. Lights imported from Star Citizen
# carry the full set of authored `<defaultState|auxiliaryState|emergencyState
# |cinematicState>` snapshots. The runtime switcher stores the JSON-encoded
# map on the Light datablock and the currently-applied state name on the
# same datablock so we can restore values when the user toggles states.
PROP_LIGHT_STATES_JSON = "starbreaker_light_states"
PROP_LIGHT_ACTIVE_STATE = "starbreaker_light_active_state"
PROP_LIGHT_SEMANTIC_KIND = "starbreaker_light_semantic_kind"
# Blender power per unit of authored intensity from the engine light rule
# (``runtime/importer/light_power.py``); absent when the legacy conversion applies.
PROP_LIGHT_POWER_PER_INTENSITY = "starbreaker_light_power_per_intensity"
# Instance glow of a GeomLink-linked brush (WOR-1381/1382, ``runtime/instance_glow.py``):
# the exporter's JSON ``{"active", "states"}`` on the object, and the RGB the
# shader graph input ``Instance Glow`` reads through an Attribute node (Object).
PROP_INSTANCE_GLOW_JSON = "starbreaker_instance_glow"
PROP_INSTANCE_GLOW_RGB = "starbreaker_instance_glow_rgb"
# The screen's UI owner shows only in the seated pilot view (WOR-2191/WOR-2196): the owner's
# `UIOwnerEntityComponentParams.visibiltyTags` (contract `ui_bindings[].owner_visibility_tags`)
# holds one of PILOT_VIEW_OWNER_TAGS. Checked in the game: at one pose, the Gladius flight HUD
# (owner tag `Vehicle`) shows seated and is gone in free cam, while untagged screens stay.
# Game match compares are free-cam frames, so `lighting_mode.sync_pilot_view_ui` hides these
# objects from the render in Game match; Realistic keeps the pilot view with the HUD.
PROP_UI_PILOT_VIEW_ONLY = "starbreaker_ui_pilot_view_only"
PILOT_VIEW_OWNER_TAGS = frozenset({"Vehicle"})
# Set on an object that Game match hid for PROP_UI_PILOT_VIEW_ONLY, so Realistic (or a removed
# mark) undoes only that hide and leaves objects hidden for another reason alone.
PROP_UI_PILOT_VIEW_HIDDEN = "starbreaker_pilot_view_hidden"
PROP_ENGINE_GLOW_CONTROL_JSON = "starbreaker_engine_glow_control"
PROP_ENGINE_GLOW_STRENGTH = "starbreaker_engine_glow_strength"
# Engines on (thrust) on a package root; absent = idle, the contract default_state (WOR-1967).
PROP_ENGINE_GLOW_ON = "starbreaker_engine_glow_on"
PROP_SHARED_GLOW_CONTROL_JSON = "starbreaker_shared_glow_control"
PROP_SHARED_GLOW_STRENGTH = "starbreaker_shared_glow_strength"
# On a package root: the wear of that package (runtime/package_settings.py).
PROP_PACKAGE_WEAR = "starbreaker_wear_strength"
# On a glow copy of such a package: a pointer to the material that it stands for.
PROP_GLOW_ORIGIN = "starbreaker_glow_origin"
# The input of a translated material that has the wear: the name in the exporter's binding table.
INSTANCE_WEAR_INPUT = "Instance Wear"
SCENE_WEAR_STRENGTH_PROP = "starbreaker_wear_strength"
SCENE_ENGINE_GLOW_PROP = "starbreaker_engine_glow_strength"
SCENE_ENGINE_GLOW_ON_PROP = "starbreaker_engine_glow_on"
SCENE_SHARED_GLOW_PROP = "starbreaker_shared_glow_strength"
DECAL_OFFSET_MODIFIER_NAME = "StarBreaker Decal Offset"
# Its vertex group; the one of a paint with other decals ends in `_<number>`.
DECAL_OFFSET_GROUP_NAME = "starbreaker_decal_offset"
# What "Reset to Default Value" gives on a decal offset slider, nothing else. The
# lift itself comes from the export, which picks it per object (hull 5 mm, or 2 mm
# on a vehicle under 16 m; interior and loadout 1 mm: see "Decal offset in the mesh
# .blend" in docs/decomposed-export-contract.md) and the sliders start there.
DECAL_OFFSET_EXTERNAL_DEFAULT = 0.005
DECAL_OFFSET_INTERNAL_DEFAULT = 0.001
# Duplicated reusable templates (e.g. control-only MeshDecal POM host overlays on
# FPS weapons) cap their decal Displace offset tighter than the ship hull default
# so the relief overlay does not visibly lift off small geometry.
DECAL_OFFSET_TEMPLATE_CAP = 0.0005

# Translated shaders (shader graphs, ``crates/starbreaker-nodes``).
# A material uses the graph of its variant when the package has one and each input
# has a value; if not, it gets the missing-data group (or, for an excluded family,
# the hand port) and the import report gives the reason.
# For translated materials: ``False`` sets the depth of each parallax search to 0 (``parallax.py``).
SCENE_TRANSLATED_PARALLAX_PROP = "starbreaker_translated_parallax"
SCENE_TRANSLATED_PARALLAX_DEFAULT = True
# The graph input that has the depth: the name of the ``parallax_scale`` parameter, or of its packed
# field, in the exporter's binding tables (``tests/test_parallax.py`` compares them).
PARALLAX_DEPTH_INPUTS = ("PomDisplacement", "Displacement")
# On a group node while the control is off: the depth that it gets back.
PROP_PARALLAX_DEPTH = "starbreaker_parallax_depth"
# For translated materials: the season at the camera, 0 to 1 (one year), the
# ``view`` input ``season`` (the engine's ``GetSeasonAtCamera()``, set each frame
# from the planet; WOR-1269). No game data has it: the user sets it. An
# Attribute node of type View Layer reads it, so a change shows at once.
SCENE_SEASON_PROP = "starbreaker_season"
SCENE_VIEWPORT_PIXEL_PROP = "starbreaker_viewport_pixel"
# For translated materials: the exposure state of the frame (WOR-1547), the ``view``
# inputs ``adapted_luminance`` (the engine's ``ExposureState[0].adaptedLuminance``,
# linear) and ``mean_log_luminance`` (``logLumAvg``, log2). With DBA_GLOBAL a screen,
# hologram or glass multiplies its emission by ``clamp(adapted, ...) / 0.18``, so the
# auto exposure does not change how it looks. Settled, the adapted luminance is
# ``0.18 / exposure``: the Auto Exposure operator and the shader compare renders set
# both from the same metering as the exposure (``runtime/auto_exposure.py``). The
# defaults are the engine at exposure 1 (``auto_exposure.MIDDLE_GREY``, its log2), and the
# exporter writes the same ones into ``scene.blend`` (``crates/starbreaker-nodes/src/scene_value.rs``).
SCENE_ADAPTED_LUMINANCE_PROP = "starbreaker_adapted_luminance"
SCENE_MEAN_LOG_LUMINANCE_PROP = "starbreaker_mean_log_luminance"
SCENE_ADAPTED_LUMINANCE_DEFAULT = 0.18  # OpticsExposure ``middleGray`` (= auto_exposure.MIDDLE_GREY)
# Authored projected decals (WOR-1065): when on, a
# projector shows on decal meshes, the receiver faces inside its box (WOR-1630; off only hides
# them: ``projected_decal_control.py``). On by default under the owner's compatibility rule (WOR-1078: instance
# opacity 1, scene.json order for overlaps; named on each composed decal).
# The user can switch it off. The projector Empties are created either way.
SCENE_PROJECTED_DECALS_PROP = "starbreaker_projected_decals"
SCENE_PROJECTED_DECALS_DEFAULT = True
# Lighting mode (WOR-1897, ``runtime/lighting_mode.py``). ``GAME_MATCH`` keeps the engine's
# shortcuts: the baked probe fill (``importer/environment_probes.py``), lamp shadows from
# ``shadow_casting`` and area lamps light-linked to their room (``importer/area_lights.py``).
# ``REALISTIC`` (the default for users) turns those off, so Cycles does the bounce, the
# shadows and the reflections. The light calibration is the same in both. Shader compares
# (``scripts/shader_compare``) set ``GAME_MATCH``.
SCENE_LIGHTING_MODE_PROP = "starbreaker_lighting_mode"
# System sky and star lamp (WOR-2463, ``runtime/system_sky.py``): the sky is one of the
# baked systems of ``Data/skyboxes.json`` or the package's own world. The star lamp
# has no data default until the index has a ``star`` object (WOR-2461): strength 0
# (no light) and straight down are neutral starting values, not game data.
SCENE_SYSTEM_SKY_PROP = "starbreaker_system_sky"
# The world that was active before the first system sky (an ID, or "" for none):
# "Package" puts it back when the package has no ``world`` of its own.
SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP = "starbreaker_world_before_system_sky"
SCENE_STAR_LAMP_PROP = "starbreaker_star_lamp"
SCENE_STAR_STRENGTH_PROP = "starbreaker_star_strength"
SCENE_STAR_DIRECTION_PROP = "starbreaker_star_direction"
SCENE_STAR_COLOR_PROP = "starbreaker_star_color"
# Fill light (WOR-2622, ``runtime/fill_light.py``): a user light, not game data. A bright
# disc in the world nodes, hidden from camera rays. Its strength is irradiance (W/m²),
# like a sun lamp, so the disc size does not change how much light it gives; the size
# only sets how soft the shadows are. A larger disc is softer and less noisy in Cycles.
SCENE_FILL_LIGHT_PROP = "starbreaker_fill_light"
SCENE_FILL_STRENGTH_PROP = "starbreaker_fill_strength"
SCENE_FILL_DIRECTION_PROP = "starbreaker_fill_direction"
SCENE_FILL_COLOR_PROP = "starbreaker_fill_color"
FILL_LIGHT_DISC_DEGREES = 10.0  # angular diameter of the disc (a look choice, not game data)
LIGHTING_MODE_GAME_MATCH = "GAME_MATCH"
LIGHTING_MODE_REALISTIC = "REALISTIC"
SCENE_LIGHTING_MODE_DEFAULT = LIGHTING_MODE_REALISTIC
LIGHTING_MODE_ITEMS = (
    (LIGHTING_MODE_REALISTIC, "Realistic",
     "Cycles does bounce light, every lamp shadow and room reflections. The light calibration stays"),
    (LIGHTING_MODE_GAME_MATCH, "Game match",
     "The engine's limits: baked probe fill in rooms, shadows only where the game casts them, "
     "area lamps light only their room. For compares with the game"),
)
# 1.0 in Game match, else 0.0 or absent: a scene custom property that ``lighting_mode`` keeps in
# step with the enum, because a View Layer Attribute node cannot read an enum. The emission gate
# (``importer/emission_gate.py``, WOR-1973) reads it at render time, so a mode switch rebuilds no material.
SCENE_GAME_MATCH_FLAG_PROP = "starbreaker_game_match"
# On a decal mesh object and on a decal material: the key of its projector.
PROP_DECAL_PROJECTOR = "starbreaker_decal_projector"
# On a decal object that the Projected Decals control hides: [hide_viewport, hide_render] without the control.
PROP_DECALS_OFF = "starbreaker_projected_decals_off"
# On the group with the nodes that all decals on a material share: the name of that material.
PROP_DECAL_RECEIVER = "starbreaker_decal_receiver"
# On a package root: JSON counts of the last projector run (``projected_decal_utils.projector_report``).
PROP_PROJECTOR_REPORT = "starbreaker_projector_report"
# Baked environment probe fill (WOR-1825, ``importer/environment_probes.py``).
# The cube face axes in the probe frame (``env_probe_utils.CUBE_FROM_PROBE``): the engine's
# ``projectorMatrix`` is a CPU constant. ``probe_axes`` (cube +X/+Y/+Z = probe +X/+Y/+Z):
# six Cycles views at the Clipper's habitation and medbay probe centres match the cube read
# this way (corr 0.44 / 0.48, next of the 48 signed axis maps 0.25 / 0.26; ``y_up`` 0.06 /
# -0.09; WOR-1903). Brightness A/B renders (WOR-1818, WOR-1825) cannot tell: a rotation
# keeps the cube's total energy.
ENV_PROBE_CUBE_CONVENTION = "probe_axes"
PROP_ENV_PROBE_ID = "starbreaker_env_probe_id"  # on a probe box object
PROP_ENV_PROBE_SOURCE = "starbreaker_env_probe_source"  # JSON, on a probe box and its image
PROP_ENV_PROBE_STATES = "starbreaker_env_probe_states"  # JSON: active state and every authored state
PROP_ENV_PROBE_HID_DIFFUSE = "starbreaker_env_probe_hid_diffuse"  # on a mesh the last run hid from diffuse rays
PROP_ENV_PROBE_HID_GLOSSY = "starbreaker_env_probe_hid_glossy"  # on a mesh the last run hid from glossy rays
PROP_ENV_PROBE_MIS_OFF = "starbreaker_env_probe_mis_off"  # on a lamp the last run made light-sampled only
PROP_ENV_PROBE_REPORT = "starbreaker_env_probe_report"  # JSON, on a package root
PROP_FOG_VOLUME_ID = "starbreaker_fog_volume_id"  # on a fog volume object (WOR-1957)
PROP_FOG_VOLUME_REPORT = "starbreaker_fog_volume_report"  # JSON, on a package root
PROP_FOG_VOLUME_AMBIENT = "starbreaker_fog_volume_ambient"  # JSON, on a fog volume: its ambient probes and lights (WOR-2467)
PROP_FOG_HID_WORLD_SCATTER = "starbreaker_fog_hid_world_scatter"  # on a world the fog pass hid from volume-scatter rays
# Area lights (``importer/area_lights.py``, WOR-1863).
PROP_AREA_RECEIVERS = "starbreaker_area_receivers"  # on a generated light-link collection: its package root
PROP_AREA_EMPTY_RECEIVER = "starbreaker_area_empty_receiver"  # on a receiver collection: its generated Empty
PROP_AREA_LIGHT_ROOM = "starbreaker_area_light_room"  # on a linked lamp: its room ("" = outside every room)
PROP_AREA_LIGHT_REPORT = "starbreaker_area_light_report"  # JSON, on a package root
LAMP_ORIGIN_SHADOW_TOLERANCE_M = 0.02  # Realistic shadow linking (WOR-2642)
BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE = 1e-5  # Blender float32 placement matrices
# On a material: "translated", "hand_port" or "missing_data" (how the exporter made it).
PROP_MATERIAL_SOURCE = "starbreaker_material_source"
MATERIAL_BUILT_TRANSLATED = "translated"
PROP_TRANSLATED_WEAR = "starbreaker_translated_wear"
# On an image: it belongs to the translated shaders, which read the stored values
# (alpha mode ``CHANNEL_PACKED``).
PROP_IMAGE_STORED_VALUES = "starbreaker_stored_values"
#: The modification time of the file of an image, as text. Only the add-on's images have it.
PROP_IMAGE_SOURCE_MTIME = "starbreaker_source_mtime_ns"
#: On an image of a cube: the mip level that it holds.
PROP_MIP_LEVEL = "starbreaker_mip_level"
STORED_VALUES_IMAGE_SUFFIX = " (stored)"
# On a material: "exporter:<n>" when the exporter wrote its nodes. On a package root: JSON of
# the steps that the exporter finished (``material_handoff.py``, WOR-3217).
PROP_MATERIAL_WRITER = "starbreaker_material_writer"
# On the exporter's copy of a material for a raised sheet, which has no writer mark: the name of that material.
PROP_RAISED_SHEET_SOURCE = "starbreaker_raised_sheet_source"
PROP_PACKAGE_READY = "starbreaker_ready"
# The finished materials of the Game match mode: ``game_match_table.py`` (WOR-3858).
PROP_GAME_MATCH_MATERIALS = "starbreaker_game_match_materials"
PROP_GAME_MATCH_REGISTRY = "starbreaker_game_match_registry"
# The paint table that the exporter writes; what each one holds: ``paint_table.py`` (WOR-3618).
PROP_PAINTS = "starbreaker_paints"
PROP_PAINT_REGISTRY = "starbreaker_paint_registry"
PROP_ACTIVE_PAINT = "starbreaker_active_paint"
PROP_PAINT_SLOTS_PREFIX = "starbreaker_paint_slots_"
PROP_PAINT_LOOKS = "starbreaker_paint_looks"
PROP_PAINT_MESHES = "starbreaker_paint_meshes"
PROP_PAINT_MESH_PREFIX = "starbreaker_paint_mesh_"
PROP_PAINT_HIDDEN = "starbreaker_paint_hidden"
PROP_PAINT_SHEETS_PREFIX = "starbreaker_paint_sheets_"
PROP_PAINT_LIFTS = "starbreaker_paint_lifts"
PROP_PAINT_DECALS = "starbreaker_paint_decals"
PROP_PAINT_TEXTS = "starbreaker_paint_texts"
PROP_PAINT_BLOCKERS = "starbreaker_paint_blockers"
PROP_PAINT_BLOCKER_PREFIX = "starbreaker_paint_blocker_"
PROP_PAINT_USER_HIDDEN = "starbreaker_paint_user_hidden"
# On the package root of a character: number as text -> pointer to a material that an option of the hair,
# beard or brows gives a linked object ("Choice Table" in ``docs/decomposed-export-contract.md``, WOR-3903).
PROP_CHOICE_REGISTRY = "starbreaker_choice_registry"
# The rest of that table: ``character/choice_table.py`` (WOR-3920).
PROP_CHOICE_MATERIALS = "starbreaker_choice_materials"
PROP_CHOICE_SLOTS_PREFIX = "starbreaker_choice_slots_"
# On a package root: JSON report of the materials of the last build or change of the outfit.
PROP_TRANSLATION_REPORT = "starbreaker_translation_report"

GLTF_PBR_WATTS_TO_LUMENS = 683.0
LUMENS_PER_WATT_WHITE = 120.0
# Conversion from Star Citizen light intensity to Blender Point/Spot/Area
# radiant-flux Watts. SC intensities are treated as KHR_lights_punctual-style
# candela values (matching Blender's own glTF importer behaviour): total
# luminous flux = intensity * 4π, which divided by 683 lm/W gives Watts.
# Updated to 1500.0 for brighter interior lighting
# (Phase 36+: aligned with Max script's PowerModifier and user-verified brightness).
# See ``docs/star-citizen-lighting-research.md``.
import math as _math

SC_LIGHT_CANDELA_SCALE = 1500.0
LIGHT_CANDELA_TO_WATT = (4.0 * _math.pi) / GLTF_PBR_WATTS_TO_LUMENS
# Empirical visual-brightness multiplier. Star Citizen's in-engine light
# response is much brighter than a bare KHR conversion suggests; without this
# multiplier Aurora interiors render nearly black. Tuned against Aurora Mk2
# cabin default lighting to give a usable (but not over-exposed) first pass.
LIGHT_VISUAL_GAIN = 20.0
SCENE_AXIS_CONVERSION = Matrix(
    (
        (1.0, 0.0, 0.0, 0.0),
        (0.0, 0.0, -1.0, 0.0),
        (0.0, 1.0, 0.0, 0.0),
        (0.0, 0.0, 0.0, 1.0),
    )
)

# A random walk scatters only inside the object it starts in, so the skin meshes of
# one skeleton (head, body, teeth, eyes) render as one object: the largest carries
# this Geometry Nodes modifier and draws the others (runtime/skin_medium.py, WOR-2292).
SKIN_MEDIUM_MODIFIER = "StarBreaker Skin Medium"
PROP_SKIN_MEDIUM_HOST = "starbreaker_skin_medium_host"  # on a source: the host's name
# Deletes the faces of NoDraw slots at evaluation (runtime/importer/nodraw_faces.py, WOR-3495).
NODRAW_FACES_MODIFIER = "StarBreaker NoDraw Faces"
# Moves the panes of culled glass apart at evaluation (runtime/importer/glass_panes.py, WOR-3667).
GLASS_PANES_MODIFIER = "StarBreaker Glass Panes"
# Metres along the normal. A renderer limit, not game data: the game draws each pane with
# CullMode = Back and needs no gap. The outer and the inner pane go opposite ways, so they end up
# 1 mm apart. Cycles skips a gap under about 0.03 mm at 60 m, and the positions are rounded by
# about 0.07 mm.
GLASS_PANE_OFFSET = 0.0005
