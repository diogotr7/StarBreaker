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

`render_report.json` records `bucket0_fraction` for each shot: the share of the
frame's weight in the darkest bucket (black included). With no dark discard, a
black backdrop counts at full weight and raises the exposure; read that number
before reading a shot's exposure as a finding about its lighting.
