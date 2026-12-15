# Shader compare tools (WOR-1321)

Tools for plan WOR-1317 (compare translated shaders to the game): find the
game camera of a screenshot, then compare the game's colours with a Blender
render from that camera.

| Need | Command |
| --- | --- |
| Camera of a screenshot (shots 1-3) | `blender -b <scene.blend> --python-exit-code 1 --python scripts/shader_compare/blender_solve.py -- --image shot.png --out camera.json [--init rough.json] [--overlay overlay.png] [--hide-collection "ShaderCompare Hangar"] [--max-steps 3]` |
| Colour compare, aligned (shots 1-3) | `uv run python scripts/shader_compare/compare.py game.png blender.png --out DIR --patches patches.json [--mask-game M.png]` |
| Colour compare, close-up (shot 4) | `uv run python scripts/shader_compare/compare.py game.png blender.png --out DIR --mode patches --patches patches.json` |
| Side by side (shot 5, POM) | `uv run python scripts/shader_compare/compare.py game.png blender.png --out DIR --mode side` |
| Proof on Blender renders | `bash scripts/shader_compare/proof.sh "<export>/Packages/<ship>/scene.blend" <out_dir>` (about 10 min for 9 cases) |
| Unit tests | `uv run python -m unittest discover -s scripts/shader_compare/tests -t .` (`test_glass_passes_blender` runs headless Blender; skips without it) |

Blender: use `$BLENDER_BIN`, `blender` on `PATH` or `/snap/bin/blender`. A snap
Blender has its own `/tmp`, so keep image and output paths under `$HOME`.

## Camera solve

The ship's geometry gives the known points; no hand-picked points.

1. Blender renders the ship's world position and face normal per pixel (Cycles,
   1 sample) from the current camera. The visible outline and creases become
   world-space edge points. The render handles visibility, so the hidden
   interior never counts.
   The passes see through what the game draws blended: the shader families
   GlassPBR, Hologram, HologramCIG and Shield_Holo, and any material with an
   authored `Opacity` below 1 (`blender_scene.see_through`; it reads what the
   add-on stores on a refreshed material). Their faces become transparent in
   the passes, so a canopy's mesh edges never become edge points. Before this,
   on Hyun 6 (through the canopy) the glass pulled the solve 0.9 m off the
   centre line with 9-16 degrees of roll (WOR-1555, WOR-1605). The scene's
   materials must be refreshed by the add-on; an unrefreshed material counts
   as opaque.
2. A camera's score is the mean distance (capped) from each projected point to
   the nearest edge of the screenshot (Canny-style edges).
3. First step: a sampled search around the rough start (cross-entropy
   method), because a ship has many edges and plain descent stops in a local
   minimum. Then Levenberg-Marquardt with smaller caps.
   The search score is two-way: it also adds the mean distance from each
   screenshot edge near the ship (within the search cap of the start camera's
   ship pixels) to the nearest projected point. With the one-way score alone, a
   camera that shrinks the ship onto its own busy inside (paint, panel lines)
   scored better than the true camera on a game screenshot (WOR-1328). The
   score alone does not show this; the overlay does.
4. Render again from the new camera and repeat.

Fitted: location, rotation, horizontal FOV. `--fix-fov` keeps the start FOV.

**The rough start.** `--init rough.json` (format below), else the .blend's
scene camera (place it by hand near the screenshot's view, with the game's
FOV). It must be within about 5 % of the distance, 3 degrees and 10 degrees
of FOV (the search spreads in `solve.search_camera`).
Further off, the solve ends in a wrong view, and the edge distance does not
show it. Shot 1 of WOR-1426 had both errors:
- Height: a start at eye height (1.7 m, 17° up), for a shot taken from about
  12 m, ended low and close at 2.25 px.
- Side: a ship that is close to mirror-symmetric fits from the wrong side
  too. The start at the right height but on the wrong side ended at 2.18 px,
  and the right side at 2.00 px. The overlay looked right both times, because
  the outline is nearly the same. Only a render (or the position pass) from
  the solved camera shows which way round the ship is.
Start from a solved shot of the same session where there is one (turn it
about the ship). Before you trust a solve, compare a pass from the solved
camera with the screenshot for a part that is not symmetric.
The solve stops when a step moves the camera less than 1 px. If the steps run
out first, the JSON has `extra.solve.converged: false` and the log a warning:
run again from the written camera, or with `--max-steps N`.

**Camera JSON** (`camera.py`): Blender conventions. `location` (m),
`rotation_euler` (XYZ, radians), `fov_deg` (horizontal; sensor fit
horizontal), `width`, `height`. `vertical_fov_deg` is written for reading
only. Set the render camera from it with `blender_scene.use_camera`.

The overlay PNG shows the screenshot with the solved edge points in red: check
it by eye before trusting a solve on a game screenshot.

## Colour compare

- Colours are compared in linear light (sRGB decoded). A patch colour is the
  median of its kept pixels.
- **Ratios** (paint A / paint B, paint / grey wall, per channel and for
  luminance) are the main check: a light-level difference between the game
  and Blender cancels in a ratio. `ratio_error_pct` = Blender ratio / game
  ratio - 1.
- **Masks**: a PNG the size of its image, white = leave out (bike rider,
  HUD left-overs, reflections). `--exclude-bright 0.98` also leaves out
  clipped highlights.
- Output in `--out`: `side_by_side.png` (game left), `difference.png`
  (aligned mode; grey = left out), `report.json`, `report.md` (the table:
  patch, game colour, Blender colour, difference).

Patches file:

```json
{"patches": [{"name": "paint_a", "game": [x, y, w, h], "blender": [x, y, w, h]},
             {"name": "wall", "game": [x, y, w, h]}],
 "ratios": [["paint_a", "wall"]]}
```

In aligned mode `blender` may be left out (same rectangle).

## Proof (Blender renders, no game)

`proof.sh` renders the Clipper (or any export) from a known camera per shot
view (front 3/4, rear 3/4, side) and true FOV 60, 70, 80, with a floor, a back
wall and a sun so the image has shadow and wall edges that are not ship. The
solve starts 3 % of the distance away, turned 2 degrees, at FOV 70. Pass: mean
pixel shift of 2000 ship vertices at most 1.5 px at 1280x720, FOV within 1.5
degrees or an FOV error that alone moves the vertices at most 0.6 px (the
side view cannot see the FOV: about 0.12 px per degree) (the measured noise
floor of the edge fit is 0.6-1.2 px; see `proof.py`). Then the compare tool must report zero difference between two renders
of the same scene. `report.json` keeps the numbers per case.

Render rule (WOR-1317, WOR-1986): `blender_scene.render_image` denoises on the
GPU (OpenImageDenoise), takes 64 samples by default and refuses more than 256.
The position and normal passes are data, not pictures: they stay at 1 sample
without denoise.

## Limits

- The proof's screenshots are Cycles renders of the same geometry. A game
  screenshot has different shading and more clutter; check the overlay.
  The real-shot check: Clipper shot 1 (`ships/wor1325_clipper1/shot1_1920.png`,
  workspace tree) from rough starts at FOV 90 and 114 gives the same camera
  (0.2 px apart, FOV 88.6-88.7).
- Workbench renders of an export .blend came out empty in headless Blender
  5.3 (cause not found), so the proof and the passes use Cycles.
- Close-ups (shots 4-5) are not solved (plan revision 6).
