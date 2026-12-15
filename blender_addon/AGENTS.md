# StarBreaker Blender Addon — AI Agent Instructions

Project-wide notes live in [../AGENTS.md](../AGENTS.md). This file covers
the Blender addon specifically: target versions, layout, deploy flow,
tests, and hard-won lessons about driving Blender from an agent.

## Agent Self-Maintenance Rule

If you hit a problem during a session that cost real time and isn't already
covered in this file — wrong operator name, confusing CLI output path, a
Blender API pitfall — **document the fix here before committing**. Keep
entries short and factual. This file must stay concise to limit token use;
prefer a one-liner or a compact code block over prose.

- Worktree fixture tests: set `STARBREAKER_TEST_WORKSPACE` to a scratch directory
  containing `ships/`. The manifest/template suites otherwise look beside the
  worktree and can auto-export there when the debug CLI is present.
- Fixture auto-export helpers use the DataCore name `ARGO_MOLE`; the exported
  package uses the display name `ARGO MOLE`. Keep lookup and output names distinct.
- Socpak CLI export labels also replace underscores with spaces. Find the written
  `Packages/*/scene.json` before constructing a headless probe path.
- The legacy manifest resolver fixture also expects a cargo-pod GLB. A fresh
  export supplies `.blend`; generate a geometry-only GLB for that fixture with
  `export_materials='NONE'` because its placeholder materials have no node trees.
- Headless validation (`blender -b --factory-startup --python x.py`): the load-post
  material refresh is timer-driven and never runs. `sys.path.insert(0, blender_addon)`,
  `bpy.ops.wm.open_mainfile(<package>/scene.blend)`, *then* `starbreaker_addon.register()`
  (opening a file drops it), then `package_ops.refresh_materials_for_package_root`.
- Select refresh roots with `starbreaker_package_root` (`PROP_PACKAGE_ROOT`),
  not `starbreaker_scene_path`, which is also present on mesh/instance objects.
- Headless probes: use `--python-exit-code 1` to fail on Python assertions;
  inspect `obj.material_slots` to include object-linked material overrides.
- Run the stub suite with `PYTHONUTF8=1` on Windows (fixtures are UTF-8).
- `tests/test_translated_blender.py` and `test_palette_group_blender.py` run headless Blender when
  `BLENDER_BIN` names it (the first also finds `blender` on `PATH`). Clear `__pycache__` after
  an edit made in the same second as a test run: Python keeps the old bytecode.
  `test_translated_glass.py` also runs one (`translated_glass_blender_probe.py`). A snap Blender has
  its own `/tmp`: set `TMPDIR` to a folder under your home, or the probe finds no file.
- Cycles treats an empty light-link receiver collection as unrestricted. Add an Empty to
  a receiver set that has no geometry to suppress its lamps (WOR-1863).
- Cycles allows 64 receiver collections and 64 light sets per scene (all packages together; a
  set = one distinct membership of an object, the default set included, so 63 one-mesh rooms fit).
  Past it Cycles prints `Maximum number of light linking ... exceeded` and drops links: those
  lamps light everything. The Empty of an empty room counts too. `runtime/light_link_budget.py`
  keeps the area pass within it (WOR-1892).
- A probe that renders from `--factory-startup` must delete the default cube first: it hides the object.
- Cycles Light Path (5.3, WOR-1828): `Transparent Depth` counts every transparent pass of the whole
  path (not reset at a diffuse/glossy bounce), so it is no "first hit" test for a later ray; a
  transparent pass keeps the ray origin, so `Ray Length` at the next hit is from the last scatter.
- `tests/test_view_exposure_blender.py` (`view_exposure_blender_probe.py`) runs the Meter Exposure
  operator headless; `SB_VIEW_EXPOSURE_PROBE_BLEND` + `SB_VIEW_EXPOSURE_PROBE_CAMERAS` (camera files,
  `os.pathsep`-separated) run it on an imported ship. An EXR from `save_render` is linear: view
  exposure and view transform do not reach it.
- A probe that registered the add-on and then reopens a file must `unregister()` first: `open_mainfile`
  in a running script keeps the classes, so a second `register()` fails (`translated_hair_lobes_blender_probe.py`).
- Blender keeps 63 characters of a node label and cuts the rest silently; put long text in a custom property.
- `Object.matrix_local` reads back from `matrix_world`: on a new object (no depsgraph update yet)
  the value just set is not returned. Keep the matrix you set; do not read it back.
- `tests/test_projected_decal_blender.py` (`projected_decal_blender_probe.py`) runs headless Blender when
  `BLENDER_BIN` names it; aim a 1-pixel probe at a face centre of a flat-shaded mesh, or it straddles faces.
- Cycles refuses a shader past its SVM stack (255 slots): the log says `out of SVM stack space,
  shader "<name>" too big` and the material renders black. Values shared by several chains into
  one closure stay on the stack, so a chain of N projectors costs O(N) (WOR-1623; why
  projected decals draw on decal meshes, WOR-1630). Grep a render log for it before you trust a black surface.
- Cycles ends a ray black after `transparent_max_bounces` transparent passes (default 8). Hair
  cards stack up to ~80 deep, so a beard showed hard black strand shapes (WOR-2059). Import and
  material refresh set Cycles' maximum, 1024 (`runtime/transparent_depth.py`); a probe that
  builds its own scene must set it too.
- If Cycles drops images or the linker fails with a very large file-descriptor limit,
  lower `ulimit -n` in the probe shell (WOR-683); check image-load errors before trusting a render.
- Hair and skin packed-alpha images need a separate datablock from shared decal images;
  request `alpha_mode="CHANNEL_PACKED"` from `_image_node`, never mutate a shared image's alpha mode.
- Render rule (the owner, WOR-1317/WOR-1986): every Cycles render has denoise on with a GPU denoiser,
  64 samples by default, 256 at most: `runtime/render_rule.apply_render_rule(scene.cycles, n, prefs)`
  (`prefs` = `bpy.context.preferences.addons["cycles"].preferences`: with no GPU device on there,
  `denoising_use_gpu` denoises on the CPU without a message; a CPU render can denoise on the GPU).
  Noise left at 256 with denoise is a scene or light-sampling fault: do not raise samples. The only
  exception is a data render (1-sample position/normal/ID passes, a probe that reads pixel values; see below).
