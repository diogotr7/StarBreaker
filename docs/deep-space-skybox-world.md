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
