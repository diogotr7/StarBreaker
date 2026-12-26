# Material pipeline notes

Material build, reuse, refresh and decal rules. Moved from `blender_addon/AGENTS.md` (WOR-2068); paths are relative to `blender_addon/` unless they start with `../`.

- **Old export** (`runtime/old_export.py`, `old_export_ui.py`, WOR-3922): a package root with no `material_version` in
  `starbreaker_ready`, or a lower one than `MATERIAL_WRITER_VERSION`. The user gets one message on open and import and
  a box in the panel. No load runs, and the paint, item and glow controls are off for that package. A new file with an
  open step is a fault of the exporter and gets another text. A synthetic root in a test needs the version too.
- **Finished by the exporter** (`runtime/material_handoff.py`, WOR-3217; format in its module doc). The
  load refresh keeps a slot whose material has `starbreaker_material_writer` = `exporter:<n>`, and with a
  `starbreaker_ready` root mark it runs only the open closing passes and the passes that need them. A
  paint change and a manual refresh keep nothing (a package with a paint table keeps its slots). A pass that
  writes the scene, not the package, also goes in `SCENE_STEPS`: an append brings the mark without the scene.
  The lamps have their own test, `paint_lamps.lamps_are_open`: a manual refresh runs their pass only when the scene is over the light set limit. When you change what a closing pass writes, raise its
  version in `PACKAGE_PASSES`; a new pass goes in that table and in `package_ops._PACKAGE_PASS_CALLS`.
  A versioned node group that the exporter also writes belongs in `material_handoff._has_old_group`.
  Ask `exporter_material_is_stale` before you reuse a material that you found by its name: the groups of
  a stale one can be current already, because materials share them (`mark_stale_materials`).
  The exporter writes most surface slots itself (WOR-3709, WOR-3710, WOR-3711): `crates/starbreaker-nodes` makes the
  tree of `importer/translated.py` and `graph_emit*.py` a second time, and `material_template.rs` has the
  rule of `templates.py`. When you change what that builder, a fixed group, the template rule or the custom
  properties of a finished material write, change both, raise `MATERIAL_WRITER_VERSION` and the exporter's
  `WRITER_VERSION` (then each older file is an old export, see below), and run `python3 tests/test_graph_plan_parity.py --write`: it writes the stage plan, the
  groups of all operations and the print cases that the Rust tests compare with. The proof
  is `scripts/ready_file_check.py`: `SAME`, add-on material against exporter material.
  It writes the palette groups too (WOR-3791, `crates/starbreaker-nodes/src/palette.rs`). A change of
  `_ensure_palette_group` or `resolved_palette_id` needs the same change there or in `blend_assembly/scene_palettes.rs`:
  raise `PALETTE_GROUP_VERSION` on both sides and run `python3 tests/test_palette_group_parity.py --write`.
  Also made twice, for characters (WOR-3711): the mip images (`runtime/mip_chain.py`, `mip_chain.rs`), the face
  controls and texture slots of a material (`controls.rs`), and the skin medium (`importer/skin_medium.py`,
  `skin_medium.rs`; `python3 tests/test_skin_medium_blender.py --write` writes the group for the Rust test).
  And the decals (WOR-3845): the wrapper with a white vertex colour, the multiply of a relief decal
  (`relief_pom_overlay.py`), its copy of the host (`relief_pom_host_material.py`) and the hull edge are also in
  `crates/starbreaker-nodes/src/relief.rs`, the choice between them in `blend_assembly/decal_rules.rs` and
  `relief_hosts.rs`. A load keeps a finished copy, also when a later pass asks for the same decal and host
  (`_decal_host_variant_was_issued`).
  In a group that the exporter also writes, make a Mix or Principled node with `node_utils.new_node`: a new node
  has other defaults in Blender 5.3 than in 5.1, whose values the exporter writes. The check finds a node type that
  is not in `new_node` yet as a difference in 5.3 only.
