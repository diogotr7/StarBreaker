# Testing and headless probes

Lessons for the test suite, headless Blender probes and UI screenshots. Moved from `blender_addon/AGENTS.md` (WOR-2068); paths are relative to `blender_addon/` unless they start with `../`.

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
- A probe that renders from `--factory-startup` must delete the default cube first: it hides the object.
- `tests/hair_mip_coverage_blender_probe.py` (WOR-2664) imports a character export and measures the
  hair cover on the top of the head from `reference/in-game/Me/cams/me_1.json` (in the
  workspace root next to `StarBreaker/`, not in the repo); usage is in its docstring. It
  needs an export with the WOR-2671 crown fix (0.593; older exports give 0.494 and fail). Do not put a script named after a stdlib module (`inspect.py`, `types.py`) in the
  working directory of a Blender run: it shadows the module and imports fail.
- `tests/test_view_exposure_blender.py` (`view_exposure_blender_probe.py`) runs the Auto Exposure
  operator headless; `SB_VIEW_EXPOSURE_PROBE_BLEND` + `SB_VIEW_EXPOSURE_PROBE_CAMERAS` (camera files,
  `os.pathsep`-separated) run it on an imported ship. An EXR from `save_render` is linear: view
  exposure and view transform do not reach it.
- A probe that registered the add-on and then reopens a file must `unregister()` first: `open_mainfile`
  in a running script keeps the classes, so a second `register()` fails (`translated_hair_lobes_blender_probe.py`).
- `tests/test_projected_decal_blender.py` (`projected_decal_blender_probe.py`) runs headless Blender when
  `BLENDER_BIN` names it; aim a 1-pixel probe at a face centre of a flat-shaded mesh, or it straddles faces.
- A test that reads a node value from a tiny Cycles render must set `scene.cycles.use_denoising = False`
  and fill the view with the plane: the denoiser changes the values of a flat 4x4 image.
- `tests/test_translated_export.py` does the check of `test_translated_blender.py` with the graphs of a
  real export. It runs only when `STARBREAKER_SHADER_GRAPH_EXPORT` names the root of an export made
  by the CLI or app, which always write graphs (game data: never in the repository). `translated_export_probe.py` takes
  variant keys after the result path, to run a part of the graphs.
- The numerical export probe uses a partial importer: call the translated builder
  directly and record refusals. Entering a legacy builder crashes before its report.
  View inputs have distinct meanings; sample pixel dither rather than supplying camera distance.
- A ray cast at a hangar wall often hits a decal (`starbreaker_template_key` `decal_stencil`,
  a thin overlay), not the wall: cast again past it (WOR-1355). The template is set by the refresh.
- A hangar export is in bind pose: the ship lift is 104 m down its shaft under closed doors. Snap
  each `<owner>__door_open` clip to `snap_last` for the game's delivered state; that also opens the
  roof doors (WOR-1489, `build_hangar_rig.set_open_pose`).
- Pillow cannot open Blender 5.3's PNG (its `cICP` chunk); read the EXR or open the PNG in Blender.

- `bpy.app.timers` never fire in `blender -b`: a probe of a timer-driven operator calls the
  timer function itself (`tests/character_cli_blender_probe.py`, `character.operators._tick`).
- Xvfb is not on PATH here: it is extracted at `~/.cache/xvfb/root/usr/bin/Xvfb`. Start it with
  `LD_LIBRARY_PATH=~/.cache/xvfb/root/usr/lib/x86_64-linux-gnu Xvfb :97 -screen 0 1600x900x24 -xkbdir /usr/share/X11/xkb &`,
  then run Blender with `DISPLAY=:97 XDG_RUNTIME_DIR= WAYLAND_DISPLAY=` (else the snap picks Wayland and exits).
  Stop it with `pkill -f "Xvfb :97"` as its own command (never in the chain that needs the result).
- If Xvfb crashes in `libEGL_nvidia.so` during startup, give the Xvfb process
  `__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json`
  and `LIBGL_ALWAYS_SOFTWARE=1` (WOR-2633).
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
- `blender -b`: `ed.undo` polls False until the stack has two steps; push one after the change.
  A registered `GizmoGroup` is not an attribute of `bpy.types`.
- LIVE smoke targets must match shader family and material identity as well as name.
  A HUD name substring can select an RTT UIPlane while a legacy DisplayScreen record has no faces.
