# Light pipeline

Lamp power, light window, lighting modes, probes and fog. Moved from `blender_addon/AGENTS.md` (WOR-2068); paths are relative to `blender_addon/` unless they start with `../`.

- Exporter emits `color`, `intensity` (cd), `temperature` (K),
  `use_temperature`, `radius`, `inner_angle`, `outer_angle`,
  `projector_texture`, `active_state`, `states` on every light.
- Addon stashes the full state map as JSON on the `bpy.types.Light`
  datablock: `starbreaker_light_states`,
  `starbreaker_light_active_state`.
- The exporter makes every lamp of `scene.blend` (`blend_assembly.rs`, `starbreaker-blend` `light_tree*.rs`).
- Energy: the engine rule (WOR-1331, `../docs/engine-light-ambient-exposure-rule.md`),
  exporter `blend_assembly/light_power.rs`; the add-on has only what a light state needs (`importer/light_power.py`):
  - Point / Spot: `P = 4π² · n² · intensity_raw` (the engine uploads
    `I / rb_gpu²`; WOR-1733). `n` matches the lamp to the engine at the light radius (WOR-4183): with
    `x = radius_m / rb_gpu` and `t = attenuation_tweak`, `n = 1 / (t + (1 - t) / x)` for `x > 1`, else `n = x`. `shadow_soft_size = bulb_radius_m`.
  - Area: RECTANGLE `plane_width × plane_height`, `P = π² · intensity_raw · w · h / rb_gpu²`,
    `rb_gpu = (w + h) / 4`.
  - The factor is stored on the light as `starbreaker_light_power_per_intensity`;
    the state switcher multiplies each state's `intensity_raw` by it.
  - `affects_objects = false` lights are not created (flare / fog only), nor are Ambient
    lights (they scale the engine's ambient term, add no light; WOR-1448).
  - Point / Spot also get the Cycles window in their node tree (Light Path >
    Ray Length; `light_tree.rs`):
    bulb falloff and a cut-off at `radius_m` with `FORCED_FADE_FRACTION`. Area
    lamps get the cut-off alone; a record's `clip_box`
    multiplies in the light clip box (`light_tree_clip.rs`, WOR-1533), mapped by the
    lamp's actual rotation.
  - A spot's gobo image reads the UV of `light_tree_point.rs`: the
    engine's lookup from the light centre. Cycles' own spot UV (Texture Coordinate
    > UV, or an unlinked Vector) comes from the sampled bulb point and blurs the gobo
    by the bulb (WOR-1570). Test a gobo with a non-linear pattern: blur keeps a linear ramp.
  - `specular_multiplier` k (WOR-1576): the engine scales only the light's specular by it.
    Cycles ignores `Light.specular_factor`, so k != 1 hides the lamp from glossy rays and
    k > 0 adds a glossy-only copy at k x energy carrying `starbreaker_light_specular_multiplier`
    (`blend_assembly/light_specular.rs`; the state switcher scales it, `runtime/light_specular.py`).
  - `affects_fog` false (WOR-2468): the engine's fog skips the light, so the lamp and its
    glossy copy get `visible_volume_scatter = False`; null keeps the default.
  - Suns and old packages without the fields keep the legacy
    conversion (`intensity_cd * 4π/683`, `× LIGHT_VISUAL_GAIN` for point/spot;
    retirement: WOR-1049).
- Runtime state switcher: `STARBREAKER_OT_switch_light_state` (N-panel
  buttons) calls `runtime.package_ops.apply_light_state(name)` which
  reapplies colour, temperature, and energy per light from the
  chosen state. Lights that lack that state keep their current values.
- Instance glow of a GeomLink-linked brush (`*_Linked` materials, WOR-1382,
  `runtime/instance_glow.py`): the graph input `Instance Glow` is an Attribute node
  (Object) reading `starbreaker_instance_glow_rgb`, written by the
  exporter (WOR-3792), else set from its JSON
  `starbreaker_instance_glow` when a part comes in (a saved value stays) and by
  `apply_light_state`. An Attribute node cannot read inside a JSON string.
- Lighting mode (WOR-1897, scene setting `starbreaker_lighting_mode`, `runtime/lighting_mode.py`):
  `GAME_MATCH` runs the engine's shortcuts below (probe fill, lamp MIS off, shadows from
  `shadow_casting`, area light linking, and since WOR-1994 the light radius fade, the clip box
  and the `specular_multiplier` split; since WOR-1966 the camera-distance fade from each record's
  `LightFadeParams`, `runtime/lamp_camera_fade.py`: node `camera fade`, its distance a simple-expression
  driver on `scene.camera`, so it follows the camera); `REALISTIC` (default) leaves them out: every lamp casts
  a shadow, lights past its radius and box with its full specular, and Cycles does bounce and
  reflections. The light power and the window's falloff curve are the same in both
  (`runtime/lamp_game_terms.py` switches the rest on the lamp trees' named nodes `fade window`
  and `box squared`, and on the glossy copies). A change runs the probe and area passes
  again on every package (each undoes its last run first). The probe boxes and the
  fog take the finished materials of `scene.blend` (`runtime/game_match_table.py`, WOR-3858). Those materials are
  in the space of their object, so the user can move, turn or duplicate the ship (WOR-4289). The passes do their box tests
  with the ship where the exporter put it (`way_home`): test there too, or a turned ship gets other results. A ship
  duplicated in Game match gets its own light links from `link_duplicates` (a depsgraph handler and a timer in `ui.py`;
  a script in the background calls it). Each pass takes only the objects of its own ship (`own_objects`), not those of a ship
  parented under it. A linked duplicate (Alt D) shares the lamp data of the first ship, and the passes write in it, so
  `PackagePasses` first gives the ship its own (`separate_lamp_data`). A duplicate needs its own light sets, and Cycles allows 64 in a scene
  (`cycles-and-bpy-pitfalls.md`): the probe boxes of the rooms over the limit light their whole box, so such a copy
  does not look the same (`rooms_over_link_limit` in `starbreaker_area_light_report`). A fog volume that the user moves or
  copies alone keeps the light of its old place. When one interior is out of its place in the ship (`places` in the table), or the
  file is older (no `moves_with_ship`) and the ship was moved, there is no probe box and the fog stays Realistic; the
  reason is in `starbreaker_env_probe_report`. A package appended into a scene of the other
  mode gets its passes at once (`lighting_mode` in `starbreaker_ready`, `MODE_STEPS`). The
  shader-compare builders set `GAME_MATCH`; `render_shots.py` stops on a Realistic scene.
  A probe that does not register the add-on must define the setting itself to test Game match.
  The rule for which mode a change goes in is in `blender_addon/AGENTS.md`, "Lighting mode".