- A test that reads a node value from a tiny Cycles render must set `scene.cycles.use_denoising = False`
  and fill the view with the plane: the denoiser changes the values of a flat 4x4 image.
- `tests/test_translated_export.py` does the check of `test_translated_blender.py` with the graphs of a
  real export. It runs only when `STARBREAKER_SHADER_GRAPH_EXPORT` names the root of an export made
  with `--shader-graphs` (game data: never in the repository). `translated_export_probe.py` takes
  variant keys after the result path, to run a part of the graphs.
- The numerical export probe uses a partial importer: call the translated builder
  directly and record refusals. Entering a legacy builder crashes before its report.
  View inputs have distinct meanings; sample pixel dither rather than supplying camera distance.
- Node tree build cost (Blender 5.3, measured in WOR-828): each `interface.new_socket`, `node_groups.new`
  and `ID.copy` updates the whole file (about 1 ms in a ship). Each `links.new`, `nodes.new` and node
  property set updates the whole tree (cost grows with its node count). `verify_limits=False` does not
  help, and a link to the empty socket of a Group Input does not make an interface socket from Python.
  `graph_emit` copies a group with the same interface instead of making its sockets again. A node group
  with 0 users is not saved. A node or link change also costs time in proportion to the node trees in
  the file (0.07 ms at 2,000 materials, 1.2 ms at 7,000; `ID.copy` stays ~0.7 ms): when a run makes
  thousands of materials, do the node edits first and copy last (`projected_decals._retarget`, WOR-1630).
