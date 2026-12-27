"""Top-level constants used across the StarBreaker runtime.

These names were formerly module-level in ``runtime.py``. They are imported
back into :mod:`._legacy` (and eventually into the split modules) so any
``from .runtime import PROP_*`` keeps working.
"""

from __future__ import annotations

import math

from mathutils import Matrix, Quaternion


PROP_PACKAGE_ROOT = "starbreaker_package_root"
PROP_ASSEMBLY_KIND = "starbreaker_assembly_kind"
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
PROP_PALETTE_SCOPE = "starbreaker_palette_scope"
PROP_PALETTE_SCOPE_MAP = "starbreaker_palette_scope_map"
PROP_SHADER_FAMILY = "starbreaker_shader_family"
PROP_TEMPLATE_KEY = "starbreaker_template_key"
PROP_SUBMATERIAL_JSON = "starbreaker_submaterial_json"
PROP_MATERIAL_IDENTITY = "starbreaker_material_identity"
PROP_SOURCE_MATERIAL_ID = "starbreaker_source_material_id"
PROP_IMPORTED_SLOT_MAP = "starbreaker_imported_slot_map"
PROP_IMPORTED_SLOT_NAMES = "starbreaker_imported_slot_names"
PROP_TEMPLATE_PATH = "starbreaker_template_path"
# Records the active paint variant's exterior material sidecar on the package root.
# Set when a paint variant with a different material file is applied; used by
# _effective_exterior_material_sidecars() so that subsequent palette changes still
# reach the newly-built materials.
PROP_PAINT_VARIANT_SIDECAR = "starbreaker_paint_variant_sidecar"
PROP_SOURCE_NODE_NAME = "starbreaker_source_node_name"
PROP_MISSING_ASSET = "starbreaker_missing_asset"
PROP_SURFACE_SHADER_MODE = "starbreaker_surface_shader_mode"
# On a decal clone made for one host material: the name of that material.
PROP_DECAL_HOST_MATERIAL_NAME = "starbreaker_decal_host_material_name"
# Mesh property the exporter writes on a mesh with a POM decal face: the host slot of
# each split decal slot, -1 for every other slot (export contract, "Decal host split").
PROP_DECAL_HOST_SLOTS = "starbreaker_decal_host_slots"
# Mesh property the add-on writes: the slots that the foreign host pass added, one per
# host on another object (``relief_pom_host_foreign.py``, WOR-2528).
PROP_DECAL_FOREIGN_HOST_SLOTS = "starbreaker_decal_foreign_host_slots"
# Mesh properties the add-on writes in a package with a paint table (``source_mesh.py``): the mesh
# before that pass changed it, and a digest of all that the pass left and a user can edit.
PROP_SOURCE_MESH = "starbreaker_source_mesh"
PROP_SOURCE_MESH_SHAPE = "starbreaker_source_mesh_shape"
# On the package root of a character: keep the source meshes, as a package with a paint table does.
PROP_KEEP_SOURCE_MESHES = "starbreaker_keep_source_meshes"
# True when the source submaterial's StringGenMask decoded to
# ``has_parallax_occlusion_mapping``. Used by the MeshDecal host-tint
# rebinder to keep host tint on POM decals only (phases 10+11).
PROP_HAS_POM = "starbreaker_has_pom"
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
# True when the entity's authored default state is "off" (e.g. an
# `SCItemDisplayScreen` whose `defaultView` resolved to a view with no
# concrete canvas content). The exporter still renders a "switched on" image
# so the texture is non-blank, but downstream tools can use this flag to gate
# initial visibility of the UI surface.
PROP_UI_DEFAULT_STATE_IS_OFF = "starbreaker_ui_default_state_is_off"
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
SURFACE_SHADER_MODE_PRINCIPLED = "principled_first"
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
# Metres (a Blender setting, not game data): any surface behind a decal counts, so longer than any ship.
DECAL_CARD_RAY_LENGTH = 10000.0

