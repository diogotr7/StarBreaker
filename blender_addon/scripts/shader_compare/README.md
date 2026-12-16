# Shader compare: the light-only hangar scene

Tools for comparing a ship's Blender render with in-game screenshots taken in the
New Babbage hangar (plan: WOR-1317). The full hangar does not fit in 12 GB of VRAM,
so the scene keeps only the hangar's lights and a floor, four walls and a ceiling
with the hangar's own materials.

Needs `docs/game-tone-map-and-exposure.md` from WOR-1319 (merge WOR-1319 first) and
the camera solve of WOR-1321 (`scripts/shader_compare/`).

Run each step in its own headless Blender (`blender -b --factory-startup`). With a
snap Blender, set `TMPDIR` to a folder under your home.

1. **Rig** (once per hangar export):

   ```bash
   blender -b --factory-startup "<root>/Packages/hangar xltop 001 newbab_LOD0_TEX0/scene.blend" \
     --python blender_addon/scripts/shader_compare/build_hangar_rig.py -- \
     newbab_rig.blend --probe 0,0,-60 --report newbab_rig.json
   ```

   `--probe` is one point inside the hangar, in the hangar's own space. For New
   Babbage `0,0,-60` is mid-air above the pad (the roof is at z = 0, the floor at
   about z = -112). The floor, walls, ceiling and texture scale come from rays cast
   from it; the report lists what was found. Each wall is 16 horizontal bands, one ray
   each, so it keeps its setbacks and overhangs (with step faces between bands). A ray
   that hits a decal is cast again past it (WOR-1355).

   The floor is cast with each animated entity at the last frame of its `door_open`
   clip (a clip id `<owner>__door_open`; WOR-1489): the ship lift up and its shaft doors
   open, the state of every game shot of a delivered ship. So the floor plane takes the
   lift top's material (in New Babbage `landing_surface_b`, with its palette, textures
   and relief); the lift mesh is not in the rig. The walls and the ceiling are cast in
   the export's pose, because `door_open` also opens the roof doors, which are shut in
   the game shots. The report lists the posed clips (`open_clips`).

