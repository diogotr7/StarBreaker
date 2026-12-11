# Game tone map and exposure (SDR output)

How Star Engine turns the HDR scene colour into the 8-bit image a screenshot
captures. Use it to make a Blender render comparable to a game screenshot
(WOR-1317 shader compare). Read from the game's own shader cache (LIVE build,
grammar cache `0x00b222be`) with the StarBreaker MCP `shader_source` /
`shader_search` tools. Formulas are paraphrased here; the decoded source is
game content and is not committed.

## Where it lives

| Step | Shader bin | Function |
|---|---|---|
| Final scene pass | `HDRPostProcess` (effect) | `HDRFinalScenePS`, `DisplayMapping` |
| Tone curve | `Tonemapping` (include) | `HuePreservingShoulder` |
| sRGB encode, luminance | `common` (include) | `ToSRGB`, `GetLuminance` |
| Exposure state and EV maths | `OpticsExposure` (include) | `FrameState`, `CalculateLogLumTarget`, `CalculateEVCompensation`, `PigmentAdaptation`, `PupilAdaptation` |
| Metering | `Histogram` (include) | 256-bucket log-luminance histogram |
| Same exposure rule, on one texture | `renderToTextureLib` (include) | `RTT_CalculateLDRExposure` |

## The final pass, in order (`HDRFinalScenePS`)

1. `c = lerp(scene, bloom, optics.x)`, then add sun shafts and flares.
2. `c *= vignette * exposure`. `exposure` = `FrameState.exposure` (auto-exposure, below).
3. Optional grading LUT (32³), only in the `%_RT_SAMPLE3` permutation.
4. `DisplayMapping`: `c = HuePreservingShoulder(c, curveParams.x, curveParams.y, curveParams.z)`,
   then `out = ToSRGB(saturate(c))` (SDR; the HDR-output permutation skips the sRGB encode).
5. Dither / film grain (`dither.x` strength).

Without the developer-options permutation (`%_RT_SAMPLE2`), the shader fixes
`nDisplayCurve = 1` (the `HuePreservingShoulder` curve, not the 2023 variant)
and histogram exposure on.

## Tone curve: `HuePreservingShoulder(col, maxNits, refWhite, toeScale)`

For SDR, `maxNits = 80` and `refWhite = 1`: every SDR call site that passes
literals uses exactly these (`UIPlane`, `UIMesh` non-HDR path; GI debug views
use `MaxDisplayNitsLDR = 80` from `Tonemapping`). With those values:

```
L      = 1                         # maxDisplayLum = (80 / 1) / 80
m      = max(r, g, b, 1e-6)        # brightest channel
ratio  = col / m
ks     = L - 0.5 = 0.5             # shoulder start
toe    = lerp(m^(1 + 0.1*toeScale), m, smoothstep(0, 0.15, m))
m'     = m < ks ? toe : ks + (L - ks) * (1 - exp(-(m - ks)/(L - ks)))
         # -> 0.5 + 0.5*(1 - exp(-2*(m - 0.5)))
e      = (3,3,3); e.rg = lerp(e.rg, (2.0, 2.2), sat(max(ratio.r, ratio.g) - 3*ratio.b))
                  e.rg = lerp(e.rg, (5.0, 2.0), sat(ratio.b - max(3*ratio.r, ratio.g)))
avg    = (r + g + b) / 3
ratio  = lerp(ratio, 1, (avg / ((L - 0.2) + avg))^e)   # desaturate towards white as it brightens
out    = m' * ratio * refWhite
```

- Below 0.5 the max channel is unchanged (apart from the toe when `toeScale > 0`).
  The desaturation term still acts there, but weakly: for a grey-ish patch at
  `avg = 0.2` the blend weight is `(0.2/1.0)^3 = 0.008`.
- It approaches 1.0 asymptotically: white point is display 1.0 = 80 nits.
- It is hue-preserving (works on the max channel) but blends bright colours to
  white with per-hue exponents `e`.
- `toeScale` (`curveParams.z`) is set by the engine on the CPU and is **not
  known** from the shader cache. With `toeScale = 0` the toe is exactly linear.

## sRGB output (`common.ToSRGB`)

Standard piecewise sRGB: `12.92*x` below `0.0031308`, else `1.055*x^(1/2.4) - 0.055`.
Luminance weights (`GetLuminance`): Rec.709 `0.2126, 0.7152, 0.0722`.

