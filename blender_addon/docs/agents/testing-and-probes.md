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
- Headless validation (`blender -b --factory-startup --python x.py`): the passes after a load
  are timer-driven and never run. `sys.path.insert(0, blender_addon)`,
  `bpy.ops.wm.open_mainfile(<package>/scene.blend)`, *then* `starbreaker_addon.register()`
  (opening a file drops it), then `package_passes.complete_package(bpy.context, root)`.
- Select package roots with `starbreaker_package_root` (`PROP_PACKAGE_ROOT`),
  not `starbreaker_scene_path`, which is also present on mesh/instance objects.
- Headless probes: use `--python-exit-code 1` to fail on Python assertions;
  inspect `obj.material_slots` to include object-linked material overrides.
- Run the stub suite with `PYTHONUTF8=1` on Windows (fixtures are UTF-8).
- The `tests/test_*_blender.py` modules run headless Blender when `BLENDER_BIN` names it. Clear `__pycache__` after
  an edit made in the same second as a test run: Python keeps the old bytecode. A snap Blender has
  its own `/tmp`: set `TMPDIR` to a folder under your home, or the probe finds no file.
- A probe that renders from `--factory-startup` must delete the default cube first: it hides the object.
- Do not put a script named after a stdlib module (`inspect.py`, `types.py`) in the
  working directory of a Blender run: it shadows the module and imports fail.
- `tests/test_view_exposure_blender.py` (`view_exposure_blender_probe.py`) runs the Auto Exposure
  operator headless; `SB_VIEW_EXPOSURE_PROBE_BLEND` + `SB_VIEW_EXPOSURE_PROBE_CAMERAS` (camera files,
  `os.pathsep`-separated) run it on an imported ship. An EXR from `save_render` is linear: view
  exposure and view transform do not reach it.
- A probe that registered the add-on and then reopens a file must `unregister()` first: `open_mainfile`
  in a running script keeps the classes, so a second `register()` fails.
- Aim a 1-pixel probe at a face centre of a flat-shaded mesh, or it straddles faces.
- A test that reads a node value from a tiny Cycles render must set `scene.cycles.use_denoising = False`
  and fill the view with the plane: the denoiser changes the values of a flat 4x4 image.
- A ray cast at a hangar wall often hits a decal (`starbreaker_template_key` `decal_stencil`,
  a thin overlay), not the wall: cast again past it (WOR-1355).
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
- A Blender window in Xvfb still draws on the real GPU, the one of the user's desktop. Never run two at a time, also not in
  two `aqua-slot` places, and check the free VRAM first: two Marauders at once ended with `VK_ERROR_DEVICE_LOST` in
  both, a thread that hangs in the driver, and a dead desktop (WOR-4563).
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
- `scripts/skybox_export_button_probe.py` runs a modal CLI operator in a window and records the progress texts and the
  longest UI gap. With no shell `&`, start Xvfb from a small Python `subprocess.Popen` wrapper and terminate it by PID.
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
  exports each ship both ways, changes to two test paints and back, compares with
  fresh exports, and prints a table. The old way needs the material builder: for a commit without it the script takes the
  add-on of the tag `last-material-builder`. A name with `.socpak` in it is a room (WOR-4008). A stopped run goes on
  where it was. Use it before you write a proof script. For Blender 5.3 give another `<folder>` and `--blender`.
- `tests/paint_table_blender_probe.py` (the paint table) is a unittest that runs inside Blender.
- Test set of the ready-file check (WOR-3339): `scripts/ready_file_test_set.py` makes the reference
  files again and checks them, in one command. Run it after a change to the exporter or the add-on
  (from the repo root; `Me.chf`, a saved character, must be in the folder):
  `run-job --detach --issue WOR-N --slot blender -- uv run python blender_addon/scripts/ready_file_test_set.py <ships>/ready_file_test_set --export <starbreaker> --blender <blender>`.
  Its scenes: AEGS Avenger Titan (rooms, projected decals, and a skybox from `--world`), ARGO MPUV
  (POM, probe, fog, light linking, instance glow), ORIG 125a (holo, POM, transparent), ANVL Valkyrie and the room
  `surf_base_tns_001` (projected decals),
  a character (skin). A scene that does not show its feature fails. All are in Game match only.
  The Avenger fails for three missing lamp images until the exporter has the fix for WOR-3245.
- The node data of the Rust material writer (`../crates/starbreaker-nodes/data/`) was recorded with the add-on of the tag
  `last-material-builder` in Blender 5.1: see the `README.md` there.
