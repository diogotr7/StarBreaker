# Engine light, ambient and exposure rule (WOR-1327)

How Star Engine turns an authored light into surface brightness, where the
ambient light in a hangar or ship interior comes from, and what that means for
the Blender scene. Read from the LIVE shader cache (grammar cache `0x00b222be`)
with the StarBreaker MCP `shader_source` / `shader_search` tools, from the
`.soc` CryXML of the hangar and the Clipper, and from one Blender measurement.
Formulas are paraphrased; decoded shader source is game content and is not
committed. Companion note for the final image: `docs/game-tone-map-and-exposure.md`
(WOR-1319 branch).

**Where the code is (WOR-3924).** The exporter makes every lamp, fog and probe material. The add-on code that this
document names as a second maker (`create_light`, `importer/light_power.py` for the lamp parts,
`importer/environment_probe_nodes.py`) and its tests (`test_light_window_blender.py`) are at the tag
`last-material-builder`. The measurements stay valid.

## 1. Punctual lights (Omni, SoftOmni, Projector)

Sources: `ShadeLib` (`GetPhysicalLightAttenuation`, `GetLightForcedDistanceFade`,
`GetSpotAttenuation`, `DiffuseLambert`), `MergedTiledShading`
(`TiledLight_ProcessLight`), `TiledShadingFragLib` (`frag_default_light_callback`).

For a surface at distance `d` from the light, the engine adds to the diffuse
accumulator, per colour channel:

```
diffuse += C * NdotL * phys(d) * fade(d) * cone * projTex
C        = light colour (state colour * state intensity, set on the CPU)
phys(d)  = 1 / (1 + t * max(d / rb - 1, 0))^2      # rb = bulb radius, t = attenuationTweak
         = (rb / d)^2 for t = 1 and d > rb; 1 inside the bulb
fade(d)  = saturate((1 - d / R) / f)^2            # R = lightRadius, f = forced-falloff fraction (CPU)
cone     = 1 - saturate((cosInner - PdotL) / width)^2   # projectors; then the projector texture
DiffuseLambert(NdotL) = NdotL                     # no 1/pi
```

The pixel is `albedo * diffuse` (plus specular, which uses the same `C`,
`phys` and `fade` and `light.color.a` as the specular multiplier).

Consequences:

> **Superseded by the capture (WOR-1733, "The lamp upload, read from the capture" below).**
> The CPU uploads `C = I * colour / rb_gpu^2`, so brightness at distance scales with the
> intensity alone, not with `intensity * bulbRadius^2`. The exporter and the add-on follow
> that since WOR-1733 (section 2). The first bullet and the unit reading below are kept as
> the record of what the shader alone suggested.

- **Brightness at distance scales with `intensity * bulbRadius^2`**, not with
  intensity alone. `sizeParams.bulbRadius` is part of the light's strength.
  `lightRadius` is only a cut-off window (0 at `R`), not the falloff.
- The engine convention has no `1/pi` in the diffuse term, so `C` is π times
  the radiance of the bulb surface. Read with `HDR_LUMINANCE_SCALE = 1000`
  (`common`): `C = 1` is a bulb of about 1000/π cd/m². With that reading the
  authored data is physically coherent: hangar key floods `I = 50, rb = 0.5 m`
  (a 1 m disc of ~16 000 cd/m²), hangar wall omnis `I = 0.1, rb = 0.05`,
  Clipper cabin projectors `I = 0.2, rb = 0.2`, Clipper indicator omnis
  `I = 0.01, rb = 0.001` (a 2 mm LED that lights nothing).
- Whether the CPU multiplies `intensity * colour` by a further constant `K`
  before upload is **not in the shader cache**. `K = 1` is the CryEngine
  convention and gives the coherent units above. `K` only matters for the
  ratio between lights and emissive surfaces (section 4); with auto exposure
  it does not change the ratio between two lit surfaces.

### The fade fraction `f` (WOR-1360)

`MergedTiledShading` reads `1/f` per light from `light.attenuationParams.z`
(GI: `forcedFalloffRcp`, a half float in the packed light). The CPU fills it;
it is not in the data:

- shader cache: only the per-light upload above;
- DataCore: `LightComponentParams` has no such field (`sizeParams` holds
  `lightRadius`, `bulbRadius`, `planeWidth`, `planeHeight`; `fadeParams` is the
  camera-distance fade `minDistance`/`maxDistance`, a different thing;
  `miscParams.attenuationTweak` is `t`);
- `Engine/Config/*.cfg` and `CVarGroups/*.cfg`: no light falloff CVar.

Where the engine computes the same fade without the uploaded value, it uses
`f = 0.2`: `LightBeam` and `GasCloudGen` call `GetLightForcedDistanceFade(d,
1/R, 1/0.2)`. **Stand-in: `f = 0.2`** (full light out to `0.8 R`, 0 at `R`).
WOR-1355 rendered the two ends in Cycles: `f = 1` (`(1 - d/R)^2`) turns the
hull nearly black; `f -> 0` (a hard cut at `R`) takes the shot-1 crop
bg/hull ratio from 2.31 to 0.82. `f = 0.2` (WOR-1361, same rig and camera)
gives 0.83, with the hull at 0.0252 against 0.0286 for the hard cut, so the
stand-in is the hard cut to within 12% here; the remaining gap to the game
(0.017) is not the window (WOR-1355: hangar albedo, WOR-1359). If a per-light
`f` is ever found, only this constant changes (`FORCED_FADE_FRACTION` in the
exporter's `blend_assembly/light_power.rs` and the add-on's
`importer/light_power.py`).

### Planar lights

Source: `AreaLightDiffuse` (`PlanarLightDiffuse`, `PlanarLightSolidAngle`).
The diffuse term is `C * Ω * mean(NdotL)` over the light's rectangle (5-point
or form-factor integration), with `Ω` the solid angle of the
`planeWidth x planeHeight` rectangle. So `C` is again π times the panel's
radiance, and brightness scales with `intensity * area`, not with the bulb
radius. The rectangle comes from the projector matrix: row 3 `.xy` is half of
`planeWidth` / `planeHeight` (Scorpius capture, WOR-2108: `0.1 0.1` for a
0.2 x 0.2 m panel, `0.25 0.1` for 0.5 x 0.2 m), so its full size is
`planeWidth x planeHeight`.

**Spot cone (WOR-2108).** `TiledLight_ProcessLight` multiplies a Planar light by
`GetSpotAttenuation(PdotL, projectorMatrix[3].z, projectorMatrix[3].w)` =
`1 - saturate((spotInner - PdotL) / falloffWidth)^2`, with `PdotL` the cosine
off the light's axis of the direction from the closest point of the rectangle.
Planar is not a projector type, so no gobo is sampled. Every Planar light of the
captured `TiledLightsProjectorMatricesCB` (400i, Clipper, F7A Mk2, Gladius, Hyun,
Scorpius: 17 distinct pairs) fits `spotInner = c + c(1 - c)`,
`falloffWidth = c(1 - c)` (to 5e-6), and on the Scorpius `c = cos(FOV / 2)` of the
light's `projectorParams.FOV`: its four wing keys (FOV 65) upload
`0.9755 / 0.1321` (full to 12.8°, zero at 32.5°).
The export writes the half FOV as `outer_angle`; `scene.blend` lamps
(`light_tree_cone.rs`) and `create_light` (`build_planar_cone`) put the factor in
the lamp's node tree, in both lighting modes (it is the light's beam). Before it,
Blender area lamps emitted over the whole hemisphere: the Scorpius wing keys
(FOV 65, aimed along the wing) lit the inner wing faces blue where the game
leaves them almost dark (ext_shadow_left HDR ship ratio 6.63 -> 1.52).

**The largest angle (WOR-4185).** The engine's light node stores the half-angle
`min(FOV / 2, 87.5°)`, for each light type (setter and
light setup in the 5.0.205 executable; formulas paraphrased, nothing copied). The same
stored angle gives the projector's bulb radius `max(rb, 0.002) / tan(angle)` (the value
measured in "The lamp upload" below, passed on with the light's per-frame setup), the
projector matrix, the Planar cone and the linked glow (section 4). So a light with FOV 180
is a light of 175°: finite bulb radius (`rb / 22.9`), a distance window and a gobo that
covers 87.5° to each side. The export keeps the authored `FOV / 2` in `outer_angle`; the
lamp writer applies the limit (`light_power.rs`, `engine_half_angle`).

