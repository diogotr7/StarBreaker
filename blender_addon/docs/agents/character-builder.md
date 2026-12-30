# Character builder

The `character/` package: builds, outfits, face and body controls. Moved from `blender_addon/AGENTS.md` (WOR-2068); paths are relative to `blender_addon/` unless they start with `../`.

- The character builder never adds to `ui.py` / `package_ops.py` (plan WOR-1431): new code
  goes in `character/`.
- A character package goes into an open scene by appending the collection that holds the
  package root from its `scene.blend` (`character/scene_import.py`, WOR-1440).
- An armour swap adds pieces with no new `scene.blend` (`character/armour_scene.py`): link the asset's
  objects (`libraries.load(link=True)`), `obj.copy()` each (a local object, its mesh stays linked), then
  remove the linked objects. Probe `tests/character_armour_swap_probe.py` checks a swap against a fresh export.
  A pick and most clears start a build; `armour_ops.apply_outfit` changes the block and pushes the undo step
  when the result arrives: `tests/character_apply_outfit_probe.py` checks it (synthetic, WOR-1723).
- The materials of a change come from the export (WOR-3920): `character/finished_items.py` loads the item files
  that `outfit.finished` names, `character/choice_table.py` reads the hair table of `scene.blend`. The add-on
  makes no material: a slot that the exporter left (`null`, `left`), or an outfit of an exporter without these fields, is an error and
  changes nothing. A style with no row leaves its linked object as it is. Each part
  of the plan is checked before the first change, also the slots of a part that stays and takes other materials (a part
  that keeps its materials can have a slot of the user). A loaded material gets the wear of the character. A change that
  touches no material still runs the passes that read the whole outfit (`package_passes.after_a_change_of_parts`). The mesh of a decal over another item comes
  from the item file (`character/relief_meshes.py`, WOR-4064) and keeps its source (`runtime/source_mesh.py`); the add-on looks for no
  hosts. One that the user edited stays, with the decals of the outfit before. A raised sheet names its copy (`<material>__raised_sheet`, WOR-4116). An outfit without the `raised_sheets` pass is refused. Test: `tests/test_finished_items_blender.py` (synthetic).
  The item files are linked and only the new groups and pictures are copied (`importer/shared_groups.py`, `load_shared`,
  WOR-4002). Do not append them: see `docs/agents/cycles-and-bpy-pitfalls.md`.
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
  the exporter (`../crates/starbreaker-nodes/src/controls.rs`) into each target socket; a slider writes that node. A pattern switch swaps the sample
  node's image: both images need `use_fake_user`, or the purge (`runtime/validators.py`) and a save drop the unused one.
  Probes: `tests/character_face_controls_probe.py` (live = baked, one change reaches head and body),
  `tests/character_face_screens.py` (section 2 screenshot).
- Face choices (WOR-1671, `character/choices.py`, `choices_scene.py`, `choices_ops.py`, `choices_export.py`): the
  chosen options are the package root's `starbreaker_character_choices`; item choices hide through
  `armour_scene.set_visibility` (with `covered_objects`), pattern choices swap the image of the sample nodes that
  the exporter stamps `starbreaker_texture_slot` (from `slot_defaults` only). Export-root paths in `scene.json`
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
- A real saved character for tests: the owner's `Me.chf` in the LIVE game data,
  `~/projects/StarCitizen_LIVE/user/client/0/customcharacters/Me.chf` (read only; copy it to scratch).
  `starbreaker chf to-json <file> <output>` shows its item ports (body and head parts only, no undersuit).
- A reused package keeps in its `scene.json` the outfit it was first made with; a later build with no
  `--outfit`, `--wear` or `--attach` returns `outfit: null` and the body slots only. So "New" / "Load .chf"
  pass `outfit=True` (`panel._start`): the file's own outfit, or the scene keeps an old undersuit that the
  Armour section shows as an empty slot (WOR-2365, `tests/test_character_new_outfit.py`).