# Translated shaders (shader graphs from the exporter, ``importer/translated.py``).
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
# Attribute node of type View Layer reads it, so a change shows with no refresh.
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
# Authored projected decals (WOR-1065, ``importer/projected_decals.py``): when on, a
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
# The most projectors one decal material composes: the projector and the earlier ones whose
# box overlaps its box (WOR-1630). A Blender host limit, not game data: each projector in a
# chain holds values on the Cycles SVM stack (255 slots) while the other targets of the chain
# are compiled, and past the stack the material renders black (WOR-1623). Measured on Blender
# 5.3.1: the New Babbage hangar wall materials compile with 22 and overflow with 30; a small
# receiver overflows between 40 and 60. The New Babbage hangar needs 13 at most. A projector
# whose chain is cut gets the note ``projector_overlap_compose_limit``.
PROJECTOR_COMPOSE_LIMIT = 16
# How far (metres, world) a decal mesh is lifted along the face normal for each draw layer
# (WOR-1630). A Blender host value, not game data (the game blends decals in the G-buffer,
# with no geometry). A coplanar copy of the receiver fights it for depth in EEVEE and for
# the hit in Cycles; 1 mm is far above float precision at hangar distances (32-bit floats
# at 1 km resolve 0.06 mm) and small next to relief. The lift is depth x this, and depth is
# not bounded by PROJECTOR_COMPOSE_LIMIT: New Babbage reaches 8 (8 mm, seen only at a box
# edge at grazing view; docs/retirement/projector-composition.md).
PROJECTOR_DECAL_LIFT = 0.001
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
# Equirectangular bake of the specular cube (width, height). Diffuse rays only need its
# Lambert integral, which the solid-angle binning keeps; a small image keeps noise low.
ENV_PROBE_EQUIRECT_SIZE = (64, 32)
PROP_ENV_PROBE_ID = "starbreaker_env_probe_id"  # on a probe box object
PROP_ENV_PROBE_SOURCE = "starbreaker_env_probe_source"  # JSON, on a probe box and its image
PROP_ENV_PROBE_STATES = "starbreaker_env_probe_states"  # JSON: active state and every authored state
PROP_ENV_PROBE_HID_DIFFUSE = "starbreaker_env_probe_hid_diffuse"  # on a mesh the last run hid from diffuse rays
PROP_ENV_PROBE_HID_GLOSSY = "starbreaker_env_probe_hid_glossy"  # on a mesh the last run hid from glossy rays
PROP_ENV_PROBE_MIS_OFF = "starbreaker_env_probe_mis_off"  # on a lamp the last run made light-sampled only
PROP_ENV_PROBE_REPORT = "starbreaker_env_probe_report"  # JSON, on a package root
PROP_FOG_VOLUME_ID = "starbreaker_fog_volume_id"  # on a fog volume object (WOR-1957)
PROP_HOLO_VOLUME_ID = "starbreaker_holo_volume_id"  # on a Sphere3D radar card: its helper (WOR-2208)
PROP_FOG_VOLUME_PARAMS = "starbreaker_fog_volume_params"  # JSON: the record's resolved params
PROP_FOG_VOLUME_REPORT = "starbreaker_fog_volume_report"  # JSON, on a package root
PROP_FOG_VOLUME_AMBIENT = "starbreaker_fog_volume_ambient"  # JSON, on a fog volume: its ambient probes and lights (WOR-2467)
PROP_FOG_HID_WORLD_SCATTER = "starbreaker_fog_hid_world_scatter"  # on a world the fog pass hid from volume-scatter rays
# Area lights (``importer/area_lights.py``, WOR-1863).
PROP_AREA_RECEIVERS = "starbreaker_area_receivers"  # on a generated light-link collection: its package root
PROP_AREA_EMPTY_RECEIVER = "starbreaker_area_empty_receiver"  # on a receiver collection: its generated Empty
PROP_AREA_LIGHT_ROOM = "starbreaker_area_light_room"  # on a linked lamp: its room ("" = outside every room)
PROP_AREA_LIGHT_REPORT = "starbreaker_area_light_report"  # JSON, on a package root
# Raised opaque sheets (``importer/raised_sheets.py``, WOR-3324).
PROP_RAISED_SHEET_SOURCE = "starbreaker_raised_sheet_source"  # on a shadowless copy: the material it copies
RAISED_SHEET_GAP_M = (0.0005, 0.012)  # nearest and farthest height above the surface below (measured on 80 ships, WOR-3312)
RAISED_SHEET_MIN_COVER = 0.9  # share of the sheet's area that must lie over that surface
# The limits of that count: a smaller piece shows no line, a more detailed one is a part, not a sheet.
RAISED_SHEET_MIN_AREA_M2 = 0.005
RAISED_SHEET_MAX_TRIANGLES = 600
LAMP_ORIGIN_SHADOW_TOLERANCE_M = 0.02  # Realistic shadow linking (WOR-2642)
BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE = 1e-5  # Blender float32 placement matrices
# On an interior container anchor made by the add-on: its index in ``scene.json``.
PROP_INTERIOR_INDEX = "starbreaker_interior_index"
# On a projector Empty (JSON where noted).
PROP_PROJECTOR_ID = "starbreaker_projector_id"
PROP_PROJECTOR_SOURCE = "starbreaker_projector_source"  # JSON
PROP_PROJECTOR_REFUSALS = "starbreaker_projector_refusals"  # JSON: why it is not composed
PROP_PROJECTOR_SOURCE_REFUSALS = "starbreaker_projector_source_refusals"  # JSON: the exporter's codes
PROP_PROJECTOR_ASSUMPTIONS = "starbreaker_projector_assumptions"  # JSON
PROP_PROJECTOR_RECEIVERS = "starbreaker_projector_receivers"  # JSON: composed objects and materials
PROP_PROJECTOR_RECEIVER_NOTES = "starbreaker_projector_receiver_notes"  # JSON: receivers left alone
# On a material: "translated", "hand_port" or "missing_data" (how it was built;
# "missing_data": the shared group SB_MissingData, importer/missing_data.py).
PROP_MATERIAL_SOURCE = "starbreaker_material_source"
MATERIAL_BUILT_TRANSLATED = "translated"
MATERIAL_BUILT_HAND_PORT = "hand_port"
MATERIAL_BUILT_MISSING_DATA = "missing_data"
# On a translated material: the variant key of the graph that built it.
PROP_TRANSLATED_VARIANT = "starbreaker_translated_variant"
PROP_TRANSLATED_WEAR = "starbreaker_translated_wear"
# On a translated material whose graph is not a compiled translation: what it is
# (``COMPAT_LIGHTING_TYPES`` in ``shader_graph_plan.py``). Absent on a compiled translation.
PROP_TRANSLATED_CLASS = "starbreaker_translated_class"
# On an image: it belongs to the translated shaders, which read the stored values
# (alpha mode ``CHANNEL_PACKED``). The hand-made builders never use such an image.
PROP_IMAGE_STORED_VALUES = "starbreaker_stored_values"
#: The modification time of the file of an image, as text. Only the add-on's images have it.
PROP_IMAGE_SOURCE_MTIME = "starbreaker_source_mtime_ns"
PROP_IMAGE_PACKED_ALPHA = "starbreaker_image_packed_alpha"
STORED_VALUES_IMAGE_SUFFIX = " (stored)"
# On an image: the render target of an object with no UI image, all four channels 0
# (``docs/decomposed-export-contract.md``, ``shader_graph`` textures; WOR-1416).
PROP_IMAGE_NO_IMAGE = "starbreaker_render_target_no_image"
# On a material: "exporter:<n>" when the exporter wrote its nodes. On a package root: JSON of
# the steps that the exporter finished (``material_handoff.py``, WOR-3217).
PROP_MATERIAL_WRITER = "starbreaker_material_writer"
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
# The object in scene.json: its index in `children`, -1 for the hull. An interior part has none.
PROP_SCENE_CHILD = "starbreaker_scene_child"
# On the package root of a character: number as text -> pointer to a material that an option of the hair,
# beard or brows gives a linked object ("Choice Table" in ``docs/decomposed-export-contract.md``, WOR-3903).
PROP_CHOICE_REGISTRY = "starbreaker_choice_registry"
# The rest of that table: ``character/choice_table.py`` (WOR-3920).
PROP_CHOICE_MATERIALS = "starbreaker_choice_materials"
PROP_CHOICE_SLOTS_PREFIX = "starbreaker_choice_slots_"
# On a package root: JSON report of the last material build (see ``translation_report``).
PROP_TRANSLATION_REPORT = "starbreaker_translation_report"
# On a package root: JSON, by material name: the palette finish parts that the material
# reads and the package has no value for (see ``_report_missing_palette_finish``).
PROP_PALETTE_FINISH_REPORT = "starbreaker_palette_finish_report"
# ``SB To Principled <type>``: the index of refraction comes from the largest
# channel of the reflectance colour (F0). These limits keep it finite (F0 = 1
# has no index of refraction). Add-on choice, not game data.
TO_PRINCIPLED_F0_MIN = 1e-4
TO_PRINCIPLED_F0_MAX = 0.99
# ``SB To Principled Hair``: the game's hair lighting model, from the HairPBR shader
# source (not material data). ``ZPassPS`` stores ``Reflectance = reflectance * 0.5``;
# ``DeferredShadingHairCS`` reads it back ``* 2`` as the weight of the hair reflection
# lobe, whose Fresnel (``Hair_F``) has F0 0.045. So the lobe's F0 is
# ``0.045 * 2 * reflectance`` (WOR-2101).
HAIR_REFLECTANCE_DECODE = 2.0
HAIR_FRESNEL_F0 = 0.045
# ``SB To Principled Glass``: the index of refraction of the graph output ``refraction``, the
# light of the shader's reads of the picture behind. From the engine's shader source
# (``glassLib``, ``CalculateRefraction`` in ``transparentLib``): the pane is a slab. The view is
# refracted by ``1 / IOR`` at the front and by ``IOR`` at the back, so it leaves in the direction it
# came, and 1.0 (no bend) is that slab in one face. Left out: the shift by ``Thickness``, and the
# bend by ``Curvature`` and the normal map. The engine scales the bend by ``RefractionDist / (camera
# distance + RefractionDist)`` and drops an offset under ``RefractionMinPixels / 1920`` of the
# screen; it is 0 on the canopies of the Gladius and the Mantis at ship distance (WOR-3473).
TO_PRINCIPLED_GLASS_IOR = 1.0
# ``SB To Principled`` coat (lighting type ``clear_coat``). The game's deferred pass
# (``MergedTiledShading``) mixes in a mirror reflection of the environment (the probe at
# level 0) with weight ``coat * lerp(0.02, 1, Fresnel)``: a coat with no roughness and a
# reflectance of 0.02 at normal incidence, so the index of refraction is
# ``(1 + sqrt(0.02)) / (1 - sqrt(0.02))``, about 1.33. From the engine's shader source.
TO_PRINCIPLED_COAT_ROUGHNESS = 0.0
TO_PRINCIPLED_COAT_IOR = (1.0 + 0.02**0.5) / (1.0 - 0.02**0.5)
# ``SB To Principled`` added specular (Game match, WOR-2441): the engine's environment Fresnel,
# ``ShadeLib`` ``EnvProbeGGXApprox(F0, gloss, NdotV)``: with ``F = saturate(1 - NdotV)^5``,
# ``rgb = lerp(F0, saturate(mean(F0) / 0.02), F / (40 - 39 * gloss))`` and ``a = lerp(0.02, 1, F)``,
# the coat's share of the specular (``MergedTiledShading``). From the engine's shader source.
ENV_FRESNEL_DIELECTRIC_F0 = 0.02
ENV_FRESNEL_ROUGH_DIVISOR = 40.0
ENV_FRESNEL_GLOSS_DIVISOR_SLOPE = 39.0
# Blender's neutral Principled "Specular IOR Level": the dielectric specular of the IOR as it is
# (a Blender definition, not game data). Game match sets it to 0 on the main BSDF (WOR-2092).
PRINCIPLED_NEUTRAL_SPECULAR_LEVEL = 0.5