## Units

`common` defines `HDR_LUMINANCE_SCALE = 1000` and `LOG2_LUMINANCE_TO_EV = 3`;
`OpticsExposure.LogLumToEV(logL) = logL + 3 + log2(1000)`. So a scene-buffer
value of 1.0 is 1000 cd/m², and `EV = log2(nits * 8)` (the usual EV100
relation). After exposure, display value 1.0 = 80 nits (`HDRFinalDebugScenePS`
reports nits as `luminance(scene * exposure) * 80`).

## Auto-exposure

`Histogram`: 256 buckets of log2 luminance over `[-14, 16]`; the darkest
`nDiscardDark` and brightest `nDiscardBright` samples are dropped, the rest give
the metered log luminance: the sample-weighted mean of the kept **bucket centres**
(`ParallelReduce`; `ParallelReduce_Range` also keeps only buckets within
`dynamicRange` of the brightest). A sample's weight is the solid angle of its pixel
(`HistogramDebug`: `CalcProjectedPixelArea`, `QuantizeSolidAngle`), so the frame
centre counts more than its corners. The exposure rule (spelled out in
`RTT_CalculateLDRExposure`, which uses the same `OpticsExposure` helpers):

```
logTarget = lerp(logMetered, clamp(manualLogLumTarget, -14, 16), manualBlendAmt)
            # only when a manual target is set; else logMetered
EV        = logTarget + 3 + log2(1000)
evComp    = piecewise linear in EV: slopes/intercepts .x (EV<4), .y (<8), .z (<12), .w (>=12)
            # blended with manualEVComp by manualBlendAmt when set
exposure  = clamp(0.18 / 2^(logTarget - evComp), minExposure, maxExposure)
```

So the game exposes the metered scene to middle grey 0.18, shifted by an
EV-dependent compensation. Over time it adapts with two exponential decays
(`PigmentAdaptation`: separate dark/bright half-lives; `PupilAdaptation`:
range-limited), stored in `FrameState`.

## What the shader cache does NOT give

These are engine CPU constants (`SExposureParams`, `CB_ToneMapping`), not in the
shader cache, not in DataCore (no exposure types) and not as files in the P4k:

- the EV-compensation slopes / intercepts, `minExposure` / `maxExposure`;
- the histogram discard counts;
- `curveParams.z` (toe), bloom amount `optics.x`, grain strength `dither.x`;
- the actual exposure of a given frame (it depends on what the camera sees).

## How to use it for the compare

- Blender side: render linear scene-referred colour, then apply
  `HuePreservingShoulder(c * exposure, 80, 1, 0)` and `ToSRGB`. Blender's own
  "Standard" view transform is sRGB without a shoulder; "Filmic"/"AgX" are not
  the game curve.