The distance window applies to Planar lights too (WOR-1517): `TiledLight_ProcessLight`
multiplies every non-ambient light, Planar included, by
`GetLightForcedDistanceFade(d, 1/R, 1/f)`, with `d` the distance to the closest
point of the rectangle (`PlanarLightClosestPointToPos`). The Cycles window of
section 2 is built for Omni / SoftOmni / Projector only, so an AREA lamp lights
past `lightRadius`. The hangar's large wall panels have `R = 13 m` and lit back-wall
patches about 50 m away on shot 1 (7 to 28% of those patches' light).
`scene.blend` AREA lamps now carry that window (`PlanarWindow`: the clamped
`saturate((1 - d/R) / f)` squared, `d` = Ray Length). In Cycles, Ray Length is the
distance to the sampled point of the rectangle, not to its closest point, so a
large panel fades a little later than in the engine.

### Light clip box (WOR-1517)

Source: `MergedTiledShading` (`TiledLight_ProcessLight`), `TiledShading`
(`LightBoxFade`), `ShadeLib` (`STiledLightLightBox`); GI has the same term
(`GlobalIllumination_Lighting`, `GILight_LightBoxFade`). After the distance fade,
a light with an active box is multiplied by

```
u     = mCRtoBoxSpace * P              # surface point in box space, the box is [0,1]^3
a_min = saturate(u / fadeMin)          # per axis
a_max = saturate((1 - u) / (1 - fadeMax))
box   = (a_min.x a_min.y a_min.z a_max.x a_max.y a_max.z)^2
```

So the light is 0 outside the box and fades in over `fadeMin` from the low faces
and over `1 - fadeMax` toward the high faces.

Data (`.soc` CryXML, per `Light` node of a LightGroup): `clipBoxParams useClipBox`
(and `autoDetectClipBox`) in `LightComponentParams`, and on the `Light` node
`RelativeClipBounds` (`col0..col2` the box edges with their length, `col3` the
corner at `u = 0`, in the LightGroup entity's frame, the same frame as
`RelativeXForm`) and `ClipFadeAABB` (`min`, `max` = `fadeMin`, `fadeMax`).

Export (WOR-1517): the light record's `clip_box` (contract: Light Records) holds
the box in the light's own frame, so it moves with the light through every
container and port transform. `scene.blend` multiplies the box factor into the
lamp's Cycles node tree, in the lamp object's frame: the shaded point is
`Texture Coordinate > Object + (World -> Object)(Geometry > Incoming) * Ray Length`
(measured in Cycles 5.3.1 with a parented, turned lamp), and a light-frame point
`p` is `C^-1 A p` in the lamp frame (`A` the scene axis change, `C` the lamp basis
correction of `convert_quaternion_sc_to_blender`). A lamp under a scaled parent
would need that scale too; containers are not scaled. EEVEE ignores light node
trees, so it has no box.

The add-on's `create_light` (the `import_package` path, WOR-1533) builds the same
box and the Planar window (`importer/light_power.py`: `lamp_clip_box`,
`build_clip_box`, `build_planar_window`). It maps the box with
`Q_lamp^-1 Q_light A`, the lamp's actual rotation, which is `C^-1 A` for a lamp
turned by its rotation and stays right for a spot aimed by `direction_sc`.
Cycles 5.3.1 (`blender_addon/tests/test_light_window_blender.py`, synthetic box
under a turned parent; rendered over a plain lamp): 1.000 inside, 0.000 outside
on two faces, 0.250 halfway through a high fade (rule 0.25), 0.064 a quarter into
a low fade (rule 0.0625, the plane spans the steep band); Planar 1.000 at
`0.5 R`, 0.250 at `0.9 R`, 0.000 at `1.05 R`.

`hangar_xltop_001.soc` (newbab hangar): 101 of 1501 lights have `useClipBox = 1`
(none `autoDetectClipBox`); 63 carry `RelativeClipBounds`. The 38 without bounds
are dim wall-module lights (`I = 0.005`, `R = 8 m`); how the engine treats a box
with no bounds is not known. The boxed lights include all 20
`l_hngr_xltop_ht_low_wall_fill_omni` (SoftOmni, `rb = 10 m`, `t = 0.3`, `R = 70` to
`90 m`, `I = 0.2`), the hangar's wall fills: four bands, one per wall, each
50 m deep, 90 m high, fading in over the bottom 18 m and out above 45 m. The 6
`l_hngr_xltop_ht_high_wall_key_proj` keys (197 kW lamps, 93% of the hull's light
on shot 1) also have a box: the hangar interior, ending at the side walls.

`affectsThisAreaOnly` and `enabledWithGI` do not explain the hangar walls:
`enabledWithGI = Always` on all 1501 lights, and every hangar light and wall is in
the hangar's own area.

Measured on shot 1 (WOR-1452 rig `ships/wor1452/clipper.blend`, probe patches of
WOR-1417, probe scripts `ships/wor1517/`), with the box and the Planar window added
to the rig lamps by script:

| Patch | rig/game wall-to-hull, as exported | + clip box | + Planar window |
|---|---:|---:|---:|
| wall_ul | 15.1 | 9.1 | 7.3 |
| wall_ul_lo | 15.8 | 10.1 | 9.1 |
| wall_mid | 3.7 | 2.2 | 2.0 |
| wall_r | 11.3 | 9.9 | 9.4 |
| wall_r_lo | 7.5 | 6.7 | 6.7 |
| hull, floor | 1.0, 1.1 | unchanged | unchanged |

After both, 75 to 91% of the wall light is the wall fills, which still light the
walls inside their boxes under the engine's rule.

What is ruled out for the rest (WOR-1539):

- **Tone curve toe.** It is off at the default settings (`r_ColorGrading = 2` disables it),
  so measuring as if the toe were 0 is right. At its default of 1.0 it would still be only
  about 1.5x on the darkest wall patches (`docs/game-tone-map-and-exposure.md`, tone curve).
- **Key gobo values.** `spot_100.dds` (the six keys) is 8-bit with peak 1.0, and the export
  keeps it. The engine applies no cone to a projector apart from the texture
  (`GetSpotAttenuation` runs only for Planar lights in `TiledLight_ProcessLight`).
- **A smaller diffuse bulb radius for SoftOmni lights.** The diffuse reads its bulb radius
  from `attenuationParams.y` and the area specular reads it from `.x`, but the GI light
  packing sets an Omni's specular bulb radius to `1 / attenuationBulbRadiusRcp`. So the two
  radii are the same value.
- **Rig wall fills too strong per light.** In Cycles before WOR-1611, a fill-sized bulb
  (`rb = 10 m`, `t = 0.3`) was 0.69 / 0.85 / 0.92x of the rule at 12 / 20 / 30 m (section 2,
  "Large bulbs"; now 1.000). That made the rig walls darker, not brighter.

Floor/hull matches the game and both are key-lit, so the gap is between the fills and the
keys.

On the rebuilt rig (WOR-1607 export: clip box and Planar window in the lamps; camera
`reference/in-game/Clipper/cams/clipper_1.json`, 1.28 px), with light-group passes, the
rig/game wall-to-hull ratio is 3.20 / 2.44 / 2.67 / 2.64 (wall_ul, wall_ul_lo, wall_r,
wall_r_lo). The fills (`rb = 10 m`, `t = 0.3`, `I = 0.2`) give 82 to 97% of the wall light.
The six ceiling keys (`I = 5000`, `rb = 1 m`, 3 to 9 degrees off axis for the two that
dominate) give 98% of the hull and floor light. That rig predates the WOR-1611 fix, so its
fills are about 0.85x of the rule at the walls, and the gap at the rule is about 3x. Also
ruled out (WOR-1539, scripts `ships/wor1539/c1/`):

- **The rig's box walls.** The full hangar export from the same camera, with a white
  Lambert override and direct light only, gets 0.95 to 1.36x the rig's fill light at the
  wall patches. The real panels and overhangs do not shade the fills.
- **Rig wall materials.** The full hangar with its real materials (projected decals off,
  see below) has the same wall albedo as the rig (0.90 to 1.05x). Its walls are brighter
  than the rig's, not darker. The mesh `Color` attribute at the patches is 0.9 to 1.0, as
  the rig records it.
- **Palette.** The wall chroma matches the game (rgb/g 0.54/1/1.66 against 0.59/1/1.54).
  The Aeroview palette's primary (0.64) is brighter than the rig's grey (0.40).
- **Camera-distance fade.** The fills have `fade_max_distance_m = 600`.
- **Clip box placement.** The lamp trees put each fill's box on its own wall, lit from
  z 14 to 58 m.

So the rig follows the rule, and the game lights its walls with the fills about 3x weaker
than the rule, relative to the keys. The engine term is not found yet.

A full hangar import with `starbreaker_projected_decals` on (the default) renders every
wall black (WOR-1623). The rig avoids this only because its walls sit 112 m above the
projector boxes.

Third reference on shot 1 (WOR-1539, after the WOR-1624 second opinion, which doubted the
single hull patch as the key anchor; same render, `ships/wor1539/c1/meas2.py` to `keyrule.py`):

- **The key anchor holds.** Five key-lit diffuse ship points at different places and beam
  angles (hull top, nacelle, both wings) give rig/game 0.86 to 1.03 against the hull patch.
  Two oblique, dark patches give 1.6 and 1.9. The keys do not light the ship
  unevenly in a way the rig misses.
- **The game has a non-key term the rig lacks.** In the game, the floor in the ship's
  shadow is 0.126 of the lit floor; in the rig it is 0.018. The floor is dark metal, so
  this is probably probe or GI reflection. It also falls on the game's walls, so the fills
  alone light those walls even less than the measured ratio suggests: the gap is at least 3x.
- **Ship placement in the hangar is off, but only by about 1.2x in light.** The camera was
  solved on the ship with the hangar hidden, so nothing pins the hangar. Hangar features
  (doors, alcoves, the far corner) reproject 125 to 210 px left of the game. A PnP on six of
  them puts the game ship about 13 m along +x and turned 5 degrees against the scene's
  placement. The keys are 130 to 165 m from the ship, so under the rule the key light on the
  visible hull faces changes by 1.15 to 1.26x (0.49x on the -x faces, which the camera does
  not see). That is in the right direction, but it is not the 3x.
- **The clip-box formula.** The exporter and the add-on use the shader's own
  `LightBoxFade`: `saturate(u / fadeMin) * saturate((1 - u) / (1 - fadeMax))` per axis,
  product squared, in the light's frame. The fills' boxes have `fade_max.z = 0.5`, so half
  of each box is a ramp, and the rig includes it.

So the gap is still about 3x, between the SoftOmni wall fills and the Projector keys, and
the GPU path matches the rule for both. What is left is the CPU light upload in the
executable (a per-type or per-importance factor on the colour, or a per-light forced-fade
fraction `f` other than 0.2). Neither is in the shader cache or in the data.

**Direction: the keys (WOR-1683).** The shader compare round 4 (WOR-1586) close-ups of the
Clipper's yellow paint, read through the metering curve, put the game's paint about 2.5 to
3x above the render in absolute terms, and the walls about right. So the factor is on the
key-lit hull and floor, not on the fills. The close-up frames are 0.53 / 0.58x the game
(Clipper 4 / 5); the Clipper 1 hull patch is 0.42x. Ruled out on that scene
(`ships/wor1586/clipper.blend`, cameras `reference/in-game/Clipper/cams/`, scripts and
renders `ships/wor1683/`):

- **The `f = 0.2` stand-in on the keys.** The keys have `R = 170 m`, and four of the six
  are 152 to 165 m from the ship, so the stand-in leaves them 0.03 to 0.3 of their light there
  (`key_distance.py`). But the paint and hull are lit by one near key (`-244`, 132 m,
  unfaded). With the keys' `f` at 0.05 and 0.001 (a hard cut; `setf.py` then
  `render_shots.py`, 128 samples, engine exposure rule), Clipper 4 / 5 go from 0.536 / 0.583
  to 0.565 / 0.625 and 0.566 / 0.631, the Clipper 1 hull patch from 0.42 to 0.44, and the
  floor patch from 0.59 to 0.79. So `f` is worth about 1.06x on the paint, and up to 1.34x
  on the floor.
- **The rig against the rule.** The rule (section 1, every key with `phys`, `fade`,
  `NdotL`, the `spot_100` gobo at the centre projection and a shadow ray, `rule.py`) gives
  luminance 0.125 at three Clipper 4 paint points. The render's Diffuse Direct pass there is
  0.14 (WOR-1586 M6 probe). Diffuse Indirect is 2.5% of that.