- Progress of a StarBreaker call (WOR-1912, `character/progress.py`): the status bar is a window's
  `global_areas` entry, not in `screen.areas`: tag it too or it keeps old text. `Window.global_areas`
  is missing in Blender 5.1 (present in 5.3): read it with `getattr`, or every build fails there
  (WOR-2677). `self.report` in an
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
- Poses and animations (WOR-2076, section 6; `character/clips.py` bpy-free, `clips_scene.py`, `clips_ops.py`): the
  catalogue `character_clips_<gender>.json` and clip assets `Data/<id>.clip.json` come from `starbreaker character clips`;
  the gender is the build record's `gender`. Values are bone-local: the add-on converts them with the armature's own rest
  (`clips.rest_local`). Blender 5.x has no `Action.fcurves`: `action.fcurve_ensure_for_datablock(obj, path, index=,
  group_name=)` after the action is assigned, keys by `keyframe_points.add` + `foreach_set("co")`; reuse an action by
  clearing `layer.strips[].channelbags[].fcurves`. A clip never keys pose SCALE (the body sliders own it).
  Probe: `tests/character_clips_probe.py` (env vars in its doc).
- Skin seam (WOR-2292): head, eyes, teeth and body skin render as one mesh through the body's
  `StarBreaker Skin Medium` modifier (`runtime/importer/skin_medium.py`); the head object itself is
  driven invisible. Hide a part with `hide_render` (as `armour_scene._set_hidden` does) and the join
  drops it; probe: `tests/test_skin_medium_blender.py` (`BLENDER_BIN`).
- Clip browser (WOR-2275; `character/clip_tree.py` bpy-free, `clips_browser.py`): folders come from the clip id path
  (common root stripped, single-child chains collapsed; no names list in code), pose vs animation from the frame
  count (<= 1 is a pose). Rows live in a WindowManager collection drawn by a UIList; a draw can't write properties, so
  a stale list is rebuilt from a one-shot timer. `clip_tree.trim` shows a name start every row shares once ("All
  start …"); the chosen box wraps the full name at `_`. Screens probe: `tests/character_clips_screens.py` (args in its
  doc). For a tall UI shot pass `--window-geometry 0 0 1600 1200` to Blender; a taller Xvfb screen alone does not help.
- Old export (WOR-4574, `character/export_again.py`): `old_export_ui.announce` exports an old character again, from the build
  record in its `scene.json`, and puts the new one in its place as one undo step. New state that the user can change on a
  character must go into `_Changes`, or it is lost there. The objects, constraints and drivers of the user, and each pointer to
  a part, go over in `character/hand_over.py`; what cannot go over (modifiers and materials of the user on a part, NLA tracks)
  is named in a pop-up. The old `scene.blend` stays as `scene.before_export.blend`, then `scene.before_export.2.blend`: a copy
  is never written over. Look for the parts of a character with `own_objects(root)`, not `children_recursive`: another package
  can hang on it. A program
  that is older than the add-on writes the old materials again: the old character stays, with a message. Nothing starts in
  `blender -b`. The export only starts for a `Packages/<name>/scene.json`, with a program that has a
  full path (`cli_command.find_program`; give it the stored preference, not `bpy.path.abspath` of it). Test:
  `tests/test_character_export_again_blender.py` (synthetic).
- Old export of a ship (WOR-4575): the same queue, with `entity export-again` (it reads `.export_stamp.json`; a ship with no
  stamp keeps the message). `character/ship_again.py` has what stays: place, paint, wear, light state, changed lamps,
  animations, glow, decal offsets, hidden parts and collections. New state that the user can change on a ship must go into
  `ShipSwap`. Not kept, and in the message: materials, ray visibility and custom properties that the user gave to a part, and
  parts moved, showed or deleted by hand (a newer exporter hides parts that an old one showed). In the ship's own
  `scene.blend` the new file opens and takes the work of the user (`character/ship_reopen.py`): no undo back, the old
  session is in `scene.before_export.blend`.
  A new character or ship goes beside the old one in each scene and each collection that has it (`scene_import.link_in_place_of`).
  A save does not write the changed pixels of a picture, so with one that is not saved the swap waits for the button.
  In another file an append longer than `SHORT_SECONDS` waits for the button Export Again. Test:
  `tests/test_ship_export_again_blender.py` (synthetic).
