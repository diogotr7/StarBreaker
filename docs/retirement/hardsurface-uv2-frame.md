# HardSurface UV2 POM: the screen-derivative frame from mesh steps (WOR-1219)

Status: **translator and exporter implemented** (WOR-1219); contract agreed
with the add-on side in WOR-1221. The add-on part (attribute nodes and the
handedness flip in `graph_emit`) is the add-on owner's follow-up. The
fields are in `docs/decomposed-export-contract.md` ("Mesh steps") and
`docs/shader-graph-contract.md` (version 10, "Mesh steps").

## The rows

34 `HardSurface` rows with `%PARALLAX_OCCLUSION_MAPPING%MACRO_HEIGHT_MAP%USE_UV2_FOR_MACRO_MAPS`
are refused (LIVE census of 1,402 files, 2026-12-08, WOR-1114). The add-on
draws them with `SB_MissingData`, cause `refused`.

`ApplyPOM_MacroUV2` (include `HardSurfaceParallax`) builds the tangent frame of
UV set 2 in `CalcUV2Context` from screen derivatives:

```
Px_perp = cross(ddx_fine(PosCR), N)      Py_perp = cross(N, ddy_fine(PosCR))
tangent2   = Py_perp * ddx(uv2).x + Px_perp * ddy(uv2).x     (same for bitangent2 with .y,
tangent1   = Py_perp * ddx(uv1).x + Px_perp * ddy(uv1).x      and for UV set 1)
TangentToWorld2 = [tangent2 / |tangent2|, bitangent2 / |bitangent2|, N]
```

then marches the macro height map along UV2 and moves UV1 by the UV2 offset,
through `TangentToWorld2`, the mesh tangent frame and the ratios
`|tangent1| / |tangent2|` and so on.

## What the derivatives really give

Write `a = ddx(PosCR)`, `b = ddy(PosCR)` (two steps on the surface) and
`D = N . (a x b)`. For any value `f` on the surface with surface gradient `g`,
`ddx(f) = g . a` and `ddy(f) = g . b`. Then

```
Py_perp * ddx(f) + Px_perp * ddy(f) = -D * g
```

So `tangent2 = -D * grad(u2)`, `bitangent2 = -D * grad(v2)`, `tangent1 = -D * grad(u1)`,
`bitangent1 = -D * grad(v1)`. Every length the function uses is a ratio of
two of them, so `|D|` cancels. Only the sign of `D` stays: it flips the first
two rows of `TangentToWorld2`.

**Result:** the outputs of `ApplyPOM_MacroUV2` are the same for ANY pair of
steps `a`, `b` on the surface with `N . (a x b) < 0`, of any length and any
angle, as long as the UV derivatives are the matching `grad(uv) . a` and
`grad(uv) . b`. With `D < 0` the rows of `TangentToWorld2` are `+grad(u2)` and
`+grad(v2)`, normalised: the UV2 frame in the same sense as the mesh frame
that `ApplyPOM` (UV set 1) uses with the same `ParallaxOcclusionMap`. That is
also the screen orientation of D3D and of Vulkan with the usual y flip
(screen y down: on a front face `ddx(P) x ddy(P)` points away from the camera).
Checked numerically (random gradients, 4 random skewed and scaled step pairs
with `D < 0`: the same 6 outputs to 5 digits; a pair with `D > 0`: all signs
flipped). The script is in the WOR-1219 thread.

The derivatives that only set the detail level of a texture read
(`pomData.ddx_uv`, `ddy_uv`) are dropped as for every family: Blender selects
the level.

## Design

### Translator

No pattern. Each screen derivative of a pixel input becomes a graph input,
the existing `derivative_input` mechanism that `HairPBR` uses for the
position:

| derivative | graph input |
|---|---|
| `ddx(PosCR)`, `ddy(PosCR)` | mesh attribute `position_step_x`, `position_step_y` |
| `ddx(baseTC.xy)`, `ddy(baseTC.xy)` | mesh attribute `uv_step_x`, `uv_step_y` |
| `ddx(secondUV)`, `ddy(secondUV)` | mesh attribute `uv2_step_x`, `uv2_step_y` |

A new binding-table rule for `HardSurface` names these, with scale 1 and no
constant: a derivative of any other leaf stays in the graph and the row stays
refused (no assumed value). Shader-graph contract version 10 adds the six
mesh attributes.

### Exporter

For a mesh with both UV sets that has a submaterial the table's `mesh_steps`
rule names, six point-domain `FLOAT_VECTOR` attributes in the `.blend`
(object space, the game's UV convention, V down): `starbreaker_step_x` (`a`,
a unit vector on the tangent plane), `starbreaker_step_y` (`b = a x N`),
`starbreaker_uv_step_x`/`_y` and `starbreaker_uv2_step_x`/`_y` (`(du, dv, 0)`
along `a` and `b`). Code: `crates/starbreaker-3d/src/pipeline/blend_assembly/mesh_steps.rs`.

`grad` per vertex: the area-weighted mean of the per-triangle UV gradients
(each triangle's are exact: a UV set is affine on a triangle), on the tangent
plane of the vertex normal. `a`: the direction of `grad(u1)` there (any unit
vector works; see above). A mesh without UV set 2 gets no attributes. A
graph that reads a step for a material the rule does not name is refused.

### Add-on (WOR-1221 agreement)

`position_step_*` is the attribute through a Vector Transform (vector,
object to world); the UV steps are read as stored. Then the add-on makes the
pair follow the screen: where `dot(a' x b', Incoming) > 0` (a mirrored
object, a back face) it negates the three `*_step_y` inputs together. Real
screen derivatives have `ddx P x ddy P` pointing away from the camera; with
that, the frame rows are `+grad(u2)`, `+grad(v2)` as derived above.

## Proof (after implementation)

- `uv run python scripts/shader_census.py HardSurface --base feature/shader-graph`:
  0 refused with this cause, or the rows whose mesh has no UV set 2, listed.
- `scripts/shader_import_probe.sh` on a ship that has one of these
  materials: `hand_port` 0.