- **The key record.** The scene lamp carries every key field as authored (`I = 5000`,
  `rb = 1 m`, `t = 1`, `R = 170 m`, 90° FOV, colour (0.45, 0.62, 0.90) passed through raw
  from the `.soc`, `spot_100`). The keys differ from the fills in `importance = Key` and
  `shadow_casting = true`. Nothing in DataCore scales a light by either. The exe's
  `attenuationFalloffMax` string belongs to `EnvironmentLightMiscParams` (probes), not to
  punctual lights. `LightStatusMultiplier` (a per-state multiplier of an entity "lighting
  extension") is not a field of `LightComponentParams`; whether the hangar's light groups
  use one was not checked.
- **Meter mode 3.** The incident-meter blend is not built (`docs/game-tone-map-and-exposure.md`),
  but at a 0.5 blend it moves the metered value by about half the log2 of the frame's mean
  albedo, which the curve damps further: a few tenths of an EV, not 1.5.
- **Hangar emissive surfaces.** The full hangar with real materials (WOR-1539 `fullmat.exr`)
  puts 3 to 4% of the key-lit floor's light outside the lamp groups (emission and bounce).
  Only the materials of objects the camera sees were refreshed, so the ceiling panels are
  not proven.

So the 2 to 3x is a factor on the key's light at the hull that neither the data nor the
shader cache has. The candidates left are CPU-side: a factor on `Key`-importance or
shadow-casting projectors in the light upload, or a probe / GI term the rig lacks that lights
upward faces (the game's floor in the ship's shadow is 0.126 of the lit floor, the rig's
0.018). Reading the light upload needs a disassembly anchored on code, not strings: none of
the light-upload names are in the exe's strings.

*Superseded:* the conclusion of this paragraph (a factor on the keys) is withdrawn. The
wall/hull gap fits `attenuationTweak` read as 1 (WOR-1683, next paragraph), and the uniform
level left after that fits one global light scale `k` of about 2 to 2.5 (WOR-1729, below).
Both are fits; neither is a factor on `Key` lights.

**The wall/hull gap fits `attenuationTweak` read as 1 (WOR-1683, after the WOR-1728 second
opinion).** WOR-1728 pointed out that Clipper 1 cannot tell keys-low from fills-high: auto
exposure holds its frame median (0.95x the game), so it gives only the wall/hull ratio.
The direction above rests on Clipper 4 / 5 alone. It also noted that the shader reads `t`
from a CPU-filled value, and the cache does not show that this value is the data field.
The keys have `t = 1`. The fills have `t = 0.3`, and with `t = 1` they would be 2.4 / 3.5 /
4.8x dimmer at 20 / 30 / 45 m. Test: every lamp with `t < 1` (125 lamps: the 20 fills at
0.3, others from 0.007 to 0.75) re-rendered at `t = 1` (`ships/wor1683/sett1.py` before
`render_shots.py`, 128 samples, engine exposure rule; renders `t1/`, numbers `m_t1.json`):

| Clipper 1 (render/game) | as authored | `t = 1` |
|---|---:|---:|
| wall/hull, exposure cancelled | 3.68 | 1.29 |
| hull/floor, exposure cancelled | 0.70 | 0.71 |
| wall, hull, floor patches | 1.54, 0.42, 0.59 | 0.63, 0.49, 0.69 |
| frame median | 0.95 | 0.59 |
| wall rows of 40 px blocks, log2(render/game) spread top to bottom | about 2 EV | 0.6 to 0.9 EV |

Clipper 4 / 5 stay at 0.53 / 0.58 (their frames hold no fill light). The per-block map
(`blockspread.py`) is the distance test WOR-1728 asked for. As authored, the walls run from
−1.3 EV at the top rows (far from the fills, above their boxes' fade) to +0.7 EV in the
lower rows (near the fills). At `t = 1` they sit at about −1.1 EV over the whole wall. The
error that grew with distance is gone. So the wall/hull gap of WOR-1539 is what the engine
would give if it lit with `t = 1`, and not a factor on the keys. This is a fit, not a read
of the CPU code: whether the upload drops `attenuationTweak`, clamps it, or maps it some
other way is not in the cache or the data. The lamps with very small `t` (0.007, 0.05) are
where the two readings differ most, so a scene lit mainly by one of them is the next
check. The exporter and the add-on still use the authored `t`.

What is left after `t = 1` is one level for the whole Clipper 1 frame: wall 0.63, hull 0.49,
floor 0.69 of the game, close to the close-ups' 0.53 / 0.58. A uniform shortfall at auto
exposure is an exposure-side or global-scale question (the metering curve, meter mode 3,
the light constant `K` against emissives), not a per-light one. The close-ups were already
+0.9 / +1.5 EV off the exe curve in WOR-1525. WOR-1728 also found the Clipper 1 hull/floor
ratio 0.70x the game, so the yellow paint may be about 1.4x dark against the floor; check
it against the palette before looking for a key factor in the close-ups.

**The small-`t` check cannot be made on the matched cameras (WOR-1729).** Every lamp with
`t` below 0.05 belongs to a ship: the Clipper's 10 nose and wing spots (`t = 0.007`) and
36 Hyun exterior lamps (`t = 0.01`, among them the two 23.8 kW cargo spots, and the
headlights at 0.006). The hangar's smallest is 0.05 (12 wall spots). Read as authored,
these lamps light almost nothing in the matched shots. With them switched off
(`ships/wor1729/offsmall.py` before `render_shots.py`, same settings as the WOR-1683 and
WOR-1684 renders) and the linear EXRs differenced (`diff.py`), they carry 0.3% of the
frame's light in Clipper 1, 4 and 5, and 0.7 to 1.3% in Hyun 1 to 4. Only 0.02 to 0.3% of
the pixels get a quarter of their light from them, and those pixels are scattered noise,
not a pool (`m_hyun_4.png`). So neither reading of `t` changes a matched frame, and no
current shot can confirm or refute `t = 1`. That takes a new game capture close to one
of these lamps with the ship powered: the Hyun cargo spots or headlights, or the Clipper's
nose spots, lighting the floor. Until then `t = 1` stays a fit.

**The uniform ~0.55x is one global light scale of about 2.3x (WOR-1729): a fit, cause
not found.** Multiplying a render's linear light by `k` (every lamp and emissive) and
metering it again with the engine rule (`ships/wor1729/kscan.py`: `auto_exposure.py`, the
game curve, 960x540 display-linear medians, the WOR-1586 patches) gives, render/game:

| `k` | Clipper 1 frame (hull, floor, wall) | Clipper 4 | Clipper 5 | Clipper 7 | Clipper 6 |
|---|---|---:|---:|---:|---:|
| 1 | 0.58 (0.49, 0.68, 0.63) | 0.53 | 0.58 | 0.75 | 1.44 |
| 2 | 0.90 (0.77, 1.08, 0.98) | 0.85 | 0.93 | 1.04 | 1.95 |
| 2.5 | 1.05 (0.90, 1.25, 1.14) | 0.95 | 1.08 | 1.12 | 2.08 |
| 3 | 1.19 (1.02, 1.43, 1.30) | 1.02 | 1.22 | 1.20 | 2.15 |

Clipper 1, 4 and 5 use the `t = 1` renders (`ships/wor1683/t1/`), and Clipper 6 and 7 the
WOR-1586 interior renders (their lamps all have `t = 1`). `k = 1` gives back the WOR-1683
numbers, so the tool matches `render_shots.py`. With `k` between 2 and 2.5, every
matched-camera number (Clipper 1 frame and patches, Clipper 4 and 5) is inside
0.67 to 1.5x: the WOR-1683 done line holds under this one factor. Clipper 7 agrees (1.12 at
`k = 2.5`), but it is supporting evidence only: its camera is a PnP solve on 3 glow bars and
a ring centre (WOR-1588), rated "best known" in the README because `blender_solve` fails
there, and too rough to pin small features such as its glow bars (see the lamps-only bullet
below). The done line rests on Clipper 1, 4 and 5. Clipper 6 does not fit, but
its camera was placed by hand (README lesson C9). The interior shots sit at EV 0 to 1 and
the hangar shots at EV 4 to 7, on different curve segments, and one `k` fits both.

Scaling all scene light by `k` and moving the meter's units by `log2 k` (the
`3 + log2(1000)` in `EV`) give the same display (`k^s` with `s` the curve slope), so the
screenshots read one number: the render's luminance is about 2.3x (1.2 EV) under the
engine's, against the exe's compensation curve. Where it comes from is not found:

- Meter mode 3 does not give it. The incident meter reads light without albedo, so with
  a white-reflector scale it reads above the reflected meter, and blending it in lowers
  the exposure. To raise the exposure by 0.86 EV, the blended meter would have to read
  about 2.6 EV lower (slope 0.675), so the incident meter about 5 EV under the reflected
  one. Its CPU-made weights are not known, but that would need a mean albedo above 1.
- The data and the shader cache give no factor on lamps (section above, WOR-1683). The
  exporter's `4π² I rb²` is checked against the rule (`rule.py`, 0.125 against 0.14).
- Lamps-only (`K` against emissives) or all light cannot be told apart on these frames:
  the emitters in view are clipped by the shoulder or are the rig's stand-in fittings, and
  the Clipper 7 camera is too rough for its glow bars. The test is an emitter that stays
  below the shoulder in a matched frame: with a lamps-only factor its render/game ratio
  falls as `k^(s-1)` (about 0.74x at `k = 2.5`), with a global one it rises with the lit
  surfaces.
- `π` (3.14) is the obvious candidate and fits worse: Clipper 1 floor 1.47, wall 1.34.

No scale is applied in the exporter or the add-on: this is a fit, as `t = 1` is. Reading
the CPU light upload or the meter's units in the exe is what decides it.

**The exe read narrows the ~2.3x but does not decide it (WOR-1731).** LIVE 4.10.201
`StarCitizen.exe` and the shader cache, plus two tests on the WOR-1729 renders and the game
frames (scripts in `ships/wor1731/`):

- **Not the display side.** The final pass (`PostEffectsGame` `ImageAdjustment_PS`) applies
  `pow(c, fInverseGamma) * fWhiteLevel + fBlackLevel` after the tone curve. The settings
  menu's Gamma / Brightness / Contrast sliders feed it through `r_gamma` / `r_brightness` /
  `r_contrast` (the exe's settings table). Their defaults are 1 / 0.5 / 0.5 (help text), read
  as identity. Two tests rule this pass out as the cause. (1) A gamma bends the frame's
  render/game ratio with level. The quantile-quantile comparison does not need matched
  pixels (`qq.py`, display linear, 960x540), and on Clipper 4 and 5 the ratio is flat over
  the 40th to 90th percentiles: 0.49-0.56 at game levels 0.16 to 0.30 (the 0.49 at q90
  falls, the opposite way to a gamma), and 0.52-0.58 at 0.07 to 0.21. A gamma that gives
  0.55 at 0.2 would give 0.37 at 0.07 and 0.64 at 0.3. On Clipper 1 and 7 the ratio does
  rise with level (C1 0.36 to 0.71, C7 0.40 to 1.77), but a display gamma is global and
  cannot be flat on 4 and 5 while bending on 1 and 7; that bend is scene content
  (registration, lamp patches, and Clipper 7 is a supporting camera only), so only 4 and 5
  are cited.
  (2) A white-level gain of ~1.75 after the shoulder would clip, in the game, every pixel the
  render maps above 0.571. That is 1.1 / 1.4 / 0.2 / 2.0% of Clipper 1 / 4 / 5 / 7
  (`clip2.py`), but only 0.01 / 0.20 / 0.00 / 0.04% of the game frames are at 255, with a
  smooth roll-off below. So the factor acts before the shoulder: on the scene light or on
  the meter.
- **No light-scale CVar.** No `r_` or `e_` CVar in the exe scales punctual lights or lamp
  units (the light ones are debug, shadow, volume and particle settings).
  `e_ParticleLightingIntensityScale` and the `e_ParticleNewLightingConversion_*` set are
  for particles only. `ELightUnit` {`Irradiance`, `Radiance`} goes with `SLightAmount`,
  the glow-amount unit already read in section 4 (WOR-1466), not with the lamp upload.
- **The meter's units are shader constants.** `HDR_LUMINANCE_SCALE` and
  `LOG2_LUMINANCE_TO_EV` live in `common`, not in a CPU constant. The CPU sets only
  the optional manual terms: `r_ExposureTargetEV` (default 0, "lock the exposure to the
  given EV", so off) and a camera's Exposure Target / Compensation / Blend Amount (CryMovie
  and `EntityComponentCameraSource` keys, for cinematics; not checked for the player camera).
  `r_exposureNoiseRatio10EV` / `40EV` (5 / 10, "scene EV at which sensor noise is
  acceptable / excellent by ISO standards") are not in the WOR-1525 table. Their only code
  reference is their registration, so how they are used is not read. A noise limit would
  bend the scale with scene EV, and one `k` fits EV 0 to 7, so it is not the uniform
  factor.
- **The lamp upload is not reachable from strings.** The renderer's CVars are read through
  pointers, not by RIP-relative loads (no code reference except the registration, for
  `r_Exposure*`, `r_Gamma`, `r_Brightness` and `r_Contrast` alike). Without symbols, a CVar
  or a name does not lead to the code that packs `C` for `TiledShading`.

So: the factor sits on the scene side (lamps, emitters or both) or on the meter, not on
the display, and the exe gives neither its cause nor its value. Deciding it needs the game
captures of the WOR-1729 list. They are raised to the owner (WOR-1731), with the Gamma /
Brightness / Contrast slider values of the capture machine as a free check. Still no scale
in the exporter or the add-on.

**The capture profile (WOR-1733).** The LIVE folder on the export machine is the owner's
game folder, and its `user/client/0/Profiles/default/attributes.xml` is the capture
profile. It has no `Gamma`, `Brightness` or `Contrast` attribute, so all three are at their
defaults, and `Game.log` reports "Found no active HDR display" (SDR output). This confirms
the display pass is out. Its `FOV` 55 is the vertical angle: at 16:9 it is
2·atan(tan 27.5° · 16/9) = 85.6° horizontal, the ~86° the camera solves found. So an
earlier note here that called this a different machine (55 against 86) was wrong. Other
post settings in the profile: `ChromaticAberration`, `FilmGrain` and `MotionBlur` 0,
`SysSpec_PostProcessing` 4. The profile renders at 2560×1440, while the Clipper shots
are 3840×2160 (same aspect). The profile does not show how the shots got to 4K.

**Scripted captures with the game's HDR target (WOR-1733, shots WOR-1816).** LIVE 4.10.201,
offline, Clipper powered in deep space (no star in the room), exact free-cam poses, so no camera
solve: `reference/in-game/Clipper/light_scale/` (`README.md`, `poses.tsv`). Pose A (habitation
room toward the cockpit door: ceiling lamp panel, wall spot, tube light, floor strip) and B
(bunk reading lamp), each auto and exposure locked to 1, plus a RenderDoc capture whose
RGBA16F target `523202` is the scene before exposure. Renders: `ships/wor1586/clipper_int.blend`
at the same poses (`ships/wor1733/pose_cams.py`, then `render_shots.py`, 128 samples); numbers
from `ships/wor1733/` (`cmp.py`, `peaks.py`, `ratiomap.py`, `kscan_pose.py`). The scene's
cockpit door is open, so the door area is left out. Results:

- **The target is the scene light before exposure, and our tone map matches.** The
  exposure-1 PNGs are `display_map(target, 1.05-1.18)` (median over pixels in the linear part
  of the curve). The auto PNGs fit `display_map(target, E)` with E = 8.9 (A) and 10.1 (B).
- **The meter is not the factor.** `auto_exposure.py` run on the game's own target gives
  9.5 (A) and 12.5 (B) against the game's 8.9 / 10.1: within 1.07-1.24x, a little over, not
  2.3x under. So the factor is on the scene light.
- **Lamps only, or all light: all light in pose A.** In the target's units the render is
  about 2^-5.2 of the game (frame median 0.030 in A, 0.023 in B), and the log2(render/game)
  map is flat over walls, floor, lamp pools and emitters. At 30x the render looks like the game
  (`ships/wor1733/ratio_A.png`). The ceiling lamp panel (0.037) and the wall spot (0.015) sit
  in the same band as the walls (0.017-0.065). With a lamps-only factor they would be about
  30x over the walls. Pose B has two exceptions: the reading-lamp head and the tray glow
  are about 30x hotter than the room (0.6 and over 1), so some emitters are off the line.
- **The size does not fit the hangar shots.** The WOR-1729 k-scan on these renders needs
  `k` of 20 to 50 (A display 0.24 at `k` = 1, 0.84 at 36; B 1.0 at 20). The hangar shots needed
  2 to 2.5. So one constant does not fit both sessions. Either the deep-space session lights the
  room more than the hangar session did (light-group state, ambient), or the hangar fit absorbed
  something else. The light states in the export (`defaultState`: room projectors 0.2,
  `cinematicState` 1) do not explain 30x by themselves.
- **t = 1 (pose B):** not tested yet. The pool on the bunk end panel sits at the room's
  ratio (0.02-0.03), but the reading lamp's `attenuationTweak` was not read, so this says
  nothing about `t` yet.

Still no scale in the exporter or the add-on. Next: the absolute check of one lamp. Take
the engine rule (section 1) for the door pool of pose A in target units and the room's
light-group state in the game. That decides whether the 30x is in our lamp units or in the
session.

**The lamp upload, read from the capture (WOR-1733).** The per-light constants that
`TiledDeferredShadingCS` reads (`TiledLightsShadeInfoCB`, `STiledLightShadeInfo` in
`ShadeLib`, 80 bytes per light) were dumped from both captures (A: 27 lights, B: 11; the
same lamp has identical constants in A and B). Each light was matched to the export's
`scene.json` light by position: camera + `positionCR`, with world axes = ship axes. Twenty-two of
the 24 lamps used are within 6 cm (projectors up to 0.7 m: their uploaded position is
shifted). Files and scripts: `reference/in-game/Clipper/light_scale/` (`rdc_A_lights/`,
`rdc_B_lights/`, `rdc_dump_lights.py`, `regress.py`; README section "Tiled-light
constants"). Findings:

- **The session is the default state.** Every lamp's uploaded hue equals its
  `defaultState` colour, and the intensities fit `defaultState`. `cinematicState`
  (intensity 1) is off by 10-1000x lamp by lamp. So the 30x is not a light-group state.
- **`attenuationParams.z` = 5 on every lamp:** `f = 0.2`, the stand-in of "The fade
  fraction" above, is the engine's value (it was not in the data, now it is measured).
- **`attenuationTweak` = 1 on every uploaded lamp.** Every lamp in view is authored
  `t = 1` too (the Clipper interior also has `t` 0.007 and 0.5 lamps, none in these
  frames), so this does not yet test the small-`t` question.
- **The bulb radius the shader uses (`1 / attenuationParams.y`) follows exact rules**
  (to 4 digits):
  - SoftOmni / Omni: `rb_gpu = max(rb, 0.002)`;
  - Projector: `rb_gpu = max(rb, 0.002) / tan(outer_angle)` (9 lamps, outer 31°-76°,
    `rb_gpu * tan(outer) / rb` = 1.00 ± 0.005);
  - Planar: `rb_gpu = (plane_width + plane_height) / 4` (3 sizes).
- **The colour is normalised by that radius:** `C = I * colour / rb_gpu^2 * K`. With
  `t = 1` the far-field light at distance `d` is `C * rb_gpu^2 / d^2 = K * I / d^2`,
  **independent of the bulb size**. For a Planar it is `C * Ω`, so it scales with
  `16 w h / (w + h)^2` (shape only), not with the area.
- **`K` depends on the light's distance from the camera** and on nothing else tested.
  Over 21 lamps (fade window [0.2, 10] m), `log K` has rms 0.62. Camera distance alone
  takes it to 0.13 (`K ≈ 0.12 d_cam^1.55` for d 1.2-4.2 m). Adding `lightRadius`, the
  authored rb, the type or `glowMultiplier` changes nothing. Lamps at 3.3-4.2 m sit at
  `K` = 0.88-1.08, so `K` looks like a dimming of lamps near the camera that reaches 1 at
  about 3-4 m. No CVar for it in the exe strings. The three `R` = 0.2 m lamps with
  fade window [0, 3] m are off this line (`K` 0.06-0.09 at 2.6 m, 0.84 at 1.55 m).
- **This is the 30x.** The exporter (`blend_assembly/light_power.rs`) and the add-on
  (`importer/light_power.py`) set power ∝ `I * rb^2 / t^2` (Planar ∝ `I * w * h`). The game is
  `K * I`. So per lamp we are `rb^2 / K` of the game. The room's main lamps (rb 0.2:
  1/0.04, `K` 0.15-1) come out at 4-25x too dark, the panels 16-49x, and the 2 mm LEDs
  (rb 0.00035) at about 10^6x. Hangar key floods (rb 0.5, far from the camera, `K` ≈ 1)
  come out at about 4x, near the 2-2.5x of the hangar fit. So one constant cannot fit both
  sessions, because the error is `1 / rb^2`, not a constant.

Not yet changed in the exporter. Before the change: (1) the WOR-1683 hangar wall/key
balance must still hold under the new rule. It moved walls against keys by `t^2`, and
under `C ∝ 1/rb_gpu^2` both scale by their own `1/rb^2`. Re-render the hangar Clipper
1/4/5 frames and poses A/B with power ∝ `K * I` (`K` = 1). (2) The near-camera `K`
cannot be in a static Blender scene. With `K` = 1 the lamps within ~3 m of a camera
come out up to ~4x too bright. Measure that against poses A/B before deciding.

**Final extraction; the captures are deleted (WOR-1733).** At the owner's request (disk) the
two `.rdc` files were deleted after a last pass (`rdc_dump_final.py`, `rdc_dump_rw.py`;
output in `rdc_A_final/`, `rdc_B_final/`, README section "Final extraction"). What came out:
- every constant block at the shading pass, decoded to names and values, with the shader
  disassembly. That is what the near-camera `K` needs next. `ShadingParams` also gives the
  star as the engine sees it: `SunColor` 1.007 / 0.713 / 0.550, `SunDir`, `SunDist`,
  `SunBulbSize`, plus `DaySkyIrradianceBoost` 0.5 / `NightSkyIrradianceBoost` 1;
- the emissive draws' `PER_MATERIAL` constants (`IlluminationZPassPS`);
- the exposure the game stored: `AdaptedState.exposure` **A 6.061, B 6.987**
  (`SEyeAdaptationCB`: metering mode 3, min/max exposure 1e-4 / 20). The tone-map fits of
  the auto PNGs gave 8.9 / 10.1, the same **1.46x** for both poses. So the tone map
  applies one more fixed factor, or our tone-map model is off by it. `HDRFinalScenePS`
  disassembly and `CB_ToneMapping` (`curveParams` 80 1, `devOptions` 1 1 1) are saved
  for that check. Until it is resolved, "the meter is right" holds only inside our model:
  against the stored value our meter reads 1.57x (A) and 1.79x (B).

Not in these captures, so a new capture is needed for them: a lamp with `attenuationTweak` < 1,
and the star on the hull (C1/C2 had no capture).

**The fix, re-rendered (WOR-1733, 13 Dec).** The exporter (`light_power.rs`) and the add-on
(`importer/light_power.py`) now set punctual power `4π² I / t²` and Planar
`π² I w h / rb_gpu²`, with the Cycles window on `rb_gpu` (section 2). Fresh export of the
Clipper and the New Babbage hangar (`ships/wor1733/export`, LIVE 4.10.201), new rig and
scenes (`ships/wor1733/clipper.blend`, `clipper_s1.blend`, `clipper_int.blend`), Cycles
128 samples. Numbers: `ships/wor1733/` (`cmp2.py`, `kscan_h2.py`, `kcam_render.py`).

- **Poses A/B, game HDR target units (frame median render/game):** 0.030 → **0.38** (A),
  0.023 → **0.31** (B). The rb² error is gone (12-13x). Lit surfaces sit at 0.55 (A) and
  0.80 (B); the dim, mostly indirect surfaces at 0.37-0.38. So what is left is about
  2.6-3.3x, and most of it is on the indirect light, not on the lamps.
- **Hangar frames, WOR-1729 k-scan at `k` = 1 (display, auto exposure):** Clipper 1
  all 0.76 (hull 0.44, floor 0.70, wall 1.74), Clipper 4 **0.54**, Clipper 5 **0.58**:
  unchanged. The rig's light is 77% from 24 projectors with `rb` = 1 m (1.18 MW of
  1.53 MW), which the fix leaves alone. Small-bulb lamps went up (the 239 `rb` 0.05 m
  spots 0.44 kW → 175 kW), and the 20 big wall fills (`rb` 8-10 m) went down 100x
  (141 kW → 1.7 kW).
- **Interior hand shots Clipper 6/7 (same k-scan):** 1.44 → **3.27** and 0.75 → **1.90**.
  They are lit by the ship's small-bulb lamps, which went up 25x.
- **The near-camera `K` does not explain it.** Lamps scaled by `min(1, 0.12 d_cam^1.55)`
  per camera (diagnostic only) make poses A/B darker (0.20 / 0.11) and bring 6/7 only to
  2.11 / 1.66. So 6/7 (hangar session, hand shots) need less light than the scene has, and
  poses A/B (deep space, scripted) need more. With the same lamps that cannot both hold.
  Something differs between the two sessions: the ship's light state when landed in a
  hangar, the indirect light (probes / GI, section 5), or how the meter treats an
  interior shot. Not decided.

Done line (Clipper 4/5 and the Clipper 1 hull within 0.67-1.5x): **not reached.** The rule
change is right by the GPU constants. It does not close the done line, because the
remaining gap is not in the lamp power. Next: the indirect light of poses A/B against the
captured `ShadingParams` / probe constants (`rdc_A_final/`), and the light state of the
ship in the hangar session.

**The whole exposure chain, read from the capture; the two sessions still disagree
(WOR-1818).** The saved `rdc_A_final/` / `rdc_B_final/` passes (`GenerateHistogramCS` 6885,
`ExposureAdaptationCS` 6893, `HDRFinalScenePS` 7549, their constants, disassembly and the
stored `FrameState`) plus the shader cache (`ExposureIncident`) give every step from the
scene buffer to the PNG. Scripts: `ships/wor1818/` (`meter.py`, `chain.py`, `kneed.py`,
`near.py`).

- **Scene meter: ours is right.** The histogram is solid-angle weighted (`PerspectiveCorrection`
  1) over a 120×68 downsample of the scene. `auto_exposure.py` on the game's own target gives
  log2 luminance −9.45 (A) and −9.99 (B); the game stored `logLumScene` −9.374 / −9.982.
- **Meter mode 3 (`MeteringMode` 3, `IncidentBlendAmt` b = 0.5) is a clamped mix, not a plain
  blend:** `metered = clamp(lerp(scene, incident, b), scene − 3b, scene + 2b)`, so between
  scene − 1.5 and scene + 1 EV. `incident = log2(0.18 · Σ lum·w / Σ w)`: the diffuse light on a
  virtual grey card 0.15 m in front of the camera (`IncidentMeter_CameraCS`), facing each
  of up to 128 weighted directions. It counts the tiled lights, the diffuse probes and sky
  irradiance, and no GI. In A and B, incident is 2.80 / 2.10 EV over the scene, so metered is
  scene + 1.0 exactly (stored −8.374 / −8.982). Then `exposure = 0.18 · 2^(evComp(metered) − metered)`,
  clamped to [1e-4, 20]. This gives the stored 6.061 / 6.987. `auto_exposure.py` leaves the
  incident step out. That is why it read 9.5 / 12.5 on the game target: the scene EV sits on
  the 0.2-slope segment below EV 4, and metered + 1 moves it onto the 0.675 segment.
  The note in "The uniform ~0.55x" above that meter mode 3 "has the wrong sign" assumed a plain
  50% blend. Its sign is right (incident over scene lowers the exposure), but the clamp caps it.
- **The 1.46x is the grading LUT.** `HDRFinalScenePS` computes
  `LUT(vignette · exposure · (lerp(scene, bloom, 0.1) + flares))` and then the shoulder curve
  (`curveParams` 80 / 1 put the shoulder at 0.5, as in `game_tonemap.py`). The 32³ RGBA16F
  LUT (`7549_ro_523221.bin`, the same in A and B) is read at
  `(1 + 0.0741 · log2(saturate(0.04 c) + 1e-4)) · 0.9688 + 0.0156`. On grey it lifts dark
  values and tints them blue-green: 1.98x at 0.002, 1.43x at 0.01, 1.25x at 0.03, 1.00 at
  0.1, 0.88-0.92x at 0.18-0.5. The interior pixels sit at 0.005-0.02 after exposure, so
  the gain there is about 1.5. That is the 1.46x between the stored exposure and the tone-map
  fit. `game_tonemap.py` has no LUT. The vignette map is UNORM (at most 1). The LUT and the
  incident step cancel each other only in a dark interior. The LUT is captured in deep
  space only, so the hangar session's LUT is not known.
- **The chain checks itself on poses A/B.** Rendering through all of it (scene meter,
  incident + 1, deep-space LUT, curve; `chain.py`) puts the display medians at 0.67 (A) and
  0.74 (B). A light scale of 2.9 / 3.25 brings them to 1.0 (`kneed.py`). The absolute
  comparison in target units, which needs no exposure, gave 2.6 / 3.2. The two routes agree.

Through the same chain (incident + 1, deep-space LUT), render/game display medians, and the
light scale `k` on the render that brings each one to 1.0:

| Shot | session | lit by | display at `k` = 1 | `k` for 1.0 |
|---|---|---|---:|---:|
| pose A / B | deep space, scripted | ship lamps | 0.67 / 0.74 | 2.9 / 3.25 |
| Clipper 1 (frame; hull) | hangar, hand shot | hangar keys | 0.82; hull 0.34 | 1.4 |
| Clipper 4 / 5 | hangar, hand shot | hangar keys | 0.45 / 0.53 | > 8 / 5.4 |
| Clipper 6 / 7 | hangar, hand shot | ship lamps (+ door) | 3.39 / 1.77 | 0.05 / 0.16 |

With incident offsets 0 or −1.5 instead of +1 (the hangar incident is unknown), 6/7 move
further up (4.96 / 2.76 at 0, 8.8 / 4.4 at −1.5) and 4/5 rise only to 0.71 / 0.83.

What this decides:

- **No single lamp rule fits.** The same ship lamps want about 3x in deep space and 0.05 to
  0.16x in the hangar session, a 20 to 60x gap. Inside the hangar session, the interior shots
  and the exterior shots (hangar keys) are 30 to 100x apart. No exposure step closes that.
  The incident clamp moves the exposure by at most +1 / −1.5 EV, and the LUT acts on display
  level, not on the session.
- **Not a ship light state that we export.** Weighted by `1/d²` around each camera, the
  `auxiliaryState` lamps are 0.15-0.20x the default and `emergencyState` 0.02-0.04x (`near.py`).
  Emergency would be about the right size, but its lamps are red (26 of 34 lit), and the
  auxiliary lamps are green-yellow ((0.78, 1, 0.46), (0.53, 1, 0.29)). Shots 6/7 show the warm
  white of the default state. The doorway lamp above the cockpit (`LightGroup-003-020`, I 1)
  is lit in shot 6, and it is black in both states.
- **Open, and needing a capture:** (1) the hangar session's exposure. The hand shots have no
  `FrameState`, so an exposure that had not settled (`AdaptTimeDark` 5 s after walking in from
  the hangar), or a different LUT, cannot be told apart from less light. (2) The hangar session's lamp
  upload (`TiledLightsShadeInfoCB`), to see whether the ship's interior lamps are dimmer when
  landed. (3) The hand shots are 3840×2160, and the capture profile renders 2560×1440, so they
  may come from another build or another settings profile. The saved captures cannot answer
  any of these. Raised to the owner as a capture card (WOR-1818).

Nothing changes in the exporter or the add-on. The two compare tools are a separate step:
`auto_exposure.py` needs the incident clamp, which needs the grey-card light at the camera
(WOR-5008 gave the Auto Exposure button the upper limit of that clamp, not the compare tools),
and `game_tonemap.py` needs the LUT, which is game data and cannot be committed. Each needs
its own change.

**The deep-space captures (WOR-1821), read without a render.** After the hangar shots were
set aside (exposure state unknown; by-eye references only), the new reference is
`reference/in-game/{Clipper,Hyun}/space/`: the star only, exact poses, an auto shot and an
exposure-locked shot (`X = 1`) per pose, and two RenderDoc extractions per ship. Two things
are settled from the files alone:
- **The tone-map input EXR is linear scene light before exposure.** `HDRFinalScenePS`
  multiplies its input by `vignetting · AdaptedState.exposure` and only then feeds the
  grading LUT (`x · 0.04`, log2 encode) and the curve (`curveParams` 80 / 1 / 0). So
  `<eid>_tonemap_input_*` (the RGBA16F one) compares directly with a Blender EXR in scene
  units, with no exposure to undo. `optics.x` 0.1 mixes 10% bloom in before that.
- **The star is Lambert without `1/π`.** On the flat sun-lit Clipper side panel
  (`ext_panel_close`, n·l = 0.585, linear albedo 0.022 grey from the GBuffer), the HDR is
  `albedo · n·l · SunColor` plus a grey rest of about 0.011 in every channel (specular and
  environment). The colour shows it: the HDR is less red than the star by just that grey
  offset. A Blender sun of strength `S` gives `S / π` on white (section 2), so the space
  scene's sun lamp is **`S = π · SunColor`** per channel (`SunColor` 1.185 / 0.840 / 0.647,
  `SunDir` 0.585 / 0.731 / 0.351 in the ship frame, the same for both ships).
  **Corrected by WOR-2085:** the "grey rest" is not a grey term. The shaded sun is
  `SunColor · AtmoSunLightRT`; see "The shaded sun colour" below, which replaces this rule.

**The shaded sun colour is `SunColor · SunSpectralRadianceToLuminance` (WOR-2085).** Found on
the WOR-2034 captures (Gladius, F7A Mk II, Scorpius, 400i), checked on all 14 Clipper /
Hyun / WOR-2034 captures. Scripts: `ships/wor2085/tools/` (`lightchroma.py`, `atmosun.py`,
`chroma_pred.py`).
- **The hull's light colour does not depend on albedo.** On sun-lit ship pixels the game
  HDR divided by the GBuffer albedo has R/G 1.12-1.13, B/G 0.79-0.81 on every ship and pose:
  white 400i (albedo 0.68), dark F7A (0.022) and tinted Gladius / Scorpius alike. So it is
  a light colour, not an added grey (a grey would move dark hulls far more than white ones).
  `SunColor` itself is R/G 1.41, B/G 0.77.
- **Where it comes from.** `TiledDeferredShadingCS` reads `ShadingParams.SunColor` (equal to
  the logged value) and, when `ShadingParams.Flags & 2` (Flags is 3 in every capture),
  multiplies it per pixel by `AtmoSunLightRT`, RGBE8-decoded as `xyz · 2^(a·255 − 128)`.
  That target is written by `PlanetAtmospherics` `LightPassPS`:
  `sunlight · RenderParams.Shading.SunSpectralRadianceToLuminance`, where `sunlight` is the
  atmosphere transmittance (1 in deep space). Hair (`HairPBR`) and water use the same texture.
- **The value.** Uniform over the frame in every capture: texel 125 157 162 / 129, so
  **0.9804 / 1.2314 / 1.2706**. The shaded sun is then 1.162 / 1.034 / 0.822 (R/G 1.124,
  B/G 0.795), luminance 1.05 against 0.90 for `SunColor` (+16%). Recorded per ship as
  `SunSpectralRadianceToLuminance` in `reference/in-game/<Ship>/space/star_light.txt`.
- **Checked.** Scaling the WOR-2035 renders per channel by it (the scene is linear in the sun;
  the nebula world is ~3e-4) moves Blender's R/G from 1.26-1.46 to 1.00-1.16 and B/G to
  0.57-0.83, against game 1.00-1.16 / 0.57-0.82: within 0.04 on all 8 ship / pose rows. The
  per-channel render/game ratios become flat (e.g. 400i panel 0.92 / 0.92 / 0.92). The level
  goes up by about 16-19%, so the old in-band luminance was partly the wrong colour.
- **Rule:** the space scene's sun lamp is **`S = π · SunColor · SunSpectralRadianceToLuminance`**
  per channel. It is the engine's own sun colour, so it holds for both lighting modes.
- **Open:** `SunSpectralRadianceToLuminance` is a CPU-set constant of the planet atmosphere
  render params; no DataCore struct or shader names its source, so it is read from a capture
  for now. Before the exporter or the add-on builds a star, find where the engine derives it
  (atmosphere preset of the system's planets, or the star's spectrum), and check whether it
  is the same in another system.

**The space scene, rendered (WOR-1818, 14 Dec).** Scripts and renders: `ships/wor1818/`
(`space_render.py`, `cmp_space.py`, `passes_render.py`, `probe_pano.py`, `probe_ambient.py`,
`only_uploaded.py`, `ship_only.py`). Cycles, linear EXR against the capture's tone-map
input (`*_tonemap_input_515987_*`, 2x2 mean), no tone map.

- **The exterior matches with the sun alone: render/game 0.94 to 1.03.** Ship only (the
  hangar rig removed), black world, one sun `S = π · SunColor` along `SunDir`, the exact
  `poses.tsv` cameras. `ext_panel_close`: frame median 0.94, panel patches 0.97 / 1.00 / 1.00;
  `ext_front34`: 1.03 (ship pixels). No scale on the star. The game's spawned Clipper wears
  the entity's own palette (`drak_clipper_default`: grey 0.038 / 0.026, orange tertiary),
  not a paint, so the scene is built without `--paint` (`clipper_default.blend`). With the
  Apis paint of the WOR-1733 scenes the panel reads 7x over: a compare against these captures
  must use the palette the capture shows.
- **The WOR-1733 pose A/B renders had hangar light in them.** `clipper_int.blend` is the
  open-door ship in the hangar rig. With the rig removed (`ship_only.py`), pose A falls from
  0.38 to 0.27 (frame) and the lit surfaces from 0.70 to 0.28. So in a deep-space scene the
  habitation room is ~3.5x under the game on lit and dim surfaces alike.
- **The capture has no GI. Indirect light is one probe at intensity 2.5.** The pose A frame
  runs `TiledDeferredShadingCS` and no `GlobalIllumination_*` / `ShadeEPRC` pass. Its light
  list holds one `PROBE` (colour 2.5 2.5 2.5 = the probe `intensity`, at ship
  (0.25, 3.44, 3.17), `1/R` 0.18), and pose B the same. A model of that probe (the room
  seen from the probe point, direct-lit diffuse plus emission, as a cosine-weighted ambient
  `g · albedo · E(n) / π` replacing Cycles' indirect diffuse; at `g` = 1 it gives the same
  frame median as Cycles' indirect, 6.8e-5 against 6.2e-5) lifts pose A (ship only) from
  0.34 to 0.45 at `g` = 2.5, dim surfaces 0.35 to 0.47, lit 0.31 to 0.36. The probe gain is
  real but is not the main gap.
- **The game's own lamps light the room ~7x more than ours.** The 27 uploaded lamps of pose
  A all have shadow mask 0 (no shadow map). Rendering only them (23 matched by name,
  the 4 weak ceiling projectors with C 0.2-0.4 missed), shadows off, every other lamp
  off: lit surfaces 0.13, frame 0.22 (`g` = 0). Shadows on: 0.11 / 0.18, so shadows are not
  it. Yet the uploaded constants follow the export: `C = K · I / rb_gpu²`
  (`LightGroup-008-001`: I 3.7, C 298, K 0.25), the Blender lamp is `4π² · I`
  (146 W), and `GetPhysicalLightAttenuation` with `t` = 1 gives `rb²/d²` beyond the bulb,
  so the engine's light is `K · I / d²` and ours `I / d²` (K ≤ 1: ours is the brighter
  one per lamp). Both sun and lamps shade with `DiffuseLambert(NdotL) = NdotL` (`ShadeLib`),
  no `π` on either, and the sun matches. So the factor is not in the lamp power, the
  falloff, the shadows, the Lambert normalisation or the probe gain, and the same pipeline
  gives the star exactly.

**Withdrawn (14 Dec, second opinion WOR-1822):** the "~7x" in the last point above came
from a geometry difference, not the lamps. In capture `523202` the central habitation door
is **closed**; `clipper_int.blend` has every door open (`open_doors.py`). With the door
rectangle masked out, the same p3/p5 renders give lit 0.70 / 0.64. `523202` is a sound
target: the saved LUT and curve at the captured exposure reproduce `A_auto.png` /
`B_auto.png` on dark pixels to 1.00 / 1.03.

**The deep-space interior, closed doors: the lamps are right, the fill is the baked probe
cube (WOR-1818, 14 Dec).** Scene `clipper_default.blend` (bind pose, all doors closed,
entity palette), ship only, Cycles CPU 64 spp, the `poses.tsv` cameras; scripts
`ships/wor1818/cmp_closed.py`, `cube_fill.py`; renders `c1/`. Render/game, 8x8-block
medians, game bands dim (1e-4, 0.003] and lit (0.003, 0.03]:

| pose A / B | frame | dim | lit |
|---|---|---|---|
| direct only (Combined − DiffInd·DiffCol − GlossInd·GlossCol) | 0.21 / 0.16 | 0.18 / 0.19 | 0.85 / 0.66 |
| Cycles, full path tracing | 0.44 / 0.39 | 0.43 / 0.43 | 1.02 / 1.48 |
| direct + 2.5 · DiffCol · DiffuseCube(n) | 0.87–1.02 / 0.69–0.72 | 0.91–1.01 / 0.76–0.78 | 1.14–1.18 / 1.33 |

(The cube column's range is two face conventions, per face means.) So:
- **The lamp rule from WOR-1733 is right:** direct lamp pools match the game (lit surfaces
  0.85 / 0.66 from direct light alone). No lamp scale is needed.
- **The missing light is the probe, and the probe is a baked cubemap, not a runtime
  capture.** `TiledLight_SampleDiffuseProbe_Default` (`MergedTiledShadingUtility`) adds
  `DiffuseCubeArray(projectorMatrix · n) · light.color · probeWeightColor` to `ambientAcc`;
  the uploaded `light.color` 2.5 is the probe's `defaultState intensity`. The cube is the
  room's `*_cm_diff.dds` (BC6H UF16, 32² per face, one mip) shipped in the interior socpak
  beside the `cubemapTexture` (`*_cm.dds`, the specular cube). The habitation cube
  `environmentlight_probe-habs_cm_diff.dds` averages 0.0043 per channel (face means
  0.0030-0.0055), so the fill is ~albedo · 0.011. Cycles' one-bounce-of-our-lamps gives
  dim surfaces less than half of that.
- The specular probe term (`SpecCubeArray` at mip `MAXMIP · (1 − gloss)`, box-parallax
  corrected, × intensity × `specularMultiplier`) is not modelled here; it can only add light,
  so the cube rows are a lower bound. Both poses are inside 0.67-1.5x.
- Open, separate: the emissive drawer panel in pose B and the bed under the pose B lamp read
  hot (red in `c1/sbs_B.png`).

Data, `base_int_body_main.soc` (Clipper): 11 `EnvironmentProbe` entities, all `active = 1`
with `runtimeParams enable = 0`, each with its own baked `cubemapTexture` and default
intensity 1 (6), 2 (3), 2.5 (habitation), 4 (`EnvironmentLight`, cockpit); box
`sizeParams` (habitation 4.8 x 8 x 6 m), `attenuationFalloffMax` 0.3, aux / emergency
intensity 0.5. The exporter skips the whole entity class (`SKIP_ENTITY_CLASSES` in
`crates/starbreaker-3d/src/socpak.rs`), so neither the probe nor its cube reaches Blender.

**Rule for both deep-space cases:** sun `S = π · SunColor · SunSpectralRadianceToLuminance`
(WOR-2085, above; was `π · SunColor`); lamps as WOR-1733 (no scale);
interior ambient = albedo · DiffuseCube(n) · probe intensity inside the probe box, and no
path-traced bounce in its place. Rendering it needs the probe exported (contract) and an
add-on ambient term; tracked as WOR-1823.

**The yellow paint against the palette (WOR-1729).** The hull patch chroma in display
linear is r/g 1.56, b/g 0.30 in the render (`t = 1`) and 1.55 / 0.32 in the game, so the
palette hue (`clipper_yellow_black_white` primary, linear 0.672 / 0.309 / 0.060) and the
key's colour match the game. The hull/floor ratio stays 0.71x at every `k` (hull 0.90 /
floor 1.25 at `k = 2.5`), still inside the done line. A screenshot cannot tell paint
brightness from key light at the hull. The next step is a Diffuse Color pass split
(lesson M6) against a game shot where the paint and the floor share one light.

### Ambient lights (`lightType = Ambient`)

Same file, `isAmbient` branch, then `TiledShadingFragLib`
(`TiledLight_LightCallback_Forward`). The weight is
`w = saturate(1 - (d/R)^2)^2` (no bulb term, no inverse square), times
`dirFactor = C > 1 ? NdotL : 1`, chosen per channel (an HLSL vector select; WOR-1859
corrects "only when every channel is above 1"). `MergedTiledShading` runs the Ambient
lights after the probe loop and the environment occlusion, before the regular lights.
The light then does **not add** to the diffuse accumulator. It scales the ambient (probe / GI) term and
the specular accumulator in place:

```
ambientAcc  *= lerp(1, C, w * dirFactor)     # C = state colour * intensity
specularAcc *= lerp(1, C, w * dirFactor)
```

So an Ambient light is a local gain on indirect light: `C > 1` brightens the
probe light inside its radius, `C < 1` darkens it, and with no probe light under
it, it lights nothing. Neither the hangar nor the Clipper has any. The Hyun
cockpit has 11 (`LightGroup_bridge-*`, intensity 10 to 25, purple), and so does
Aurora Mk2 (`docs/star-citizen-lighting-research.md`).

Blender has no per-volume gain on indirect light, so an Ambient light gets **no
lamp** (exporter `scene.blend` and add-on, WOR-1448), the same as an
`affects_objects = false` light. Until then they were POINT lamps with the legacy
power (`intensity_cd * 4π/683`): 1015 W in the Hyun cockpit, 78% of all light in
Hyun shot 6 and 74 to 99% on the cockpit surfaces, with an inverse-square
falloff the engine does not have.

The baked probe fill (WOR-1825/1828) has the probe term as box emission, so the add-on
applies the gain there (WOR-1859, `importer/environment_probe_nodes.py`): the box
multiplies its emission by every reaching light's `lerp(1, C, w · dirFactor)` at the
rebuilt ray origin. The box hit has no surface normal, so `NdotL` is
`3/2 · saturate(ray · L)` (`env_probe_utils.AMBIENT_RAY_DIRECTION_SCALE`, the mean over
cosine-distributed diffuse rays). Hyun cockpit (pose `int_cockpit`, 2304 surface
points): gain median 3.03; this estimate gives est/true median 1.08 (p10 0.98, p90 1.49),
`NdotL = 1` gave 1.46 (p90 2.75). Rendered, the fill alone rose 2.73x (median of 16 px
blocks), and the PNG ship median rose from 0.16 to 0.29 (plain Cycles 0.43). Outside a baked
probe box an Ambient light still changes nothing.

## 2. Converting to Blender (measured)

Measured in Blender 5.3.1 Cycles (white Lambert plane, no bounces, Standard view):
a point light of power `P` W at distance `d` gives a pixel value of
`P / (4π² d²)` (1000 W at 2 m: 6.38 measured, 6.33 predicted); a spot light
gives the same value inside its cone (Blender does not concentrate spot power);
a sun of strength `S` gives `S / π`. So, to keep the Blender render in engine
scene units (1.0 = 1000 cd/m² before exposure):

| Engine light | Blender light | Power |
|---|---|---|
| Omni / SoftOmni | POINT, `shadow_soft_size = rb` | `P = 4π² · I · n²` per channel colour, `n = (R / rb_gpu) sqrt(phys(R))` |
| Projector | SPOT, same radius, cone from FOV, projector texture as gobo | same `P` |
| Planar | AREA RECTANGLE `planeWidth x planeHeight` | `P = π² · I · w · h / rb_gpu²`, `rb_gpu = (w + h) / 4` |
| any | cut-off at `lightRadius` | EEVEE `cutoff_distance = R`; Cycles: light node window below |

(`n` matches the lamp to the engine at the light radius `R`. It is exactly 1 for `t = 1`,
which is 92% of exported hangar lights and 96% of Clipper lights. Until WOR-4183 the
power was the far field `4π² · I / t²`, `n = 1/t`. A light with `t = 0` has no far field:
the engine's `denom = max(t d/rb - t, 0) + 1` is 1, so the light keeps `I / rb_gpu²` up to
the fade. Five Polaris lamps have `t = 0`; they got infinite power and Cycles rendered the
hull black. A lamp without a window has no `n` and keeps `4π² · I / t²`. The add-on's
`create_light` still uses `1/t²`, with a window that fits it.) Until WOR-1733 the
punctual power was `4π² · I · rb² / t²` and the Planar `π² · I · w · h` (the shader-only
reading of section 1); the GPU capture showed the engine divides by `rb_gpu²` first. The
camera-distance `K` of the capture is left out (`K` = 1): a static scene cannot follow the
camera, and the WOR-1733 re-render does not support it (see "The fix, re-rendered").

### Cycles window (WOR-1360)

Cycles has no light cut-off, and the power above is the far field. Both are
fixed by a light node tree on each Omni / SoftOmni / Projector lamp, measured
to work in Cycles on WOR-1355:

```
d        = length(shaded point in the lamp frame)   # the lamp centre, not Ray Length
strength = phys(d) * fade(d) * (d / (rb * n))^2    # f = 0.2, section 1; rb = rb_gpu
use_soft_falloff = off
```

With the power `4π² I n²`, the last factor turns the inverse square into the engine's
`I / rb_gpu² * phys(d) * fade(d)` for `d > rb_gpu`, for every `t` from 0. `rb` here is the
engine's `rb_gpu` (WOR-1733): `max(rb, 0.002)` for Omni / SoftOmni, that over
`tan(outer half-angle, at most 87.5°)` for a Projector (a projector with no angle gets no window). (Inside the
bulb Cycles' sphere light does not follow `1/d²`, so it is not exact there;
see "Large bulbs".)
The power stays as in the table, so EEVEE (which ignores light node trees and
uses `cutoff_distance = R`) is unchanged. With a projector gobo the
strength goes into the same Emission node the gobo colour drives.

Where it lives (built in WOR-1361): the exporter writes it into the
`scene.blend` lamp (`starbreaker-blend` `light_tree.rs`, called from
`blend_assembly`), because the add-on does not rebuild lamps when the file is
opened. The add-on's `create_light` (the `import_package` path) builds the same
tree from the record's `bulb_radius_m`, `attenuation_tweak` and `radius_m`
(`importer/light_power.py`); with the add-on's gobo group the window multiplies
the gobo strength. A lamp with a light radius not above 0 gets no window. The state switch does not touch
it: it holds no intensity. The graph, with `d` = `length` of the shaded point (the
point of "Light clip box"; see "Large bulbs" for why not Ray Length):
`g = (d/(rb n)) / (1 + t max(d/rb - 1, 0))`, `h = saturate((1 - d/R) / f)` (one
clamped Multiply Add), strength `(g h)^2`. Cycles 5.3.1, white plane, `rb = 0.2`,
`R = 8` (`blender_addon/tests/test_light_window_blender.py`): rendered over the
far field 1.000 at `0.5 R`, 0.250 at `0.9 R` (rule 0.25), 0.000 at `1.05 R`, the
same for the exporter's and the add-on's tree (0.998 / 0.249 with Ray Length and soft
falloff on, before WOR-1611).

### Large bulbs (WOR-1539, WOR-1611)

The window was first built with `d` = Light Path > Ray Length and Blender's soft falloff
on, and checked only with a 0.2 m bulb. With the hangar wall fills' bulb (`rb = 10 m`,
`t = 0.3`, `R = 80 m`, `I = 0.2`; white plane facing the light, no bounces, Cycles
5.3.1; the hangar has 45 lights with `rb >= 5 m`), over the rule `I phys(d) fade(d)`:

