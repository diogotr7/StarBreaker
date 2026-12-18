# Deep-space world: the system skybox from data (WOR-1851)

Follow-up of WOR-1847 (`docs/engine-light-ambient-exposure-rule.md`, "Deep space:
the system nebula is the only ambient (WOR-1847)"). That section showed that in deep
space the only ambient light is the system skybox nebula, at
`L = 400 · Glow² · Opacity · texel_linear · texel.a`. This file pins down the
geometry: which world direction each face covers, and how each face's UVs run. It
also checks them per pixel against the game.

Data: LIVE 4.10.201. Game evidence: the four WOR-1821 HDR captures
(`reference/in-game/{Clipper,Hyun}/space/rdc_{ext_front34,ext_panel_close}/`).
Scripts: `ships/wor1851/tools/` (`glb.py` box faces, `fituv.py`, `ale.py` brush
placement, `match.py` per-pixel match, `bake_vis.py` side-by-side and equirect bake).

## The chain, from data

1. **System container to skybox OC.** `ObjectContainers/PU/system/pyro/pyrosystem.socpak`,
   `pyrosystem.xml`, child `pyroskybox.socpak`: `pos="0,0,0"`
   `rot="0.67706823,0,0,0.73592025"`. `rot` is `w,x,y,z` (the default is `1,0,0,0`;
   `socpak/room_volume.rs::parse_quat_wxyz`), so the OC is rotated **94.77° about
   world +Z**.
2. **OC to brush.** `pyroskybox.ale` holds one brush,
   `objects/space/2d/skybox/gasfield/pu_spacescape_box.cgf` with material
   `objects/space/2d/skybox/pyro/pyro_system_gas`. Its 3×4 matrix (doubles) is
   `990000 · I`, translation 0, so the brush adds no rotation. The same `.ale` holds
   a `Starfield` entity (`Materials/starfield/pu/pu_starfield_pyro`).
3. **Brush mesh.** One node, six subsets, one per sub-material ID. The mesh is a
   bulged ("spherified") cube, about 65×65 vertices per face. Face directions are in
   box-local CryEngine axes (Z up):

   | sub-material (ID) | face texture | box face |
   |---|---|---|
   | right (0) | `pyro_sys_neb_right` | −Y |
   | left (1)  | `pyro_sys_neb_left`  | +Y |
   | front (2) | `pyro_sys_neb_front` | +X |
   | back (3)  | `pyro_sys_neb_back`  | −X |
   | down (4)  | `pyro_sys_neb_bot`   | −Z |
   | up (5)    | `pyro_sys_neb_up`    | +Z |

   The names come from the skybox author, not from the SC axes ("front" is +X). Take
   the mapping from the mesh, never from the names.
4. **UVs.** UVs are 0..1 per face with (0,0) at the top-left of the texture. To first
   order (fit against the gnomonic coordinate `s = a/|axis|`, rms 0.019):
   right `u = .5 + .54 z, v = .5 − .54 x`; left `u = .5 − .54 z, v = .5 − .54 x`;
   front `u = .5 − .54 y, v = .5 − .54 z`; back `u = .5 − .54 y, v = .5 + .54 z`;
   down `u = .5 − .54 y, v = .5 − .54 x`; up `u = .5 + .54 y, v = .5 − .54 x`.
   The slope is not 0.5 and the fit is not exact: the bulge makes UV non-linear in
   direction. So an exporter must use the mesh UVs (ray to triangle, barycentric),
   not a cube-map formula.

## Check against the game, per pixel

Every background pixel of the tone-map input EXR (pre-exposure scene light,
WOR-1818), excluding the ship (WOR-1845 render mask, dilated 4 px) and the RenderDoc
overlay, was compared with a prediction. The view direction comes from
`ShadingParams.PixelToWorldData` (`d = px · row0 + py · row1 + row2`). That direction
is rotated into the box frame, the face texel is looked up through the mesh UVs, and
`L = 0.024 · texel_linear · texel.a`. The comparison uses medians over 16×16 blocks
(to remove the stars).

| capture | log-corr, data mapping | best alternative¹ | game = a · pred + c |
|---|---|---|---|
| Clipper ext_front34     | 0.939 | 0.271 | a 0.999, c 4.0e-5 |
| Clipper ext_panel_close | 0.762 | 0.302 | a 1.021, c 3.5e-5 |
| Hyun ext_front34        | 0.964 | 0.207 | a 0.997, c 4.1e-5 |
| Hyun ext_panel_close    | 0.878 | 0.088 | a 1.014, c 3.5e-5 |

¹ Alternatives tried: no OC rotation, the opposite Z rotation, the quaternion read
as `x,y,z,w` (85° about X), and the data mapping with V flipped. All score ≤ 0.30.
(`a`, `c` are a line through the octile medians.)

- **Mapping confirmed**: the OC rotation, face assignment and UV orientation above
  reproduce the game's nebula structure across the frame
  (`ships/wor1851/clipper_front34_game_vs_skybox.png`, log scale 1e-5..1e-3, game
  left, data right).
- **Strength confirmed, with no hand scale**: the slope is 1.00-1.02 on all four
  captures.
- **Open: a floor of ~4e-5**, nearly independent of direction (the game/prediction
  ratio goes 1.47 → 1.07 from the darkest to the brightest quartile, which is an
  added term, not a scale). That is about 12% of the mean nebula (3.3e-4). The likely
  source is the `Starfield` entity of the same OC (procedural `Starfield` shader:
  star masks, `MaskColor*` 9.1e-4, density gradients), not modelled here. It is not
  included in the world below. Do not add it as a constant until it is derived from
  the Starfield shader.

## Equirect bake (prototype)

`ships/wor1851/pyro_skybox_equirect_radiance.exr` (2048×1024, linear radiance in
scene units, already × `400 · Glow² · Opacity · alpha`) is the six faces
resampled into the SC world frame (x right, y forward, z up = the StarBreaker export
frame), with `phi = π − 2π u`, `theta = π v` from +Z. Its solid-angle mean luminance
is 3.30e-4. This is the convention of Blender's Environment Texture as far as is
known. It must be verified by a render in Blender before it is used.

The exporter now writes this world (`scene.json` `world`, contract "Skybox world";
`entity export --world <skybox socpak>`), so the prototype is superseded.

## Deep-space compare with the exported world (WOR-1851 items 3-4)

Setup: Clipper and Hyun exported with `--shader-graphs --world
ObjectContainers/PU/system/pyro/pyroskybox.socpak`, space scenes from
`build_ship_scene.py` (Game match), rendered with `ships/wor1851/tools/space_render.py`
(the WOR-1845 script; the world is the add-on's `apply_package_world`, turned by the
inverse of the ship root's rotation, here identity because the spawned ship is unrotated).
Cycles 128 spp, 1280×720. Baseline: the same scene with the black world
(`SB_BLACK_WORLD=1`). Game: the HDR tone-map input of the WOR-1821 / WOR-1855 /
WOR-1860 RenderDoc captures (scene light before exposure and LUT). Metric: ship pixels,
render/game; the banded table uses 8×8 blocks of ship pixels without emission
(`ships/wor1851/tools/shadow_side.py`).

Sun-lit poses (whole-ship median ratio; must stay 0.96-1.15):

| pose | sky world | black world | WOR-1845 |
|---|---|---|---|
| Clipper ext_front34 | 1.10 | 1.10 | 1.10 |
| Clipper ext_panel_close | 0.95 | 0.95 | 0.96 |
| Hyun ext_front34 | 0.99 | 0.99 | 0.99 |
| Hyun ext_panel_close | 1.16 | 1.16 | 1.15 |

The world does not move the sun-lit poses (sky = black to two decimals). The 0.01
steps from WOR-1845 are there with the black world too: newer export, not the world.

Shadow side and cockpit, render/game by game-brightness band (n = 8×8 blocks):

| pose | game band | n | game | sky world | black world | sky − black |
|---|---|---|---|---|---|---|
| Hyun ext_shadow_left | ≤1e-4 | 1882 | 2.4e-5 | **1.20** | 0.27 | 1.8e-5 |
| Hyun ext_shadow_left | 1e-4..1e-3 | 590 | 1.6-5.2e-4 | 0.26-0.27 | 0.05-0.24 | 1.2-1.8e-5 |
| Clipper ext_shadow_left | ≤1e-4 | 600 | 1.7e-5 | 2.24 | 1.61 | 7.9e-6 |
| Clipper ext_shadow_left | 1e-4..1e-3 | 153 | 1.8-5.4e-4 | 0.44-0.71 | 0.26-0.74 | 1.0-1.2e-5 |
| Hyun int_cockpit | 1e-4..3e-4 | 1375 | 2.1e-4 | **0.86** | 0.01 | 1.4e-4 |
| Hyun int_cockpit | 3e-4..1e-3 | 4017 | 5.7e-4 | **0.73** | 0.01 | 2.9e-4 |
| Hyun int_cockpit | 1e-3..1e-2 | 6287 | 2.3e-3 | 0.17 | 0.00 | 2.5e-4 |
| Clipper int_cockpit | 1e-4..1e-3 | 3020 | 2.5-4.4e-4 | 4.5 / 3.4 | 3.9 / 3.0 | 1.3-2.0e-4 |
| Clipper int_cockpit | 1e-3..1e-2 | 7828 | 2.2e-3 | 0.35 | 0.15 | 2.2e-4 |

Findings:

- **The nebula is the deep-space ambient, at the right strength.** On the Hyun (no
  exterior lamps, so the sky is the only light on its shadow side) the main shadow-side
  band goes from 0.27 (black world) to **1.20** of the game. In the Hyun cockpit, lit only
  by what comes through the canopy, the two bands that hold most dim pixels go from 0.01
  to **0.86 / 0.73**. No hand scale was used. The missing Starfield floor (~4e-5, about
  12% of the sky, see above) would add a little.
- **The Clipper shadow side was already over before the sky.** With the black world its
  dark band is 1.61 of the game: ship lamps on the exterior, not the sky. The sky adds
  7.9e-6 there (a third of the game value), which takes it to 2.24. The open part is the
  Clipper's exterior lamp light on its shadow side, not the world.
- **The Clipper cockpit is lamp-dominated**: the black world is already 3-4.5× the game
  in its dim bands. Same: an interior lamp question (WOR-1733 line), not the world.
- **Not explained by the sky**: the brighter bands (1e-3..1e-2) stay low on both ships
  (cockpits 0.17 / 0.35; Hyun shadow side 0.26 in 1e-4..1e-3). The sky adds a near-constant
  1-3e-4 inside and 1-2e-5 outside, so these pixels need another light. Candidates, not
  checked: the sun through the canopy (the Hyun cockpit's black-world render is 0.00 even in
  the 1e-2 band, where the game is sun-lit: the render's sun does not reach those
  surfaces), and the engine's runtime probe specular on glossy surfaces.
- **PNG route**: the PNG ratios on the shadow side stay 0.00-0.02 with the world. That is
  the grading LUT's black lift (WOR-1847), so judge these poses on HDR only.

## Every system sky from data (WOR-2446)

`starbreaker skybox export <export root>` finds the system skies in the P4k and
bakes each one into `Data/`, with the index `Data/skyboxes.json` (format: the
decomposed export contract, "System skybox index"). The rule: a Skybox OC that
places a brush and that the system container in the same directory places. On
LIVE this finds `nyx`, `pyro` and `stanton`.

- **Nyx** face textures are half-float RGBA DDS (`D3DFMT_A16B16G16R16F`). The
  material flags them sRGB, but a float format has no sRGB view, so the GPU
  reads them linearly. The bake does the same.
- **Stanton** is 69 brush records placing 6 layered translucent nebula cards
  (`stanton_nebula_*.cgf`, one material), not one closed box; the last record
  places no geometry. The bake alpha-blends the cards back to front, front
  faces only, as the DistanceNebula shader does (WOR-2462). Directions no card
  covers are black; the procedural starfield is not part of the bake.
- **Star** (WOR-2461): every index entry has `star`, the system's `SunLight`
  entity (found by its `SunLightComponentParams` component) with its system
  space position, linear colour and full parameters. The Pyro capture
  (`reference/in-game/*/space/star_light.txt`) matches its direction, bulb
  size and colour; see the contract for the intensity-curve note.
- **Blender** (WOR-2494): the Lighting settings button Export System Skies runs
  this command on the package's export folder with a progress bar. Choosing a
  system then sets the world and the Star Lamp colour and strength
  (`π · intensity1`) from the index.