- Never key a cache by `id(record)` unless the cache keeps the record: a freed record gives its
  id to a new one (a translated material was built from another material's graph).
- `Mesh.materials.clear()` also deletes the face attribute `material_index` (all faces fall to
  slot 0). To strip materials, remove them from `bpy.data.materials` and keep the slots.
- With a .blend open, `bpy.data.images.load(abs_path)` stays absolute when saved. Files for
  another user (the owner cannot read the agent's home folder, `~`) need relative image paths and a relative
  `starbreaker_scene_path`: see `make_paths_relative` in `tests/shader_graph_bench.py`.
- `save_pre` handlers get the target path as first argument; `bpy.data.filepath` is still the
  old path. A package `.blend` saved out of its package folder records `starbreaker_export_root`
  there; an unanchored relative scene path outside its package folder is refused (WOR-1338).
- Load-post material auto-refresh must treat local placeholder materials with no
  node tree as "needs refresh"; saved refreshed materials are local too, so
  checking only for linked materials is insufficient.
- VIEW_3D `Region.active_panel_category` is read-only (`AttributeError`) while the sidebar has
  not drawn yet: it reads `UNSUPPORTED` (Blender 5.3.1, WOR-1480). Set it only after the first
  draw; the load-post path retries from a short deferred timer.
- A colour texture is stored sRGB or linear, for each texture and not for each slot. The exporter
  marks the PNG (`sRGB` chunk, or `gAMA` 1.0 for linear) and Blender does not read the mark:
  a hand-port colour image gets its colour space from `runtime/image_encoding.py`.
- Exported normal images are in the game's channel order: a hand-port Normal Map node needs
  `importer/game_normal.py`'s conversion (red = green, green = 1 − red) on the base colour.

- Translated material reuse must compare the stored scene wear with the current slider,
  in both the importer cache and the saved material reuse path. A matching variant key
  alone does not make a material current (WOR-1005).
- Returning to the authored paint must restore per-instance palettes and sidecars,
  including after palette-only paint; exterior components can have distinct palettes.

- A driver in a shared node group reads scene values with a `CONTEXT_PROP` variable
  (`ACTIVE_SCENE`), not a `SINGLE_PROP` bound to one scene (WOR-1301). A headless probe of a
  node-tree driver needs an object using the material in the scene; read the value through
  `tree.evaluated_get(depsgraph)`.

- A package `scene.blend` links its meshes by `//../../Data/...` paths. Save a copy elsewhere with
  `save_as_mainfile(relative_remap=True)`, or the copy opens with no ship meshes (WOR-1320).
- Python can edit a mesh linked from a library (face `material_index`, `data.materials`), but the
  edit is not saved: the file reads the mesh from its library again. Make it local first
  (`BuildersMixin._local_mesh_for_edit`); a headless check must reopen the saved file (WOR-1367).
- Translated graphs read the mesh colour attribute `Color` (RGB and alpha): a new mesh given a
  translated material without it renders near black (WOR-1348). Copy it from the source mesh.
- A ray cast at a hangar wall often hits a decal (`starbreaker_template_key` `decal_stencil`,
  a thin overlay), not the wall: cast again past it (WOR-1355). The template is set by the refresh.
- A hangar export is in bind pose: the ship lift is 104 m down its shaft under closed doors. Snap
  each `<owner>__door_open` clip to `snap_last` for the game's delivered state; that also opens the
  roof doors (WOR-1489, `build_hangar_rig.set_open_pose`).
- Pillow cannot open Blender 5.3's PNG (its `cICP` chunk); read the EXR or open the PNG in Blender.

- `bpy.app.timers` never fire in `blender -b`: a probe of a timer-driven operator calls the
  timer function itself (`tests/character_cli_blender_probe.py`, `character.operators._tick`).
  The character builder never adds to `ui.py` / `package_ops.py` (plan WOR-1431): new code
  goes in `character/`.
- A character package goes into an open scene by appending the collection that holds the
  package root from its `scene.blend` (`character/scene_import.py`): `package_ops.import_package`
  builds no armature for a character (WOR-1440).
- UI screenshots on a machine with no free display: a private Xvfb from the `xvfb` .deb
  (`apt-get download xvfb && dpkg-deb -x`, no root) on its own display number; never another
  user's display. Open a saved `.blend` (no splash). `Region.active_panel_category` can be set
  from a timer once the sidebar has drawn (see the note above). The snap Blender writes `/tmp` paths into its own `/tmp`: save shots under your home.
  A fresh `HOME` shows the first-run "Quick Setup" splash even with a `.blend`: start with
  `--enable-event-simulate` and send ESC (`window.event_simulate`); `MOUSEMOVE` gives real hover
  tooltips. Call `wm.redraw_timer(type="DRAW_WIN_SWAP")` before `screen.screenshot`
  (`tests/character_layout_screens.py`, WOR-1511).
- A `layout.panel_prop` open state set from Python AFTER the panel has drawn goes back to the drawn
  state on the next draw (Blender 5.3.1, WOR-1511); before the first draw it holds.
- An armour swap adds pieces with no new `scene.blend` (`character/armour_scene.py`): link the asset's
  objects (`libraries.load(link=True)`), `obj.copy()` each (a local object, its mesh stays linked), then
  remove the linked objects. Probe `tests/character_armour_swap_probe.py` checks a swap against a fresh export.
  A pick and most clears start a build; `armour_ops.apply_outfit` changes the block and pushes the undo step
  when the result arrives: `tests/character_apply_outfit_probe.py` checks it (synthetic, WOR-1723).
- A `character build` call costs 10 s or more, also when it writes nothing. A clear of a rigid item that hides no port,
  publishes no `head_tags` and owns no row needs no call: `character/take_off.py` (bpy-free) gives the outfit less the item,
  `armour_ops.take_off` applies it (~0.4 s). An item that owns rows (a backpack) is local too when they are empty: the result's
  `ports_given_back` (block `given_back`) names the rows that come back (WOR-1983). A garment still takes the call (zones and transferable ports change). Probe:
  `tests/character_take_off_probe.py`, test `test_character_take_off_blender.py` (game data, WOR-1917).
- A character package nests the armature below the head's anchor, and rigid items below the armature:
  one item's objects stop at an armature and at another `starbreaker_mesh_asset` (`armour_scene._tree`),
  or hiding a covered head hides the armature too. `tests/character_armour_outfits_probe.py` checks
  outfits against `armour export` GLBs (the GLB has no rigid items and names the head by its geometry).
- Rigid items (backpack, carried items, their loadout parts) are `character/gear_scene.py`'s, known by
  package object name (`starbreaker_entity_name`), not by mesh asset: one rifle can be on two ports. In
  `scene.blend` a package child has one anchor per mesh object of its asset (`<mesh object>_anchor`), its
  node objects are `<mesh object>_<i>_<node>`, and an item's own armature sits below its anchor.
  Probes: `tests/character_gear_blender_probe.py` (synthetic), `character_gear_export_probe.py` (game data).
- Face controls (WOR-1670, `character/face_controls.py`, `face_nodes.py`, `face_panel.py`): one node group
  `SB Character Controls <package>` per character, one Value/RGB node per control, linked by
  `translated.py` into each target socket; a slider writes that node. A pattern switch swaps the sample
  node's image: both images need `use_fake_user`, or the refresh purge and a save drop the unused one.
  Probes: `tests/character_face_controls_probe.py` (live = baked, one change reaches head and body),
  `tests/character_face_screens.py` (section 2 screenshot).
- Face choices (WOR-1671, `character/choices.py`, `choices_scene.py`, `choices_ops.py`, `choices_export.py`): the
  chosen options are the package root's `starbreaker_character_choices`; item choices hide through
  `armour_scene.set_visibility` (with `covered_objects`), pattern choices swap the image of the sample nodes that
  `translated.py` stamps `starbreaker_texture_slot` (from `slot_defaults` only). Export-root paths in `scene.json`
  can differ in case from the file on disk: resolve with `armour.resolve_any_case`. Probe:
  `tests/character_choices_probe.py` (`STARBREAKER_CHOICES_PROBE`); panel shot `tests/character_choices_screens.py`
  opens fold-outs by simulated clicks at points read from a first shot (`event_simulate` y is from the bottom).
- Face shape (WOR-1672, `character/face_shape.py` bpy-free, `face_shape_scene.py`, `face_shape_ops.py`, `face_hotspots.py`):
  rows on the package root (`Object.starbreaker_face_shape`); a drag moves head/eyes/teeth/visible fitted parts at once
  (~50 ms), a timer settles shape keys and hidden parts (~0.4 s); `blender -b` settles at once. The head custom normal is
  a CORNER `INT16_2D` attribute: write it with `normals_split_custom_set_from_vertices`. Expression shape keys are absolute
  positions: a neutral change moves each key. Probe: `tests/character_face_shape_probe.py` (two packages of one sex);
  shots: `tests/character_face_shape_screens.py`.
- Body sliders (WOR-1673, `character/body_shape.py` bpy-free, `body_shape_scene.py`, `body_shape_ops.py`): values on the
  package root (`Object.starbreaker_body_shape`), groups from `character.body` (the game's body mapping) and the bone tree.
  Pose-bone scale with every bone `inherit_scale = "ALIGNED"` (`FULL` shears a child of a non-uniform scale; the child's
  place still follows the parent's scale). A bone child (rigid item) gets parent inverse `T(0, -length, 0) @ unscale`
  (`gear_scene.place` too). Probe: `tests/character_body_shape_probe.py`; shots `character_body_shape_screens.py`
  (Workbench) and `character_body_shape_panel_screens.py` (Xvfb).
- App link (WOR-1674, `character/app_link.py` bpy-free): the app's "Install add-on" writes `app_link.json` into the
  add-on folder (the `starbreaker` program, shipped beside the app as the sidecar `starbreaker-cli` (WOR-1748), and
  `Data.p4k` paths). The add-on copies each into its preference only
  when that preference is empty and the path is a file; a path the user set is never replaced. Not an export file.
- A character package's build record (`character.build.source`) is what an outfit swap or a choice count sends back
  to `character build` (`armour_ops.request_outfit`, `choices_export.py`); a swap rebuilds that same file. For a face
  edited in the app, that file is the package's `Data/Characters/<id>/source.chf` (WOR-1717).
- Blender 5.3 `FunctionNodeCompare` has only the inputs of its data type: INT `A`/`B` are `inputs[0]`/`[1]`.
- `blender -b`: `ed.undo` polls False until the stack has two steps; push one after the change.
  A registered `GizmoGroup` is not an attribute of `bpy.types`.
- Progress of a StarBreaker call (WOR-1912, `character/progress.py`): the status bar is a window's
  `global_areas` entry, not in `screen.areas`: tag it too or it keeps old text. `self.report` in an
  operator that Python calls (also from a timer) prints only, with no banner: show results yourself.
  Shots: `tests/character_progress_screens.py` (a real armour swap).
- Outfit calls run in parallel (WOR-1918): `operators.start_build(key=...)`, one key per call;
  the desired outfit and which result may go in are `character/outfit_calls.py` (bpy-free).
  Build each new request from `armour_ops.view_block` (the desired outfit), never from
  `outfit_json` alone, or a change made while calls run drops theirs. Probe (3 quick picks, real
  program): `tests/character_parallel_screens.py`.
  At most `outfit_calls.MAX_CALLS` (3) run per scene (~2 GB each; a cancelled call counts until its
  process ends). A change over it waits; `finished` returns one call for the newest desired outfit,
  which `armour_ops._finished` starts, also when the result fails to go in (WOR-1923).
- Every `character build` call (outfit change; new character since WOR-2045) goes first to one kept `starbreaker character serve` process (WOR-2002,
  `character/cli_server.py`, bpy-free; game data loaded once, ~1 s against ~3 s a call). It answers
  only changes that need no export; `needs_export`, or a server that ends, runs `character build`
  with the same arguments. Served requests run one at a time. Tests: `tests/test_character_cli_server.py`.

- The builder's export folder (WOR-2044): a scene with none shows the last folder set in any file, kept in
  `<Blender user config>/starbreaker/character_builder.json` (`character/last_folder.py`, bpy-free; get/set on
  `state.export_root`). A folder that is gone reads as none. A probe or `*_screens.py` script that sets the
  folder calls `tests/blender_user_config.require_own()` and stops with no `BLENDER_USER_CONFIG`; its runner
  passes `blender_user_config.env(<scratch folder>)` (WOR-2049). By hand: `BLENDER_USER_CONFIG=<scratch> blender ...`.

- LIVE smoke targets must match shader family and material identity as well as name.
  A HUD name substring can select an RTT UIPlane while a legacy DisplayScreen record has no faces.

## Target Blender

- **Latest LTS** and **latest release**. Record the versions used for each release check.
  Cycles is the priority renderer; EEVEE parity should be considered
  where it's cheap, but do not compromise Cycles output for it.
- Use the Python bundled with the Blender version under test.
- The addon is a legacy `bl_info` addon (not a Blender extension — there
  is no `blender_manifest.toml`). It installs into the user addons folder:
  - Windows: `%APPDATA%\Blender Foundation\Blender\5.1\scripts\addons\starbreaker_addon\`
  - Linux: `~/.config/blender/5.1/scripts/addons/starbreaker_addon/`
  - macOS: `~/Library/Application Support/Blender/5.1/scripts/addons/starbreaker_addon/`

  The 5.1 paths above are examples. Point-version bumps change the path; update the deploy
  commands below if the user moves to a newer Blender.

## Repository Layout

```
blender_addon/
├── starbreaker_addon/          # the addon itself (what gets deployed)
│   ├── __init__.py             # bl_info, register/unregister
│   ├── manifest.py             # scene.json → dataclass parsers
│   ├── templates.py            # template plan of a submaterial (blend mode, nodraw)
│   ├── palette.py              # palette / livery record handling
│   ├── shader_inventory.py     # CLI: shader-family usage summary of an export root
│   ├── ui.py                   # N-panel + operators
│   ├── preferences.py          # add-on preferences (incl. starbreaker program, Data.p4k)
│   ├── character/              # character builder: link to `starbreaker character build`
│   │                           #   (cli_command / cli_job / cli_result / source / app_link bpy-free;
│   │                           #   operators, state, scene_import, panel; armour*, gear*,
│   │                           #   face_*, choices*, face_shape*, body_shape*: sections 2 to 5)
│   └── runtime/
│       ├── constants.py        # tuning knobs (light gain, cd→W, …)
│       ├── package_ops.py      # apply_paint / apply_palette / apply_light_state
│       ├── animation_tools.py  # MCP-friendly animation wrappers
│       ├── node_utils.py       # shared node-graph helpers
│       ├── palette_utils.py
│       ├── record_utils.py
│       ├── validators.py
│       ├── image_encoding.py   # bpy-free: the colour encoding mark of an exported PNG
│       ├── render_rule.py      # bpy-free: the render rule (GPU denoise, 64 / 256 samples)
│       ├── shader_graph.py     # bpy-free reader/validator of docs/shader-graph-contract.md
│       └── importer/           # package import pipeline (mixins)
├── tests/                      # unittest suite (stubs bpy)
└── scripts/                    # headless verification scripts
```

### PackageImporter composition (runtime/importer/)

`PackageImporter` is composed from mixins in this order:
`(PaletteMixin, DecalsMixin, LayersMixin, MaterialsMixin,
BuildersMixin, TranslatedMixin, GroupsMixin,
ProjectedDecalsMixin, EnvironmentProbesMixin, OrchestrationMixin)`.
`TranslatedMixin` (`importer/translated.py`) builds a material from the shader
graph of its variant (`docs/shader-graph-contract.md`): plan in the bpy-free
`runtime/shader_graph_plan.py`, shared groups in `importer/graph_emit.py`,
`SB To Principled <type>` in `importer/to_principled.py`. The scene setting
`starbreaker_material_source` (`Auto`, `Translated`) selects it. A material with no
graph gets `SB_MissingData` (`importer/missing_data.py`); only a family in
`EXCLUDED_FAMILIES` (sky, water, planet, beams, particles, clouds, Ping, debug/tool shaders)
still gets the hand-made `_build_principled_material` (`importer/builders.py`).
The scene setting `starbreaker_translated_parallax` (default on) selects the
graph of a material with parallax: off uses its `without_parallax` record,
a smaller graph. A material records its graph (`starbreaker_translated_variant`);
a material refresh builds it again when the setting selects the other graph.
The scene setting `starbreaker_season` (0..1, user-set) is the `view` input `season`:
an Attribute node of type View Layer reads it at render time, so no refresh is needed.
The scene settings `starbreaker_adapted_luminance` / `starbreaker_mean_log_luminance`
(defaults 0.18 / log2 0.18) are the `view` inputs `adapted_luminance` / `mean_log_luminance`,
read the same way: DBA_GLOBAL screens scale by `adapted / 0.18`. Meter Exposure and
`render_shots.py` set them (`view_exposure.settle_exposure_state`, WOR-1547).
The engine glow control writes the graph input `Emission Strength` (linear
glow) only while "Engines: Thrust" is on (`starbreaker_engine_glow_on`, WOR-1967): a
package starts idle (`default_state`), targets keep their own glow, and turning it off
writes each target's `static_glow` into its glow copy. The shared glow control writes `Glow + strength` into a hand-port
group and `400 * (Glow + strength)^2` (linear glow) into a translated one.
A glow copy of a material follows the build of that material.
`ProjectedDecalsMixin` (`importer/projected_decals.py`) runs after an import and each
material refresh: an Empty (CUBE = the box) per `interiors[].projectors[]` record under
its container anchor, and, with the scene setting `starbreaker_projected_decals` (default
on: the owner's compatibility rule, WOR-1078), decal meshes (WOR-1630): the receiver faces
cut to the box (`importer/projected_decal_meshes.py`, bpy-free cut and draw layers in
`runtime/projected_decal_geometry.py`), parented to the receiver and lifted by draw layer, with a
copy of the receiver material that has `SB Projected Decal` (`importer/projected_decal_nodes.py`)
in front of `SB To Principled`. Receiver materials are not changed. Composed decals carry named assumptions; their count is the package root's
`starbreaker_projector_report`, apart from the translation report. Math, refusals and the
reference composition: bpy-free `runtime/projected_decal_utils.py` / `_blend.py`
(rules: `../docs/retirement/projector-composition.md`).
Tests that stub mixin modules by name
(`test_scene_instances.py`) must list every mixin module.

Orchestration owns `create_light`, interior placement, and the
top-level import loop. When adding a new per-entity behaviour, add it
as its own mixin rather than bloating orchestration.

## Coding Practices

See the project-wide `Coding Practices` and `Troubleshooting` sections in
[../AGENTS.md](../AGENTS.md) (root cause, no hard-coding, ask how Star
Engine handles it). Addon-specific reinforcements:

- **Keep module files small.** The addon already splits imports into
  mixins and runtime helpers; when a file passes ~500 lines, extract
  a sibling module (`runtime/<thing>_utils.py`) or a new mixin
  instead of letting it grow.
- **Prefer the runtime helpers.** `runtime/node_utils.py`,
  `palette_utils.py`, and `record_utils.py` exist so operators and
  mixins stay focused on orchestration. Reach for them before
  inlining ad-hoc node or palette code.
- **Tune via `runtime/constants.py`.** Visible knobs
  (`LIGHT_VISUAL_GAIN`, `LIGHT_CANDELA_TO_WATT`, shadow-radius
  floors, custom-property names) live there. Never hard-code a
  magic number inside a mixin.
- **Never leave the scene dirty for the next test.** If an operator
  mutates `bpy.data` in a way that another test might observe, unwind
  it or reset between fixtures (see "Reset the scene" below).

## Deploy

The installed copy must stay in lockstep with the source tree or the
MCP bridge will execute stale code. **Always sync the live Blender
install before asking the user to test** — Blender keeps running the
installed copy until its addon directory is updated. From the repo root:

```bash
# Linux
rsync -a --delete blender_addon/starbreaker_addon/ \
  "$HOME/.config/blender/5.1/scripts/addons/starbreaker_addon/"
```

```powershell
# Windows
robocopy blender_addon\starbreaker_addon "$env:APPDATA\Blender Foundation\Blender\5.1\scripts\addons\starbreaker_addon" /MIR
```

Mirroring (`--delete` / `/MIR`) is important: it removes stray stale
`.py` files (deleted modules, renamed files) that would otherwise
shadow the new code.

After syncing, force-reload the addon in Blender before validating
behaviour (see "Reload the addon after deploy"); Python module caching
keeps stale function objects alive otherwise.

## Running the Tests

The suite stubs `bpy` so it runs on system Python, not inside Blender:

```bash
cd blender_addon
python3 -m unittest discover -s tests -q
```

The suite must pass with **zero failures** after every change; the
skips are bpy-only tests that require a real `bpy` and run only under
Blender — do not try to make them pass headless. Three tests
(`test_layer_manifest_preserves_texture_slots`,
`test_representative_textures_pick_exportable_maps`,
`test_smoothness_texture_reference_falls_back_to_layer_texture_slots`)
read `component_master_01_TEX0.materials.json` from a decomposed export at
`../../ships/Data` and skip when that export is absent.
CI (`.github/workflows/ci.yml`, job `addon`) runs this suite on Ubuntu and Windows,
and on Windows also `test_character_cli_blender.py` in a downloaded Blender. That test
compiles its fake `starbreaker` from `tests/fake_starbreaker.rs` with `rustc`.

**TDD rule:** When a bug is found, write a failing test that reproduces
it *before* changing any code. Verify the test fails. Then fix the code.
Verify the test passes. Pure-Python tests (no `bpy` calls) live in
`tests/` and run immediately. Tests that require a live Blender session
are decorated with `@unittest.skipUnless(HAVE_BPY, "requires bpy")`.
Do not mark a test as skip-unless-bpy if it can be tested with stubs.

## Driving Blender from an Agent (MCP)

The Blender MCP's `execute_blender_code` tool runs Python inside a
connected Blender instance. A few rules that have burned us:

### Reset the scene

Always reset between experiments in a live session — even if the scene
looks empty.
Leftover `SB_*` / `POM_*` / `StarBreaker*` node groups and `__host_*`
materials silently poison the new import.

```python
import bpy
bpy.ops.wm.read_homefile(app_template="")
```

**Do NOT** try to clear the scene by hand (`bpy.data.objects.remove`
loops, `bpy.ops.wm.read_factory_settings`, scene unlinks, etc.).
`read_homefile(app_template="")` is the only path that reliably
restores a clean Blender default without leaving orphaned data,
broken templates, or unregistered addons. Everything else either
leaves residue (lights, world, view layers, node groups) or crashes
Blender outright.

### Reload the addon after deploy

When iterating, modules get cached:

```python
import sys, bpy
for name in [n for n in sys.modules if n.startswith("starbreaker_addon")]:
    del sys.modules[name]
try:
    bpy.ops.preferences.addon_disable(module="starbreaker_addon")
except Exception:
    pass
bpy.ops.wm.read_homefile(app_template="")
bpy.ops.preferences.addon_enable(module="starbreaker_addon")
```

Without the `sys.modules` purge, `importlib.reload` is not enough —
sub-modules keep serving stale code.

### Export and open a ship

Export with the wrapper from the root [AGENTS.md](../AGENTS.md#cli-re-export)
(decomposed, `--lod 0 --mip 0 --materials all` by default; `Data.p4k`
is auto-detected — do not set `SC_DATA_P4K`):

```bash
scripts/export_ship.sh aurora_mk2 ships
```

The output argument is the **shared export root** (the parent that
holds `Packages/` and the deduplicated `Data/` tree), **not** the
package folder. The package folder is named `<entity>_LOD<n>_TEX<n>`,
so Aurora lands at `ships/Packages/RSI Aurora Mk2_LOD0_TEX0/scene.json`
and shared meshes/textures/materials land in `ships/Data/...` for reuse
across ships. Passing a package folder as the root produces a
double-nested `Packages/.../Packages/...` layout.

The exporter also assembles `scene.blend` next to `scene.json`. There is
no import operator: open that file (`bpy.ops.wm.open_mainfile`), and with
the addon enabled its load-post handler rebuilds the package materials
(preference "Refresh unloaded materials after file load", on by default;
the N-panel's **Refresh Materials** does the same on demand).

**Default test target: LOD 0, TEX0.** Validate against the
`<entity>_LOD0_TEX0` package; TEX0 is the canonical test baseline, not
TEX2.

### MCP animation tools

`starbreaker_addon/runtime/animation_tools.py` provides MCP-friendly
wrappers — no window-manager context or active-object selection required.

```python
from starbreaker_addon.runtime import animation_tools
root = "StarBreaker RSI Scorpius_LOD0_TEX0"
```

**`get_animation_list(context, root)`** → list of dicts, one per clip.
Each entry: `short_name` (e.g. `"Canopy"`), `long_name`
(`"Canopy — canopy_open"`), `fragment`, `clip_names`, `clip_fps`,
`frame_count`, `bone_count`, `modes`
(`["none", "snap_first", "snap_last", "action"]`).

**`apply_animation_mode(context, root, animation_name, mode)`**
Resolves a human name (fragment or clip name) to the internal
`fragment:<idx>:<clip>` key and applies it. Modes: `"none"`,
`"snap_first"`, `"snap_last"`, `"action"`. Returns
`{"status": "ok", "updated_count": N}`.

```python
animation_tools.apply_animation_mode(bpy.context, root, "Canopy", "snap_first")
animation_tools.apply_animation_mode(bpy.context, root, "landing_gear_extend", "snap_last")
```

**`resolve_animation_key(context, root, animation_name)`** — low-level
helper; returns the raw `fragment:<idx>:<clip>` key for use with
`apply_animation_mode_to_package_root` directly.

**`apply_fragment_pose(context, root, fragment, frag_tag, mode)`** — snaps a
Mannequin fragment in every scope (each scope's option by its `scope_defs` tags,
by layer; `runtime/mannequin_scopes.py`, WOR-1407). One-option `apply_animation_mode`
leaves gears with a per-scope body clip folded.

**`apply_animation_layer(context, root, clip, mode)`** — snaps a clip on top of the
current pose (a higher engine layer: it wins shared bones); `apply_animation_mode` instead
drops an applied clip that shares a bone. For a clip an interaction state plays while
landed (the Hyun's `cargo_deploy`, WOR-1684).

**`clear_animation_mode(context, root, animation_name)`** — shorthand
for `apply_animation_mode(..., mode="none")`.

To apply using the lower-level API directly (e.g. when you already have
the fragment key from `scene.json`):

```python
from starbreaker_addon.runtime.package_ops import apply_animation_mode_to_package_root
obj = bpy.data.objects.get("StarBreaker RSI Scorpius_LOD0_TEX0")
apply_animation_mode_to_package_root(bpy.context, obj, "fragment:4:canopy_close", "action")
```

### MCP output size

`execute_blender_code` will spill to a temp JSON file if stdout is
big. Keep probes targeted; filter with list comprehensions before
printing.

## Light Pipeline

- Exporter emits `color`, `intensity` (cd), `temperature` (K),
  `use_temperature`, `radius`, `inner_angle`, `outer_angle`,
  `projector_texture`, `active_state`, `states` on every light.
- Addon stashes the full state map as JSON on the `bpy.types.Light`
  datablock: `starbreaker_light_states`,
  `starbreaker_light_active_state`.
- `scene.blend` lamps are written by the exporter (`blend_assembly.rs`), not by
  `create_light` (that runs only for the `import_package` API). Change both.
- Energy: the engine rule (WOR-1331, `../docs/engine-light-ambient-exposure-rule.md`),
  exporter `blend_assembly/light_power.rs`, add-on `importer/light_power.py`:
  - Point / Spot: `P = 4π² · intensity_raw / attenuation_tweak²` (the engine uploads
    `I / rb_gpu²`, so the bulb size does not change far light; WOR-1733),
    `shadow_soft_size = bulb_radius_m`. The window uses `light_power.engine_bulb_radius`.
  - Area: RECTANGLE `plane_width × plane_height`, `P = π² · intensity_raw · w · h / rb_gpu²`,
    `rb_gpu = (w + h) / 4`.
  - The factor is stored on the light as `starbreaker_light_power_per_intensity`;
    the state switcher multiplies each state's `intensity_raw` by it.
  - `affects_objects = false` lights are not created (flare / fog only), nor are Ambient
    lights (`light_power.makes_lamp`: they scale the engine's ambient term, add no light; WOR-1448).
  - Point / Spot also get the Cycles window in their node tree (Light Path >
    Ray Length; `light_power.wire_light_strength`, exporter `light_tree.rs`):
    bulb falloff and a cut-off at `radius_m` with `FORCED_FADE_FRACTION`. Area
    lamps get the cut-off alone (`build_planar_window`); a record's `clip_box`
    multiplies in the light clip box (`build_clip_box`, WOR-1533), mapped by the
    lamp's actual rotation. Probes: `tests/test_light_window_blender.py`.
  - A spot's gobo image reads `build_gobo_uv` (exporter `light_tree_point.rs`): the
    engine's lookup from the light centre. Cycles' own spot UV (Texture Coordinate
    > UV, or an unlinked Vector) comes from the sampled bulb point and blurs the gobo
    by the bulb (WOR-1570). Test a gobo with a non-linear pattern: blur keeps a linear ramp.
  - `specular_multiplier` k (WOR-1576): the engine scales only the light's specular by it.
    Cycles ignores `Light.specular_factor`, so k != 1 hides the lamp from glossy rays and
    k > 0 adds a glossy-only copy at k x energy carrying `starbreaker_light_specular_multiplier`
    (`runtime/light_specular.py`, exporter `blend_assembly/light_specular.rs`).
  - Suns and old packages without the fields keep the legacy
    conversion (`intensity_cd * 4π/683`, `× LIGHT_VISUAL_GAIN` for point/spot;
    retirement: WOR-1049).
- Runtime state switcher: `STARBREAKER_OT_switch_light_state` (N-panel
  buttons) calls `runtime.package_ops.apply_light_state(name)` which
  reapplies colour, temperature, and energy per light from the
  chosen state. Lights that lack that state keep their current values.
- Instance glow of a GeomLink-linked brush (`*_Linked` materials, WOR-1382,
  `runtime/instance_glow.py`): the graph input `Instance Glow` is an Attribute node
  (Object) reading `starbreaker_instance_glow_rgb`, set from the exporter's JSON
  `starbreaker_instance_glow` at import / refresh (a saved value stays) and by
  `apply_light_state`. An Attribute node cannot read inside a JSON string.
- Lighting mode (WOR-1897, scene setting `starbreaker_lighting_mode`, `runtime/lighting_mode.py`):
  `GAME_MATCH` runs the engine's shortcuts below (probe fill, lamp MIS off, shadows from
  `shadow_casting`, area light linking, and since WOR-1994 the light radius fade, the clip box
  and the `specular_multiplier` split; since WOR-1966 the camera-distance fade from each record's
  `LightFadeParams`, `runtime/lamp_camera_fade.py`: node `camera fade`, its distance a simple-expression
  driver on `scene.camera`, so it follows the camera with no refresh); `REALISTIC` (default) leaves them out: every lamp casts
  a shadow, lights past its radius and box with its full specular, and Cycles does bounce and
  reflections. The light power and the window's falloff curve are the same in both
  (`runtime/lamp_game_terms.py` switches the rest on the lamp trees' named nodes `fade window`
  and `box squared`, and on the glossy copies). A change runs the probe and area passes
  again on every package (each undoes its last run first); no material is rebuilt. The
  shader-compare builders set `GAME_MATCH`; `render_shots.py` stops on a Realistic scene.
  A probe that does not register the add-on must define the setting itself to test Game match.
  **Rule for new changes (the owner, WOR-1317 / WOR-1994):** a change to shaders, lights or
  effects that makes the render less physically real only to look like the game (an engine
  shortcut: probe fill, no shadow, light linking, a light cut-off, glow that lights nothing) goes
  in `GAME_MATCH` only. A real engine rule, missing data or a bug fix goes in both. Then check
  `REALISTIC` for the side effect and compensate there in a realistic way: one rule for all
  ships, from game data where possible, never so far that it looks wrong (a glowing strip must
  still look lit). Not sure it is "less real"? Keep it in `GAME_MATCH` only and ask.
- Baked environment probes (`interiors[].environment_probes[]`, WOR-1825/WOR-1828,
  `importer/environment_probes.py`, nodes `importer/environment_probe_nodes.py`, bpy-free math
  `runtime/env_probe_utils.py`): the engine's indoor fill is its probe loop, diffuse
  `DiffuseCube(n)` and specular `SpecCube(r)`, × colour × intensity × weight. Each baked probe
  gets an inward box (`env_probe_<name>`) seen by diffuse and glossy rays, emitting the specular
  cube (two packed equirect bakes: small for diffuse rays, cube-size `4n × 2n` float for glossy,
  ~8 MB per 256 cube in the `.blend`). Its material rebuilds the ray origin (`Position + Incoming
  · Ray Length`) and runs the engine's weights there: box-edge falloff (`attenuation_falloff_max`)
  and `w = (1 − Σ) · a` over the overlapping boxes of every container in engine order (report
  `order`). The container's meshes that reach a box are hidden from diffuse and glossy rays, and
  the other package meshes that lie inside one (seats, loadout items: not under the container; the
  hull is not inside, WOR-1974) from diffuse rays only: glossy rays still see them, as the engine's
  screen-space reflection does (WOR-2041) (`starbreaker_env_probe_hid_diffuse` / `_hid_glossy`;
  report `meshes_hidden_from_probe_rays`):
  no Cycles bounce or room reflections there, as in the engine. Side effects: a hidden emissive
  mesh stops lighting diffuse surfaces (2.05 → 0.20 on a test floor) and is not reflected, and a
  mesh that touches any box is hidden for every ray, also from rooms with no baked probe. Lamps
  under those containers lose MIS (`starbreaker_env_probe_mis_off`). Runs after import and each
  refresh; run-time / cube-less probes build nothing; `global` probes are ordered last.
  An `affects_this_area_only` box is light-linked by the area pass to the meshes of its probe's room
  (engine clip-volume weight; WOR-1956): it no longer lights the hull or the next room. Engine Ambient lights (any container) whose radius
  reaches a box multiply its emission by `lerp(1, C, w · dirFactor)` at the origin, `NdotL` taken as
  `3/2 · saturate(ray · L)` (WOR-1859; report `ambient_lights`). The fill is built in Game match only. Probe: `tests/test_environment_probe_blender.py`.
  `scene.blend` is not written with the boxes: the add-on refresh builds them.
- Fog volumes (`interiors[].fog_volumes[]`, WOR-1957, `importer/fog_volumes.py`, bpy-free
  `runtime/fog_volume_utils.py`): a unit box/sphere (`size / 2` in the matrix) with a Principled
  Volume whose density is the engine's `InjectFogDensityCS` function, read from a RenderDoc capture:
  `0.1·globalDensity · max(smoothstep(soft edge on the box→sphere map) − 0.001·densityOffset, 0)`.
  Seen by camera, transmission and volume-scatter rays only (the engine applies fog to the view).
  Built in both lighting modes. Probe `tests/test_fog_volume_blender.py` checks the density field,
  not a transmittance render: Cycles' heterogeneous-volume estimator reads darker on silhouette pixels.

The light schema is in `../docs/decomposed-export-contract.md` (Light
Records); engine research is in `../docs/star-citizen-lighting-research.md`.

## Material Pipeline Notes

- **Glass** uses a Light Path trick to stay visible through stacked
  interior+exterior panes.
- **Sidedness** follows the engine (`CullMode = Back` in the camera and shadow passes): a
  material whose sidecar has `alpha_config.cull_back = true` goes through
  `StarBreaker Runtime Backface Cull` (camera rays pass its back face; shadow rays pass the
  face the light sees from behind). Do not read `two_sided` for this: some techniques draw
  with `CullMode = None` whatever the MTL says (HairPBR cards). Exports without `cull_back`
  keep both sides (WOR-1379).
- **POM decals** gate host-material tinting: decals with POM height
  inherit the host palette; flat MeshDecals do not. A translated relief-only
  POM face draws a clone of its host face's material with the decal's diffuse and
  normal in it (`importer/relief_pom_host_binding.py`, WOR-1388); the decal faces
  hold the host's UVs/colour, their own in `starbreaker_decal_*`. With no translated
  host the face keeps the camera-ray multiply overlay (`importer/relief_pom_overlay.py`, WOR-1378).
  A clone is `host.copy()` and carries the host's recorded .mtl ID: its slot must map to no ID
  (`slot_ids.is_decal_host_variant`), or a repaint draws the plain host there (WOR-1549).
  Clones sit on the SHARED mesh, named per (decal, host): a stale one is rebuilt with `user_remap`,
  never removed under another mesh's faces; a refresh returns old object overrides of clone slots to
  `DATA` (`slot_ids.release_generated_slot_overrides`, WOR-1580). A stale `__host_<channel>` /
  `__host_<key>` clone is retired, never removed mid-rebind: the rebind still holds it
  (`_retire_stale_decal_host_variant`: rename, `user_remap`, orphan queue; WOR-1585).
- An inactive decal (`activation_state`, base colour only at run time: a render target,
  the palette's decal texture) that does not translate is NoDraw, not `SB_MissingData`
  (`missing_data.hidden_when_untranslated`, WOR-1395).
- A `$RenderToTexture` input on an object with no UI image reads `SB Render Target No Image`
  (generated 1×1, all channels 0; `translated.render_target_no_image`, WOR-1416/WOR-1519), not `SB_MissingData`.
- `SB_MissingData` emits only for camera rays (Light Path `Is Camera Ray`); other rays get no
  closure, so the marker lights nothing (WOR-1415). Probe: `tests/test_missing_data_blender.py`.
- Emission of `SB To Principled` and hand-port principled materials goes through
  `importer/emission_gate.py` (WOR-1973): in Game match only camera rays, a view through glass and
  the camera's first reflection (the engine's SSR, WOR-2041; it also reflects glows off screen,
  which SSR cannot: a known overshoot) see a glow; it lights nothing, as in the
  engine. The gate reads the scene flag `starbreaker_game_match` (View Layer Attribute), kept in step
  by `lighting_mode.sync_game_match_flag`, which also turns emission sampling off on the gated
  materials in Game match (a light sample sees the gate at 0, so MIS would cut the reflection).
  Probe: `tests/test_emission_camera_blender.py`.
- Each POM face takes the host whose *surface* is nearest its centre
  (`runtime/decal_host_utils.py`): not host face *centres* (a big panel's lie far off)
  and not one host per island (a stud strip crosses panel seams) (WOR-1377).
- **Shimmerscale paint** green channel is documented as engine-authored
  teal. Primary channel handling uses palette tint as the dominant colour.
- **Interior palette** routes through the exterior palette for
  specific ship parts (chairs) that DataCore marks as interior-paint
  targets.
- POM node groups collapse to a small fixed set instead of one per
  texture.
- **POM (parallax-occlusion) relief** is a port of the upstream
  [scorg-tools/Blender-Tools](https://github.com/scorg-tools/Blender-Tools)
  addon (not vendored in this repo). Before
  touching it read `../docs/blender-pom-parallax-occlusion.md` — it
  documents the `POM_Vector` chain, the `Scale`/`Bias`/`Layers`
  parameters, and the failure modes that cost real time. The non-obvious
  ones: the height sampler **must be `REPEAT`** (`CLIP` collapses the
  ray-march → inert Bias + a constant UV shift); `Bias` is the
  **reference plane** = the height-map background (top-left pixel), not
  0.5 — getting it wrong reads as a recessed "hole", and that is a
  mid-level problem, **not** a `Scale` problem; mirrored-UV faces need
  the `starbreaker_bitangent_sign` correction or vertical parallax
  inverts; and `image.pixels`/`image.size` are unreliable mid-import
  (read the background from a fresh throwaway image load). Diagnose POM
  with data (Bias/Scale distribution across nodes, pixel-diffs, UV
  winding), not by eyeballing renders — motion artifacts don't show in
  stills.
- Imported meshes without authored normals get a **Weld** + **Weighted
  Normal modifier** (Face Area, Weight=50, Threshold=0.01) to smooth
  shading across flat faces. Meshes with authored normals carry
  them as the `custom_normal` corner attribute instead and get neither
  (both would override or misdecode them).

See `../docs/blender-material-contract-naming-rules.md` for the
in-repo material contract and `../docs/blender-pom-parallax-occlusion.md`
for the POM runbook.