PACKAGE_ROOT_PREFIX = "StarBreaker"
TEMPLATE_COLLECTION_NAME = "StarBreaker Template Cache"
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
SCENE_AXIS_CONVERSION_INV = SCENE_AXIS_CONVERSION.inverted()
GLTF_LIGHT_BASIS_CORRECTION = Quaternion((math.sqrt(0.5), 0.0, -math.sqrt(0.5), 0.0))
NON_COLOR_INPUT_KEYWORDS = ("normal", "roughness", "gloss", "mask", "height", "specular", "opacity", "id_map")
#: Not v14: files hold keyed v14 materials from before fleet release 5 changed the decals.
MATERIAL_IDENTITY_SCHEMA = "runtime_material_v15"
#: A record with no `record_key` (an older export): the identity is a hash of the whole record.
#: The number is the one of `feature/shaders`, which hashes every record.
MATERIAL_IDENTITY_SCHEMA_NO_KEY = "runtime_material_v14"

# HumanSkin_V2 → Principled BSDF. CryEngine's LIGHTINGMODEL_SKIN (screen-space
# skin scattering + thin-region transmittance) has no direct Principled
# equivalent; skin is rendered as random-walk subsurface with these knobs.
# Used by the ``SB To Principled`` skin and eye groups (``importer/to_principled.py``).
SKIN_SUBSURFACE_WEIGHT = 1.0
# Random Walk (Skin): plain Random Walk lets the long red path leave through thin
# geometry (eyelids, lid rims), so they render cyan-green and the red shows up as a
# halo next to them (WOR-2363).
SKIN_SUBSURFACE_METHOD = "RANDOM_WALK_SKIN"
SKIN_SUBSURFACE_RADIUS = (1.0, 0.35, 0.2)  # per-channel scatter ratio; red travels furthest
SKIN_SUBSURFACE_SCALE = 0.004  # metres (packages are metre-scale)
# HumanSkin_V2 transmittance = TexSlot12.r * TranslucencyMultiplier * 0.25;
# widens the subsurface distance in thin regions (ears, nostrils).
SKIN_TRANSMITTANCE_SCALE_GAIN = 4.0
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