| d (m) | 12 | 15 | 20 | 30 | 45 | 60 |
|---|---|---|---|---|---|---|
| old: Ray Length, `use_soft_falloff` on (WOR-1539) | 0.69 | 0.77 | 0.85 | 0.92 | 0.96 | 0.98 |
| add-on tree now (WOR-1611) | 1.000 | 0.999 | 1.000 | 1.000 | 1.000 | 1.000 |
| exporter `scene.blend` lamp now (WOR-1611) | 1.000 | 0.999 | 1.000 | 1.000 | 1.000 | 1.000 |

Two causes, both fixed in both writers (WOR-1611):

1. Ray Length is the distance to the sampled point on the sphere, not to its centre,
   which is what the engine uses (`length(surfaceToLightCenterCR)`, `MergedTiledShading`).
   The window now reads `length` of the shaded point in the lamp frame (exporter
   `light_tree_point.rs` `centre_distance`, add-on `light_power.build_window`).
2. Blender's soft falloff dims a point light near its radius; the engine has no such
   term. Every lamp with the window has `use_soft_falloff` off (exporter
   `set_lamp_hard_falloff` on `LA_USE_SOFT_FALLOFF`, add-on `light_power.window_factor`).
   Neither change alone is enough: the centre distance with soft falloff on reads 0.59 at
   12 m, soft falloff off with Ray Length 0.07.

