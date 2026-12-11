# Authored projector composition (WOR-1065)

WOR-1065 starts at `f2ab66a28` (`feature/shader-graph`, contains the WOR-1064
decoder). This note records what the source proves about composing a type-16
projector onto receiving surfaces. It paraphrases the game shaders; no decoded
shader source is checked in. LIVE archive: 162,451,169,280 bytes, mtime
2026-11-25.

## Projection volume: the engine rule

The `Decal` family's projected pass (`ProjectedDecalVS`/`ProjectedDecalPS`,
include `decalLib`) reads, per instance, a rotation quaternion, a position and
a per-axis `scale` (plus its inverse). It builds the proxy box as the local cube
`[-scale, +scale]` on each axis, rotated and placed by the instance transform.
For a receiver point `p` (reconstructed from depth) it computes the local point
`l = R^-1 (p - position)` and the clip coordinates:

- `u = (l.x + scale.x) / (2 scale.x)`
- `v = (scale.y - l.y) / (2 scale.y)` (V runs down local +Y)
- `w = (scale.z - l.z) / (2 scale.z)` (0 at local +Z, 1 at local -Z)

The pixel is discarded unless all three lie in `[0, 1]`: the projector affects
only receiver points inside its box. There is no other depth or offset input.

Attenuation for the ordinary (non-biplanar, non-planet) permutation is
`(1 - |2w - 1| ^ AlphaFalloff) * smoothstep(AngleFadeThreshold, 1,
clamp(dot(N, Z), AngleFadeThreshold, 1))`, where `N` is the receiver normal from
the G-buffer and `Z` is the projector's local +Z axis. Receivers facing away from
+Z are rejected. `AlphaFalloff` and `AngleFadeThreshold` are material
parameters with shader-declared defaults.

Opacity is `MatDifColor.a * instance_opacity * attenuation * opacity_map`.
`instance_opacity` is the fourth component of the per-instance material info.
Its source in the record is **not proved** (see Limits).

Colour, normal and gloss/specular are written to the G-buffer with **separate**
weights: `opacity * ColorBlendFactor`, `opacity * NormalBlendFactor` (0 without
a normal map) and `opacity * GlossySpecularBlendFactor`. Blend modes (alpha
blend permutation only): albedo Over / Overlay / Multiply / InverseOverlay;
normal Over / AddDetail; gloss/specular Over / Overlay. The decal normal is
tangent space in the projector frame with Y flipped.

Receiver filters in the pass: `ObjectTypeCullMask` (a set bit excludes static
objects or terrain), `IndoorCull` (outdoor-only), and a vis-area / clip-volume
match unless the instance affects everything. Only opaque G-buffer geometry
receives a projected decal; forward (transparent) surfaces do not.

## Record fields: what LIVE proves

`projector_box_frames` (committed example) tests the cube hypothesis over the
whole archive:

```sh
cargo run -p starbreaker-3d --example projector_box_frames -- \
  "$HOME/projects/scorg_tools/StarBreaker/.game-data/StarCitizen_LIVE/Data.p4k"
```

It runs the exporter's own `prove_boxes` (`included_projector_box.rs`). Result:
409,940 records. 297,054 match a cube of half extent `source_size` under the
record rotation directly (`evidence: direct`). 112,848 match after one fitted
authoring-frame rotation per IncludedObjects chunk (`authoring_frame`): their
AABB is stored in a rotated authoring frame. 38 records in 25 chunks do not fit
and keep `projector_box_unproved`. So **99.99 % of records are a cube with
`scale = (s, s, s)`**, `s = source_size`, at `position` with `rotation_xyzw`.
This replaces the WOR-1064 "full projection meaning unproved" for those records.

Header bytes +52..+64: 85 distinct values. Bytes 10 and 11 vary like CryEngine
render-node view-distance and LOD ratios (mostly 100). Tail bytes +130..+136:
byte 2 is 16 for most records and nearby values elsewhere. Neither block is
proved to carry draw order, instance opacity or receiver filters.

## Blend formulas (from the shared includes)

