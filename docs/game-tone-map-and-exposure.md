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
- `toeScale` (`curveParams.z`) is set by the engine on the CPU from the CVar
  `r_HDRTonemappingCurveToe` (WOR-1539, LIVE 4.10.201 `StarCitizen.exe`). Its default is
  1.0 and its help text says "Adjusts the image contrast by darkening shadow tones
  (disabled when color grading is active)". `r_ColorGrading` defaults to 2 ("hdr color
  grading"), so with the default settings the toe is off: `toeScale = 0`, and the toe is
  exactly linear. Even at 1.0 it is small: `m^1.1` darkens a patch at `m = 0.02` by
  about 1.5x. `r_HDRTonemappingCurve` defaults to 1 ("hue-preserving display mapping"). Both
  registrations load the CVar's global into `r8` and call the console through `r9`/`r10`
  (`mov r9, [rax + 0x48]; call r9`), with the float default in `xmm3`, and the global
  is in `.bss`, so `exe_cvar_defaults.py` cannot read them. They were read by hand from
  the disassembly at the name's `lea rdx`.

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
            # only when a manual target is set; else `metered`, below
EV        = logTarget + 3 + log2(1000)
evComp    = piecewise linear in EV: slopes/intercepts .x (EV<4), .y (<8), .z (<12), .w (>=12)
            # blended with manualEVComp by manualBlendAmt when set
exposure  = clamp(0.18 / 2^(logTarget - evComp), minExposure, maxExposure)
```

### The whole rule (WOR-4992, WOR-5003)

The compute pass `ExposureAdaptationCS`, read in GPU frames of 4.10 and 5.0, makes `logTarget` from two meters. It repeats
the values of 37 ship frames of 4.10 within 3e-7, and the exposure of the planet frames of 5.0 to 4 digits:

```
avg    = mean log2 luminance after the discard, only buckets within 10 stops of the brightest   # logLumReflected
inc    = log2(0.18 * mean light at 128 places of the scene)                                      # logLumIncident
metered = mix(avg, inc, b)                       # r_exposureIncidentBlendAmt, b = 0.5
metered = clamp(metered, avg - 3b, avg + 2b)     # mode 3 (the default): avg - 1.5 .. avg + 1
exposure = clamp(0.18 / 2^(metered - evComp(metered + 3 + log2(1000))), 1e-4, 20)
```

The clamp of mode 3 is in this shader. Sections below that call it CPU code are from before it was read.

The curve `evComp` depends on the **version of the game**:

| Version | EV 0 | EV 4 | EV 8 | EV 12 | EV 16 | Slopes | Intercepts |
|---|---|---|---|---|---|---|---|
| 4.10 | -4.5 | -3.7 | -1 | 0.5 | 2 | 0.2, 0.675, 0.375, 0.375 | -4.5, -6.4, -4, -4 |
| 5.0 | -4 | -3 | -1 | -0.5 | 0.5 | 0.25, 0.5, 0.125, 0.25 | -4, -5, -2, -3.5 |

All other exposure CVars are the same in both. Two consequences:

- The planet scenes have the 5.0 rule (`crates/starbreaker-nodes/src/display.rs`, WOR-5002), as the frames that they were compared with.
- The Auto Exposure button has the 5.0 rule too (`auto_exposure.ExposureParams()`, WOR-5008, WOR-5018). The compare tools and the sections from
  "Registered assumptions" on have the 4.10 curve, and no incident meter (`COMPARE_4_10_PARAMS`). The kept ship references are 4.10 frames: a compare against them must keep the 4.10 curve.

### Exposure of a place (WOR-4992)

Before the chart, the game changes the exposure of each pixel by the light around it. `s` is the luminance of the pixel and `b` that of the picture with a blur of
24 pixels (for 1080 lines), both before the exposure `E`:

```
lc    = (b - s) / max(b + s, 1e-4);  w = saturate(lc)
c     = lerp(c, blurred, 0.1 * w)
c    *= max(1 + saturate(-lc) * (s - b) / max(s, 1e-4), 0)
over  = max(log2(max(b * E, 1e-4) / 0.18), 0)
c    *= E * 2^(-0.3 * over * (1 - w))
```

### Colour chart (WOR-4992)

With `r_ColorGrading` = 2 the picture then goes through a table of 32 x 32 x 32, and after that through the tone curve with no toe. The table is over
`1 + log2(saturate(c / 25) + 2^-13.5) / 13.5`. `docs/decomposed-export-contract.md`, "Display", says which chart a place has and how its file is laid out.
The model in numpy and the nodes give the picture of the frame of `nyx1` within 1.6 of 255 from the light of the game, and that of microTech within 2.8 away from the
edges of the picture.

### What it does

The game exposes the metered scene to middle grey 0.18, shifted by an
EV-dependent compensation. Over time it adapts with two exponential decays
(`PigmentAdaptation`: separate dark/bright half-lives; `PupilAdaptation`:
range-limited), stored in `FrameState`.

### The rule of game 5.0 (WOR-5003, WOR-5008)

The whole pass is `ExposureAdaptationCS`, read from frame captures. Its steps, for a settled frame:

```
logLumAvg     = mean of the bucket centres after the discard, only of the buckets from
                floor((logLumMax - DynamicRange + 14) / 30 * 256) up;
                logLumMax = centre of the brightest bucket that is left after the discard