Not fixed: inside the bulb (`d < rb`) Cycles stays below the rule's `I NdotL` (0.04 /
0.25 / 0.81 at 2 / 5 / 9 m, WOR-1539): a sphere light does not light a point inside it
the way the engine's bulb term does, and no window factor is put in to hide that. Both
fixes make lamps brighter near large bulbs. Test:
`blender_addon/tests/test_light_window_blender.py` (`--big-bulb` probe, 1.2 to 6 `rb`,
within 1%, the add-on's and with `SB_LIGHT_WINDOW_BIG_BULB_PROBE_BLEND` the exporter's).

### Projector gobo lookup (WOR-1570)

The engine samples a projector's texture at the shaded point projected from the
light's centre (`MergedTiledShading`: `vProjTC = projectorMatrix * surfacePos`,
`SpotTexArray.SampleLevel(..., 0)` with a border sampler), so a gobo's edges stay
sharp whatever the bulb radius. Cycles' own spot UV comes from the sampled point
on the bulb: with `shadow_soft_size = rb` the gobo is averaged over the bulb as
seen from the point (`rb = 0.2` at 1.1 m spreads it by about ±0.1 in UV; the
Clipper's square soft-edge gobo read 0.18 instead of 0.014 at the engine-room
console glass, 35.5° off the axis of a 95° projector). Both writers therefore drive
the gobo Image Texture's Vector with the centre projection of the shaded point in
the lamp's frame (the point of "Light clip box"), keeping Cycles' orientation:
`u, v = 0.5 + 0.5 (x, y) / (-z tan(spot_size / 2))`, `u` along the lamp's +X.
Exporter `light_tree_point.rs`, add-on `light_power.build_gobo_uv`. Cycles 5.3.1
(`light_gobo_blender_probe.py`, 0.2 m bulb, turned lamp under a turned parent, a
sine pattern of period 1/6 so a blur shows): 0.0004 / 0.0008 off for the add-on /
exporter tree, 0.51 off with Cycles' own UV. On the Clipper shot 7 frame this moves
the console glass by 1% only: the gobo's bright square edge still crosses the top
of the glass, so the rest of that gap is not the lookup.