- `OverlayBlendApprox(A, B)`: with `x = sqrt(ToLinear(0.5))`, `a = sqrt(A)`,
  `b = sqrt(B)`: `r = a < x ? ab / x : (a + b - ab) / (1 - x) - x / (1 - x)`;
  result `r^2`. `OverlayBlend(A, B) = A < 0.5 ? 2AB : 2A + 2B - 2AB - 1`.
- `AddDetailNormals(base, detail, up)`: `base += up`;
  `detail = 2 dot(detail, up) up - detail`;
  `normalize(base dot(base, detail) - detail dot(base, up))`.
- Layer defaults: albedo, reflectance and smoothness are 1 before the material
  multiplies (`MatDifColor.rgb`, `MatSpecColor.rgb`, `MatSpecColor.a`); the
  written reflectance is the luminance `dot(rgb, (0.2126, 0.7152, 0.0722))`.
- The G-buffer blends each target with its own alpha. Normals are stored as
  `n / max(|n|)` (best-fit scale only when smoothness >= 0.95, a runtime lookup
  texture), so a blended normal is `normalize(lerp(Nr / max|Nr|, Nd / max|Nd|, a))`.

## The compatibility rule (owner decision, WOR-1078 Option A)

Two inputs of the pass are not in the exported data:

- `instance_opacity`: no record field is proved.
- Draw order between overlapping projectors: the pass blends in submission
  order. No record field is proved to be that order.

The owner accepted a named compatibility rule for them (WOR-1078, 7 Dec 2026;
built in WOR-1100). Projected decals compose **by default** with:

- instance opacity = 1. Every composed decal carries
  `projector_instance_opacity_assumed` (on its Empty, `starbreaker_projector_assumptions`);
- scene.json (source record) order for overlapping boxes. Only a composed decal
  whose box overlaps another composed box carries `projector_draw_order_assumed`.

A decal that is not composed (refused, or the setting off) carries no
assumption. The exporter still writes `projector_instance_opacity_unavailable`
and `projector_draw_order_unproved` on each record: the data does not prove
these inputs, and the add-on applies the rule on top of them.

This is **composition under a named compatibility rule, not proved parity**.
The package root's `starbreaker_projector_report` counts these decals apart
from the translated (proved) routes: `proved` is always 0,
`compatibility_rule` is the composed count, `assumed` counts each tag,
`refused` and `refusals` count the projectors that are not composed, and
`channel_refused` and `channel_refusals` count the composed ones with a target
refused (weight 0) while the rest composes. The scene
setting `starbreaker_projected_decals` (N-panel "Projected Decals") switches
the composition off.

## Compose limit (Blender host limit, WOR-1623)

Each projector chained into one material holds values on the Cycles SVM stack
(255 slots) while the other targets of the chain compile: the albedo, normal and
gloss chains share each projector's opacity, and the opacity reads the normal the
previous projector wrote. Past the stack, Cycles refuses the shader ("out of SVM
stack space") and the material renders black. A material shared by a whole hangar
collects every projector whose box reaches any of its objects (172 on the New
Babbage hangar walls; 33 on the busiest single wall object).

So a material composes at most `PROJECTOR_COMPOSE_LIMIT` projectors
(`runtime/constants.py`, 16: the hangar walls compile with 22 and overflow with 30
on Blender 5.3.1), the first in scene.json order. Each projector past it gets the
receiver note `projector_receiver_compose_limit` with the material on its Empty,
does not list the material among its receivers, and the package report counts it
under `receiver_notes`. This is a host limit, not a rule of the game, which blends
every decal into the G-buffer per pixel.

## Limits that stay refused

- Vis-area / clip-volume membership of receivers: runtime data, not exported.
  A decal with `IndoorCull = 1` is refused (`projector_indoor_cull_unavailable`);
  one with `ObjectTypeCullMask` bit 2 (no static objects) has no exported
  receivers (`projector_static_receivers_excluded`).
- Biplanar, sprite animation, POM and planet-driven permutations.
- The 38 records that are not a proved cube.
- The best-fit normal scale for receivers with smoothness >= 0.95 (runtime
  lookup texture), and the colour space of the albedo target during blending.