- **Choice table** (WOR-3903): the materials that a hair, beard or brow option gives the scalp. Its format is in
  `docs/decomposed-export-contract.md` ("Choice Table"). `table_materials` protects them as it does the paints.
- **Paint table** (`runtime/paint_table.py`, WOR-3618; format in its module doc). A package root with a
  table changes its paint by setting object slots and hiding helper objects; the builder is not called. A
  broken table is an error, never a reason to rebuild. Its materials count as finished whatever their mark or
  version: code that builds, changes or removes a material that it found by name, identity or a loop over
  `bpy.data.materials` must skip `is_table_material(importer, material)`. Refresh Materials on such a package
  does only what the load refresh does; Apply Palette and Livery are refused, because they work in place.
  Apply Palette changes every material in the file that has `starbreaker_submaterial_json`, used or not, and
  leaves the identity and palette scope of the paint before on it.
  Its materials keep their node groups too (`importer/shared_groups.py`, WOR-3626): before you clear the
  sockets of a group that you found by name, call `tree_to_rebuild` (or `graph_emit.stale_tree`). A group
  that a table uses gets the name `<name>.001` and you make a new one. So compare the name of a group that
  a material uses with `group_base_name`, never with the bare name.
  The table also has the relief decals over other objects in each paint (WOR-3848): a swap sets the mesh of the paint,
  then its slots. A mesh of a pass that the user edited is never replaced (`runtime/source_mesh.py`): that swap runs the
  pass again. Code of the add-on that changes such a mesh outside the pass must use `keeps_shape`, or the mesh counts
  as edited.
  A slot with the number -2 is one that the exporter could not finish (a decal, today): `runtime/paint_build.py`
  builds only those slots at a swap, with the look from `paints.json` (`parts`) and `starbreaker_scene_child`. A swap also
  sets the NoDraw and the glass pane modifiers again.
- Load-post material auto-refresh must treat local placeholder materials with no
  node tree as "needs refresh"; saved refreshed materials are local too, so
  checking only for linked materials is insufficient.
- A colour texture is stored sRGB or linear, for each texture and not for each slot. The exporter
  marks the PNG (`sRGB` chunk, or `gAMA` 1.0 for linear) and Blender does not read the mark:
  a hand-port colour image gets its colour space from `runtime/image_encoding.py`.
- Exported normal images are in the game's channel order: a hand-port Normal Map node needs
  `importer/game_normal.py`'s conversion (red = green, green = 1 − red) on the base colour.

- Translated material reuse must compare the stored wear with the current one of the package
  (`package_settings.package_wear`, on each package root; the slider shows the one of the selected package),
  in both the importer cache and the saved material reuse path. A matching variant key
  alone does not make a material current (WOR-1005). Not in a package with a paint table: `package_settings.sync_wear`
  sets the wear after a build, because another ship in the file can use the same material (WOR-3917).
- Returning to the authored paint must restore per-instance palettes and sidecars,
  including after palette-only paint; exterior components can have distinct palettes.
- After a paint or livery switch, a decal copy that records its host material
  (`starbreaker_decal_host_material_name`) takes the palette of that host, also when the host
  is on another part. Any other decal clone takes the palette of its object, and a projected
  decal that of its receiver (`repaint_decal_copies`, WOR-3588).

- A driver in a shared node group reads scene values with a `CONTEXT_PROP` variable
  (`ACTIVE_SCENE`), not a `SINGLE_PROP` bound to one scene (WOR-1301). A headless probe of a
  node-tree driver needs an object using the material in the scene; read the value through
  `tree.evaluated_get(depsgraph)`.
- Translated graphs read the mesh colour attribute `Color` (RGB and alpha): a new mesh given a
  translated material without it renders near black (WOR-1348). Copy it from the source mesh.
- **Glass** uses a Light Path trick to stay visible through stacked
  interior+exterior panes.