What the export and add-on do today (`socpak.rs`
`authored_light_intensity_to_candela`, add-on `_light_energy_to_blender`):
`P = I · 1500 · 4π/683 · 20 ≈ 552 · I` for point/spot, and
`P = I / 120` for area. Bulb radius and plane size do not enter the power, and
`shadow_soft_size` is derived from the attenuation radius. Compared with the
rule, a hangar flood (`rb = 0.5`) and a wall omni (`rb = 0.05`) of equal
intensity are 100x apart in the engine and equal in Blender. Both factors
(1500, 20) are on the WOR-1049 retirement list; this rule replaces them.

## 3. Lights that do not light surfaces

`LightComponentParams` has separate `affectsObjects` and `affectsFog` flags
(DataCore struct). The tiled surface loop has no fog-only light type; a light
with `affectsObjects = 0` is a flare / fog light. Counts in the LIVE data:

| Container | Lights | `affectsObjects = 0` |
|---|---:|---:|
| `hangar_xltop_001.soc` | 1501 | 568 (482 of them the `*_glow_omni` wall glows) |
| Clipper (all socpaks) | 345 (soc) | 0 |

Until WOR-1327 the export did not carry the flag, so the add-on lit the hangar
with 568 extra lights. The export now writes `affects_objects` and
`affects_fog` (contract: Light records).