2. **Ship scene** (once per ship and paint):

   ```bash
   blender -b --factory-startup "<root>/Packages/<ship>_LOD0_TEX0/scene.blend" \
     --python blender_addon/scripts/shader_compare/build_ship_scene.py -- \
     newbab_rig.blend <ship>_compare.blend [--yaw-deg 0] [--pitch-deg 0] [--roll-deg 0] [--offset-m X,Y] \
     [--paint <palette id>] [--pose <animation>[:snap_first|snap_last]] \
     [--layer <clip>[:snap_first|snap_last]]
   ```

   The script sets the scene's lighting mode to Game match (WOR-1897) before the material
   refresh: baked probe fill, shadows from `shadow_casting`, area lamps linked to their room.
   The add-on default, Realistic, turns those off. `render_shots.py` stops on a scene whose
   packages were built in Realistic and records the mode in `render_report.json`.
   A fix found here that is an engine shortcut, not a real rule, goes in Game match only;
   Realistic keeps the real version (rule: `blender_addon/AGENTS.md`, "Lighting mode").
   `--paint` applies one of the package's paints (`paints.json`) after the authored
   materials, the way the add-on's paint switch does: the exterior only, with the
   paint's own material sidecar. The interior keeps its authored palette (WOR-1337).
   `--pose` snaps the ship to the first or last frame (default: last) of one animation,
   a clip or fragment name from the add-on's animation list, before the ship is grounded
   (WOR-1369). Without it the ship keeps its skeleton's bind pose. A clip's end state is not
   always the landed state of the game shots: check the pose against them. The Clipper's
   game shots (WOR-1505) have the gear down and the wings flat, which is its bind pose, so
   build it without `--pose`; `--pose landing_gear_deploy` folds the wings up, which no game
   shot shows. The report and `sc_ship_placement` record the pose.
   `--pose <fragment>/<frag tag>` (`Landing_Gear/Deploy`) plays a Mannequin fragment the
   way the engine does: in each scope the option of that scope's tags, stacked by layer
   (WOR-1407). A ship with a body-side clip per gear (the Hyun) needs it, or those gears
   stay folded. It needs a package exported with the fragments' `scope_defs` (WOR-1409).
   `--layer <clip>[:snap_first|snap_last]` snaps one more clip on top of `--pose`: its
   bones win the ones it shares with the pose, as a higher engine layer does. It is for a
   clip the game plays outside Mannequin while landed. The Hyun's `Cargobay_State`
   (interaction states of `EntityClassDefinition.GAMA_Hyun`) goes to
   `Cargobay_LandingOverride_*` while the gear is deployed and plays `cargo_deploy` to its
   end (`SEQ_CargoDeploy*`, layer 17): the cargo column with the mining pods stands under
   the body in every game shot. Build the Hyun with
   `--pose Landing_Gear/Deploy --layer cargo_deploy` (WOR-1684). The export does not carry
   that state link yet.
   `--pitch-deg` / `--roll-deg` give the ship its landed attitude (Euler XYZ in the
   ship's frame), `--yaw-deg` turns it about +Z; then its lowest vertex stands on the
   floor (z = 0). The landed attitude is game data, `landingRotationOffset` x / y of the
   vehicle's `VehicleComponentParams` (MCP `datacore_query <ship>
   Components[VehicleComponentParams].landingRotationOffset`). Most ships land at 0; the
   GAMA Hyun lands at x = 73.2 and stands on both ends of its hull (WOR-1385). The export
   does not carry it yet, so give it here. The rig's origin is the ship's data spot, the
   centre of the hangar's landing area (New Babbage: `LandingArea_ShipElevator_HangarXLTop`,
   on the lift pad at the probe's x, y). A game shot can show a delivered ship turned and moved
   off it (Clipper shot 1: 8.37 degrees, `--offset-m -1.45,-0.03`; WOR-1663): give the measured
   placement with `--yaw-deg` (about the rig origin) and `--offset-m` (metres on the floor, after
   the turn). Measure it from the hangar in the shot, never guess it. The saved `.blend` is the
   one space of the compare: the cameras are in its world space.

3. **Cameras**: run the camera solve (WOR-1321, `scripts/shader_compare/blender_solve.py`)
   on `<ship>_compare.blend`, one screenshot at a time. It writes one camera file per
   shot (format: `camera_spec.py`). Name each file after the shot (`1.json`, ...).
   If you rebuild the scene, use the same `--pitch-deg`/`--roll-deg`/`--yaw-deg`/`--offset-m`, or solve again
   (the scene keeps it in `sc_ship_placement`).

4. **Render** (each shot: linear `<name>.exr`, its noisy pass `<name>.noisy.exr`,
   `<name>.png` with the game's tone map, and the GPU memory):

   ```bash
   blender -b --factory-startup <ship>_compare.blend \
     --python blender_addon/scripts/shader_compare/render_shots.py -- \
     renders/ --camera 1.json [--camera 2.json ...] [--samples 64] [--device cpu] [--exposure auto] [--toe 0.0]
   ```

   The PNG is the game's SDR output of the EXR (`game_tonemap.py`, from
   `docs/game-tone-map-and-exposure.md`): `ToSRGB(HuePreservingShoulder(c * exposure))`.
   `--exposure auto` (the default) meters each shot the way the engine does
   (the add-on's `starbreaker_addon/runtime/auto_exposure.py`: a solid-angle weighted 256-bucket log-luminance histogram,
   exposed to middle grey 0.18) and records the metering in the report. The engine's
   CPU constants for it are not in the data; the neutral values taken are registered
   in the doc. A number gives a fixed exposure instead.

   Render rule (WOR-1317, WOR-1986): denoise is always on, OpenImageDenoise on the GPU.
   `--samples` is 64 by default; more than 256 stops the script. Noise left at 256 is a
   scene or light-sampling fault: find it, do not raise samples. The report records
   `samples`, `denoiser` and `denoiser_gpu`.

   Scores read the noisy pass (WOR-1991): `<name>.noisy.exr` is the Noisy Image pass,
   the denoiser's input, written by a compositor File Output node during the same render
   (no extra render time). The denoiser can remove light that arrives as a few bright
   samples from a rarely-sampled lamp (Hyun cockpit ceiling: noisy 1.36 of the game,
   denoised 0.20), so `<name>.exr` is the picture and compare scores use `noisy_exr`.

   `render_report.json` has `gpu_idle_mib` (other programs, before the render)
   and `gpu_peak_mib` for each shot. The scene's own use is the peak minus the
   first shot's idle value.

   Agents: run one shot with `render-shot` (CLI and MCP server,
   `~/paperclip-holding/bin/render-shot.md`, WOR-2073). It runs this script in the
   `aqua-slot` Blender queue, writes to `ships/wor<N>/render-shot/`, keeps the Blender log
   on disk and prints a few lines. Two options of this script serve it:
   `--lighting-mode GAME_MATCH|REALISTIC` switches the scene to that mode first (the add-on's
   Lighting setting: the probe and area light passes run again), then checks it; without it
   the scene must be in Game match, as before. `--engine workbench` renders only
   `<name>.png` with the Workbench engine, for layout checks (no EXR, exposure or mode).
   A scene built before WOR-2042 (its rig carries the hangar's package root, with no export
   root) cannot switch mode: build it again.

5. **Exposure fit** (bpy-free, WOR-1452): `game_meter.py shot.png --fov F` gives the EV
   compensation a game frame implies. `exposure_fit.py shots.json [--exr]` takes the
   render reports, cameras and game frames of several shots. It fits the engine's
   `CalculateEVCompensation` (one line) and a constant exposure, checks each fit
   leave-one-out, and with `--exr` prints the render/game median ratios at each fit's
   exposure, measured on each shot's noisy pass (a report without `noisy_exr` stops it) (`uv run --with openexr`). Results: `docs/game-tone-map-and-exposure.md`.

6. **Interior shots** (WOR-1586): `open_doors.py -- <out.blend>` on a compare scene snaps every
   `SCItemDoor` `__door_open` clip to its last frame (`build_hangar_rig.set_open_pose`) and saves
   the doors-open copy. Render the shots taken inside the ship from that copy.

7. **Relief check** (WOR-1582, WOR-1586): `relief_probe.py -- <out.json>` on a compare scene
   counts relief POM faces by the material each object slot draws: on its host clone, on the
   overlay, or on a plain host (relief lost, the face renders flat). The plain-host count must be 0.

## Known limits

- Only light objects light the scene. Glowing surfaces of the hangar (light
  panels) are not in the rig, and there is no bounce light from hangar geometry
  other than the six planes.
- Bloom (on in the game) is not applied.
- The ship stands on its lowest vertex in the chosen pose (`--pose`, else the bind pose). A collection
  instance (an Empty) under the ship root is not counted.
- Opening a package `scene.blend` keeps the bind pose; the add-on does not choose a
  start state (WOR-1369). The export does not say which animation end is the
  ship's resting state: the landing gear's start state is the vehicle's runtime state in
  the game, not a field in `scene.json`, and choosing it by a clip name such as `deploy`
  would be a name-matched rule. Choose the pose with `--pose`, or with the add-on's
  animation panel.