- Realistic shadow exclusions (WOR-2642) apply to lamps authored with
  `shadow_casting: false`. `importer/lamp_blockers.py` excludes the lamp's
  GeomLink brush and nearby mesh ray hits from that lamp's shadows. A ray goes through a mesh
  that throws no shadow, such as a projected decal, to the first one that does (WOR-4174). Cycles
  processes the exclusions per object, so any part of an excluded mesh can
  pass light from that lamp. The area pass clears its generated collections
  when it runs again. The exporter does the same
  for a new `scene.blend` (`blend_assembly/lamp_blockers.rs`, `lamp_state.rs`, WOR-3851):
  change both sides together.
- Registered renderer constants in `runtime/constants.py`:
  - `LAMP_ORIGIN_SHADOW_TOLERANCE_M` (2 cm). The Blender add-on owns this
    distance limit for a lamp authored without a shadow map.
    WOR-2641 checked `LightShadowParams` and the baked light records. The
    engine uses the authored origin and has no distance exemption because
    these lamps have no shadow map. Retire the tolerance if the import
    gains explicit shadow-blocker exceptions.
  - `BRUSH_TRANSFORM_ROUNDTRIP_TOLERANCE` (10⁻⁵ per matrix component). The
    Blender add-on uses it to compare manifest and float32 Blender placement
    matrices. Retire it when the writer carries the original brush key on
    each placement and support for older packages ends.