## 4. Emissive surfaces

`ShadeLib.CalculateEmissive`: `emissive = glowColour * (materialGlow + instanceGlow)`,
with the material glow as `400 * glow²` (`common.MaterialGlowToLinearGlow`),
in the same scene units as the lights. The shader-graph export already encodes
glow this way (`starbreaker-shadergraph` `AttributeEncode::LinearGlow`).
Emissive surfaces also feed the engine's GI (`GlobalIllumination_Shared_Tracing`
calls `CalculateEmissive`), so in game a light panel does add bounce light;
Cycles does the same with emission shaders. With `K = 1`, lights and emission
share units and the ratio of a screen to a lit wall is fixed by the data.

### Instance glow of a GeomLink-linked brush (WOR-1463)

The shader adds `instData.glow * GlowFactor` to the material glow, in the same
linear units (`CalculateEmissive`; `instData.glow` is three raw half floats,
`FXConstantDefs.unpackGlow`). So a linked strip is as bright as an unlinked one
when its instance glow equals `400 * Glow²` of its `*_Unlinked` sibling: 25 for
`Decal_Glow_Unlinked` (`Glow` 0.25) and 36 for `Glow_Unlinked` (0.3) in
`drak_int_master_01`. The WOR-1381 working rule (state colour × `intensity` ×
`glowMultiplier`, factor 1) gives 0.01 to 0.5 for the Clipper's linked lights.