- `exposure`: `render_shots.py --exposure auto` (the default, WOR-1389) meters
  each render as above (`blender_addon/starbreaker_addon/runtime/auto_exposure.py`) with the
  neutral constants registered below. This is the engine's rule on the Blender
  scene, so where the scene's light distribution differs from the game's (a
  missing light term, a too-bright rig floor), the exposure differs with it: that
  is a finding about the scene, not a reason to pick an exposure by eye.
  Colour **ratios** (the plan's Step 3) depend on exposure only through the weak
  desaturation term while both patches stay below the shoulder; compare ratios
  in linear space (undo `ToSRGB` first).
- Add-on (any imported scene, WOR-1392): the N-panel's **Meter Exposure**
  (`starbreaker.meter_exposure`, `runtime/view_exposure.py`) renders the scene
  camera once, meters the linear render with the same `auto_exposure.py`, and
  sets only Color Management: `exposure = log2(exposure)` stops, view transform
  Standard, look None. Blender has no per-frame auto exposure, so it is run again
  when the camera or the lights change. Materials and lights are not touched.
- Bloom, vignette, grain and chromatic aberration: the plan's capture settings
  turn the optional ones off; bloom stays on in the game.

## Registered assumptions for the compare (WOR-1389)

The metering compute pass (the one that fills `FrameState`) is not in the shader
cache, and its CPU constants are not in the P4k (searched: `Engine/Config/**/*.cfg`
has only `r_HDRRendering = 2` and `r_HDREyeAdaptationCache = 0`; no DataCore type,
no file). No published default exists for this CIG-specific struct, so the compare
takes the neutral value of each, which leaves the shader's own rule unchanged:

| Constant | Taken | Effect |
|---|---|---|
| `autoEVCompSlopes` / `autoEVCompIntercepts` | 0 | no EV compensation: the metered scene goes to 0.18 |
| `nDiscardDark` / `nDiscardBright` | 0 | every pixel counts |
| `minExposure` / `maxExposure` | 0 / unbounded | no clamp |
| `dynamicRange` (`ParallelReduce_Range`) | not used | plain `ParallelReduce` |
| manual target / blend | off | |
| adaptation half-lives | not used | a screenshot is a settled frame |

Replace a row when evidence turns up (for example, an implied EV compensation that
is the same function of EV across many shots of a correctly lit scene).

### Evidence against the neutral constants (WOR-1448)

With the neutral constants, every game screenshot would meter to middle grey:
the solid-angle-weighted geometric mean of its display-linear luminance (sRGB
undone, shoulder inverted, horizontal FOV 70°) would be about 0.18. None does:

| Frames (`reference/in-game/`) | Geometric mean | EV below the neutral rule |
|---|---|---|
| Clipper 4, 5 (close views of the hull) | 0.11, 0.07 | 0.7, 1.3 |
| Hangar, Clipper 1, 2, 3, 9, 10, Hyun 1, 2, 3, 4, 9_front | 0.022 to 0.047 | 1.9 to 3.0 |
| Clipper 7 (corridor), Hyun 6 (cockpit) | 0.0074, 0.0099 | 4.6, 4.2 |
| Clipper 6 (corridor to the cockpit) | 0.0044 | 5.4 |

Darker scenes are kept darker. This fits an EV compensation that falls with EV,
or a `maxExposure` clamp. It does not fit a dark discard: the discard needed for
0.18 varies from 18% to 97% between frames. Fitting the curve needs scene EVs
from renders whose lighting is right, so the hangar rig (WOR-1425) must be
fixed first. Until then, a dark interior with `--exposure auto` comes out
4 to 5 EV too bright. With the exposure set so that the render's frame mean
equals the game frame's, the Clipper shot 6 interior is 0.62x and 0.83x of the
game (median, left and right walls), against 19x and 27x with the neutral rule.

### Fit against renders (WOR-1452): not settled, the rows above stay

Eight shots with a game frame were rendered on the rig with the WOR-1425 and
WOR-1448 fixes (`build_ship_scene.py`, `render_shots.py`, 960x540, 64 samples).
The tool is `blender_addon/scripts/shader_compare/exposure_fit.py`. Cameras:
Clipper 1, Hyun 3 and 9_front came from the camera solve. The other cameras were
placed by hand, from the ship's geometry and preview renders: Clipper 6, 7 and
Hyun 6 are close to the game view, Clipper 4 and 5 are rough. The game exposure
is `neutral exposure * 2^evComp`, in the render's units.

| Shot | Scene EV | evComp (frame) | Game exposure |
|---|---|---|---|
| Clipper 7 (corridor, aft) | 0.04 | -4.61 | 57.3 |
| Clipper 6 (corridor, forward) | 1.18 | -5.33 | 15.7 |
| Hyun 6 (cockpit) | 3.96 | -4.24 | 4.9 |
| Hyun 9_front, 3 (hangar) | 4.95, 5.03 | -3.06, -2.97 | 5.6, 5.6 |
| Clipper 5 (hull, rough camera) | 5.33 | -1.32 | 14.3 |
| Clipper 1 (hangar) | 5.59 | -2.79 | 4.4 |
| Clipper 4 (hull, rough camera) | 7.19 | -0.65 | 6.3 |

- **One exposure.** Five shots (Hyun 3, 6, 9_front; Clipper 1, 4) imply the same
  exposure within ±0.3 EV (4.4 to 6.3, mean 5.2). That fits `evComp = EV + c`
  (slope 1) or `minExposure = maxExposure` over EV 4 to 7. At that exposure the
  Clipper interior renders are 5 to 14x too dark (median), so the Clipper interior
  scene in Blender is darker against the hangar than in the game.
- **One line.** All eight fit `evComp = 0.58 * EV - 5.54` with an RMS error of 0.74 EV.
  Left-one-out errors are up to 2 EV. The Clipper 6 median is 0.86x / 0.91x of the
  game, but the Hyun 6 median is 2.8x / 5.0x.
- Neither rule meets the WOR-1448 done line: Clipper 6 and Hyun 6 interior medians
  within 1.5x of the game.
- The two rules differ only in how dark the Clipper interior render is. In those
  renders, 28% (shot 6) and 43% (shot 7) of the frame's weight is below the
  histogram floor (`bucket0_fraction`). At the game-matched exposure, the 5th
  percentile is 2.5x darker than the game's, while the 95th percentile matches. That
  is unlit surface with no fill light. The Ambient lights scale the engine's ambient
  term (WOR-1448), and the render has no term in their place.
- So these renders cannot tell the exposure rule apart from the interior lighting.
  Fix the interior fill first, then run `exposure_fit.py` again.

### Interior fill light (WOR-1514): no engine term is missing

WOR-1514 looked for the engine's ambient term in the shader cache
(`docs/engine-light-ambient-exposure-rule.md`, section 5, "With GI on"). There is no
constant fill term. With GI on, indirect light is multi-bounce GI, which Cycles
already renders: on Clipper shot 6, 32 diffuse bounces give the same result as 4.
The Clipper has no Ambient lights, so WOR-1448 removed nothing from it. The
`bucket0_fraction` of shots 6 and 7 is not black pixels: the corridor median is
1.4e-4 scene units, and the 27% under the histogram floor `2^-14` lies between
`2^-16` and `2^-14` (1st percentile 1.5e-5): dim, not unlit.

So the renders stay as they are, and the rows above stay. The two rules still differ
only in how dark the Clipper interior is, and that gap is now open in two places:

- the light level of the Clipper interior (its interior lights and emissive strips,
  for example the linked-glow amount in section 4 of the light rule, which is not
  built), against the hangar seen through the door;
- the exposure rule. `FrameState` also has `logLumScene`, `logLumIncident` and
  `incidentSmooth`, and the `ExposureIncident` pass meters lighting without albedo
  (the diffuse accumulator at sample points, with probes and Ambient lights, `ndotl`
  culling, no specular). How `logLumMetered` is made from the scene and incident
  meters is CPU code and is not in the cache. A pure incident meter does not fit:
  `log2(game exposure) + metered` has a spread (sample standard deviation) of 3.1 EV
  over the 8 shots when the meter reads the render's diffuse light passes
  (`Diffuse Direct + Diffuse Indirect`, the surface normal as the meter normal),
  against 1.7 EV when it reads the same renders' scene light. Scripts and outputs:
  `ships/wor1452/work/wor1514/`.

`render_report.json` records `bucket0_fraction` for each shot: the share of the
frame's weight in the darkest bucket (black included). With no dark discard, a
black backdrop counts at full weight and raises the exposure; read that number
before reading a shot's exposure as a finding about its lighting.

### Interior light level (WOR-1524): not closed, the rows stay

WOR-1524 checked the Clipper interior's own light against the light rule
(`docs/engine-light-ambient-exposure-rule.md`, section 5, "Interior light level
(WOR-1524)"): lamps and unlinked emissives follow it, and the one missing part, the
light-side term of the linked glow (section 4), is now built. The eight shots were
rendered again with it (same cameras and settings, `patch_glow.py` gives the WOR-1452
scenes the new values) and `exposure_fit.py` was run again:

| Rule | Fit | Clipper 6 median (left, right) | Hyun 6 median (left, right) |
|---|---|---|---|
| line | `evComp = 0.585 EV - 5.56` (was `0.582 EV - 5.54`) | 0.95, 0.92 (was 0.91, 0.86) | 2.78, 5.03 (was 2.79, 5.04) |
| constant | 9.22 (was 9.25) | 0.41, 0.39 (was 0.38, 0.36) | 2.62, 4.73 (was 2.63, 4.75) |

The done line (both within 1.5x) is still not met, so the registered rows stay. With
either rule, Hyun 6 is about 3 to 5x too bright where Clipper 6 is right or too dark:
the two interiors disagree with each other at one exposure rule, so no exposure rule
alone can meet the done line. The next places to look are the hangar side
(WOR-1517) and the exposure meter. Outputs: `ships/wor1452/work/wor1524/`
(`fit_old.out`, `fit_new.out`, renders in `ships/wor1452/r1524_clipper/`, `r1524_hyun/`).