- Pilot-view UI (WOR-2196): a screen whose UI binding's `owner_visibility_tags` holds `Vehicle`
  (the Gladius flight HUD on `hud_plane`) shows in the game only in the seated pilot view, never
  in free cam (WOR-2191). The compare frames are free cam, so `sync_game_match_flag` hides from
  the render the visible objects marked `starbreaker_ui_pilot_view_only` in `GAME_MATCH` and
  records it (`starbreaker_pilot_view_hidden`); `REALISTIC` (a user render is the pilot view) and
  a removed mark undo only recorded hides, so an object hidden for another reason (port
  `invisible`, damage/debris clone, the user) stays hidden. The mark is set at material apply.
- Baked environment probes (`interiors[].environment_probes[]`, WOR-1825/WOR-1828,
  `importer/environment_probes.py`, bpy-free math
  `runtime/env_probe_utils.py`): the engine's indoor fill is its probe loop, diffuse
  `DiffuseCube(n)` and specular `SpecCube(r)`, × colour × intensity × weight. Each baked probe
  gets an inward box (`env_probe_<name>`) seen by diffuse and glossy rays, emitting the specular
  cube (two packed equirect bakes: small for diffuse rays, cube-size `4n × 2n` float for glossy,
  ~8 MB per 256 cube in the `.blend`; found by the source in the image's tag, never by its name: two
  folders can have one cube file name, WOR-3880). Its material (exporter, `crates/starbreaker-nodes/src/probe.rs`) works out the ray origin (`Position + Incoming
  · Ray Length`) and runs the engine's weights there: box-edge falloff (`attenuation_falloff_max`)
  and `w = (1 − Σ) · a` over the overlapping boxes of every container in engine order (report
  `order`). A box answers only rays whose origin is in its own box, else it is transparent (WOR-2121:
  a next room's box crossed from outside stopped the ray, and its room link gave nothing). The container's meshes that reach a box are hidden from diffuse and glossy rays, and
  the other package meshes that reach one (seats, loadout items: not under the container, WOR-1974;
  the hull, WOR-2121: the engine's probe term has no occlusion) from diffuse rays only: glossy rays still see them, as the engine's
  screen-space reflection does (WOR-2041) (`starbreaker_env_probe_hid_diffuse` / `_hid_glossy`;
  report `meshes_hidden_from_probe_rays`):
  no Cycles bounce or room reflections there, as in the engine. Side effects: a hidden emissive
  mesh stops lighting diffuse surfaces (2.05 → 0.20 on a test floor) and is not reflected, and a
  mesh that touches any box is hidden for every ray, also from rooms with no baked probe. Lamps
  under those containers lose MIS (`starbreaker_env_probe_mis_off`). Run-time / cube-less probes build nothing; `global` probes are ordered last.
  An `affects_this_area_only` box is light-linked by the area pass to the meshes of its probe's room
  (engine clip-volume weight; WOR-1956): it no longer lights the hull or the next room. Engine Ambient lights (any container) whose radius
  reaches a box multiply its emission by `lerp(1, C, w · dirFactor)` at the origin, `NdotL` taken as
  `3/2 · saturate(ray · L)` (WOR-1859; report `ambient_lights`). The boxes are there in Game match only.
  `scene.blend` has no boxes, but it has their materials and images, and those of the lit fog, in a table on the
  package root (WOR-3857, `docs/decomposed-export-contract.md`): `blend_assembly/game_match.rs`,
  `crates/starbreaker-nodes/src/probe.rs` and `fog.rs`. When the materials of older files become wrong, raise `TABLE_SCHEMA` in
  `runtime/game_match_table.py` and `SCHEMA` in `game_match.rs`.
- Fog volumes (`interiors[].fog_volumes[]`, WOR-1957, `importer/fog_volumes.py`, bpy-free
  `runtime/fog_volume_utils.py`): a unit box/sphere (`size / 2` in the matrix) with a Principled
  Volume whose density is the engine's `InjectFogDensityCS` function, read from a RenderDoc capture:
  `0.1·globalDensity · max(smoothstep(soft edge on the box→sphere map) − 0.001·densityOffset, 0)`.
  Each volume is 0.1 mm larger per side than the one before it (`FOG_FACE_STEP` in the exporter's `fog_volumes.rs`, WOR-4181): Cycles sees only
  one of two faces at the same distance, so where two boxes touched the GPU lost or doubled a fog.
  Seen by camera, transmission and volume-scatter rays only (the engine applies fog to the view).
  There in both lighting modes. Check the density field, not a transmittance render: Cycles' heterogeneous-volume estimator reads darker on silhouette pixels.
  Ambient term (WOR-2467, formula `InjectInscatteringCS`, WOR-2466): in Game match only, the
  volume emits `fogColor · A` with Emission Strength = density, A = the baked probes' diffuse cubes
  sampled along the view direction, front-to-back blended with the inject falloff (1.25, not the
  surface fill's), times the ambient lights' modulators (exporter, `fog.rs`). While any fog
  volume has that term, the world is hidden from volume-scatter rays (`PROP_FOG_HID_WORLD_SCATTER`
  marks it, the next pass restores it): Cycles' sky in-scatter through a canopy was the fog's main
  blotch noise (WOR-2458). Realistic keeps the Cycles sky in-scatter.
  The soft-edge density is not that noise: a constant density gives the same noise per unit of
  in-scatter, and `volume_bounces`, step rate, sampling method and fog shadow visibility do not
  change it. Split noise by light-path pass with two seeds before you change the density.
  The exporter makes the volumes and both materials (WOR-3712, `blend_assembly/fog_volumes.rs`,
  `crates/starbreaker-nodes/src/fog.rs`); the pass of the add-on changes the material with the lighting mode.

The light schema is in `../docs/decomposed-export-contract.md` (Light
Records); engine research is in `../docs/star-citizen-lighting-research.md`.
- **System sky and star lamp** (WOR-2463, `runtime/system_sky.py`, panel rows in
  `system_sky_panel.py`): the System Sky choice lists the systems of
  `<export root>/Data/skyboxes.json` that have a `world` (a sky that did not bake is not
  offered) and sets it with the same world builder as a package `world`
  (`skybox_world.apply_skybox_world`; a system world built before is reused). "Package" sets
  the package's own `world`, or, when the package has none, the world that was active before the
  first system sky (kept as a scene ID property with a fake user so a save keeps it). Enum items
  have stable numbers (CRC-32 of the system name), so re-exports keep the saved choice. The Star
  Lamp is one sun lamp, `StarBreaker System Star`; its direction is the way the light travels.
  Choosing a system sets the lamp colour to the star `color` and the strength to
  `π · params.intensity1` (engine sun rule, `docs/engine-light-ambient-exposure-rule.md`;
  `SystemStar.lamp_strength`, WOR-2494). Open: `intensity1` is the first point of the authored
  distance curve (a package has no position in the system), and the engine's
  SunSpectralRadianceToLuminance factor is not in the data. The direction stays the user's
  setting: every current star is at its system origin, so there is no data direction. A zero
  direction leaves the lamp unchanged and the panel shows an error. A system choice does not
  run auto exposure (the Auto Exposure button does) and, when the scene has no visible sun
  lamp of its own (Blender light type `SUN`), turns the Star Lamp on (WOR-2621).
- **Fill Light** (WOR-2622, `runtime/fill_light.py`): a user light with no game data. Nine nodes
  named `StarBreaker Fill Light *` in the active world add a disc (`FILL_LIGHT_DISC_DEGREES`) to
  whatever feeds the World Output. `Is Camera Ray` cuts the disc, so the camera sees the old
  background. Strength is irradiance in W/m², as a sun lamp: radiance = strength / disc solid
  angle. The direction ball uses `system_sky.lit_side`, the same convention as the Star Lamp
  (WOR-2601). Both balls apply on drag end through `settle_direction`, keyed per light (WOR-2600).
  A System Sky change calls the sync again, because the new world has no disc.
- **Export System Skies button** (WOR-2494, `skybox_export.py`, bpy-free call and parse in
  `skybox_export_command.py`): runs `starbreaker skybox export <export root>` as a `CliJob`
  polled by a modal timer (the WOR-2436 pattern: import progress bar, Esc cancels, navigation
  passes through). The bar reads the `skybox: <done>/<count> ...` stderr lines. The panel shows
  the button when the export folder has no `Data/skyboxes.json`, and a re-export icon next to
  the System Sky choice when it has one.