logLumScene   = the same mean without that limit (the exposure does not use it)
logLumIncident = log2(0.18 * sum / weight) of the 128 light samples on the surfaces
logLumMetered = mix(logLumAvg, logLumIncident, b), and in mode 3
                clamp(that, logLumAvg - 3b, logLumAvg + 2b);  b = IncidentBlendAmt = 0.5
exposure      = clamp(0.18 / 2^(logLumMetered - evComp(EV of logLumMetered)), 1e-4, 20)
adaptedLuminance = 2^(logLumMetered - evComp), without the clamp
```

Game 5.0 changed one thing, the compensation curve. All the other constants are equal:

| `StarCitizen.exe` | EV 0 | EV 4 | EV 8 | EV 12 | EV 16 |
|---|---|---|---|---|---|
| 4.10.201 | -4.5 | -3.7 | -1 | 0.5 | 2 |
| 5.0.205 | -4 | -3 | -1 | -0.5 | 0.5 |

`auto_exposure.ExposureParams()` has the whole rule of 5.0 (`metered_log_lum`). The light on the surfaces comes
from the scene: a planet package has it as a number, the input `Light On Ground` of the display in its compositor
(WOR-5018), and the number follows the sun lamp of the scene (WOR-5079). Any other scene does not have it. There the metered value is the upper limit of mode 3,
`logLumAvg + 1`. Checked with the stored states of 44 game frames:

- `logLumAvg` from the game's own histogram: error under 2e-6 on all 44.
- 37 ship frames in space (light of 4.10): 32 are at the limit, so the upper limit is exact there.
  The worst of the other 5 comes out 0.78 stops too dark (the shadow side of a ship).
- 4 planet frames of 5.0, from space or on the night side: exact.
- 3 planet frames of 5.0 on the ground in daylight: exact with the light that the game measured. The upper limit
  alone is 0.65, 1.38 and 1.74 stops too dark there: the picture is as bright as the light on the surfaces, or brighter.
- Our own packages, from the camera and with the sun of the game frame (WOR-5018): Nyx I +0.02 stop, microTech
  +0.22 stop (-0.83 and -1.71 with the upper limit). Most of the rest is the light of the package, which is less than
  that of the game ("Display" in `docs/decomposed-export-contract.md`).

The kept game pictures of ships are of 4.10. So the compare tools (`scripts/shader_compare/`) use
`auto_exposure.COMPARE_4_10_PARAMS`: the curve of 4.10 on `logLumScene`, as before WOR-5008. The
sections below describe that meter.

## What the shader cache does NOT give

These are engine CPU constants (`SExposureParams`, `CB_ToneMapping`), not in the
shader cache, not in DataCore (no exposure types) and not as files in the P4k. The
exposure ones are CVar defaults in `StarCitizen.exe` ("Engine CVar defaults (WOR-1525)"):

- the EV-compensation slopes / intercepts, `minExposure` / `maxExposure` (exe);
- the histogram discard counts (exe);
- `curveParams.z` (toe; now read from the exe, see the tone curve above), bloom amount
  `optics.x`, grain strength `dither.x`;
- the actual exposure of a given frame (it depends on what the camera sees).

## How to use it for the compare

- Blender side: render linear scene-referred colour, then apply
  `HuePreservingShoulder(c * exposure, 80, 1, 0)` and `ToSRGB`. Blender's own
  "Standard" view transform is sRGB without a shoulder; "Filmic"/"AgX" are not
  the game curve.
- `exposure`: `render_shots.py --exposure auto` (the default, WOR-1389) meters
  each render as above (`blender_addon/starbreaker_addon/runtime/auto_exposure.py`) with the
  4.10 constants registered below. This is the engine's rule on the Blender
  scene, so where the scene's light distribution differs from the game's (a
  missing light term, a too-bright rig floor), the exposure differs with it: that
  is a finding about the scene, not a reason to pick an exposure by eye.
  Colour **ratios** (the plan's Step 3) depend on exposure only through the weak
  desaturation term while both patches stay below the shoulder; compare ratios
  in linear space (undo `ToSRGB` first).
- Add-on (any imported scene, WOR-1392, WOR-2447): **Auto Exposure** in the
  N-panel's lighting settings (`starbreaker.meter_exposure`,
  `runtime/view_exposure.py`) renders the current view once (the 3D viewport's
  perspective view, framed by a temporary camera, or the scene camera when the
  viewport looks through it or there is no viewport), meters the linear render with the same `auto_exposure.py`
  (with the rule of game 5.0, above), and
  sets only Color Management: `exposure = log2(exposure)` stops, view transform
  Standard, look None. Blender has no per-frame auto exposure, so it is run again
  when the camera or the lights change. Materials and lights are not touched.
  A planet package has its own display of the game in the compositor, which exposes by the same rule. There the button
  turns that display on and sets the view to 0 stops, so the picture is not exposed twice (WOR-5018).
- Bloom, vignette, grain and chromatic aberration: the plan's capture settings
  turn the optional ones off; bloom stays on in the game.

## Registered assumptions for the compare (WOR-1389)

The metering compute pass (the one that fills `FrameState`) is not in the shader
cache, and its CPU constants are not in the P4k (searched: `Engine/Config/**/*.cfg`
has only `r_HDRRendering = 2` and `r_HDREyeAdaptationCache = 0`; no DataCore type,
no file). No published default exists for this CIG-specific struct, so the compare
takes the neutral value of each, which leaves the shader's own rule unchanged:

These rows are `COMPARE_4_10_PARAMS`. The Auto Exposure button has the rule of game 5.0 (above).

| Constant | Taken | Effect |
|---|---|---|
| `autoEVCompSlopes` / `autoEVCompIntercepts` | **exe (WOR-1525):** the curve through `r_ExposureCompensationEV0..16` | darker scenes are exposed further below 0.18 |
| `nDiscardDark` / `nDiscardBright` | **exe (WOR-1525):** 1% / 1% of the frame's weight | |
| `minExposure` / `maxExposure` | 0 / unbounded | no clamp; the exe's 1e-4 / 20 do not fit the render's units (below) |
| `dynamicRange` (`ParallelReduce_Range`) | not used | plain `ParallelReduce`; the exe's 10 stops are not applied (below) |
| meter (`logLumMetered`) | reflected only (`logLumScene`) | the exe's mode 3 with the incident meter is not built (below) |
| manual target / blend | off | |
| adaptation half-lives | not used | a screenshot is a settled frame |

The neutral rule (no compensation, no discard) is still there as
`auto_exposure.NEUTRAL_PARAMS`. Sections WOR-1448 to WOR-1524 below were measured with it.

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
  (the diffuse accumulator at sample points from the full `TiledLight_MainLoop`:
  punctual lights with their projector textures, diffuse probes, Ambient lights and sky
  irradiance; `ndotl` culling, no specular; WOR-1728 corrected an earlier "probes and
  Ambient lights" reading). How `logLumMetered` is made from the scene and incident
  meters was not known then; now see "The whole rule". A pure incident meter does not fit:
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

## Engine CVar defaults (WOR-1525)

The constants of the metering pass are the defaults of the engine's `r_Exposure*`
console variables. They are compiled into `StarCitizen.exe`, not in the P4k. Read from
LIVE 4.10.201 (`sc-alpha-4.10.0`, change 13220821) with
`uv run blender_addon/scripts/shader_compare/exe_cvar_defaults.py <StarCitizen.exe>`. The
script finds each CVar's registration (the name and the address of its global), and reads
the global's initial value. That value is the same as the default passed to the register call.
`--check` compares the values that the Auto Exposure button uses (the rule of game 5.0, above) with the
executable. Run it after a game update. The table has the values of 4.10 and what the compare tools use.

| CVar | Default | Help text (paraphrased) | Used |
|---|---|---|---|
| `r_ExposureCompensationEV0/4/8/12/16` | -4.5, -3.7, -1, 0.5, 2 | 5.0 has -4, -3, -1, -0.5, 0.5; compensation at EV 0 (moonlit night), 4 (dark interior), 8 (bright interior), 12 (overcast), 16 (snow in sun) | yes |
| `r_ExposureDiscardRatioDark` / `Bright` | 0.01 / 0.01 | fraction of the darkest / brightest pixels to discard | yes |
| `r_ExposureThresholdRange` | 10 | dynamic range (from the max luminance) kept after the bright discard | no |
| `r_ExposureMultiplierMin` / `Max` | 1e-4 / 20 | min / max multiplier for exposure | no |
| `r_exposureMeterMode` | 3 | 0 reflected only, 1 incident only, 2 blend of the two, 3 = 2 plus a clamp on the EV compensation "based on reflectance of snow and charcoal" | no |
| `r_exposureIncidentBlendAmt` | 0.5 | share of the incident meter in modes 2 and 3 (0 reflected, 0.5 average, 1 incident) | no |
| `r_exposureIncidentMode` | 1 | 0 at the camera, 1 at surfaces in the scene | no |
| `r_exposureIncidentNumScenePos` / `NumVectors` | 128 / 64 | measurement positions in the scene / samples at each | no |
| `r_exposureIncidentSmoothingTime` | 0.5 s | half-life of the incident meter | no (settled frame) |

The five compensation points match the shader's four segments (breaks at EV 4, 8 and 12):
slopes 0.2, 0.675, 0.375, 0.375 and intercepts -4.5, -6.4, -4, -4. The CPU packs these CVars
into the pass's constant buffer. The blend amount is clamped to [0, 1], and the discard
counts are `round(numSamples * ratio)`, capped at half the samples.

**Check against the WOR-1452 renders (no fit).** These are the EV compensations the game
frames imply (WOR-1452 table above, neutral reflected meter), next to the exe's curve at the
same scene EV:

| Shot | Camera | Scene EV | Implied | Exe curve | Difference |
|---|---|---|---|---|---|
| Clipper 7 | by hand | 0.04 | -4.61 | -4.49 | -0.12 |
| Clipper 6 | by hand | 1.18 | -5.33 | -4.26 | -1.07 |
| Hyun 6 | by hand | 3.96 | -4.24 | -3.71 | -0.53 |
| Hyun 9_front | solved | 4.95 | -3.06 | -3.06 | 0.00 |
| Hyun 3 | solved | 5.03 | -2.97 | -3.00 | +0.03 |
| Clipper 5 | rough | 5.33 | -1.32 | -2.80 | +1.48 |
| Clipper 1 | solved | 5.59 | -2.79 | -2.63 | -0.16 |
| Clipper 4 | rough | 7.19 | -0.65 | -1.55 | +0.90 |

The three solved cameras and Clipper 7 are within 0.16 EV. The free fit
(`0.585 EV - 5.56`) agrees with the curve over EV 4 to 8. So `--exposure auto` now uses the
exe's curve and discard of game 4.10 (`auto_exposure.COMPARE_4_10_PARAMS`), and
`exposure_fit.py` prints it as a third rule, `engine`, with no fitted parameter.
The Clipper 6 and Hyun 6 interiors are still 1 and 0.5 EV off. The WOR-1452 renders and cameras
(`ships/wor1452/`) were deleted on 11 Dec 2026, before the done line could be checked.

**Done line on the rebuilt rig (WOR-1534).** The WOR-1505 / WOR-1543 rig (`ships/wor1505/`, 14
shots, `render_shots.py --exposure auto` at 960x540, 128 samples) was checked with
`exposure_fit.py --exr`. The metering in its reports is the same as the current
`auto_exposure` gives from the EXRs. Render over game median (left, right, whole frame):

| Rule | Clipper 6 | Hyun 6 |
|---|---|---|
| engine (no fit) | 1.09, 0.98, 1.17 | 0.76, 3.28, 1.61 |
| line (`0.502 EV - 5.20`) | 0.70, 0.63, 0.75 | 1.00, 4.29, 2.11 |
| constant (8.37) | 0.16, 0.15, 0.18 | 0.74, 3.20, 1.57 |
| engine, `logLumReflected` (10 stops) | 1.09, 0.98, 1.17 | 0.63, 2.72, 1.33 |

Clipper 6 meets the done line with the `engine` rule. Hyun 6 does not, but the
shot does not show the game's view. Its camera was placed by hand (no solve), and the
right third shows hull and a lit hangar wall where the game frame shows the dark back of
the hangar (`ships/wor1505/sheets2/hyun_6.png`). Any exposure rule, the incident meter
included, multiplies the whole frame by one number. So no rule can bring both thirds
within 1.5x: they are 4.3x apart, and the most the done line allows is 2.25x. So the
incident meter was not built for this. The next step is a solved Hyun 6 camera.
`logLumReflected` differs from `logLumScene` only on Hyun 6 (+0.34 EV) and the Clipper
canopy (+0.03 EV), the two shots with a bright opening. These shots cannot tell which value
the meter uses.

**Hyun 6 with a solved camera (WOR-1555): the view is fixed, the done line still fails.** The
WOR-1505 rig was deleted after WOR-1534, so this uses the WOR-1548 Hyun scene
(`ships/wor1548/hyun.blend`). The `engine` rule fits nothing, so Hyun 6 needs only its own
render and game frame. `exposure_fit.py` needs a second row; a Hyun 4 render (from the
unconverged WOR-1548 camera, not the best known one) was only that filler, so its numbers are
left out and the line and constant fits mean nothing.

- Camera. `blender_solve.py` drifts on this shot: 0.9 m off the centre line and 16° of roll,
  on a level, centred game frame (WOR-1505 saw the same drift). The cause: the cockpit glass
  is in the position pass, so its mesh edges become ship edges where the game frame shows the
  hangar through the glass. A level fit (roll 0, the 14 glass objects left out of the passes,
  the solver's two-way edge score, 4 render-and-fit steps) puts the window
  frame, the lip under it and both side panels on the game's edges: location
  (-0.24, -2.33, 30.32), 31° down, yaw 0.6°, FOV 100.7. Fit error: `score_cap4` 6.07 (forward
  plus reverse mean edge distance, each capped at 4 px, at 960x540; compare a new solve on this
  score). Not converged: the last step still moved 2.0 px. Camera:
  `reference/in-game/Hyun/cams/hyun_6.json` (`extra.solve` has every step); script, glass list and
  passes: `reference/in-game/Hyun/hyun_6_solve/`.
  The seat sits about 40 px (of 960) left of the game's seat, while the frame around it
  matches. That points to the seat's pose, not the camera.
- Render: `render_shots.py`, 960x540, 128 samples, `--exposure auto`. Scene EV 7.60.

| Rule | Hyun 6 (left, right, all) |
|---|---|
| engine (no fit) | 8.69, 12.05, 11.27 |
| engine, `logLumReflected` (10 stops) | 8.69, 12.05, 11.27 |

The left and right thirds now agree: 12.05 / 8.69 = 1.39x, inside the 2.25x the done line
allows. But the whole frame is 9 to 12x too bright, so the done line (both within 1.5x) is
not met. The frame implies evComp -4.27; the engine curve gives -1.27 at EV 7.60, so the
engine exposure is 3.0 EV too high. `logLumReflected` equals `logLumScene` here: the
frame spans less than 10 stops.

The incident meter was not built, because it cannot close a gap of this size with the exe's
defaults. With `evComp` the engine curve, `log2(exposure)` moves by `-(1 - slope)` per EV of
metered log luminance: -0.325 below EV 8, -0.625 above. So a 3.0 EV darker exposure from EV
7.60 needs the metered value to rise by about 5.0 EV. Mode 2 blends the two meters at 0.5 (in
log2, most likely), so the incident meter would have to read about 10 EV above the reflected
one: a mean albedo near 0.001. The render's interior walls are pale, not black. An incident-only
meter would still need about 5 EV (albedo near 0.03). The mode-3 clamp (not known then, see
"The whole rule") moves the metered value by at most +1 EV, so it cannot close the gap either.

Where the brightness comes from: with the ship's own lamps off, the frame's mean log luminance
drops 3.55 EV. The interior lamps carry all of it (exterior lamps off: no change). Every ship lamp
is in `defaultState` (teal; `auxiliaryState` and `emergencyState` are red and orange, which the
game frame does not show). The two nearest, `LightGroup_bridge-010` / `-022` (point, 172 W),
are about 0.9 m from the camera. WOR-1452's hand-placed Hyun 6 read scene EV 3.96 for a view
"close to the game view", 3.6 EV darker than this render, but that scene and camera are deleted,
so the two cannot be compared. The next place to look is the Hyun bridge's absolute light level
(its interior lamps against the light rule, as WOR-1524 did for the Clipper), not the meter.
Lamp A/B script (`ab.py`) and the fit outputs are kept with the solve in
`reference/in-game/Hyun/hyun_6_solve/`.

**Hyun bridge lamps against the light rule (WOR-1604): the scene was older than the rule.**
The Hyun package `scene.blend` in `ships/shader_compare_wor1317` was written on 10 Dec 2026
at 15:12, before WOR-1448 was merged at 17:21. So its `scene.blend`, and `ships/wor1548/hyun.blend`
built from it, still have the 11 Ambient lights as POINT lamps with the legacy power
(`intensity_cd * 4π/683`, 1015 W in total). The current exporter and add-on give them no
lamp (`docs/engine-light-ambient-exposure-rule.md`, section 1). `LightGroup_bridge-010` and
`-022`, the two 172 W lamps 0.9 m from the camera, are two of them (Ambient, `I = 25`,
purple). The 37 other `LightGroup_bridge` lamps have the rule's power to 3 digits (`4π² I rb²`,
`π² I w h`) and their window trees. No lamp breaks the rule. The rule is right; the scene
was out of date, so the exporter is not changed.

The same scene with the Ambient lamps removed (`drop_ambient.py`, which applies the add-on's
`is_ambient` test to `starbreaker_light_semantic_kind`), rendered the same way (960x540,
128 samples, `--exposure auto`, `hyun_6.json` camera): scene EV 7.60 -> 4.67. The engine
exposure is now 1.0 EV too high, down from 3.0.

| Hyun 6, `engine` rule | left | right | all |
|---|---|---|---|
| WOR-1555 (with the Ambient lamps) | 8.69 | 12.05 | 11.27 |
| WOR-1604 (no Ambient lamps) | 1.15 | 3.44 | 1.78 |

Split by rows (display-linear medians of the PNGs, render/game):

| Rows | left | middle | right |
|---|---|---|---|
| interior, below the window (280-540) | 0.96 | 0.27 | 1.27 |
| window, the hangar through the glass (0-230) | 4.95 | 6.44 | 11.93 |

The cockpit interior now meets the done line (left and right within 1.5x). The right
third fails only through the window. The rig hangar seen through the glass (pale walls and
lit globes) is 5 to 12x brighter than the dark back of the hangar in the game frame. That is the
hangar side (WOR-1539, WOR-1517), not the bridge's light level. Still open in the interior:
the middle (0.27). The game shows the corridor floor behind the seat lit purple, while the
render's floor is black. The Ambient lights are purple (colour `0.42, 0.22, 1.0`). So this
may be their gain on indirect light, which section 5 of the light rule leaves open for the
deferred path. Not built.

Every package in `ships/shader_compare_wor1317` was written between 09:30 and 15:13 that day,
so they all predate WOR-1448. Re-export them before the next compare round, so that later fixes
(the clip box, linked glow and gobo lookup of WOR-1517, WOR-1524 and WOR-1570) are measured
on a scene that has them. Script and outputs: `reference/in-game/Hyun/hyun_6_solve/wor1604/`.

**Not applied in the compare meter, and why.** This was written before the pass was read from a
capture. "The rule of game 5.0" above answers the open points: the meter uses the 10 stop range,
the blend is in log2, the mode 3 clamp is in the shader, and the clamp of 1e-4 to 20 is on the exposure.


- `r_ExposureMultiplierMin` / `Max`. If they were `minExposure` / `maxExposure` in the
  render's units, Clipper 7 (game exposure 57 in those units) would be clamped to 20, that is
  1.5 EV darker than the game frame. It is not. So either the multiplier is relative to
  something else, or the render's units differ from the engine's at that end. Unknown.
- `r_ExposureThresholdRange`: `ParallelReduce_Range` gives two values. `logLumScene` is the
  mean after the discard. `logLumReflected` keeps only the buckets within 10 stops of the
  brightest. The meter uses `logLumReflected` (WOR-5003). On a dark interior with a bright door the two differ a lot.
- Meter mode 3. The incident meter is in the cache (`ExposureIncident`):
  `IncidentMeter_SceneCS` places a light meter 0.15 m in front of the depth at each of 128
  screen positions (`IncidentPositions`, CPU-made). It sums the diffuse light luminance
  (diffuse probes, sky irradiance, Ambient lights, the sun with its shadow; reflectance 0,
  `ndotl` culling) over 64 weighted directions (`IncidentVectors`, CPU-made, turned by the
  camera matrix). Not in the cache: the positions and the vectors. `logLumIncident` is the log of the mean, the blend is in log2, and the mode-3
  clamp is in the shader (WOR-5003). A Blender equivalent needs an irradiance probe render at those points. That waits for
  a rebuilt rig.