The CPU side is not in the shader cache. It was read from the LIVE game
executable (`CGeomLinkManager::AddGlow`, `CRenderProxy::AddGlowForSlot` and the
light render node's glow update; formulas paraphrased, nothing copied). The
light node computes an amount and hands it to the linked brush:

```
amount = colour * colour2 * glowMult * (1 + 1/r)^2 * S
colour   = state colour * intensity (the light colour); its Rec. 709 luminance
           in all three channels when the light has the flag that matches
           miscParams.linkIgnoresColor
colour2  = a second per-light RGB the node keeps (setter slot next to the
           light-style setters); assumed white at rest, not traced to data
glowMult = node field set from the third of three consecutive multipliers
           (specular, fog, glow), so miscParams.glowMultiplier
r        = bulb radius (setter clamps to >= 0.002 m); for a planar light
           r = (planeWidth + planeHeight) / 4
S        = omni:      4π r²
           projector: Ω r², Ω = 4 asin(sin²(a)), a = half FOV (clamped to
                      87.5°), the solid angle of the square frustum; or 4 r²
                      when a node flag (not yet mapped) is set; x 0.5 when the
                      projector has a texture
           planar:    planeWidth * planeHeight (setter clamps each to >= 0.004)
```

For omni and projector lights `(1 + 1/r)² r² = (1 + r)²`, so the amount is the
light colour × `glowMultiplier` × solid angle × `(1 + r)²`. The brush side tags
the amount with a unit byte (the light sends 2, which passes unchanged; 1 and 3
are divided by π, 5 is multiplied by 0.001, 0 is no glow), clamps it, rounds it
to steps of 1/512 and stores it per render object. Only then does the shader
multiply by the per-material `GlowFactor`
(`PM_TintOverWrite_Opacity_fAlphaRef_GlowFactor.w`, material constant id
`0x1f`). It is not a material attribute; the CPU picks it from a flag
(WOR-1466, LIVE `StarCitizen.exe`, `SRenderShaderResources::MT_UpdateConstants`):
0 without the linked-glow flag `MtlFlags` 0x8000, 1 with it, 2 with it and a
`TexSlot1` texture. The shader graph export derives it the same way
(`$GlowFactor`, WOR-1463). `Glow_Linked` has both, so its factor is 2; the
LayerBlend_V2 packer stores the same value as its `glowFactor`.

For the Clipper strips (projectors, bulb 0.2 m, FOV 90°, textured), `S (1 +
1/r)² ≈ 0.5 × 2.09 × 1.44 ≈ 1.5`: the amount is only about 1.5× the WOR-1381
value, and `GlowFactor` 2 doubles it (about 0.6 for a 0.2 light): still far
below the unlinked siblings' 25 to 36. The WOR-1382 probe measured at exposure 0
against the image mean, which a thin strip barely moves: the strip at glow
0.05 is about 16× that image's mean (0.003). Metered to middle grey by the
engine's auto exposure (section 6), such a strip may already clip white. So the comparison has to be made with `--exposure auto` before any
further factor is looked for.

Built in WOR-1524 (exporter `blend_assembly/instance_glow.rs`, add-on
`runtime/instance_glow.py`; contract: Light Records), with `colour2` taken as
white and the projector `4 r²` flag as unset; the unit-byte clamp and the 1/512
rounding are not applied. The export now carries `miscParams.linkIgnoresColor`
as `link_ignores_color`. On the Clipper the term is 0.25 to 3.5 for projectors,
12.6 to 33 for omnis and 0.7 to 4.2 for planar lights, so a linked strip now
glows at about 0.01 to 2.6. That is still far below the unlinked siblings'
25 to 36, and it hardly changes the interior light level (section 5,
"Interior light level (WOR-1524)").

## 5. Ambient and reflections

- Hangar (`hangar_xltop_001.soc`): `EnvironmentProbe` entities
  (`EntityComponentEnvironmentLight`) with `runtimeGBuffer = 1`,
  `numDiffuseBounce = 0`, `cubemapTexture = ""`, box projection, default state
  `intensity = 1`. Four more `EnvironmentLight` entities are `active = 0`.
- Clipper (`base_int_body_main.soc`): 11 probes, default intensity
  1 (6), 2 (3), 2.5 (1) and 4 (1). **Corrected (WOR-1818):** they are baked,
  not runtime: `runtimeParams enable = 0`, and each has a `cubemapTexture`
  (`*_cm.dds`) with a `*_cm_diff.dds` beside it in the socpak. The capture
  uploads the probe with colour = intensity and the shader samples the baked
  diffuse cube; that fill matches the deep-space interior (section 1, "The
  deep-space interior, closed doors"). The paragraph below holds only for probes
  with an empty `cubemapTexture` (the hangar):
- For those there is **no baked cubemap** to export: the engine renders the probes at
  run time from the lit scene. Indirect light in the game is that capture
  (one bounce of the same lights and emissives) plus the GI system. In Blender
  the match is Cycles path tracing with diffuse bounces, not an HDRI or a
  world colour. The Blender world should be black inside a hangar or ship.
- Gap: a probe with `intensity > 1` scales indirect light inside its box
  (up to x4 in one Clipper volume), and an Ambient light scales it inside its
  radius (section 1). Cycles has no per-volume indirect gain; neither is
  rendered, flagged here. With GI on, both gains mostly drop out (next section).

### With GI on (WOR-1514)

Sources: `TiledShadingFragLib` (`TiledForwardShading`), `MergedTiledShading`
(`TiledLight_MainLoop`, `TiledLight_ProcessEnvProbe`), `MergedTiledShadingUtility`,
`GlobalIllumination_EnvProbeCache`, `GlobalIllumination_Shared_Tracing`,
`GlobalIllumination_Shared_ScreenLighting`.

- The engine has **no constant ambient or fill term** for an indoor surface.
  `ambientAcc` gets only: diffuse probes (`DiffuseCubeArray` irradiance x probe
  colour, that is the probe `intensity`), and sky irradiance for pixels outside
  every clip volume (`IsOutsidePixel`), weighted by `1 - probeWeightSum`.
- With GI on, a surface closer than the GI far distance (`bDeferredGI`) skips
  diffuse and specular probes and sets `noAmbient`. Its indirect diffuse is the GI
  result (`GIOpaqueForward_Diffuse`), added after the light loop.
- The GI is multi-bounce. The env-probe radiance cache shades each texel with
  direct light plus bounce rays into the same cache (`ShadeEPRC_BounceLighting`:
  `directRadiance + indirectRadiance`), and the screen tracer reuses last frame's
  lit image (`GetScreenLighting`). The probe colour scale (`GetColorScale`) is used
  only when a GI ray hits nothing (`GILight_SampleLightCacheOrCubemap` fallback).
  So in an enclosed interior the probe `intensity` does not scale GI light.
- In the forward path, Ambient lights multiply `ambientAcc`, which is 0 under GI
  (`noAmbient`), so they do nothing there. The opaque deferred composite is not in
  the shader cache. Whether Ambient lights scale opaque GI light is still unknown.
- So the Blender match for an interior with GI on is Cycles path tracing with a black
  world, as built. Measured on Clipper shot 6 (Cycles, 64 samples, no denoise, light
  groups; the corridor walls are the pixels with a world normal near horizontal):
  diffuse bounces 4 and 32 give the same wall median to 4 digits (5.06e-5). Diffuse
  indirect light is 16% of it (4.24e-5 without it). Of the light on the walls (summed
  over the pixels), 51% is hangar light through the open door, 43% ship emissive
  meshes, 3% ship point lights, 2% ship spots and 1% ship area lights. The ship point
  lights reach most of the wall (mean share per pixel 40%), but at a low level.
  Scripts and outputs: `ships/wor1452/work/wor1514/` (`render_passes.py`, `analyse.py`).
- The Clipper has no Ambient lights (section 1), so WOR-1448 removed no light from
  the Clipper scene. The dark Clipper interior of WOR-1452 is not a missing ambient
  term (`docs/game-tone-map-and-exposure.md`, "Interior fill light (WOR-1514)").

### Deep space: the system nebula is the only ambient (WOR-1847)

Question: what lights the side of a ship away from the star in deep space
(WOR-1845 `ext_shadow_left`, render black, game "dim but lit"). Evidence: the
WOR-1821 captures (`reference/in-game/<Ship>/space/rdc_*`), shader source, LIVE
4.10.201 data. Scripts: `ships/wor1847/` (`sl.py` light list, `avg.py` face
means, `hdr.py` / `bg.py` game levels, `pred.py` shadow-side estimate).

- **Planet sky irradiance is 0 here.** `MergedTiledShading` adds sky irradiance
  only through `TILEDLIGHTCALLBACK_SKYIRRADIANCE`, which is
  `Scattering.irradianceAtP` (`TiledShadingFragLib`): the planet atmosphere.
  `DaySkyIrradianceBoost` / `NightSkyIrradianceBoost` belong to that atmosphere
  model (`PlanetAtmosphericsSharedHelpers.GetIrradianceBoost`, and the
  `GetSkyIrradianceCorrection` for water). With no planet near they scale 0.
- **No global probe.** Slot 0 of `TiledLightsShadeInfoCB` (where
  `TiledLight_MainLoop` looks for `TILEDLIGHT_TYPE_GLOBAL_PROBE` = 1) is
  `INVALID` in all four captures. (The RenderDoc text dump prints only 2 of the
  803 entries; decode the `.bin`, 80 bytes per light.)
- **One engine-placed runtime probe.** Every capture has a type-12 probe with
  `radiusRcp` 5.7735e-6 (a 100 km box: 1/(√3 · 100 km)), colour 1, alpha 1.
  In world coordinates it sits at the same point in the Clipper and the Hyun
  session, within about 1 m: the `goto` arrival point (-20e9, -25e9, -12e9) m
  plus about (0, 12, 5) m. So the engine placed it where the player arrived; it
  is not ship or system data. Like every runtime probe it captures the scene
  around it (section 5), and out here that scene is the sky.
- **The sky is the system skybox.** `ObjectContainers/PU/system/pyro/pyroskybox.socpak`
  (type "Skybox OC", radius 1e12): the box mesh
  `objects/space/2d/skybox/gasfield/pu_spacescape_box.cgf` with material
  `objects/space/2d/skybox/pyro/pyro_system_gas.mtl`, plus a `Starfield` entity
  (`Materials/starfield/pu/pu_starfield_pyro`). The material has seven sub-materials:
  six faces (`right left front back down up`), shader `DistanceNebula`, each with one face
  texture `Textures/PU/spacescaping/system/pyro_sys_neb_<face>.tif` (BC7 sRGB,
  2048²), `Glow` 0.01, `Opacity` 0.6 — the `down` face's file is `pyro_sys_neb_bot.tif`,
  not `_down`, so read the paths from the material, not from this pattern. The seventh
  (`SubMtl7`) is shader `NoDraw`; an export skips it by shader, not by count.
- **Radiance from data.** `DistanceNebulaPS`: `rgb = texel.rgb · MatDifColor ·
  MatEmissiveColor.a`, alpha-blended with `texel.a · Opacity`. `MatEmissiveColor.a`
  is `400 · Glow²` = 0.04 (the binding tables' `linear_glow`). So
  `L = 0.024 · texel_linear · texel.a`. Face means (mip 3, linear, × alpha):
  front 0.058 / 0.019 / 0.006, right 0.043, left 0.027, back 0.027, up 0.010,
  down 0.007 (red). The all-face luminance gives `L` ≈ **3.2e-4**.
- **Checked against the game HDR.** The background median of the tone-map input
  EXR (no ship pixels) is 2.85e-4 / 2.98e-4 (Clipper front34 / panel_close) and
  2.54e-4 / 2.82e-4 (Hyun), against 3.1-3.2e-4 from the data. They agree to
  about 10%, with no hand scale. The starfield adds almost nothing to the median.
- **What the shadow side gets.** For a −x normal the cosine-weighted nebula gives
  `E/π` ≈ 3.0e-4 (luminance), so a diffuse surface shows about `albedo · 3e-4`.
  That is about 1/1000 of the star (`SunColor` luminance 0.90), and darker than
  the background. The game PNG shows exactly that: the shadow-side hull is
  darker than the nebula behind it.
- **The PNG route cannot measure this level.** In every `*_lock.png` the
  background reads a flat 0.0019-0.0021 linear (sRGB 8-bit 4-13, median 7) in
  every view direction, although the faces differ 8x and the HDR background is
  2.5-3e-4. The grading LUT (not modelled in `display_map`) lifts black by about
  7x. So the `ext_shadow_left` 0.01 / 0.00 ratio measures the LUT's black lift,
  not missing light. With the nebula added (`pred.py`: render + Diffuse Color ·
  `E/π`) the PNG ratio only moves 0.011 → 0.017 (Clipper), 0.000 → 0.005 (Hyun).
  To judge the shadow side, use an HDR capture at that pose, or model the LUT.
- **Can the export carry it?** Yes, from data: the skybox OC of the system, its
  six face textures and `400 · Glow² · Opacity`. In Blender that is a world
  (background) shader with the six faces by direction, at that strength. The
  runtime probe and the GI ray misses are captures of that sky, so Cycles path
  tracing with that world gives the same light, on the hull and through the
  canopy (cockpit). Open: which world axis each face takes, and the UV
  orientation of each face (read them from `pu_spacescape_box.cgf` and the OC
  placement in the system container); near a planet the
  `pyro_planet_spacescapes/*` containers and the planet atmosphere add more.
  Other systems have their own skybox OC (same rule, other textures).


### Interior light level (WOR-1524)

What sets the Clipper interior's own light, checked against the rules above on the
WOR-1452 scene (`ships/wor1452/clipper.blend`, shots 6 and 7):

- **Ship lamps follow the rule.** Lamp by lamp at points on the shot 6 corridor
  walls: the scene.blend power is `4π² I rb²` (a cabin projector `I = 1, rb = 0.2`
  is 1.58 W, `I = 0.5` is 0.79 W), and the strongest projectors that reach the
  walls are occluded by the bulkheads. The walls get about 3e-4 scene units of
  direct lamp light, as the render's light groups show. No lamp is missing; most
  projectors point at the floor.
- **Unlinked emissives follow the rule** (`400 Glow²`: 25 for
  `Decal_Glow_Unlinked`, 16 for `Decal_Button_Glow_Unlinked`). They give most of
  the ship-emissive share of the wall light (26 to 34% at the walls, 62% at the
  ceiling).
- **Linked emissives** were the one part not built (section 4). With it built the
  medians move by 3 to 9% on Clipper 6 and 7 and not at all on Hyun 6
  (`exposure_fit.py`, below).

Within one frame (exposure cancels), against the hangar seen through the Clipper 6
canopy, the render's walls and floor are 4.3 to 8.4x too dark and its ceiling is
right (1.03x). Corridor walls lit by the lamps and the unlinked strips are too
dark; the ceiling, which the strips light directly, is right. Open causes, none
found in the ship data: the hangar side of the ratio (WOR-1517: hangar walls 5 to
21x too bright against the hull), and the CPU light constant `K` (section 1), which
would scale every lamp against every emissive. Scripts and outputs:
`ships/wor1452/work/wor1524/`.

## 6. Exposure

Auto exposure, histogram metered to middle grey with an EV-dependent
compensation (`docs/game-tone-map-and-exposure.md`). There is no fixed hangar
exposure in the data. The `OpticsExposure` CPU constants are not in the P4k. They are
`r_Exposure*` CVar defaults in `StarCitizen.exe` (WOR-1525). Each screenshot has its own
exposure. The compare renders meter each shot with the engine's rule, the exe's
EV-compensation curve and discard (`render_shots.py --exposure auto`, WOR-1389 and WOR-1525;
the constants are registered in `docs/game-tone-map-and-exposure.md`).

## 7. How to test with the reference shots

- Compare ratios **within one frame**. Shot `clipper_apis_1.png` has floor,
  wall and paint in one frame; that is a valid test. `newbab_xltop_8_floor.png`
  and `newbab_xltop_8_wall.png` are two frames with two auto exposures, so the
  floor/wall ratio across them is not defined unless exposure was locked when
  they were taken (question on WOR-1318).
- Undo `ToSRGB` and keep both patches below display 0.5 (linear part of the
  tone curve), then compare linear ratios. Exposure cancels in the ratio.
- In Blender: world black, the light rule of section 2, `affects_objects =
  false` lights off, Cycles with bounces, Standard view; read linear EXR values.

## Status

| Item | Owner | State |
|---|---|---|
| `affects_objects` / `affects_fog` in the export | exporter | done (WOR-1327) |
| Ambient lights get no lamp (they scale the ambient term, add no light) | exporter `scene.blend` + add-on `light_power.makes_lamp` | done (WOR-1448) |
| Ambient-light gain on the baked probe fill (`NdotL` from the ray: `3/2 · saturate(ray · L)`) | add-on `importer/environment_probe_nodes.py` | done (WOR-1859); glossy rays use the same estimate, not measured |
| power from `I / t²` / `I · w h / rb_gpu²` (WOR-1733; was `I · rb²` / `I · area`), window on `rb_gpu`, soft size = `rb`, skip `affects_objects = false`, EEVEE cut-off = `lightRadius` | exporter `scene.blend` lamps (`blend_assembly/light_power.rs`) + add-on (`importer/light_power.py`, state switch) | done (WOR-1331) |
| retire `LIGHT_AUTHORED_INTENSITY_SCALE`, `AMBIENT_PROXY_DIRECT_FACTOR`, `LIGHT_VISUAL_GAIN` | exporter + add-on | after the add-on uses the rule (WOR-1049) |
| Cycles window `phys * fade * (d / (rb n))^2`, `f = 0.2` stand-in | exporter lamp node tree + add-on `create_light` | done (WOR-1360 rule, WOR-1361 build) |
| `K`, planar size, shot-8 exposure | Tom | WOR-1318 |
| instance glow of a linked brush: light-side geometry term (section 4) | exporter `blend_assembly/instance_glow.rs` + add-on `runtime/instance_glow.py` | built (WOR-1524) with `colour2` = white and the projector `4 r²` flag unset (both still unknown); `link_ignores_color` exported. `GlowFactor` built in the shader graph (WOR-1463) |
| Planar lights: distance window `fade(d)` in Cycles | exporter lamp node tree (`light_tree.rs` `PlanarWindow`) + add-on `create_light` | exporter built (WOR-1517); add-on open |
| light clip box (`RelativeClipBounds`, `ClipFadeAABB`) in the export and the Cycles lamp tree | exporter: `clip_box` light field (`socpak/light_clip_box.rs`), lamp node tree (`starbreaker-blend` `light_tree_clip.rs`); add-on `create_light` | exporter built (WOR-1517); add-on open |
| render comparison against shot 1 | add-on | window only: bg/hull 2.31 -> 0.83 with `f = 0.2` (WOR-1361); albedo still open (WOR-1359) |
| shot 1 wall fills ~3x over the game against the keys | fit found, unproven | WOR-1683: the wall/hull gap fits the engine lighting with `attenuationTweak` = 1 (3.68 to 1.29, and the wall error no longer grows with distance); not proven from CPU code, exporter unchanged. WOR-1729: the uniform ~0.55x fits one global light scale `k` of 2 to 2.5 (render luminance about 1.2 EV under the engine's against the exe curve), which puts the Clipper 1, 4, 5 and 7 matched cameras in 0.67-1.5x. Cause not found (meter mode 3 has the wrong sign; lamps-only vs all light untested). The small-`t` lamps light under 1.3% of any matched frame, so `t = 1` cannot be tested there. Paint hue matches. WOR-1731: not the display pass (no gamma bend, no clipping at 255); no light-scale CVar; the exe without symbols does not reach the lamp upload. Captures raised to the owner. WOR-1733: the capture profile has Gamma, Brightness and Contrast at default, SDR output. WOR-1733 scripted shots with the game's HDR target: the meter is right (1.07-1.24x on the game's own target); in pose A the factor is on all light (emitters on the line with the walls), but in target units it is about 30x there, not 2.3x, so it does not fit the hangar fit. WOR-1733 lamp upload read from the capture: default state; `f` = 0.2 and `t` = 1 on every uploaded lamp; `C = I colour / rb_gpu^2 * K` (exact `rb_gpu` rules per type; `K` ≈ 1 beyond ~3-4 m from the camera, dimmer nearer), so the game's light is `K I`, independent of bulb size, while the export is ∝ `I rb^2`: the gap is `1/rb^2` (room rb 0.2: ~25x; hangar floods rb 0.5: ~4x). Exporter fix pending a hangar re-check. WOR-1818: exposure chain read whole from the capture (scene meter matches; mode 3 = incident clamped to scene −1.5/+1 EV, +1 in A/B; the 1.46x is the grading LUT's shadow lift). The chain reproduces poses A/B (k 2.9/3.25 against 2.6/3.2 absolute). Under it, the ship lamps want ~3x in deep space and 0.05-0.16x in the hangar hand shots 6/7, and the hangar keys want 1.4 to >8x. No single lamp rule or exposure step fits. Aux/emergency states ruled out by hue. Needs a hangar-session capture (owner card). No hand scale. WOR-1818 space scene (WOR-1821 captures): the exterior matches with the star alone (`S = π · SunColor`, 0.94-1.03, entity palette `drak_clipper_default`); the WOR-1733 A/B renders carried hangar light (ship only: 0.27); no GI in the capture, one probe at 2.5 (+30%); the game's 27 uploaded lamps alone, unshadowed, give lit surfaces 0.13 although C, falloff and Lambert match the export. Interior factor ~3.5x unexplained. Resolved 14 Dec: the open door in the render caused the 7x (WOR-1822); with doors closed the direct lamps match (lit 1.02 / 0.85 direct-only), and the dim-surface gap is the baked probe diffuse cube × intensity (A 0.87-1.02, B 0.69-0.72). Lamp rule unchanged |
| baked environment probes (`EnvironmentProbe`: box, intensity per state, `*_cm_diff.dds` / `*_cm.dds`) in the export, and an add-on ambient term `albedo · DiffuseCube(n) · intensity` inside the box in place of path-traced bounce | exporter (`socpak.rs` skips `EnvironmentLight` today) + add-on; contract change with the add-on owner | open (WOR-1823) |