- Load-post material load timing (WOR-2436): `scripts/load_materials_responsiveness_probe.py`
  needs a window (private Xvfb, `--gpu-backend vulkan` so it draws on the GPU, not llvmpipe).
  Compare `cpu_seconds`, not wall time: other jobs make wall time noisy. Each event-loop pass
  after material changes rebuilds the full depsgraph (0.2-0.5 s on a 3600-object ship), so a
  smaller batch budget (`runtime/step_budget.py`) costs more total time. Material names carry a
  per-run `#hash`: strip it before you compare slots. Esc needs `--enable-event-simulate`.
- Paint timing (WOR-2490): the same probe with `SB_PROBE_PAINT=<palette id>` waits for the load,
  then times `starbreaker.apply_paint` (`batches`, `long_gaps`, `depsgraph_seconds` locate a
  freeze). For the "before" side, point `SB_ADDON_DIR` at `git archive <base> blender_addon`.
  A paint step is one object: one large relief-POM host (Aurora Mk2 `geo_nose`, 63 slots) is a
  4-9 s step that no budget splits. Wall time on the shared machine varies by +-20 %: run
  before/after pairs 3 times in alternating order and compare means.
- A render proof needs an export made with `--shader-graphs`: without it every translated material
  is "missing data" and the ship renders flat magenta (WOR-2494). `scripts/skybox_export_button_probe.py`
  runs a modal CLI operator in a window and records the progress texts and the longest UI gap.
  With no shell `&`, start Xvfb from a small Python `subprocess.Popen` wrapper and terminate it by PID.
- Ready-file check (WOR-3212): `scripts/ready_file_check.py <a.blend> <b.blend>` says if two saved
  files hold the same materials and package passes (exit 0 same, 1 not, 2 not checked).
  Numbering of faces and edges, and the random palette scopes, are not a difference.
  Nor is the number of equal copies of a material: measure open time and block counts apart.
  Vertex groups go by name: a lost or changed weight is a difference, their order is not.
  `--require probes,fog` also fails a file that has none of a feature (the report prints the counts).
  Run it through `aqua-slot run blender`. More pairs in one call: `<a1> <b1> <a2> <b2>`. With `--cache <folder>`
  a file that was read before is not opened again, and `--slot "<command> --"` asks the queue for one turn
  only when a file must be opened (WOR-4008). On the shared machine use `ready-check`, which sets both. `tests/test_ready_file_check_blender.py` proves that it
  catches each fault; a new kind of saved state needs a fault there and a row in `EXPECTED`.
- Old way against new way in one command (WOR-4017): `scripts/fleet_compare.py <folder> --commit <sha> --ships <A,B>`
  exports each ship both ways, lets the add-on finish them, changes to two test paints and back, compares with
  fresh exports, and prints a table. A name with `.socpak` in it is a room (WOR-4008). A stopped run goes on
  where it was. Use it before you write a proof script. For Blender 5.3 give another `<folder>` and `--blender`.
- Paint table test file (WOR-3618): `scripts/paint_table_from_addon.py -- <finished.blend> <out.blend>
  [paint id ...]` writes the table of `runtime/paint_table.py` from the add-on's own materials.
  `tests/paint_table_blender_probe.py` is a unittest that runs inside Blender. Refresh a source file that an
  older add-on saved first: the first build changes its shared groups and unlinks every copied material.
- Test set of the ready-file check (WOR-3339): `scripts/ready_file_test_set.py` makes the reference
  files again and checks them, in one command. Run it after a change to the exporter or the add-on
  (from the repo root; `Me.chf`, a saved character, must be in the folder):
  `run-job --detach --issue WOR-N --slot blender -- uv run python blender_addon/scripts/ready_file_test_set.py <ships>/ready_file_test_set --export <starbreaker> --blender <blender>`.
  Its scenes: AEGS Avenger Titan (rooms, projected decals, and a skybox from `--world`), ARGO MPUV
  (POM, probe, fog, light linking, instance glow), ORIG 125a (holo, POM, transparent), ANVL Valkyrie and the room
  `surf_base_tns_001` (projected decals that the exporter makes; in the Avenger the add-on makes them),
  a character (skin). A scene that does not show its feature fails. All are in Game match only.
  The Avenger fails for three missing lamp images until the exporter has the fix for WOR-3245.
- Node data for the Rust material writer (WOR-3335): `tests/test_node_data_blender.py` fails when
  `crates/starbreaker-nodes/data/` is not what the add-on makes now. After a change to a fixed group
  (`SB To Principled *`, NoDraw, the wrappers, `SB_MissingData`, ...) or a new node type, run
  `scripts/dump_node_data.py` again and commit the files. It needs Blender 5.1 (`BLENDER_5_1_BIN`) and
  is skipped without it, so a green suite with that skip does not prove the files are current.