- **Sidedness** follows the engine (`CullMode = Back` in the camera and shadow passes): a
  material whose sidecar has `alpha_config.cull_back = true` goes through
  `StarBreaker Runtime Backface Cull` (camera rays and the view through a refracting glass pass its back face, WOR-3470; shadow rays pass the
  face the light sees from behind; EEVEE's shadow pass is told apart by `Ray Depth` 0, WOR-2450). Do not read `two_sided` for this: some techniques draw
  with `CullMode = None` whatever the MTL says (HairPBR cards). Exports without `cull_back`
  keep both sides (WOR-1379).
- **Decals past the hull edge**: painted decals (each `MeshDecal`, and `Illum` with `DECAL` and `DECAL_OPACITY_MAP`, no POM; not a relief decal of `relief_pom_kind.py`) can float up to 0.1 m
  over a curved skin. A second Material Output with target `CYCLES` goes through
  `StarBreaker Runtime Decal Card Edge`: a Raycast node away from the viewer, clear when it hits
  nothing. Keep it off the normal output: EEVEE's ray never hits there and hides every decal (WOR-3353).
  Limit: any surface counts. With another ship part or a floor behind the card, it still shows past the edge.
  Do not give a relief decal this output on its own surface: Cycles takes it before the active output, so the multiply overlay is lost.
  A relief decal, `MeshDecal` or `Illum` (overlay and host clone), gets it from `_cut_relief_decal_at_hull_edge`, with the test inside the
  camera-ray mix, so other rays cast no extra ray (WOR-3420, WOR-3745).
- **Translated hair** (lighting type `hair`): the graph's `smoothness` is the hair roughness and
  `reflectance` half the lobe weight (the game's hair G-buffer). `to_principled._hair` lights it with
  F0 `0.045 * 2 * reflectance`; a standard reading made hair a white mirror (WOR-2101).
- **POM decals** gate host-material tinting: decals with POM height
  inherit the host palette; flat MeshDecals do not. A translated relief-only
  MeshDecal POM face draws a clone of its host face's material with the decal's diffuse and
  normal in it (`importer/relief_pom_host_binding.py`, WOR-1388); the decal faces
  hold the host's UVs/colour, their own in `starbreaker_decal_*`. With no translated
  host the face keeps the camera-ray multiply overlay (`importer/relief_pom_overlay.py`, WOR-1378).
  A tint mask in `TexSlot6` makes a MeshDecal POM a visible decal, unless its `MtlFlags` has bit
  `0x20000000`: the gun gimbals' `component_master_01:Decal_POM` is relief-only (WOR-3325).
  The token `DISABLE_ALPHA_BLEND` makes a MeshDecal POM a visible decal too: the game writes the
  decal's own surface and does not blend it into the host (the metal caps of the Tyilui, WOR-3826).
  A translated Illum decal, with or without parallax (WOR-3320), is relief-only when its `MtlFlags`
  has bit `0x20000000` and it has no stencil / blend layer / tint signal
  (`importer/relief_pom_kind.py`, WOR-2435, WOR-3166). Without parallax an `Emissive` colour makes
  it a glow, not a relief decal. An
  opacity map does not change that. It draws a host clone like a relief MeshDecal (WOR-3529). A
  clone is opaque, so the exporter gives no host to a decal over a painted marking (WOR-3323,
  WOR-3528): that face keeps the multiply overlay. An opaque Illum surface is a host for a relief
  decal (WOR-3174). Without the bit the decal keeps its own surface. The bit was found by comparing
  materials; no frame capture confirms it yet (WOR-2438).
  The clone's decal frame (normal map, POM UV frame) reads the game tangent layer
  `starbreaker_decal_tangent`, not MikkTSpace: half-float decal UVs give zero UV area, where
  MikkTSpace has no tangent (`importer/relief_pom_game_tangent.py`, WOR-2618).
  A clone is `host.copy()` and carries the host's recorded .mtl ID: its slot must map to no ID
  (`slot_ids.is_decal_host_variant`), or a repaint draws the plain host there (WOR-1549).
  Clones sit on the SHARED mesh, named per (decal, host): a stale one is rebuilt with `user_remap`,
  never removed under another mesh's faces; a refresh returns old object overrides of clone slots to
  `DATA` (`slot_ids.release_generated_slot_overrides`, WOR-1580). Files of an older add-on
  also have clones per host colour (`__host_<channel>`, `__host_rgb_<key>`, `__host_<key>`). Nothing
  makes them now; `slot_ids.is_decal_host_variant` must still know them (WOR-3911).
- An inactive decal (`activation_state`, base colour only at run time: a render target,
  the palette's decal texture) that does not translate is NoDraw, not `SB_MissingData`
  (`missing_data.hidden_when_untranslated`, WOR-1395).
- A `$RenderToTexture` input on an object with no UI image reads `SB Render Target No Image`
  (generated 1×1, all channels 0; `translated.render_target_no_image`, WOR-1416/WOR-1519), not `SB_MissingData`.
  A record with `ui_image_missing_data` (a screen with no glow) keeps its graph on every object: dark glass,
  never `SB_MissingData` and never an invented glow. On an object with a UI binding,
  `submaterial_for_ui_object` adds `missing_data` beside the graph: that object has its own material
  (WOR-2761) and the translation report still counts it as missing data (WOR-3226).
- Material identity (WOR-3338): plain text v15 with the exporter's `record_key` (`utils._material_identity`);
  a record with no key gets the v14 hash. Code that changes a loaded record keeps its key, so the change
  needs its own part in the identity (as `|missing_data` for the UI copy). `ensure_graph_groups` uses finished
  stage groups before it makes a region.
- `$TintPaletteDecal` with a palette that authors no decal (empty `decal.source_path`) reads the same
  zero image on an active decal, so its own logo texture still draws; a named but unexported decal
  stays `SB_MissingData` (`palette.palette_authors_no_decal`, WOR-3106).
  The image is in the material, not in the palette group: a palette-only switch builds each such
  material again in place, also a NoDraw one (`MaterialBuildMixin._rebuild_for_palette`, WOR-3115).
- `SB_MissingData` emits only for camera rays (Light Path `Is Camera Ray`); other rays get no
  closure, so the marker lights nothing (WOR-1415). Probe: `tests/test_missing_data_blender.py`.
- Emission of `SB To Principled` and hand-port principled materials goes through
  `importer/emission_gate.py` (WOR-1973): in Game match only camera rays, a view through glass and
  the camera's first reflection (the engine's SSR, WOR-2041; it also reflects glows off screen,
  which SSR cannot: a known overshoot) see a glow; it lights nothing, as in the
  engine. The gate reads the scene flag `starbreaker_game_match` (View Layer Attribute), kept in step
  by `lighting_mode.sync_game_match_flag`, which also turns emission sampling off on the gated
  materials in Game match (a light sample sees the gate at 0, so MIS would cut the reflection).
  Probe: `tests/test_emission_camera_blender.py`. In Realistic a textured glow that is
  lit on less than half of its faces' area samples (`importer/emission_evenness.py`) also gets
  emission sampling `NONE` (WOR-2459): Cycles picks a mesh-light point by area, not by texel, so a
  mostly dark mask made the Clipper cockpit panels blotchy (noise 0.95 -> 0.55 of the mean at
  64 spp). It still lights the scene through the rays that hit it. Every other glow keeps `AUTO`: with
  `NONE`, a lamp on the lit part of its texture put white specks on the paint next to it (Lynx,
  WOR-3542). A paint change from the table sets only the materials that other slots or meshes show
  after it (`emission_evenness.shown_slots`, WOR-4074); a mode change and a refresh set all. Do not read
  `socket.links` in a loop over a tree: each read walks all links of the tree. Read `tree.links` once.
  Stub tests: `tests/test_emission_sampling.py`, `tests/test_emission_evenness.py`.
- A decal with a full reflection (`Specular` 1,1,1 and no texture read in the graph's reflectance) uses
  the group `SB To Principled <type> Print` (`translated._is_print`, WOR-3546): where F0 is full in every
  channel it adds the specular to the print in Realistic too. Layered, the reflection hid the print. A
  white specular texture is a metal and stays layered. It is a tree of its own, not a new socket: a
  changed interface unlinks the materials of saved files (WOR-2168).
- The exporter binds each POM face to the host surface under it (WOR-1377, WOR-2500): it moves
  the faces over each host to a split slot, writes the host slot per slot in the mesh prop
  `starbreaker_decal_host_slots` (-1 for no host) and the host's corner values in
  `starbreaker_decal_host_uv` / `_uv2` / `_color`. The add-on only sets the split slot's
  object-level material (`BuildersMixin._bind_split_pom_decal_slots`, WOR-2511): the mesh stays
  linked, never copied. An old export without the prop binds nothing: export it again.
- The exporter's mesh files see one mesh at a time, so a relief POM face over another object (a lens frame
  in a hole of the wing panel) gets a wrong host from its own mesh. A package pass after all
  materials (`runtime/importer/relief_pom_host_foreign.py`, WOR-2528; also after each palette
  rebuild) casts the exporter's rays into one world tree of all rendered host triangles. A face
  whose first host is another object goes to an added slot with the clone of that host, and
  its host layers get that surface's corner values. Only such an object gets its own mesh copy.
  The mesh prop `starbreaker_decal_foreign_host_slots` lists the added slots. A palette rebuild
  gives them no .mtl ID (the mesh material is a clone) and leaves the old clone in them, and
  `_restore_generated_decal_host_variant_polygons` moves their faces to the decal's first slot
  (E2-Lite can then give it an object-wide variant). So the pass reads a face in any slot that
  draws the decal or a variant of it, puts the new clone in an added slot that holds no wanted
  clone, and empties an added slot with no face: the slot count stays the same. A face half over the other object and half over its own mesh takes
  one host. A stamp whose clone would hide a light or a painted marking on any object takes no
  clone and keeps the multiply overlay; so does each face that would close a hole with a copy of
  an item mounted more than 5 mm down in it, but not the rest of its stamp
  (`relief_pom_host_foreign_cover.py`, WOR-3529; what is a hole: `relief_pom_host_foreign_hole.py`, WOR-3766). The overlay
  darkens glow too, so a face without a clone that lies mostly over a light draws nothing: the pass
  moves it to an added slot with `<decal>__host_over_light` (`relief_pom_over_light.py`, WOR-3689).
  The exporter runs a port of this pass and writes the result to `scene.blend` (WOR-3848), so the first
  load does not run it (`material_handoff.kept_passes`). Change both sides together.
  A light that blends is no host, so the pass has a ray tree of those lights apart. The exporter
  lifts such a card with the relief under it (its vertices are in the decal offset group); the pass
  takes it where it is drawn (`light_lifts`), so that relief keeps its clone (WOR-3725).
  Blender test: `tests/test_relief_pom_host_foreign_blender.py`.
- **Shimmerscale paint** green channel is documented as engine-authored
  teal. Primary channel handling uses palette tint as the dominant colour.
- **Interior palette** routes through the exterior palette for
  specific ship parts (chairs) that DataCore marks as interior-paint
  targets.
- **Parallax** comes from the translated game shader; the add-on has no parallax code of its own.
  Code map and known faults: `../docs/blender-pom-parallax-occlusion.md`.
- Imported meshes without authored normals get a **Weld** + **Weighted
  Normal modifier** (Face Area, Weight=50, Threshold=0.01) to smooth
  shading across flat faces. Meshes with authored normals carry
  them as the `custom_normal` corner attribute instead and get neither
  (both would override or misdecode them).

See `../docs/blender-material-contract-naming-rules.md` for the
in-repo material contract and `../docs/blender-pom-parallax-occlusion.md`
for relief decals and parallax.
