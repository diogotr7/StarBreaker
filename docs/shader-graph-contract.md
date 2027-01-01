# Shader Graph Contract

A shader graph file carries one translated shader variant from the translator to
the writer of the Blender materials. The exporter translates a compiled pixel shader to a graph
of simple operations, and makes shared node groups from each graph: all
materials of the variant use them.

**Who makes the nodes.** Until WOR-3924 the Blender add-on made them. Now the exporter
does (`crates/starbreaker-nodes`), and the add-on makes no material and reads no graph. In the notes and
counts below, "the add-on" as the maker of a node or a material is that old code (tag
`last-material-builder`); the rules are the same in the exporter.

This document is the format. Version: **18**.

| Side | Code |
|---|---|
| Rust types, reader, validator | `crates/starbreaker-shadergraph` |
| Writer of the Blender nodes | `crates/starbreaker-nodes` |
| Fixtures | `crates/starbreaker-shadergraph/tests/fixtures/contract_v18` |

Version 1 was the file format and its validation. Version 2 adds the
operations `frem`, `exp` and `log`. Version 3 adds the palette part `decal`
(see [Palette parts](#palette-parts)). Version 4 adds the surface output
`cloth` (see [Surface outputs](#surface-outputs)). Version 5 adds the lighting
type `glass` and the surface outputs `specular_weight` and `transmission`.
Version 6 adds the surface output `transmittance`. Version 7 adds the
lighting type `clear_coat` and the surface output `coat`. Version 8 defines
`source.spirv_hash` for a composed pair of compiled pixel modules as well as
for one module (see below). Version 9 adds the lighting type `hair_lobes` and
the surface outputs `hair_tangent`, `hair_exponent`, `hair_colour`,
`hair_tangent_secondary`, `hair_exponent_secondary` and
`hair_colour_secondary`. Version 10 adds the mesh attributes
`position_step_x`, `position_step_y`, `uv_step_x`, `uv_step_y`, `uv2_step_x`
and `uv2_step_y` (see [Mesh steps](#mesh-steps)). Version 11 adds the
surface output `refraction` and gives `transmission` of lighting type
`glass` only the blend share (see [Surface outputs](#surface-outputs)).
Version 12 adds the mesh attributes `uv_pixel_x` and `uv_pixel_y` (see
[Pixel derivatives](#pixel-derivatives)). Version 13 adds the operation
`sample_level` (see [Operations](#operations)). Version 14 adds the input
class `object_value` and its field `default` (see [Values of the
object](#values-of-the-object)). Version 15 adds the mesh attributes
`unpacked_color` and `unpacked_color_alpha`. Version 16 adds the surface
output `translucency`, and version 17 the surface output `grass` (see
[Surface outputs](#surface-outputs)). Version 18 adds the mesh attributes
`box_point` and `box_size` and the `view` inputs `view_object`, `object_x`,
`object_y` and `object_z` (see [Pictures of an object](#pictures-of-an-object)). A
reader of version 18 refuses an earlier version (`unknown_version`). So an
export made with version 17 or earlier needs
a new export:
until then the add-on asks for a new export. The exporter writes graphs with its shader graph option: the path of
the files in an export, and the fields that connect a material to its graph,
are in `docs/decomposed-export-contract.md`, section "Shader Graphs". How
nodes are made from a graph: see [The emitter](#the-emitter).

## Version rule

`contract_version` is an integer. A reader reads it before all other fields.

- A reader refuses a version that it does not know (`unknown_version`). It
  does not try to read the other fields. The material then has no graph.
- Each change to what a valid file is gets a new version. This includes a new
  field, a new operation, a new input class and a new enum word. So a reader
  also refuses a field or a word that it does not know (`malformed`).
- A meaning for a name that is already valid (the `view` input
  `view_distance`) is not a change to what a valid file is, and keeps the
  version. A reader that does not know the meaning reads the file; the
  emitter then has no source for the input and refuses the graph.

## File

One JSON object. All fields are necessary.

| Field | Type | Content |
|---|---|---|
| `contract_version` | integer | `17` |
| `source` | object | `spirv_hash`: SHA-256 of one compiled module, or the ordered pair identity described below. `translator_version`: version of the translator. Both are text, not empty. |
| `family` | text | The shader family. Not empty. |
| `variant_key` | text | The key of this variant. Materials with the same key share the graph. Not empty. |
| `inputs` | list | [Inputs](#inputs) |
| `regions` | list | [Regions](#regions) |
| `ops` | list | The top-level [operations](#operations) |
| `outputs` | object | [Surface outputs](#surface-outputs) |

A value has one of two types: `float`, or `vector` (three floats). A colour is
a vector. A condition is a float: 1 is true, 0 is false.

For an alpha-only pass followed by additive colour, `source.spirv_hash` is
SHA-256 of the UTF-8 text `alpha-then-additive-v1\n<alpha hash>\n<colour hash>\n`.
Here `\n` is one line-feed byte. Each module hash is its lower-case SHA-256
in hex. Single-module hashes keep
their existing meaning. Both module hashes therefore enter translation and
variant identities; each module also has its own vertex binding and material
probe assumptions. This changes provenance semantics, not surface sockets.

## Inputs

Each input has a `name` (not empty, used one time only) and a `class`. The
class sets the other fields. A field that is not in the row must be absent.

| `class` | Other fields | What it is |
|---|---|---|
| `parameter` | `type` | A public parameter of the material. |
| `packed_field` | `type` | One field of a packed parameter word, as the float after the unpack. |
| `palette_entry` | `type`, `entry`, `part` | One part of a tint palette entry. `entry` is the index (integer, 0 or more). `part` is `diffuse` (vector), `specular` (vector), `gloss` (float), `decal` (vector) or `glass` (vector). See [Palette parts](#palette-parts). |
| `texture` | `encoding` | A texture of the material. |
| `engine_texture` | `encoding` | A texture that is the same for all materials. |
| `mesh_attribute` | `type`, `attribute` | A value from the mesh, at the shaded point. |
| `view` | `type` | A value from the view. The input `view_distance` (type `float`) is the distance from the camera to the shaded point, in metres. The input `view_depth` (type `float`) is the depth of the shaded point along the camera axis, in metres (the clip-space `w` of a perspective camera). The input `view_tangent` (type `vector`) is the vector from the shaded point to the camera, not normalised, in metres, in the tangent frame: its dot products with the `tangent`, the `bitangent` and the `normal` mesh attributes. The input `screen_position` (type `vector`) is the position of the shaded point in the rendered image before the divide by `view_depth`: after that divide, 0 to 1 from the left edge, 0 to 1 from the top edge; the third component is 0. The input `view_dither` (type `float`) is a random number from 0 to 1 for each pixel (for each render sample), with a uniform distribution. It is the value of a dither texture of the game. The input `camera_right` (type `vector`) is the camera's right direction in the world, length 1, in the frame of the mesh attribute `position`. The input `time` (type `float`) is the game time `g_Time.x` in seconds: in Blender, `(frame - frame_start) / fps`, so 0 at the first frame of the scene. The input `season` (type `float`) is the season at the camera, 0 to 1 (one year): the engine's `GetSeasonAtCamera()`, which it sets for each frame from the state of the planet; no material and no game data has it, so the add-on takes it from a setting of the scene (WOR-1269). The input `adapted_luminance` (type `float`) is the adapted luminance of the frame, linear: the engine's `ExposureState[0].adaptedLuminance`, which its auto exposure sets for each frame; a settled frame has `0.18 / exposure` (`exposure = 0.18 / 2^(logLum - evCompensation)`). With `DBA_GLOBAL` a screen, hologram or glass multiplies its emission by `clamp(adapted_luminance, 0.00025, 2.048) / 0.18` (`GetGlobalDBAMultiplier_HDR`), so the exposure does not change how it looks. The input `mean_log_luminance` (type `float`) is the mean log2 luminance of the frame, `ExposureState[0].logLumAvg`: the metered value of the auto exposure. The add-on takes both from settings of the scene that the exposure metering sets; the defaults are the engine at exposure 1 (0.18 and its log2) (WOR-1547). The input `view_object` (type `vector`) is the vector from the shaded point to the viewer, not normalised, in the axes and the lengths of the object. The viewer is where the ray comes from; for a shadow ray it is the light. The length is the distance to the camera. The inputs `object_x`, `object_y` and `object_z` (type `vector`) are the axes of the object in the world, length 1. These four are since version 18. Any other `view` input has no defined source: an add-on uses its hand-made shader for its material. |
| `object_value` | `type`, `default` | A value that the object gives: see [Values of the object](#values-of-the-object). `default` is a constant of `type`. Since version 14. |

`type` is `float` or `vector`. For `palette_entry` and `mesh_attribute` the
type is fixed, and `type` must be equal to it.

### Palette parts

| `part` | Type | Value |
|---|---|---|
| `diffuse` | vector | The colour of the entry. |
| `specular` | vector | The specular colour of the entry. |
| `gloss` | float | The gloss of the entry. |
| `decal` | vector | A decal colour of the palette, linear. Entry 1, 2, 3 is the colour for the red, green and blue channel of a stencil texture (the palette words `DecalR`, `DecalG`, `DecalB`). Since version 3. |
| `glass` | vector | The glass colour of the palette, linear (the palette word `Glass`). One per palette, not one per entry: `entry` is 1. |

### Mesh attributes

The value is what the pixel shader gets, in the game's conventions. The add-on
makes it from Blender's data.

| `attribute` | Type | Value |
|---|---|---|
| `uv`, `uv2` | vector | First and second texture coordinate. V goes down. The third component is 0. |
| `tangent`, `bitangent`, `normal` | vector | The tangent frame. |
| `position` | vector | The position of the point from the camera, in world axes and in metres. |
| `color` | vector | The first three channels of the vertex colour, as stored (no colour space conversion). |
| `color_alpha` | float | The fourth channel of the vertex colour. |
| `front_facing` | float | 1 on a front face, 0 on a back face. |
| `position_step_x`, `position_step_y` | vector | A step on the surface for the screen x and y axis: the screen derivative of the position, up to a common factor (see [Mesh steps](#mesh-steps)). In world axes, as `position`. Since version 10. |
| `uv_step_x`, `uv_step_y` | vector | The change of `uv` along `position_step_x` and `position_step_y`: `(du, dv, 0)`, V down. Since version 10. |
| `uv2_step_x`, `uv2_step_y` | vector | The same for `uv2`. Since version 10. |
| `uv_pixel_x`, `uv_pixel_y` | vector | The change of `uv` from one pixel of the render to the next along the screen x and y axis: the exact screen derivatives `ddx(uv)`, `ddy(uv)`, `(du, dv, 0)`, V down (see [Pixel derivatives](#pixel-derivatives)). Since version 12. |
| `unpacked_color`, `unpacked_color_alpha` | vector, float | The values that a plant packs in the bits of its vertex colour: the height of blend layer 1, of blend layer 2 and the ambient occlusion; and the displacement mask. The vertex shader unpacks them at each vertex, so they are attributes of the mesh (`docs/decomposed-export-contract.md`, "Unpacked vertex colour"). Since version 15. |
| `box_point`, `box_size` | vector | The point from the centre of the box of the model, and the size of that box, in the axes and the lengths of the object (see [Pictures of an object](#pictures-of-an-object)). Since version 18. |

#### Pictures of an object

The last level of some plants is a grid of pictures of the plant, one for each
direction in the upper half (`Vegetation` with `%OCTAHEDRAL_HEMI`, WOR-4939). The
game draws it as one face that its vertex shader turns to the viewer. A mesh in
Blender does not turn to each ray, so the exporter writes the box of the model
(`docs/decomposed-export-contract.md`, "Box of pictures"), and the graph computes for
each shaded point what the vertex shader gives (`picture.rs`):

- the direction from the centre of the box to the viewer. It is level for a viewer
  below the centre, as in the game;
- the point where the ray meets the plane of the face;
- the three pictures nearest to the direction, and their weights.

As the game does, the graph then takes one of the three pictures for each render
sample, by the weights and `view_dither`. The shader makes the normal in the axes of
the object, and the graph turns it to the world with `object_x`, `object_y` and
`object_z`. The pictures are a texture array in the game. The exported image has them in
one grid.

#### Mesh steps

A pixel shader can build a tangent frame from the screen derivatives of the
position and of a UV set (`HardSurface`'s `CalcUV2Context`, for the frame of
the second UV set). Blender has no screen derivative. Such a frame uses only
ratios of `cross(ddx P, N) * ddy(f) + cross(N, ddy P) * ddx(f)` (which is
`-D * grad(f)`, `D = N . (ddx P x ddy P)`), so ANY pair of steps on the
tangent plane, with the change of each UV set along them, gives the same
frame, up to the sign of `D` (`docs/retirement/hardsurface-uv2-frame.md`).
The translator makes each such derivative the step input of its axis (table
rule `mesh_steps`); the exporter writes one pair for each vertex as mesh
attributes (`docs/decomposed-export-contract.md`, "Mesh steps"). The pair
must turn as the screen does: real screen derivatives have `ddx P x ddy P`
pointing away from the camera. The add-on makes `position_step_*` from the
stored pair in world axes, and where `dot(a x b, Incoming) > 0` it negates
`position_step_y`, `uv_step_y` and `uv2_step_y` together (mirrored objects
and back faces). The exporter does not do that.

#### Pixel derivatives

`HairPBR` thickens a hair card with the detail level of its opacity map:
`CalcCoverageScaleFactor` multiplies the opacity by
`1 + mipLevel * 0.125 * OpacityMipScale`, and `CalcMipLevel` takes the level
from `ddx` and `ddy` of the texture coordinate times the map's size. A fixed
value makes the level 0, so cards seen at a distance or at a grazing angle
lose up to half their cover (WOR-2102). These derivatives are values, not
ratios, so the mesh steps do not give them. The translator makes each screen
derivative of the first UV set the input `uv_pixel_x` or `uv_pixel_y` (table
rule `pixel_derivatives`), through the chain rule of the linear operations
on the way (`uv * size` gives `size * uv_pixel_x`). The add-on makes them per
pixel: the camera's pixel step at the point's depth (Value nodes driven by
the projection and size of the rendered viewport when one is open, otherwise
by the active scene's camera and render size), moved along the view ray onto
the surface (`w = e - D (N . e) / (N . D)`, `N` the true normal), and turned
into a UV change with the deformed UV tangent frame and the mesh's UV metric
(`starbreaker_uv_metric`, `docs/decomposed-export-contract.md`, "UV metric";
`crates/starbreaker-nodes`). The metric does not change
when an armature turns the mesh. A Blender test renders these inputs and the
UV of a tilted, scaled plane, and compares them with the UV change from one
rendered pixel to the next (`tests/test_translated_uv_pixel.py` at the tag
`last-material-builder`).

### Values of the object

Some values of a shader are not in a material: the game gets them from the
place of the object, for example the colour of the ground under a rock. Such an
input has the class `object_value`. Its `name` is the name of the value. Its
`default` is the value for an object that does not have it.

The writer of the nodes reads the value from the attribute
`starbreaker_<name>` of the instance (Attribute node, type `INSTANCER`): of
the points on which the objects are placed (`Instance on Points`; it also works for a linked
model), or a custom property of an object. A `vector` is a vector attribute, a
`float` is a float attribute. `starbreaker_nodes::object_value_attribute` gives
the name. An attribute that is not there gives 0 for `Alpha`, and the nodes
then use the default.

The names now. All but `ground_color_srgb` and `object_number` are from the table
of `Organic` (flag `PLANET_DRIVEN_SHADING`). `Illum` with the flag
`TERRAIN_BLENDING` has `ground_color_srgb` and `ground_gloss`, and with the flag
`LUT_TINTING` it has `object_number`. `Vegetation` without the flag
`DISABLE_SEASON` has `object_number`, `season_offset` and `health` (see "The
season of a plant"). The colours are linear, but not `ground_color_srgb`.

| `name` | Type | Default | Value |
|---|---|---|---|
| `ground_color`, `ground_gloss` | vector, float | 0.5 | The colour and the gloss of the soil at the object. |
| `ground_color_srgb` | vector | 0.5 | The same colour as `ground_color`, as sRGB numbers: `Illum` blends it in that form (`Planet_ReadGroundColorSRGBGloss`). The game reads it at each vertex, the graph has one value for the object. On a body of planet tech V5 the shader takes the tint of the object here, not the soil. |
| `bedrock_color`, `bedrock_gloss` | vector, float | 0.5 | The colour and the gloss of the bedrock at the object. On a body of planet tech V5: the tint of the object, and a gloss of 0.5. |
| `size` | float | 1 | The size of the object as a factor of its mesh. A material with `WorldSpaceLayerTiling` multiplies the texture coordinates of its layers and of its cover by it, so that their pattern has the same size on each object. |
| `up_direction` | vector | (0, 0, 1) | The direction away from the ground, in the axes of the scene, length 1. |
| `cover_color` | vector | 0.5 | The colour of the cover. For a surface group that uses the ground colour: that colour. |
| `cover_smoothness` | float | 0.2 | The smoothness of the cover. |
| `cover_slope_limit` | float | 0.984807753 | The cosine of the slope where the cover ends. |
| `cover_falloff` | float | 0.6 | How soft the end of the cover is. More than 0. |
| `cover_faces_up` | float | 1 | 1: the cover is on the faces that look up. 0: on the side of `slopeThreshold` that the shader selects without `isZUp`. |
| `object_number` | float | 0 | The number of the object, a whole number from 1 to 255: the column of its tint (see "LUT tint"). 0 gives the column 1. In a graph of `Vegetation` it moves the season, and the default is 127.5: not moved. On a body of planet tech V5 it is from 0 to 255 and not a whole number, and only `Vegetation` reads it: `LUT_TINTING` takes the column 1 there, which the export does not do yet. No plant of the one V5 body has that flag. |
| `season_offset` | float | 1.5 | How far a plant is ahead of the season at the camera, as `offset - 0.5` of its parameter `InputSeasonOffsetRange`. The game has 127 / 255 for the plants of microTech: almost not moved. On a body of planet tech V5 it is the season of the place plus 0.5. The default is the shader of an object that no planet placed. |
| `health` | float | 1 | 1: the healthy colours of a plant, 0: those of a dying one, and a mix between them. The game has 1 for the ground cover and 0 for all other objects. On a body of planet tech V5 each plant has its own, from its climate and light. |

The table has where each default comes from (`why`). The `cover_*` values are in
a graph only if the caller names a cover material (`SubMaterial::cover`): see
[The cover of a second material](#the-cover-of-a-second-material).

### Texture encodings

`encoding` says how the exported image gives the value that the shader's
sampler returns.

| `encoding` | Rule |
|---|---|
| `srgb` | The colour channels are sRGB. The value is the linear colour. |
| `linear` | The value is the stored value. |
| `signed` | The value of each colour channel is `stored * 2 - 1`. |

Alpha is always the stored value. The encoding is that of the source file, also
for a signed file (BC5 SNORM) in a slot that is no normal slot.

A source file of one or two channels (BC4, BC5, R8, R8G8, R16, R16G16) has an exported image with the
missing channels filled. The sampler of the game gives 0 for them, and 1 for the
alpha. The graph has these constants and does not read those channels.

## References

An operand is one of these:

| Form | Meaning | Type |
|---|---|---|
| `0.5` | A constant. | float |
| `[1.0, 0.0, 0.5]` | A constant. Three numbers. | vector |
| `{"op": "<id>"}` | The result of an operation. | the result type |
| `{"op": "<id>", "output": "<name>"}` | One named result of `separate`, `sample` or `call`. | the type of that result |
| `{"input": "<name>"}` | A graph input. Not a texture. | the input's type |
| `{"socket": "<name>"}` | An input of the region. Only in a region. | the socket's type |

- `{"op": ...}` can name only an operation that is earlier in the same list.
  So a graph has no loop.
- `output` is necessary for `separate`, `sample` and `call`. It must be absent
  for all other operations.
- A float can go where a vector is necessary: it is used for all three
  components. A vector cannot go where a float is necessary.
- A number is finite. `true`, `false` and text are not numbers.

## Regions

A region is a named part of the graph. It becomes one node group. `call` uses
it, and more than one `call` can use the same region.

| Field | Content |
|---|---|
| `name` | Not empty. Used one time only. |
| `inputs` | List of `{"name", "type"}`. Names are not empty and used one time only in the region. |
| `ops` | The [operations](#operations) of the region. |
| `outputs` | List of `{"name", "type", "value"}`. At least one. `value` is a reference. Names are not empty and used one time only in the region. |

Rules:

- A region can call only a region that is earlier in `regions`. So there is no
  recursion.
- **A region holds no material data.** Its operations can refer to graph
  inputs of the classes `engine_texture`, `mesh_attribute` and `view` only.
  The values of `parameter`, `packed_field` and `palette_entry` inputs, and
  the results of `sample` on a `texture` input, come in through the region's
  inputs. This is what lets all materials of a variant share the node group.

## Operations

An operation is `{"id", "op", "args"}`, plus:

- `texture` (for `sample` only, and necessary there): the name of a `texture`
  or `engine_texture` input.
- `region` (for `call` only, and necessary there): the name of a region.
- `label` (optional): the label of the Blender node. It does not change the
  result.

`id` is not empty and is used one time only in its list. The top level and
each region have their own ids.

The operation set is fixed. Each operation is one Blender node, and its result
is the result of that node. `f` is a float and `v` is a vector.

| `op` | Operands | Result | Blender node |
|---|---|---|---|
| `add`, `sub`, `mul`, `div` | `f, f` | `f` | Math: Add, Subtract, Multiply, Divide |
| `min`, `max`, `pow` | `f, f` | `f` | Math: Minimum, Maximum, Power |
| `lt`, `gt` | `f, f` | `f` (1 or 0) | Math: Less Than, Greater Than |
| `sqrt`, `abs`, `floor`, `fract`, `sin`, `cos`, `sign` | `f` | `f` | Math: Square Root, Absolute, Floor, Fraction, Sine, Cosine, Sign |
| `frem` | `a, b` | the remainder of `a / b`, with the sign of `a` | Math: Modulo (Truncated Modulo in the menu) |
| `exp` | `f` | e to the power `f` | Math: Exponent |
| `log` | `a, base` | the logarithm of `a` to `base` | Math: Logarithm |
| `compare` | `a, b, epsilon` | `f` (1 or 0) | Math: Compare |
| `madd` | `a, b, c` | `a * b + c` | Math: Multiply Add |
| `clamp` | `x, low, high` | `f` | Clamp (Min Max) |
| `mix` | `a, b, t` | `a * (1 - t) + b * t`, `t` is not clamped | Mix (Float) |
| `smoothstep` | `edge0, edge1, x` | `f` | Map Range (Smooth Step, to 0..1) |
| `vadd`, `vsub`, `vmul`, `vdiv`, `vmin`, `vmax` | `v, v` | `v` | Vector Math: Add, Subtract, Multiply, Divide, Minimum, Maximum |
| `vabs`, `vfloor`, `vfract`, `normalize` | `v` | `v` | Vector Math: Absolute, Floor, Fraction, Normalize |
| `vmadd` | `a, b, c` (all `v`) | `a * b + c` | Vector Math: Multiply Add |
| `vmix` | `a, b, t` (all `v`) | for each component, as `mix` | Mix (Vector, non-uniform factor) |
| `scale` | `v, f` | `v` | Vector Math: Scale |
| `dot` | `v, v` | `f` | Vector Math: Dot Product |
| `combine` | `f, f, f` | `v` | Combine XYZ |
| `separate` | `v` | `x`, `y`, `z` (each `f`) | Separate XYZ; if not all three are read, Vector Math: Dot Product for each one that is |
| `sample` | `uv` (`v`) | `color` (`v`), `alpha` (`f`) | Image Texture |
| `sample_level` | `uv` (`v`), `level` (`f`) | `color` (`v`), `alpha` (`f`) | Group of Image Texture nodes, one for each mip (v13) |
| `call` | one for each input of the region, in the region's order | the outputs of the region, by name | Group |

The translator must write a shader operation that is not in the table as
operations that are (for example "less or equal" as `1 - gt`). If it cannot,
it writes no graph for that variant.

`frem`, `exp`, `log`:

- `frem` is the truncated remainder (C `fmod`, the shader's `OpFRem`):
  `frem(-7.5, 2)` is -1.5. It is not Blender's Floored Modulo. The result is
  0 when `b` is 0.
- `log` is `ln(a) / ln(base)`. The result is 0 when `a` or `base` is not
  more than 0, and when `base` is 1. The translator writes the shader's
  natural logarithm as `log(a, e)`, with e as a 32-bit float
  (2.7182817). The logarithm of that base is not exactly 1, so the result
  can differ from the shader's in the last bit.

`compare`:

- The result is 1 when `|a - b| <= max(epsilon, 0.00001)`. The Blender node
  has that floor. So `compare(a, b, 0)` is not an exact "equal": two values
  that are less than 0.00001 apart are equal.
- The shader's "not equal" is ordered: it is false when an operand is "not a
  number". The translator writes it as `1 - compare(a, b, 0)`. That form is
  correct for numbers only: with a "not a number" operand `compare` is 0, and
  the form gives 1 where the shader gives 0.

Blender semantics, where the shader's result is not a finite number:

- Six node results are 0 where IEEE arithmetic gives "not a number" or an
  infinity: `div(x, 0)` (also `div(0, 0)`), `sqrt` of a negative, `pow`
  of a negative base with an exponent that is not an integer, `frem(x, 0)`,
  `log` of 0 or of a negative, and each component of `vdiv` with a zero
  divisor. The compiled
  shader gives "not a number" or an infinity there. The graph has the result
  of the node, not of the shader.
- The translator can thus write `0 / x` as the constant 0, and `0 * x` as the
  constant 0. That is the result of the Blender node for each finite `x`,
  and for `x` = 0. It is not the IEEE result: `0 / 0` and `0 * infinity` are
  "not a number" in the shader. Today the translator does this for `0 * x`
  only (`Graph::op` in `crates/starbreaker-shadergraph/src/graph.rs`).
- A check of a graph against the shader must not count a pixel where the
  shader has such a value (`tidy/check.rs` sets the trial aside).

`sample`:

- `uv` is in the game's convention (V goes down), as the `uv` mesh attribute.
- The texture is two-dimensional and repeats.
- In a region, `texture` can name an `engine_texture` input only (see
  [Regions](#regions)).
- A `sample` of a `texture` input is thus always at the top level. Its image
  is material data, and a Blender node group has no image input. So its Image
  Texture node is in the tree of the material, not in a shared node group.
  When its `uv` is the result of an operation, the add-on puts the operations
  before the sample and the operations after it in different shared node
  groups. A step that is used many times and needs such a sample (for example
  one parallax step) cannot be one region: the sample is at the top level,
  between two `call` operations.

`sample_level` (v13, WOR-2664):

- As `sample`, with the texture's mip level as a second argument. All rules
  of `sample` above apply (a `texture` input, so always at the top level).
- `level` is relative to a texture one texel wide: the level of a texture
  `W` texels wide is `level + log2(W)`. The translator writes it from the
  screen derivatives (`uv_pixel_x`, `uv_pixel_y`): `0.5 * log2(max(|ddx|^2,
  |ddy|^2))` of the UV in texels of a one-texel texture, with the texture's
  height-to-width ratio from the variant (`texture_shape:<image>` in the
  variant key). For a read with a bias (`SampleBias`), the bias is added:
  the GPU's level is the footprint level plus the bias.
- The translator writes it only for an implicit-level or bias read of a
  texture input whose result reaches a discard (the `HairPBR` card opacity).
  Other reads stay `sample` at level 0.
- The add-on makes the mip chain of the image with a 2 by 2 box filter, as the
  game's DDS mips. It samples trilinear: `L = clamp(level + log2(W), 0, K)`,
  `K` the last mip, and mixes the two nearest levels by `fract(L)`
  (`crates/starbreaker-nodes/src/mip.rs`, group `SB Mip <image>`).
- A `sample_level` node has no texture-slot property and no pattern binding.
  A later texture-slot swap does not rebuild its mips; the mips stay those of
  the image at import.

## Surface outputs

`outputs` is an object. `lighting_type` is necessary. At least one surface
value is necessary. Each value is a reference at the top level.

| Field | Type | Content |
|---|---|---|
| `lighting_type` | word | `standard`, `skin`, `eye`, `hair`, `cloth`, `clear_coat`, `glass`, `unlit` or `hair_lobes`. It selects the add-on's lighting table. `clear_coat` since version 7. `hair_lobes` since version 9. |
| `albedo` | vector | |
| `normal` | vector | |
| `smoothness` | float | |
| `reflectance` | vector | |
| `emission` | vector | The light that the surface gives: colour times strength, linear. A graph whose shader gives no light has no `emission` output. |
| `alpha` | float | The opacity of a decal that the game blends onto the surface below (see Blended decals). A graph of another surface has no `alpha` output. |
| `discard` | float | 1: the pixel is not drawn. |
| `cloth` | float | The cloth amount, 0 to 1: the value that the game's deferred pass reads for its cloth lighting model. A writer writes it only with `lighting_type` `cloth`. Since version 4. |
| `specular_weight` | vector | The weight of the specular light, for each colour channel. Since version 5. |
| `transmission` | vector | The light that passes through the surface, for each colour channel. Since version 5. For lighting type `glass` since version 11: only the blend share of the picture behind (`1 - opacity`), the light that passes straight through. |
| `refraction` | vector | The light of the shader's reads of the picture behind, for each colour channel: the light that the surface bends on its way through (the screen-space refraction read of `GlassPBR`). Only with `lighting_type` `glass`: a reader refuses it with another type (`malformed`). A graph whose value is always 0 has no `refraction` output. Since version 11. |
| `transmittance` | float | The transmittance of skin and teeth: the value that the game's G-buffer stores for its skin and teeth lighting models (`bufferC.z`, not the colour that the deferred pass makes of it), 0 for a pixel of another model. A graph whose value is always 0 has no `transmittance` output. Since version 6. |
| `translucency` | vector | The part of the light behind a thin sheet that goes through it, for each colour channel, before the albedo: the transmittance colour that the game's G-buffer stores for its lighting model 11 (leaves, tarpaulins), 0 for a pixel of another model. A graph whose value is always 0 has no `translucency` output. Since version 16. |
| `grass` | float | The share of the grass lighting, 0 to 1: the value that the game's G-buffer stores for its lighting model 6 (`bufferB.w`), 0 for a pixel of another model. The game lights such a blade by its normal alone, also when the light is behind its flat face. A graph whose value is always 0 has no `grass` output. Since version 17. |
| `coat` | float | The clear coat amount, 0 to 1: the value that the game's G-buffer stores for its clear coat lighting model (`bufferB.w`), 0 for a pixel of another model. A writer writes it only with `lighting_type` `clear_coat` or `cloth` (a shader that selects cloth or clear coat for each pixel). A graph whose value is always 0 has no `coat` output. Since version 7. |
| `hair_tangent` | vector | The shifted hair tangent of the primary lobe, in the space of `normal`. A writer writes it only with `lighting_type` `hair_lobes`, together with the five other hair outputs. Since version 9. |
| `hair_exponent` | float | The Kajiya-Kay exponent of the primary lobe, as the game computes it (not a roughness). A writer writes it only with `lighting_type` `hair_lobes`, together with the five other hair outputs. Since version 9. |
| `hair_colour` | vector | The colour of the primary lobe (the weight of its light). A writer writes it only with `lighting_type` `hair_lobes`, together with the five other hair outputs. Since version 9. |
| `hair_tangent_secondary` | vector | The same as `hair_tangent`, for the secondary lobe. Since version 9. |
| `hair_exponent_secondary` | float | The same as `hair_exponent`, for the secondary lobe. Since version 9. |
| `hair_colour_secondary` | vector | The same as `hair_colour`, for the secondary lobe. Since version 9. |

The values are the surface values before the shader packs them for its render
targets.

Lighting type `glass`: a lit forward pass whose surface Blender lights itself.
Its outputs are `albedo`, `normal`, `smoothness`, `reflectance`,
`specular_weight`, `transmission`, `refraction` (optional), `discard`
(optional) and `emission`.
The picture behind reaches the colour in two ways: the blend share
(`transmission`, straight through) and the reads of the shader
(`refraction`).

Lighting type `hair`: the G-buffer values of the game's hair lighting model
(`LIGHTINGMODEL_HAIR`, `HairPBR` `ZPassPS`), not those of a standard surface.
`smoothness` holds the hair's roughness (`0.15 + (1 - Smoothness) * 0.85`), and
`reflectance` holds half the weight of the hair reflection lobe
(`reflectance * 0.5`). `DeferredShadingHairCS` reads them back so, and the
lobe's Fresnel has F0 0.045 (`Hair_F`). The add-on's hair group lights the
lobe with F0 `0.045 * 2 * reflectance` and the roughness as it is (WOR-2101).
Read as a standard surface, the hair was a near mirror and rendered white.

Lighting type `hair_lobes`: a compatibility graph (the shipped `Hair` table,
WOR-1137). It is not a compiled translation of a shader. It is a lit
forward pass whose surface Blender lights itself with a diffuse lobe and two
hair reflection lobes. Its outputs are `albedo`, `normal`, `emission`,
`transmission`, `discard` (optional) and the six hair outputs. The picture is
`diffuse(albedo) + hair_reflection(hair_tangent, hair_exponent, hair_colour) +
hair_reflection(hair_tangent_secondary, hair_exponent_secondary,
hair_colour_secondary) + emission + transmission * behind`. A writer writes the
six hair outputs only with this lighting type, and all six together. The
emitter for this type is described under
[The emitter](#the-emitter).

Lighting type `unlit`: the game does not light the surface. Its picture is
`emission + (1 - alpha) * behind`, where `behind` is what the surface covers.
So `emission` is the light that the surface adds (already multiplied by its
coverage), and `alpha` is how much of what is behind it the surface hides: 0
adds light only, 1 hides all. An `unlit` graph has `emission`; with no
`alpha` it hides all.

## Refusal codes

A reader refuses a file with one of these codes. The codes are part of the
contract: both readers give the same code for the same file.

| Code | When |
|---|---|
| `unknown_version` | `contract_version` is an integer, but not a version that the reader knows. |
| `malformed` | The file does not have the shape in this document: not JSON, `contract_version` is not an integer from 0 to 2^64 - 1, a missing or unknown field, a wrong JSON type, an unknown word, an empty name, a wrong field for an input class or an operation, a region with no output, no surface value. For a writer: a constant that is not finite. |
| `duplicate_name` | Two inputs, two regions, two inputs or two outputs of one region, or two operations in one list have the same name. |
| `unknown_reference` | A reference, `texture` or `region` names a thing that does not exist there: an operation that is not earlier, an input, a socket (or a socket at the top level), a region that is not earlier, a named result that the operation does not have. |
| `type_mismatch` | A vector where a float is necessary. A texture input used as a value. `sample` of an input that is not a texture. A `type` that is not the fixed type of the mesh attribute or the palette part. |
| `bad_arity` | The number of operands is wrong. |
| `material_data_in_region` | A region refers to an input of the class `parameter`, `packed_field`, `palette_entry` or `texture`. |

Order of the checks: the version, then the shape of the whole file, then the
other rules from the start of the file to its end (inputs, each region,
top-level operations, surface outputs). In an operation: `texture`, `region`,
the number of operands, each operand, then the `id`. The first failure gives
the code.

An optional field that is `null` is the same as an absent field.

## Tests

- `valid/*.json`: the reader must read each file. `all_ops.json` uses each
  operation. A test checks that the operations in that file are equal to
  the operation table.
- `invalid_cases.json`: each case is `valid/full.json` with one change, and
  names the code. The reader must refuse it with that code.
- The fixtures are synthetic. They contain no game data.

When you change the contract: change this document, the reader, the emitter and the
fixtures in the same change, and give the contract a new version where the
[version rule](#version-rule) asks for one.

## The emitter

This section is not part of the format. It says what the exporter makes from a
valid graph. Code: `crates/starbreaker-nodes/src/`: `plan.rs` (the stages), `emit.rs` (the operations) and
`material.rs` (the material).

- **Source.** Each material with a usable graph is translated; there is no
  scene setting for it (WOR-2431). A material with no usable graph gets the shared
  `SB_MissingData` group (cause `refused`); only a family that the owner
  excluded from the retirement (`EXCLUDED_FAMILIES` in
  `pipeline/blend_assembly/hand_made.rs`) gets the hand-made principled shader.
  `starbreaker_translation_report` gives the reason.
- **Stages.** The Image Texture node of a `texture` input is in the tree of
  the material. So the emitter cuts the top-level operations at each such
  `sample` into stages. Each stage is one shared node group. A graph with no
  `sample` whose `uv` needs another `sample` has one stage.
- **Names.** `SB <Family> <short key>` for a stage (`[1/3]`, `[2/3]` ... after
  it when there is more than one). The short key is the first 8 characters
  of `variant_key`, or more when two keys start with the same characters.
  `SB <Family> <content key> <region>` for a region. The content key is the
  first 12 hex characters of a SHA-256 of the family, the region (operations,
  outputs, sockets) and the definition of each graph input that the region
  reads (its `sample` textures and `input` references). Blender keeps 63
  bytes of a name, so the emitter cuts a longer region name to 63 bytes; the
  content key comes before the region name, so only the region name is cut.
  The inputs of a stage have the names of the graph inputs.
- **Shared.** A group is made one time. A stage is used by all materials of
  its variant. A region is used by every variant of the family whose region
  and read inputs are equal (the same content key; the full key is stored on
  the group and checked). A new group gets a layout; an existing group is not
  changed.
- **Conversions.** Each operation is one node. The add-on adds nodes only for
  the mesh attributes, for `view_distance` (output `View Distance` of a
  Camera Data node, in the group), for `view_depth` (output `View Z Depth`
  of the Camera Data node), for `view_tangent` (output `Incoming` of a
  Geometry node times `View Distance`, dotted with the nodes of the
  `tangent`, `bitangent` and `normal` mesh attributes, then Combine XYZ), for
  `screen_position` (output `Window` of a Texture Coordinate node, in the
  group, with `1 - y`, times `View Z Depth`), for `view_dither` (output `Value` of a
  White Noise Texture node of the `Position` of a Geometry node, in the group), for `camera_right` (a Vector Transform node,
  vector from camera to world, of (1, 0, 0)), for `view_object` (the same node from world to object, of `Incoming` times `View Distance`, the other way round for a shadow ray, then its parts along the mesh attributes `starbreaker_box_x`, `_y` and `_z`), for `object_x`, `object_y` and `object_z` (those attributes from object to world, normalised), for `season` (a float setting of the scene, when the add-on knows it), for the V direction of a texture coordinate, and for
  the decode of a `signed` texture, and to turn a length from the camera into
  metres in a scene with another unit (the objects of a planet). An image is loaded with the alpha mode
  "channel packed", so its colour is the stored colour. That image datablock
  (name suffix ` (stored)`, property `starbreaker_stored_values`) belongs to
  the translated materials only. The hand-made builders set other alpha modes,
  so they never use it, also not for the same file.
- **Lighting.** The surface outputs go into the group
  `SB To Principled <type>`, and that goes into the Material Output. Each
  type has a group. `standard`, `skin`, `eye`, `hair`, `cloth` and
  `clear_coat` need `albedo`, `normal`, `smoothness` and `reflectance`.
  Each of these groups has the game's clear coat: the Principled BSDF's
  coat with the `coat` output as weight (0 if the graph has none), the
  `normal` as coat normal, roughness 0 and index of refraction
  `(1 + sqrt(0.02)) / (1 - sqrt(0.02))`, about 1.33. The game's deferred
  pass (`MergedTiledShading`) mixes a mirror reflection of the environment
  (the probe at level 0, the same normal) into the specular light with
  weight `coat * lerp(0.02, 1, Fresnel)`. Blender's coat also covers the
  direct lights, a choice of the add-on. `clear_coat` is this content. `skin` and `eye` add
  random-walk subsurface. Its scale is the hand-made skin shader's: the
  constant scale times `1 + 4 * transmittance` (`transmittance` 0 if the
  graph has none), so thin regions such as ears scatter further. `cloth` adds sheen: its weight is the `cloth`
  output (0 if the graph has none), its tint is `reflectance`, and its
  roughness is Blender's default. The game's cloth model has its own specular term for the fibres
  (`SpecularCloth` in the shader include `clothLib`); sheen is the nearest
  Blender closure, a choice of the add-on.
  `unlit` needs `emission`: an Emission shader (strength 1) added to a
  Transparent BSDF whose colour is `1 - alpha`. A discarded pixel adds and
  hides nothing.
  `glass` needs `albedo`, `normal`, `smoothness`, `reflectance`,
  `specular_weight` and `transmission`. Its picture is the one of the forward
  pass: a Diffuse BSDF (colour `albedo`), a Glossy BSDF (colour
  `specular_weight` times the Schlick Fresnel of `reflectance` at `|N.V|`),
  a Transparent BSDF (colour `transmission`: the blend share goes straight
  through), a Refraction BSDF (colour `refraction`, 0 if the graph has none,
  index of refraction 1.0, roughness 0: the engine's pane is a slab, so the view
  leaves it in the direction it came; WOR-3473)
  and an Emission shader (strength 1).
  The refraction does not read `smoothness`: the engine's picture behind is a
  read of the back buffer at a small offset (`GlassPBR` blurs it by its
  scattering, which the graph does not carry; a blended pass such as the
  `%HAIR_CAP` cap has no blur), never a rough lobe (WOR-2046).
  The Fresnel is in the add-on because the graph leaves out the probe's own;
  `transmission` and `refraction` already hold the share that the front
  reflects away, so they have none. A camera ray and a view through glass (a
  transmission ray with no diffuse or glossy bounce) see the closures: the engine
  draws the glass behind first, so a refraction read holds its tint (WOR-2420).
  A shadow or a bounce sees a clear Transparent BSDF. A view through the
  blend share stays a camera ray and sees the next pane: blend shares
  compound, as the engine's blends do. Emission is on every ray.
  A discarded pixel adds and hides nothing, on every ray (WOR-4307).
  `hair_lobes` needs `albedo`, `normal`, `transmission` and the six hair
  outputs. It is a compatibility graph, not a compiled translation: the
  material has the property `starbreaker_translated_class` ("compatibility:
  old Hair two-lobe, Blender hair lobes for Kajiya-Kay"), and its
  `SB To Principled Hair_Lobes` node has the label "Compatibility graph,
  not a translation". A compiled translation has no such property. The group
  adds a Diffuse BSDF (colour `albedo`, normal `normal`), two Hair BSDF
  nodes, an Emission shader (colour `emission`, strength 1) and a Transparent
  BSDF (colour `transmission`, the light from behind). Each Hair BSDF is one
  lobe: component Reflection, colour the lobe colour, offset 0, azimuthal
  roughness (`RoughnessV`) 1, longitudinal roughness (`RoughnessU`)
  `sqrt(2 / (exponent + 2))` from the lobe exponent, and tangent the lobe
  tangent. The tangent is linked as it is, as the glass group links
  `normal`: both are in the space of the mesh attribute nodes. Add Shader
  nodes sum the closures. A discarded pixel adds and hides nothing. What is
  not the game's: the highlight shape is Blender's hair reflection lobe, not
  Kajiya-Kay `pow(sin, exponent)`, and `sqrt(2 / (exponent + 2))` is the
  approved approximation of the exponent as a roughness. The diffuse is a
  Diffuse BSDF, not the game's wrapped diffuse that averages the normal and
  the vertex normal. Blender's world light replaces the game's environment
  probes and sky irradiance.
- **Values.** A `parameter` or `packed_field` value is set on the input of
  the group node, except `Instance Wear`: it is 0 in the file, and the wear
  slider of the add-on writes it in the materials of the package. A `palette_entry` is a link from the palette group of the
  package (`StarBreaker Palette ...`), which has the colours of that palette.
- **Palette outputs.** Entry `1`, `2`, `3` of the part `diffuse`,
  `specular` or `gloss` links from the output `<Channel>`,
  `<Channel> SpecColor` or `<Channel> Glossiness` of the palette group.
  `<Channel>` is `Primary`, `Secondary` or `Tertiary`. Entry `1`, `2`, `3` of
  the part `decal` links from the output `Decal Red`, `Decal Green` or
  `Decal Blue`. Each of these three outputs is one plain colour of the
  palette (`decal_red`, `decal_green`, `decal_blue` of the palette record).
  The part `glass` (entry 1) links from the output `Glass Color`, the glass
  colour of the palette (`glass` of the palette record).
  Code: `crates/starbreaker-nodes/src/palette.rs`.
- **Material settings.** The blend mode, the shadow mode, the backface
  setting and the shadowless wrapper follow the same rules as for the hand-made
  materials (`material.rs`).
- **A relief-only POM decal draws on its host (WOR-1378, WOR-1388).**
  A `MeshDecal` with parallax and no colour signal (`relief_only` in
  `material_semantics.rs`) has a light-grey relief map as its diffuse. The
  decoded `MeshDecalZPassPS` writes its normal, diffuse and reflectance over the
  host's G-buffer with `SetGBufferBlending` (an alpha-over on each target, WOR-1400);
  the host keeps its own texture and gloss, and the light runs on
  the decal's normal, so the walls of a recess turn dark (Clipper shot 4: the
  vent slats). Cycles has no G-buffer, so each decal face draws a clone of the
  material of the host face under it with the decal graph in it: albedo =
  host albedo * `lerp(1, decal albedo, c)`, reflectance = host reflectance * the
  same factor (a dark seam on a hull that is nearly all reflection must stay
  dark, WOR-3690), normal =
  `normalize(lerp(host normal, decal normal, c))`, every other value the host's,
  `c = alpha * (1 - discard)`; camera rays only, clear elsewhere. The exporter
  puts the decal faces over each host in their own slot and writes the host's
  corner values on them in `starbreaker_decal_host_uv` / `_uv2` / `_color`
  (WOR-2500); the host part of the clone reads those, the decal part the
  graph's own layers (WOR-2511). Code:
  `crates/starbreaker-nodes/src/relief.rs`. A face whose host material has no translated
  surface keeps the WOR-1378 overlay: a camera-ray
  Transparent BSDF of colour `lerp(1, albedo, c)`, so the host renders through
  it; it keeps the decal's own surface on an inactive output for the clones.
  Both replace the host tint of WOR-854 (`SB_ReliefPOMHostTint`), which
  multiplied the decal's diffuse by one flat host colour and took a black
  channel as white.
  An `Illum` `%DECAL` decal whose `MtlFlags` has bit 0x20000000, with no
  stencil, blend layer or tint signal (`pipeline/blend_assembly/decal_rules.rs`, WOR-2435), is
  drawn as a multiply too. The decoded `IllumDecalPS` selects the pass by the
  runtime flag `%_RT_MULTIPLYBLEND` (`RunTime.ext`, bit 0x80000000): with it
  the pass writes `MaterialAttribs_ForwardMultiplyBlend`,
  `rgb = lerp(1, albedo, opacity)`, albedo only, on the lit frame; with no flag
  it is an alpha-over. In-game shots of the Valkyrie also show the relief of
  these decals in the paint, so a decal with a host draws a host clone with its
  normal in it, and its diffuse multiplies the host's albedo and reflectance
  (WOR-3529). A clone is opaque and hides a painted marking between the decal
  and its host, so the exporter gives such a decal no host (WOR-3323,
  WOR-3528); without a host it keeps the camera-ray multiply overlay. An opaque `Illum` surface is a host for a relief
  decal (WOR-3172, WOR-3174).
  The graph also multiplies its albedo by the RGB of the vertex colour. The
  overlay takes that RGB as white and keeps the vertex alpha (WOR-3260): the
  Storm's studded pad has (1, 0, 1) and is neutral grey in the game, and other
  decals of this kind hold blue, cyan or black there, so it is a mask.
  The `MtlFlags` bit was found by comparing materials (WOR-3166). The decals
  that in-game shots show in the paint below them have it: the Vulture
  `ext_decal_pom` and the Constellation `decals_pom` (opacity map, white
  sheet, WOR-3126). In the fleet exports of 22 Dec 2026, 1 of the 2617 `Illum`
  parallax materials that are no decal has it, and no printed text, logo,
  livery or dirt decal has it. POM decals with a coloured sheet (the Herald's
  `Buttons`) and stitches with a thread colour in `Diffuse` do not have it,
  with two exceptions: `pom_thread` of `ORIG_85x_Int` and `thread_pom` of
  `orig_100i_interior` (a coloured sheet, a grey `Diffuse`), which multiply
  too. A decal without the bit keeps its own surface.
  Parallax is not needed (WOR-3320): the bolts and strips of the Javelin's
  manned turrets (`ext_pom_b`) have the bit and no parallax. Without parallax,
  a decal with an `Emissive` colour keeps its own surface: it is a glow
  (`GlowLink_INT` of the Cutlasses). With parallax `Emissive` changes nothing.
  **Open:** the name of the bit is not known, and no frame capture shows which
  pass draws these decals (WOR-2438).
- **No graph.** The material gets the shared `SB_MissingData` group when the
  material has no graph, the graph file is refused, an input has no value or
  no file, the graph has a `view` input other than a `float` `view_distance`, `view_depth` or `view_dither`, or a `vector` `view_tangent`, `screen_position`, `camera_right`, `view_object`, `object_x`, `object_y` or `object_z`, the lighting type has no group, or
  the palette has no value for a part that the graph reads (for example a
  `decal` part when the palette has no decal colour for that channel). The report
  (on the package root, `starbreaker_translation_report`, and in the panel)
  lists each such material with the reason.

**The material record.** The emitter reads, in a submaterial record of
`*.materials.json`:

```json
"shader_graph": {
  "variant_key": "<key>",
  "values": {"<parameter or packed_field input>": 0.5, "<a vector one>": [1.0, 0.5, 0.0]},
  "textures": {"<texture or engine_texture input>": "<path from the export root>"}
}
```

A character material's record can also have `slot_defaults` (the engine
default image of each exported texture slot, for the face controls'
pattern switch; `docs/decomposed-export-contract.md`, "The material
record"). It is not a part of the graph file.

A texture path that is `$TintPaletteDecal` is not a file: the image is the
decal texture of the object's palette (`decal.export_path` in
`palettes.json`). The game binds that texture for a material whose stencil
slot names `$TintPaletteDecal`. The graph reads it as `linear`: its red, green
and blue are the masks of the three decal colours. The image of a one-channel
file (R8, BC4) has 0 in green and blue, as the game's sampler gives, and has its
own name (`<name>_red_TEX<mip>.png`): a material slot that names the same file
gets the grey image. A palette that authors no decal (an
empty `decal.source_path`) gives an active material a stencil with all
channels 0, so only the material's own textures draw. An inactive material
(`activation_state`) with such a palette draws nothing. A decal texture that
the palette names and the export does not have is missing data.

The graph file is `Data/ShaderGraphs/<variant_key>.json` under the export
root. Palette entry `1`, `2`, `3` is the primary, secondary and tertiary
channel of the palette group, and the red, green and blue decal colour for
the part `decal`. The exporter's side of these fields is in
`docs/decomposed-export-contract.md`, section "Shader Graphs".

## The exporter's writer

This section is not part of the format. It says what the exporter writes
today. Code: `crates/starbreaker-shadergraph` (`variant.rs`, `binding.rs`,
`reads.rs`, `bind.rs`, the pixel input bindings in `vertex.rs`, and the tidy
pass in `tidy/`) and `crates/starbreaker-3d/src/shader_graph/`.

The exporter writes each graph with the tidy pass of the next section. It
has no other writer. `source.translator_version` is `tidy-35` (WOR-4939: contract v18, a grid of pictures. `tidy-34`, WOR-4917: contract v17, the `grass` output. `tidy-33`, WOR-4781: contract v16, the `translucency` output, and the reflectance of grass comes from its albedo. `tidy-32`, WOR-4623: a cube map read by a direction is a read of the image of its faces, a point sampler of `HardSurface` gives one texel, and a signed right shift by a constant has a form. `tidy-31`, WOR-4306: a loop with no constant number of steps refuses the material only if a value that the exporter takes reads it. `tidy-30`, WOR-4304: a render target channel that no surface value reads does not refuse the material. `tidy-28`, WOR-4305: an integer input without a value refuses the material only if the graph still reads it when all constants are in place. `tidy-27`, WOR-3875: a zero clamp inside the range limit of a lit colour. `tidy-26`, WOR-2664: contract v13, `sample_level` for the opacity read of the `HairPBR` card discard. `tidy-25`, WOR-2102: contract v12, the `HairPBR` pixel derivatives. `tidy-24`, WOR-2047: contract v11, the `refraction` output of a lit forward pass. `tidy-23`, WOR-1239: a texel offset at the implicit level is taken at level 0, owner's decision. `tidy-22`, WOR-1219: contract v10 and the `HardSurface` mesh steps. `tidy-21`, WOR-1116: integer bounds from selects and the vertex colour; WOR-1115's unlit cut. `tidy-20`, WOR-1068: contract v9 and the opt-in `hair_lobes` cut; for other families only `contract_version` changes against `tidy-19`).

- **Distance from the camera.** A pixel input that the vertex shader makes
  as the length of the position from the camera is the `view` input
  `view_distance` (`vertex.rs`, `Component::ViewDistance`).
- **Position on the screen.** A pixel input that the vertex shader makes as
  `0.5 * x + 0.5 * w` or `-0.5 * y + 0.5 * w` of the clip-space position that
  it writes is the `view` input `screen_position`, component 0 or 1
  (`Component::Screen`), before the divide by the clip-space `w`.
- **Depth.** A pixel input that the vertex shader writes from the same value
  as the clip-space `w` of its position (the same node of the scalar graph,
  not a constant) is the `view` input `view_depth` (`Component::ViewDepth`).
  The shader divides the screen position by it.
- **Vector to the camera.** A pixel input that the vertex shader makes as
  `dot(tangent, camera - position)`, or with the bitangent or the normal, is
  the `view` input `view_tangent`, component 0, 1 or 2
  (`Component::ViewTangent`).
- **Function of the view angle.** A pixel input that the vertex shader makes
  only from the cosine between the mesh normal and the direction to the
  camera, from constants and from uniforms with a material value, is that
  function (`Component::Facing`, `vertex_facing.rs`, WOR-4065). The graph
  computes the cosine as `view_tangent`, component 2, divided by
  `view_distance`. Illum and Vegetation raise the alpha cut-off so
  (`ComputeParallelAlphaClipValue` of the include `ShadeLib`):
  `a = 1 - abs(cosine)`, and the cut-off is the alpha reference plus
  `a * OpacityViewFalloff` where `a >= OpacityMaxAngle`. With
  `OpacityMaxAngle` 1, the shader's default, there is no fade and the input
  stays a constant. The game computes the function at each vertex and
  interpolates it; the graph computes it at each shaded point, so the two are
  equal at the vertices and can differ a little between them. The vertex
  shaders that link to the pixel shader must all give the same function.
- **Products of uniforms.** A pixel input that the vertex shader makes only
  by multiplying float constants and uniforms (no vertex stream) is one
  number for each material (`Component::Uniforms`): the constants times the
  value that the binding table gives each uniform (a material attribute, an
  instance value, a view constant). It is a `parameter` input named by the
  product; a product that is 0 is folded. A uniform with no value gives the
  input no value (the material has no graph), except when another uniform of
  the product is 0: then the product is 0.
- <a id="engine-flags"></a>**Engine flags** (WOR-952). The flags that
  select the pass and the compiled shader are the flags of the material file
  after two rules of the game data, in this order:
  - The texture rules of the family's `.ext` file: `DependencySet =
    $TEX_<name>` sets the flag when the material has a file in the slot of
    that texture, `DependencyReset = $TEX_<name>` clears it when the slot is
    empty. `<name>` is the texture that a texture of the shader source names
    (`Texture = $<name>`), and its slot is that of the binding table
    (HardSurface `%MACRO_AO_MAP` with `$TEX_TexSlot1`, Illum
    `%PARALLAX_OCCLUSION_MAPPING` with `$TEX_Normal`). A rule whose texture
    is in no slot of the table, or in two, changes nothing.
  - The source's own flag rules: `#undefine %FLAG` (and `#define %FLAG`) on
    the path that the flags take. `IllumValidations` removes `%DECAL` when
    the material has `%BLENDLAYER`, and `%DISPLACEMENT_MAPPING`,
    `%PHONG_TESSELLATION` and `%PN_TESSELLATION` when it has
    `%PARALLAX_OCCLUSION_MAPPING`. `HairPBR` keeps one of `%HAIR_CARDS`,
    `%HAIR_STRANDS`, `%HAIR_COAT`, `%HAIR_CAP`. `HardSurface`, `LayerBlend_V2`,
    `Eye`, `Cloth`, `HumanSkin_V2` and `UIMesh` have such rules too. The
    parameter defaults use the same flags.

  Proof: the shader cache has no Illum pixel shader with both
  `%PARALLAX_OCCLUSION_MAPPING` and `%DISPLACEMENT_MAPPING` (0 of 25,000;
  each flag alone in thousands), and the LIVE census of 4 Dec 2026 gives
  1211 more graphs and no new refusal. The exact match of the flags in the
  cache key is not changed.
- **Forward passes.** A family with no G-buffer pass (`Hologram`, `UIMesh`,
  `HologramCIG`, `UIPlane`, `HolographicProjection`) has forward passes in its binding table in place
  of the G-buffer entry: the entry point, the generation flag that selects
  the pass, and the blend of the pass from the technique of the shader. The
  graph has lighting type `unlit`, and `emission` and `alpha` in the form of
  [Surface outputs](#surface-outputs) for each blend: additive (`alpha` 0),
  premultiplied, alpha blend (the colour times the alpha), and dual source
  (`alpha` from the second render target, which must be the same for each
  colour channel). A pass with an alpha-blend runtime flag uses it and the
  alpha blend for a material that does not have the additive flag of the
  material file. A technique of two passes can name an `alpha_entry` in
  addition to its colour `entry`, with a fixed `premultiplied` blend.
  `UIMesh` without `DEPTHPASS` or `SINGLE_PASS_ADDITIVE_BLENDING` draws
  `UIMeshAlphaPS` (`ONE, InvSrcAlpha`, colour 0), then `UIMeshAdditivePS`
  (`ONE, ONE`, colour `rgb * a`). The exporter translates both actual
  modules and imports the alpha cone into the colour graph when the cache
  lacks the equivalent `UIMeshPS` entry. If that entry exists, the existing
  single-module alpha blend stays: it returns `(rgb, a)` from the same
  `ComputeColourAndAlpha` function. Flag-selected additive and depth passes
  keep their existing entry selection. Discard
  affects each pass separately; only a fragment discarded by both passes
  is discarded by the combined graph. `DEPTHPASS` keeps the alpha blend
  of `UIMeshPS`; `SINGLE_PASS_ADDITIVE_BLENDING` keeps the additive pass.
- **Forward passes with the material's blend.** A pass with no blend state
  and no `IgnoreMaterialState` blends as the material says
  (`material_state` in the table): additive for a material with the
  additive flag, the alpha blend for an opacity below 1, else no blend
  (`opaque`: `alpha` 1). `Monitor` has one such pass (`MonitorPS`, with
  `MonitorVS`): its G-buffer pass writes only the normal, and the game draws
  the screen in this pass over it. In the LIVE data of 4 Dec 2026, 1038 of
  1484 `Monitor` submaterials are opaque, 296 alpha blended and 150
  additive. An alpha-blended `Monitor` (often an opacity near 0.1) is a
  faint glow over the layers below it, which carry the text of the screen.
- **Lit forward passes.** A family whose forward pass lights the surface
  itself (`GlassPBR`) has a `lit` rule in its table: the resources whose
  reads are light, and the role rules. The export translates the shader with
  the light rule (light loops and shadow reads become light values), cuts
  the colour at the lighting (`tidy::lit::cut`: the normal, the smoothness
  and the reflectance by role, and the light terms by class), then puts in
  the values of the material, then makes the surface (`tidy::lit::glass`):
  `albedo` and `specular_weight` are the weights of the diffuse and the
  specular light, `transmission` is `1 - opacity` of the blend (the light
  that passes straight through, 0 for an opaque pass), `refraction` is the
  light of the reads of the picture behind (no output when it is 0), and
  `emission` is the rest. The graph has lighting type `glass`. A shader that does not fit the
  rules has no graph, with the reason. A colour that reads no light (the
  flags turn the pass's lighting off: `GlassPBR` `%SCREENSPACE_LIGHTING` sets
  `LightingResult lighting = 0`) has no light terms: `albedo` and
  `specular_weight` are 0, `smoothness` and `reflectance` are 0 (nothing
  reads them), and `normal` is the mesh pixel input that fits the normal
  rule (WOR-1115). The cut comes before the material
  values because the shadow code of the sun reads view data that the
  values do not fold. A channel of a texture that the game fills at run
  time can be a constant (`constant_channels`): the alpha of the picture
  behind a glass is 1.
  A light term that reads the smoothness is specular light, another is
  diffuse light. A diffuse model can read the roughness too: the light
  callback of `Illum` with `%TRANSMITTANCE_LIGHTING` lights the diffuse part
  with `DiffuseApproxOrenNayar`. The engine multiplies all diffuse light by
  one albedo (`(Diffuse + Ambient) * Albedo`), so a term that does not read
  the reflectance and has the coefficient of a diffuse term is diffuse
  light (WOR-897).
  Each blend is `k * colour + (1 - o) * behind`: an alpha blend has `k = o =
  alpha` (the weights and the emission are multiplied by the alpha), the
  others `k = 1` with `o` 1 (opaque), 0 (additive), the alpha
  (premultiplied) or the second render target (dual source). The
  `transmission` is `1 - o`. A `HairPBR` cap (`%HAIR_CAP`) is a decal with
  a plain alpha blend and no read of the picture behind: its `transmission`
  is `1 - alpha` and it has no `refraction` (WOR-2047).
  A terminal `max(colour, 0)` is an outgoing-radiance range conversion,
  as in `DisplayScreenPS` after `Reflectance_SingleColourBlend`, also when
  the half-float limit is outside it: `min(max(colour, 0), 64512)`, as in
  `IlluminationPS` with `%HOLOGRAPHIC_PROJECTION` (WOR-3875). The cut
  extracts material weights before it: Blender evaluates nonnegative
  radiance itself. Internal clamps and other floors stay in the light model.
  This has the same renderer-domain limit as the half-float upper clamp;
  it does not preserve negative light or negative emission experiments.
  `UIMesh` lights only a material with the flag `SCENE_LIGHTING` (the `flag`
  of its `lit` rule; the others are `unlit`). In the LIVE data of 4 Dec 2026
  these are the planets and moons of the star map
  (`Materials/UI/Starmap/PlanetsMoons`). `AddLighting` in `UIMesh` lights
  the albedo texture (`$TexSlot4`) with the engine's default surface layer
  and mixes the lit colour into the hologram colour by
  `LightingBlendFactor`: the graph's `albedo` and `specular_weight` hold
  that factor, and its `emission` holds the hologram colour times one minus
  it. The default layer's smoothness and reflectance fold into the light
  code, so the cut cannot find them: the table gives them (`constants` of
  the roles, with an "assumed" note), and a light term is diffuse if its
  coefficient reads the albedo texture (`diffuse` of the roles). The
  hologram colour also reads the mesh normal (its `N.V`) and is a boundary
  value (the mix by `LightingBlendFactor` is lit): the normal rule leaves it
  out by its material and view values.
- <a id="flag-selected-forward-passes"></a>**Flag-selected forward passes**
  (WOR-944). Some generation flags take the Z pass out of the technique of
  a G-buffer family: the technique `General` then draws only its forward
  pass. A G-buffer table can name such passes in `forward`, each with a
  `flag`; a material with that flag uses the pass in place of the G-buffer
  pass. The blend comes from the technique (decoded with the `reconstruct`
  example of `starbreaker-shadercache`). A pixel shader that always
  discards writes no render target; its graph has colour 0 and `discard` 1.
  A render target name has no case (`EyePS` writes `SV_Target0`).
  The internal pass binding also supports `source1_alpha` (`SRC1_ALPHA`,
  `ONE_MINUS_SRC1_ALPHA`): colour is scaled by the second target's alpha,
  and the background by its complement. The first alpha can be depth metadata
  (old `Hair`) and must not supply opacity. Unlit lowering gives the existing
  emission/alpha outputs; lit lowering scales each light weight and emission
  and gives complementary transmission. This adds no graph-file fields or
  contract version. It does not enable old Hair: its two-lobe lighting and
  ordered passes still need a separate adapter. See
  [Hair and projected Decal feasibility](retirement/hair-decal-feasibility.md).
  - `HairPBR` with `%HAIR_CAP` (the scalp cap; its script declares it a
    `Decal`): `HairPS`, `SrcBlend = SRC_ALPHA, DestBlend =
    ONE_MINUS_SRC_ALPHA` (alpha), no Z pass and no shadow pass. Lighting type
    `glass`. `HairShading` of a cap returns diffuse light only:
    `lerp(wrap(N.L), KajiyaKay(T, L), 0.5) * hairColor * 0.5 * shadow` for
    each light, inside the light loop, and `0.375 * hairColor` times the
    probe light. So the cut cannot take the colour from a coefficient. The
    `albedo` rule of the roles names it: for each colour channel, the latest
    light-free value that fits the rule and that each light term reads (in
    the term through the witnesses of the light loop, or in its
    coefficient). That value is `hairColor = clamp(ColorMap.rgb *
    BaseTintColor * MatDifColor, 0.0001, 0.99)`, the value that the G-buffer
    pass of the other hair stores as albedo; the deferred hair pass lights it
    with the same model, so the factors 0.5 and 0.375 are the light model's.
    The smoothness and the reflectance are 0 (`constants`: no specular
    lobe). The normal is the strand normal of the game,
    `normalize(V - T (V.T))` with `T` the bitangent (the rule names the mesh
    attributes `bitangent` and `position`). The alpha is `ColorMap.a` times
    a fade at the silhouette, `1 - (1 - N.V)^16`.
  - `Eye` with `%EYE_SPECULAR_OVERLAY` (the wet layer): `EyePS`,
    `SrcBlend = ONE, DestBlend = SRC_ALPHA` (`one_src_alpha`: `c.rgb + c.a *
    behind`, so `o = 1 - c.a`). Lighting type `glass`, with specular light
    only: `specular_weight` is `DiffuseTex.r * DiffuseTex.a`, the normal is
    `NormalTex`, the reflectance 0.055 (`constants`), and `transmission` 1.
    The shader multiplies the smoothness by 0.85, and the compiler folds that
    factor into each form that the lighting reads (`6 - 5.1 t`), so no node
    is the smoothness: `smoothness_scale` of the roles gives it. With the
    render feature `REFRACTION` the pass writes the picture behind at four
    small offsets and alpha 0, else colour 0 and alpha 1: the blend gives the
    same picture behind. `g_RenderFeatureFlags` is 0 (`view_constants`); a
    view constant of the table also folds in integer logic. Most wet layers
    have no texture: the empty slots have the engine defaults of the other
    tables (white, a flat normal).
  - `Eye` with `%EYE_AO_OVERLAY`: `EyePS` discards each pixel and the
    technique has no Z pass, so the game draws nothing. The graph is `unlit`
    with `discard` 1.
- <a id="the-transparent-pass-of-a-g-buffer-family"></a>**The transparent pass of a G-buffer family.** The engine draws a
  material with the additive flag or an opacity below 1 in the transparent
  forward pass, not in the G-buffer (`transparent` in the table). `Illum`:
  technique `General`, pass `p0`, `IlluminationPS` with `IlluminationVS`.
  The pass has no blend state, so it blends as the material says
  (`material_state`), and it is lit (the table's `lit` rule, used only in
  this pass). Its runtime flags are its own (`runtime_flags` of the pass),
  not the G-buffer's: the cache compiles `IlluminationPS` with
  `%_RT_OBJECT_TINT` and `%_RT_DISSOLVE` (about a third of its 11,972 LIVE
  permutations each), never with `%_RT_MOTION_VECTORS` or `%_RT_EMISSIVE`
  (4.x LIVE, 4 Dec 2026). The shader
  reads `forwardInstData.IsTransparent()` (bit 0 of `instanceFlags`, set in
  this pass) to keep the material opacity. With the alpha test the pass
  clips twice: `diffuseMap.a - AlphaTest`, then `diffuseMap.a * opacity *
  MatDifColor.a (* vertex alpha) - AlphaTest`; so a material with `Opacity <
  AlphaTest` draws nothing (`crates/starbreaker-3d/tests/illum_transparent.rs`).
  A material with `DECAL` stays in the G-buffer pass (`not_flag`): its
  shader script declares it a `Decal`, and the engine draws it as a decal.
  The cache holds only the shaders that the game used. When it has no
  G-buffer shader for the flags of a material but has the transparent pass
  shader for them, the game draws the material only in the transparent
  pass, for any opacity (`Table::transparent_pass`, WOR-964). The blend is
  still the material's: opaque for an opacity of 1. LIVE, 4 Dec 2026: 14
  `Illum` materials with `%TRANSMITTANCE_LIGHTING`. 2 of them (the derelict
  Javelin hull, with parallax and a blend layer) have `IlluminationPS` with
  the runtime flags of the main view (`%_RT_TILED_SHADING %_RT_FOG`) and
  `IlluminationVS` with `%_RT_ALPHABLEND`. The other 12 (`Paint_Wet` of the
  paint bucket icons) have only `IlluminationPS` with
  `%_RT_GLOBAL_ILLUMINATION` and no tiled lights: their graph is the only
  shader that the game has for them.
- **Constants and inputs.** An integer that the shader uses in integer logic
  (a lighting type, a palette index, a flag) is a constant of the graph. A
  float, and a packed field that the shader only unpacks to a float, is an
  input. An input that is 0 in the material is a constant, and the graph
  folds. Palette entries, `Instance Wear` and `Instance Glow` are never
  constants. Nor is a parameter that the caller lists as live for one
  material (`MaterialValues::live_params`): the decomposed export lists the
  parameters that a character's serialization presets export, so the face
  controls reach them (WOR-1670, `character.controls`). The list changes the
  variant key, not the file format. An empty texture slot that such a
  material keeps (an exported texture slot) is bound to its engine default
  image, not folded to the default's one value. `Instance Glow` (`parameter`, `vector`, WOR-1381) is the glow
  of the instance, `instData.glow`, that `MeshDecal`, `Illum` and
  `HardSurface` add to the emission as `glow * GetPerInstanceGlowFactor()`
  (`ShadeLib.CalculateEmissive`). The factor is the material constant
  `$GlowFactor`, derived as the engine's CPU does (WOR-1463): 0 without the
  linked-glow flag `MtlFlags` 0x8000 (the term then folds away), 1 with it,
  2 with it and a `TexSlot1` texture. Its value in the graph is 0. The add-on sets it from the object
  property `starbreaker_instance_glow` (`docs/decomposed-export-contract.md`,
  Light Records), and keeps 0 without it. This is a meaning for an input name
  that is already valid, so it keeps the version (see the
  [version rule](#version-rule)). Nor is an
  instance value that the add-on drives after import (`instance_inputs` of
  the binding table): the 24 wrinkle weights of `HumanSkin_V2`
  (`wrinkle_00` to `wrinkle_23`, `PI_WrinklesMask` in flat order, as the
  hand-made skin shader names them) and its `Sweat Amount`.
- **A word chosen at run time.** `Entries[tintEntry - 1]` with an entry
  that the mesh decides (paletteLib, a `MeshDecal` tint mode from the UV
  tile or the vertex colour): the shader chooses one of the words, then
  unpacks it. The bit field of a chosen word is the choice of the bit fields
  of the words (`Graph::field`), so each stays a palette input.
- **Integer logic on mesh floats.** Such an entry is integer logic on a float
  of the mesh (`int(floor(uv))`, clamped, compared). Blender has no integer
  node, so the tidy pass writes each signed integer as the float of the same
  value (`tidy/vector.rs`, `integer_op`). Before lowering, `tidy/range.rs`
  propagates conservative bounds from constants, field widths, selects,
  float clamps and supported arithmetic. Every emitted integer, including
  constants and operands of comparisons, must be proven in the closed
  interval [-2^24, 2^24]. Unknown bounds, precision loss and possible wrap
  are refused with `integer_range`. Mesh UVs and material inputs have no
  assumed range. An unsigned conversion of a negative integer is the float
  plus 2^32; a float made unsigned is `floor(max(x, 0))` only when its bound
  is below 2^31 (`f2u_range` otherwise), and its integer result must also
  meet the precision bound. Random proof inputs do not establish these
  bounds. Bit operations and unsigned compares stay refused.
  The complete LIVE `--families` census of 5 Dec 2026 (12 shards,
  `tidy-16`) gives 6664 of 7138 MeshDecal submaterials a graph, against
  6784 before this guard: 120 `integer_range` refusals at `IMul`. The
  other 16 binding-table families are unchanged. No `f2u_range` refusal
  occurs in this census; synthetic boundary tests cover that case.
  These counts measure graph availability. The separate add-on
  import-decision inventory needs a recount before its totals are updated.
  WOR-1049 (`tidy-19`) adds source-format bounds for unsigned normalized
  texture channels. Known BC1/3/4/5/7 UNORM formats supply [0, 1]; signed,
  floating-point, unknown, normal/gloss repacks and runtime images supply no
  new bounds. Proof metadata stays internal; contract v8 is unchanged.
  The replay of the 120 indexed integer refusals recovers eight exporter
  graphs and retains 86 UV-dependent and 26 vertex-colour integer refusals. This is a targeted
  replay, not a new full census or a builder-removal claim.
  WOR-1116 (`tidy-21`) recovers those 112. A select bounds a value that its
  own condition compares (`x < -4 ? -4 : x` is at least -4), so the tile
  index `clamp(int(floor(uv)), -4, 3)` written as two compare-and-selects is
  proven in [-4, 3]. The conversion `int(floor(uv))` itself has no bound,
  but its float keeps the integer's order, so it may stay outside the
  interval when it is only compared with a proven operand or selected into
  a proven result; arithmetic on it is still refused. Vulkan gives no value
  to a float-to-integer conversion of NaN, an infinity or a float past the
  integer limits, so those inputs are outside the proof. The mesh
  attributes `color` and `color_alpha` are in [0, 1]: the export stores the
  vertex colour as one u8 per channel (`Mesh::colors`).
- **Flags in a word with a value.** The shader tests a flag with a mask
  (`word & 8`). A mask that is one run of bits is a bit field of the word,
  shifted back into place (`Graph::field` in `graph.rs`). Then the flag is
  the constant, and the other bits of the word (for example the parallax
  depth in `pomDispl_miscFlags`) stay an input. Without this rule the whole
  word is a constant, and each value of the depth gives one more variant.
- **Palette decal colours.** The shader reads a decal colour of the palette
  as three 8-bit fields that hold the square root of each channel, and
  squares them. The input (`palette_entry`, part `decal`) is the colour, and
  the graph has the square root before the shader's square
  (`palette_words` of the binding table, field `sqrt`).
- **Values that the game data does not give.** The binding table has a rule
  for each, with a note that starts with "assumed":
  - a texture slot with no file, or a normal map with no attached gloss
    image, where the table has the channels (`absent`);
  - a value that the game sets for a material whose texture slot names a
    virtual input (`virtual_inputs`): for `HardSurface`, the value that the
    shader tests to read the decal colours of the palette is 1 for a
    material with the stencil `$TintPaletteDecal`, else 0;
  - a value of the view that is a constant in each graph (`view_constants`);
  - a uniform or a pixel input that is a value of the mesh or the view at
    the shaded point, or a constant (`uniform_sources`; a rule replaces the
    source from the vertex stage, for example `LayerBlend_V2`'s `DECAL_TC`
    is 0, see below). For `UIPlane`, the engine's matrix from the pixel
    position to the world gives the direction from the camera through the
    pixel; the table reads it at pixel 0, 0 (`view_constants`), where it is
    one row, and that row is the mesh attribute `position` (the vector from
    the camera to the point, the same direction). For `GlassPBR`, the
    camera's right direction `g_CameraRight` is the `view` input
    `camera_right` (`{"camera_right": axis}`): the shader measures the
    refraction offset on the screen with it. HardSurface's
    `CB_PER_VIEW_COMMON.g_CameraFront` is the camera's backward direction
    in world axes. In the Clipper exterior panel capture (draw 5280),
    `g_CameraRight × g_CameraUp` gives `g_CameraFront`, which is the
    negated direction of clip-space W. Blender's shader camera space
    uses positive depth, so the add-on transforms its negative Z axis
    into world space (WOR-2734);
  - a value of the grid of pictures (`{"picture": "cell", "component": 0,
    "count": "<leaf>"}`), only in a table with the rule `pictures`: that table
    is for the materials of the family with its `flag` alone
    (`binding::table_of`);
  - the place of the pixel on the screen, in a shader that only makes noise from
    it (`{"dither": <number>}`): that number times `view_dither`;
  - a half-float field of a view word that the shader reads by its bits,
    that is a float `view` input (`view_fields`: the word's leaf to
    `shift`, `width`, `input` and `why`; `bind::FIELD_VIEW_INPUTS`). The
    word is read as an integer word (`Binding::packed_word`), and the unpack
    of that field (`f16tof32` of it) becomes the input (`Binding::view_field`);
    a field of the word with no rule has no input. For `Vegetation`, the
    season at the camera `GetSeasonAtCamera()` is
    `UnpackHalf2(asuint(g_PlanetData.y)).y`, and CIGMathLib's `UnpackHalf2`
    is `float2(f16tof32(p >> 16), f16tof32(p))`: the season is bits 0 to 16,
    the `view` input `season` (WOR-1269). The high half (`.x`,
    `GetBedrockMaxAngle`) has no rule;
  - one value for each screen derivative (`screen_derivative`): Blender has
    no screen derivative. `HumanSkin_V2` uses the derivatives of the texture
    coordinates only as a ratio, and 1 gives the full micro detail.
    `HairPBR` uses 0.5 for the derivatives that are not of the first UV set
    (those are the pixel derivatives, `pixel_derivatives`, since version 12;
    before, the opacity map's detail level was always 0). The derivative
    of a pixel input that is the mesh position is not a constant: it is the
    tangent (screen x) or the bitangent (screen y) times the value, so that
    the normal of a hair card from `cross(ddy(P), ddx(P))` is the normal of
    the surface and not a zero vector (`Binding::derivative_input`). The
    tangent is the pixel input that carries it, else the mesh attribute
    itself: a `HairPBR` pixel shader with no normal map reads the position
    and no tangent. (The graph leaf is `mesh.tangent.x` and so on,
    `bind::mesh_leaf`; it binds to the `mesh_attribute` input.) With a
    constant there, the normal was `normalize(0)`, 0 / 0, and 1059 `HairPBR`
    submaterials had no graph (WOR-893);
  - the variants whose screen derivatives of the position and of the UV sets
    are the mesh steps (`mesh_steps`: `flags`, each of which the material
    has, and `why`). Each such derivative is then the step input of its
    axis and component (`mesh.position_step_x.y` and so on), with no factor;
    a derivative of any other input stays, and the material has no graph.
    `HardSurface` names `%PARALLAX_OCCLUSION_MAPPING`, `%USE_UV2_FOR_MACRO_MAPS`
    and `%MACRO_HEIGHT_MAP` (`ApplyPOM_MacroUV2`, WOR-1219). The exporter
    writes the steps into each mesh with both UV sets that has such a
    submaterial; a graph that reads a step for a material that the rule does
    not name is refused;
  - a texture that the shader reads with a texel fetch as a noise value for
    each pixel (`dither_textures`): the read is the `view` input
    `view_dither`, a random number from 0 to 1;
  - a material parameter that only bends the mesh in the vertex stage
    (`still_uniforms`, by prefix; Illum and Vegetation `Wind_`): the vertex stage has it at
    rest, as the export writes the mesh unbent. The pixel stage still reads
    the material's value. Also the water parameters of `%OCEAN_SWAY` (Illum)
    and `%FLOAT_OCEAN_SURFACE` (Illum, Vegetation);
  - a texture that only moves the mesh in the vertex stage
    (`still_textures`; Illum and Vegetation `WaterBuffer` and
    `WaterBufferLUT`, the water surface of the planet, and the same two of the
    frame before, `...Prev`): it reads 0 there, as
    the export writes the mesh at rest. The engine's own displacement is 0
    for a point with no water region;
  - a material parameter that says how many times the pixel shader runs a loop
    (`loop_counts`; the steps of the depth in the pictures of a plant): the
    shader is translated once for each value in the materials, with the loop
    written out;
  - a texture of the view that is one colour in each graph
    (`view_textures`). For `GlassPBR`, the fog volume of the scene
    (`VolFog_Texture`, read only with the runtime flag `%_RT_FOG`) is
    (0, 0, 0, 1): `VolFog_Apply` then gives the inscatter 0 and the
    outscatter 1, the values of the shader with no fog. For
    `HardSurface`, the environment probe of the planet (`envMapCUBE`, read
    only by `%INTERIOR_MAPPING`) is black: an export has no planet, so the
    room behind the window has its own lights only (WOR-2577).
    The lights of a room can depend on the hour (`%INTERIOR_USE_TIME_OF_DAY`),
    which the shader computes from `g_PlanetTransform` and `g_SunLightDir`.
    These are `view_constants` that give midnight on the equator: that agrees
    with the black probe, and at noon the shader turns every room off. A
    material with `TODUseDebugTime` uses its own hour, `TODDebugTime`
    (WOR-4623).
- **Texture matrix (WOR-987).** The binding table's `texture_matrices`
  maps each material uniform prefix to its texture slot. Parsing expands
  the mapping into 16 ordinary `material_attributes` rules. The engine's
  shared `FXConstantDefs` registers are `MatDiffuseTCMatrix` (TexSlot1),
  `MatNormalTCMatrix` (TexSlot2), and `MatDecalOverlayTCMatrix` (TexSlot9).
  The computed attributes are `<slot>.TexCoordMatrix`, in engine row order.
  A missing slot or modifier has identity. Static modifiers use fixed
  rotation about the authored center, fixed movement, authored U/V/W
  rotation, then tiling and offset. Angles quantize through the engine's
  unsigned 16-bit turn representation. Authored zero tiling becomes one,
  matching the engine's `fsel` rule; no positive floor is imposed.
  The modifier update follows `SEfResTexture::UpdateWithModifier` in
  [Lumberyard ShaderCore.cpp](https://github.com/aws/lumberyard/blob/master/dev/Code/CryEngine/RenderDll/Common/Shaders/ShaderCore.cpp#L2692)
  and the XML fields follow
  [MaterialHelpers::SetTexModFromXml](https://github.com/aws/lumberyard/blob/master/dev/Code/CryEngine/Cry3DEngine/MaterialHelpers.cpp#L225).
  LIVE's `vertexLib` confirms row-vector multiplication of UV by the diffuse
  matrix. Slot names and matrix layout are format rules, not copied game
  values.
  Before the matrix, the modes are normalized as
  `CShaderResources::CreateModifiers` does (WOR-1110): a rotate, move or
  texgen type at or past its `Max` is the default, and a move whose time
  term is 0 (fixed with no rate; constant, pan, stretch, stretch repeat
  with no rate or no amplitude) is "no change". A kept mode whose value
  does not change with time is static too: jitter with no amplitude (0),
  constant rotation with no amplitude (the phase, taken as radians, with
  the transposed rotation) and oscillated rotation with no amplitude or no
  rate. Modes that move with the real time, generated/projected
  coordinates, unknown fields, and malformed values have no static matrix;
  the material values carry the cause (`MaterialValues::unavailable`), for
  example "the texture matrix of TexSlot1 animates with time:
  TexMod_UOscillatorType 2 (constant) ...". An explicitly bound matrix with
  no value invalidates the vertex probe assumption. A graph that still
  reads that input is refused with that cause. A modifier on another slot has no effect on
  this slot's matrix.
  A pixel shader that clips at the material's current opacity does not by
  itself make an animated UV exportable: opacity and alpha test remain live,
  and the complete graph still reads that UV. The Illum clipping fixture
  checks each listed pixel shader separately from exportability. Since
  WOR-1111, graphs with deterministic UV motion read `time`, and the
  exporter refuses UV jitter with a named cause.
  See `crates/starbreaker-3d/tests/fixtures/illum_opacity_at_most_alpha_test.notes.md`
  for the engine evidence and the two test contracts (WOR-1018).
  On the material re-probe, a structural affine proof recognizes sums and
  products of mesh UV/UV2 and explicitly bound matrix cells, including fused
  multiply-adds. It folds material-only conditions before selecting a branch:
  LIVE's `ModificatorTC` guards the diffuse matrix multiply with its last
  diagonal cell. Unknown guards remain unproven. It rejects
  nonlinear expressions and unbound uniforms. Exact affine coefficients
  take precedence over tolerant numeric names, so a small scale survives.
  Specialization emits ordinary mesh inputs and float arithmetic, and hashes
  all five coefficients into the variant key. The graph file schema is
  unchanged. `SELECT_VERSION` is 10 to invalidate cached vertex bindings.
  Modes that move with the real time (WOR-1111): the matrix is built as
  `UpdateWithModifier` builds it each frame, each cell an expression of the
  time (`texture_matrix_in_time`): constant rotation (`fTime *= 1000`, the
  amplitude in degrees per millisecond, the transposed rotation),
  oscillated rotation (`amp * sin(2 PI (frac(t * rate) + phase))`, used as
  radians), constant movement (`amp * t * rate`), pan
  (`amp * sin(2 PI frac(t * rate) + 2 PI phase)`), stretch and stretch
  repeat (`1 + amp * sin(k PI frac(t * rate) + 2 PI phase)` on the scale of
  the axis, `k` 2 and 0.5). The cells that do not move stay material
  values; the others are `MaterialValues::moving`. On the re-probe such a
  cell stays a symbol of the affine proof: each coefficient is a constant
  plus a sum of moving cells times constants (a product of two moving
  cells gives no proof). Specialization writes each moving cell with the
  `view` input `time`, and the coefficients and the expressions go into the
  variant key (`SELECT_VERSION` 16). A jitter with an amplitude has no
  matrix: the engine picks a random offset each period (`cry_random`); its
  refusal ("moves by a random offset") is the missing-data cause
  `random_value` (`decomposed-export-contract.md`).
  `shader_texmods <Data.p4k>` reports all table-family modifiers and counts
  identity, static nonidentity, and unavailable static matrices separately.
  LIVE survey, 5 Dec 2026 (170,591 submaterials in the 17 table families):
  19,423 have a TexMod, and 17,485 have a static nonidentity modifier on at
  least one slot. Static diffuse modifiers affect 5,015 submaterials,
  including 4,612 Illum submaterials. Another 1,601 submaterials have a
  modifier with no static value on at least one slot. The two categories
  can overlap across slots. No material file was unreadable. These count
  material-file definitions, not placed instances or shader permutations.
  Authored `TileU`/`TileV` must be finite scalars. Invalid detail tiling
  keeps an empty attribute vector, distinct from a missing texture slot;
  an absent-attribute binding default cannot replace an empty or short
  authored vector. Consumers of `DetailTiling` (declared with semantic
  `PM_DetailTiling` in `FXConstantDefs`) then refuse translation with `input without a value`
  and the leaf name. A missing `TexMod` or missing tiling axis retains the
  engine's default of one. `VARIANT_VERSION` is 6 to invalidate old results.
  `shader_detail_tiling <Data.p4k>` audits every material file and reports
  malformed authored rows and parse gaps (WOR-1033).
  LIVE audit on 5 Dec 2026: 26,335 material files, 203,956 submaterials,
  and 53,472 authored tiling scalars; no malformed rows or parse errors.
- **No compiled shader, undefined math (WOR-1199).** Two refusals of the
  writer are missing-data causes (`decomposed-export-contract.md`, "Missing
  data"); no graph file is written for them. `shader_variant`: the shader
  cache has no compiled pixel shader of the pass for the material's flags
  (`select::no_entry_reason`); no nearest shader takes its place.
  `undefined_value`: the proof of the tidy graph fails and the scalar graph,
  with the material's values, divides by a constant 0 or has a float
  constant that is not finite (`missing_data::undefined_math`; Illum
  `AnimGlowNumFrames = 0` in `GetAnimGlowColour`); no clamp. A proof that
  fails with defined math stays a refusal. `SELECT_VERSION` 20.
- **Invalid authored numeric sources (WOR-1035).** Material attributes,
  layer attributes, resolved layer-material attributes and public parameters
  retain an empty vector when authored text is malformed or nonfinite.
  This preserves presence without inventing a number. Direct attribute rules
  refuse invalid vectors and missing components, including colour vectors.
  Packed material and layer words distinguish absent factors from invalid
  factors: neither the absent-material zero nor `if_missing` may replace an
  invalid authored value. All factors are checked even when an earlier one
  is absent. An invalid `controlled_with` attribute refuses the input instead
  of making it foldable. Valid numbers and absent-source defaults keep their
  existing rules. Consumed invalid values report `input without a value`
  with the leaf name. `VARIANT_VERSION` was 7; the graph file schema was unchanged.
  `shader_material_attributes <Data.p4k>` derives the numeric consumers from
  the shipped tables and audits authored sources, reporting malformed rows,
  parse errors, and unresolved layer files separately.
  LIVE audit, 6 Dec 2026: 26,335 material files, 203,956 submaterials,
  11,136,537 authored source reads, no invalid source reads and no parse
  errors. There were 900 unresolved layer-file references (occurrences,
  not unique files); their resolved material values could not be checked.
- **Texture level from the footprint (WOR-2664).** In the variant, every
  implicit-level or bias read of a texture of known size, in a shader with
  pixel derivatives, gets its level from those derivatives
  (`TexMode::Footprint`, `variant/level.rs`), wherever its result goes; a
  bias read adds its bias. The key records the texture's shape
  (`texture_shape:<image>`) for each such read. The tidy step
  (`tidy/vector.rs`) keeps the level only for a read in the discard cone
  (it becomes `sample_level`); every other read stays `sample` at level 0.
  `VARIANT_VERSION` is 8.
- **Edge of a stencil shape.** The `HardSurface` shader makes the edge of a
  stencil shape one pixel wide with a screen derivative, or with no width
  when the view value `g_SubpixelInfo.z` is above 1. A graph has no node for
  a screen derivative, so the table sets that view value to 2
  (`view_constants`): the edge has no width, and the many samples for each
  pixel of the render make it smooth. The shader then computes
  `clamp(x / 0, 0, 1)`: the quotient is an infinity with the sign of `x`,
  and the result is 1 for `x` above 0, else 0. The division node gives 0
  for a divisor of 0, so the translator writes this form as a selection on
  `x > 0` (`Graph::op` in `graph.rs`). At `x` = 0 the shader has "not a
  number", and the graph has the lower limit.
- **Palette tint of a layer.** The shader reads three things from the
  palette word of a layer (`Padding_TintIdx`): the entry (bits 0 and 1), a
  bit that lets the palette tint the albedo (bit 2) and a bit that lets the
  palette specular colour take the place of the layer's specular colour
  (bit 3). The table sets the two bits only for a layer with a palette
  entry, from the layer's `TintMode`: 0 sets the two bits, 1 sets bit 2
  only, 2 sets bit 3 only (table field `zero_when`). The shader of the layer
  gives these modes their names ("Diffuse and Specular", "Diffuse only",
  "Specular only"). The game makes the word outside the shader, so the
  mode-to-bit rule is taken from those names and the names of the two bits
  in the shader.
- **Conditions.** A condition is a float (1 or 0), "and" is `min`, "or" is
  `max`, a selection is `mix`.
- **Surface.** The shader writes its surface packed for the G-buffer, and
  the game's deferred pass unpacks it. The graph has the values before the
  pack where that is proven (see the tidy pass). A shader that never
  discards has no `discard` output.
- **Lighting type.** The shader writes a lighting model number, and it can
  select it for each pixel. The binding table gives the lighting type of
  each number. All numbers that a graph can write must have the same type,
  with one exception: `standard`, `clear_coat` and `cloth` numbers mix as
  the last of them in that order: `cloth`, else `clear_coat` (WOR-932,
  WOR-934). The add-on's `cloth` and `clear_coat` are `standard` plus one
  layer (sheen, coat) with an amount as weight, and each group has the coat.
  So an amount of 0 is the standard lighting.
- **Cloth amount.** A shader that writes lighting model 4 (cloth) writes
  its cloth amount to the fourth channel of target 1 (`EncodeGBuffer` in
  `common`). That value is the `cloth` output. A shader that selects cloth
  or another model for each pixel (the cloth layers of `LayerBlend_V2`) has
  the same selection for `cloth`: that channel on cloth pixels, 0 on the
  others, where the channel holds another value (the self shadow of the
  sun).
- **Clear coat amount.** `MaterialAttribs_WriteGBuffer` in `fragLib` writes
  lighting model `LIGHTINGMODEL_CLEARCOAT` when the clear coat amount is
  above 0. The shaders write it as 5: the only number that they write and
  that no other model name explains. The reflectance of model 5 is a
  colour (`DecodeGBufferReflectance` reads a colour up to clear coat). `EncodeGBuffer` writes the amount to the fourth channel
  of target 1, as the cloth amount. That value is the `coat` output, with
  the same selection for each pixel as `cloth` (the layers of `HardSurface`,
  `Layer` and `LayerBlend_V2` select clear coat, cloth or metal). The binding
  tables of these families and of `Organic` map model 5 to `clear_coat`.
- **Transmittance lighting.** `Illum` with `%TRANSMITTANCE_LIGHTING`
  writes lighting model 11 (`LIGHTINGMODEL_TRANSMITTANCE` in `layerLib`), or
  metal where `MatSpecColor.x > 0.25`. For model 11 the G-buffer holds a
  grey reflectance and the transmittance colour
  (`TransmittanceColor * sssMap.r`, YCC in `bufferB.w`, `bufferC.z`,
  `bufferC.w`; `EncodeGBuffer` in `common`). That colour is the output
  `translucency`, 0 on the metal pixels. The binding table gives model 11 the
  lighting type `standard`: the front is a standard surface, and the material
  adds the light from behind (`translucent.rs` in `starbreaker-nodes`). The
  deferred pass (`TiledDeferredShadingCS`) adds `translucency * irradiance(-N)`
  of the environment, and of a lamp or the sun
  `translucency * t * (1 - (1 - t)^4)` with `t = saturate(dot(-N, L) + 0.2)`, to
  the diffuse light, and multiplies the sum by
  `albedo * (1 - luma(reflectance))`. `Organic` with `%TRANSMITTANCE_LIGHTING` writes model 11,
  or model 8 (`LIGHTINGMODEL_TERRAIN`, subsurface scattering 1) where
  `UseSSS`; the G-buffer of both holds a grey reflectance, and its table
  gives both `standard` (WOR-1128), so the graph does not draw what the
  lighting pass does for model 8 either (its subsurface scattering). Since
  the LIVE build of 19 Dec 2026 that branch writes model 13
  (`LIGHTINGMODEL_SNOW`) instead of 8; `EncodeGBuffer` packs model 13 as
  model 8, and the table gives it `standard` too (WOR-2651). `Vegetation` writes model 11, model 0
  where the iridescence mask is above its threshold, model 6
  (`LIGHTINGMODEL_GRASS`, `%USE_KAJIYA_KAY`) and, as every G-buffer pass,
  metal (3) where the reflectance is above 0.25
  (`MaterialAttribs_WriteGBuffer` in `fragLib`); its table gives all
  four `standard` (WOR-1130). For model 6 the deferred pass reads no
  transmittance: no light goes through the blade. It makes the reflectance
  from the albedo, a fifth of the way to its largest channel
  (`GetApproxVegSpec` in `common`), by the share in `bufferB.w`, which
  `Vegetation` sets to 1; the decode does the same. Where a shader
  selects the model for each pixel, the decode of each model sees only its
  own branch of the selection (`Graph::assume`), so the reflectance of
  metal does not read `sssMap`.
  The SSS mask `sssMap` (`$SecondaryMap`) is in `TexSlot17`: the spruce
  billboards of `Objects/planet/flora/tree/spruce_01` have their `_sss`
  file there. With `%LUT_TINTING` the mask selects the tint row, so the
  albedo reads it. A material with an empty `TexSlot17` gets the mask 1
  (white, as the other empty slots; assumed): the transmittance covers the
  whole surface, and the tint row is `TransmittanceGradientIndex`.
- **LUT tint.** `Illum` with `%LUT_TINTING` tints the albedo
  (`OverlayBlendApprox`) with one texel of `TintColorMap`:
  `TintColorMap.Load(int3(indexLUT, row, 0))`. The shader names the file
  (`Texture = Textures/planets/flora/gradient_objects.tif`, point filter),
  and the material has no slot for it, so the table gives it as an engine
  texture (`Data/Textures/planets/flora/gradient_objects.dds`, 256 by 256,
  sRGB, so each index from 0 to 255 is inside). The column
  `indexLUT` is `max(word & 0xff, 1)` of the instance word
  `wearFrostDamageInterference`. For the plants of a planet the game puts the
  number of the object there (`matInfo.w` of the massive instance): it is
  `max(1, seed & 255)`, where `seed` is the one that turns and sizes the object
  (WOR-4780). So the byte is the value `object_number` of the object (rule
  `field` in `object_values`), also in integer logic. An object without
  the number has 0 and gets the column 1, the first colour variation. The same
  byte as a float is the wear: that stays the input `Instance Wear`. The
  row is `GradientIndex`, or `TransmittanceGradientIndex` where the SSS mask
  is above 0.5. The hand-made shader has no LUT tint.
- **The season of a plant.** For a plant of a planet the game draws
  `Vegetation` with `%_RT_MASSIVE_INSTANCING_ATTR` (`placed_build` of the
  table). Its vertex shader makes the season and the health of the plant
  (`GetHealthAndSeason`) from the season at the camera, two parameters of the
  material and two words of the instance: `matInfo.y` has the offset in bits 8
  to 16 and the health in bits 16 to 24, and the low half of `matInfo.w` is the
  number of the object. These words are values of the object (`read` of the
  rule `field`: `unorm` or `half`). A pixel input that the vertex shader makes
  from those bits, and from no mesh value, stays that calculation
  (`vertex::Component::OfObject`), and the variant does it in place of the
  input. The build for one object has health 1 and no colours of a dying plant,
  so it cannot take the values. The defaults of the values give its picture.
  A material with `%DEBUG_SEASON` has one season and one health for all its
  plants (`DebugSeason`, `DebugHealth`), and the values change nothing.
  The tilt of a plant that follows the ground (`%CONFORM_TO_TERRAIN` with
  `%USE_KAJIYA_KAY`) is 0 here: the export writes the mesh at rest. A
  material whose flags have no such build in the cache keeps the build for one
  object (WOR-4833).
- **Texel fetch.** A texel fetch at level 0 of an image of known size (an
  engine texture: one image for all materials) is a read at the centre of
  the texel, `(2i + 1) / (2 * size)`, where a filter gives the texel alone
  (`reads.rs`). The integer position becomes a float: a selection of two
  integers is a selection of the floats, and a material float made an
  integer (`F2U`) is `floor(max(x, 0))`. A position outside the image
  repeats; the engine's fetch gives no defined value there. The tidy pass
  refuses each other fetch, and the proof (`tidy::check`) refuses a graph
  with a fetch.
- **Vertex entry point.** The game pairs the pixel entry point of the
  G-buffer pass with one vertex entry point in a technique of the shader
  file (`technique ZPass`: `ZPassVS` with `ZPassPS`). The cache names do not
  say it. The table field `vertex_entry` names it: only its shaders give the
  pixel inputs. With no `vertex_entry`, each vertex entry point of the family
  whose outputs fit can feed the pixel shader, and they must all agree.
  The vertex shader of a material has the flags of the material that its
  source tests. A source can test a flag only for another flag (the
  `Organic` vertex shader tests `HEIGHT_BLEND` only with
  `DISPLACEMENT_MAPPING`), so its flags are a largest set of the material's
  flags that a vertex shader of the entry point has.
  `MeshDecal` names `MeshDecalZPassVS` (`technique DecalZPass`); before, the
  forward `MeshDecalVS` fed its G-buffer pixel shader too, and the two
  disagreed on `TEXCOORD0.w` (WOR-956).
- **Twin pixel shaders.** The cache names a pixel shader with each runtime
  flag of the draw, also a flag that its code does not test. When no vertex
  shader of the pixel shader's runtime flags gives its inputs, those of a
  twin do: a pixel shader of the same entry point and generation flags with
  the same SPIR-V, or, if the cache does not have that one, runtime flags
  whose pixel shader is the same SPIR-V for each other set of generation
  flags that has both (at least one). `HumanSkin_V2` has one pixel program
  for `_RT_SKELETON_SSD` and for `_RT_SKINNING_COMPUTE`; the vertex shader
  of the first reads the bones (`BLENDWEIGHT`, `BLENDINDICES`), which the
  probe cannot, and for some flags the cache has only the first pixel
  shader (WOR-956).
- **Massive instances.** For some flags the cache has only the pixel shader
  of a massive instance (`%_RT_MASSIVE_INSTANCING_ATTR`). Its vertex shader
  places the vertex with a rotation and a position-scale, not a matrix
  (`transform_quatts_pos` in the shader include `QuatCommon`: rotate by
  `quatWorld`, scale by `posWorld.w`, add `posWorld.xyz`). The probe takes
  the instance as not moved: the `w` of `quatWorld`, `quatWorldPrev` and
  `posWorld` is 1, as a matrix row is the identity row. Before, the scale
  was 0 and the probe found no position (WOR-973, `SELECT_VERSION` 7).
- **Compute-skinned vertex.** A vertex shader with `_RT_SKINNING_COMPUTE`
  reads the vertex that compute skinning wrote: `ComputeSkinningInputBuffer`
  with `pos` and `packedQTangent` (`PackHalf4` of the tangent-frame
  quaternion, `x << 16 | y`; the sign of `w` is the handedness; decoded by
  `QTangentToTangentFrame` in `CIGMathLib`). The probe of the vertex stage
  fills it with the probe vertex in its bind pose: Blender deforms the mesh
  with the armature, as the game does before this stage
  (`starbreaker_shadergraph::vertex`, WOR-956).
- **Domain entry point.** A technique with tessellation (`Organic`) has a
  hull and a domain shader between the vertex and the pixel shader. The
  game uses it for a pixel shader with the runtime flag
  `_RT_TESSELLATION`; each domain shader has that flag. The table field
  `domain_entry` names the domain entry point. When a domain shader of the
  material's flags links to the pixel shader, the pixel inputs are those of
  the domain shader, fed by the vertex shader (`starbreaker_shadergraph::
  domain`): the probe of the vertex stage runs through the domain shader at
  a corner of the patch, where a mix of the three control points is the
  vertex value. The hull shader is taken to pass each control point through
  (the source of `OrganicHS` is `return inputPatch[uCPID];`). The domain
  shader writes the screen position where the vertex shader of the hull
  link writes the position, so the vertex shader alone gives wrong inputs
  there.
- **Uniforms of the vertex probe.** The probe of the vertex stage gives a
  uniform whose name ends in `Scale` and a diagonal cell of a matrix the
  value 1. The rotation and scale members of a massive instance described
  above are 1 too; each other uniform is 0
  (`starbreaker_shadergraph::vertex`). Selection version 8 keeps these
  identity values and the material assumptions in the same cache entry. A
  name that the probe values give a pixel input (a mesh value, a view
  value, a screen axis, a constant) holds only for those values. So the
  layout keeps, for each such input, the uniforms that it reads and their
  probe values. For each material, the binding compares them with the
  value that the binding table gives each uniform. Where one differs, the
  export probes the vertex shaders again with the material's own values
  and binds the input as they then give it (WOR-975): the alpha reference
  or a wind value of a material that the vertex shader passes on is then
  the material's constant, not 0. If the input then has no binding (its
  value is made from the position and the view), a graph that reads it is
  refused, with the uniform and its value in the reason. A uniform that the
  binding table gives no value keeps the probe's value: the view and the
  object are not moved and the time is 0. Texture matrices now have explicit
  slot rules (WOR-987, above), so they no longer inherit the probe's identity.
  Vertex deform (`_Wave*`) still uses the probe's default where no rule exists.
  Recounted on LIVE, 5 Dec 2026, against target `981e95a25`: `Illum`
  has 63,585 graphs (before: 63,845); the other 16 families are unchanged.
  This is the graph-availability census, not the add-on import-decision
  inventory in `docs/retirement/`. That dated inventory still needs its
  separate `--inventory` recount before its aggregate totals are updated.
- **Vertex stage of a grid of pictures.** The vertex shader of a table with the
  rule `pictures` reads no position of the mesh. It makes each corner from the
  number of the vertex. The probe runs it for its links and constants
  (`Probed::of_pictures`). A pixel input that comes from the number of the vertex
  gets its value from the table (`{"picture": ...}`), and a graph that reads one with
  no rule is refused.
- **Families with no flag file.** `Layer` has no flag file, and its cached
  shaders have no generation flag. Each `Layer` material then has the
  shader with no flag.
- **Size of a texture with no file.** An `absent` rule supplies channels,
  not dimensions. A shader dimension query keeps its refusal until the
  actual engine-bound image is proved. A constant sample does not prove
  the image's aspect ratio. An unsupported virtual input, and a file that
  is in the game data but has no exported image, cannot use an absent-slot
  value (WOR-1049); they stay refused.
- **A named file that is not in the game data is an empty slot
  (WOR-2311).** The engine never loads a texture file that `Data.p4k` does
  not have, and draws the slot as if it named no file (in game the
  ParaMed Refill glass has no cracks). The exporter does the same: the
  slot's engine default first (below), else the table's `absent`
  channels. As above, `absent` gives channels, not dimensions, so a size
  query on that slot is still refused. This replaces the earlier rule
  that a named missing file is missing data.
- **Failed HardSurface layer texture loads (WOR-2840, WOR-2753).** A loaded
  layer with an authored 2-D texture absent from the archive keeps a texture
  average of 1.0 in the packed layer words. A shader read of that slot uses
  the archive's `ReplaceMeRelease.dds` with the sRGB encoding from its own
  header. Gloss reads the replacement's alpha. A slot with no texture name
  follows the empty-slot rule.
- **Empty slots read the engine default (WOR-1109).** When a material has no
  entry for a texture, the exporter reads the engine's default texture from
  `Data.p4k`: its one texel value as the shader samples it, and its real
  size for `size()`. This replaces a table's `absent` value; it is not
  reported as assumed. The `TexUsage` of the shader's texture declaration
  picks the default (`binding::declaration_default`), by Star Engine's own
  switch, read from the game executable and held whole in
  `binding::USAGE_DEFAULTS` (WOR-1240, WOR-1287): `Normal` takes `White_ddn`,
  `Height` `flatHeight_displ`, `Blend` `Grey`, `Stencil` `BlackAlpha`,
  `EdgeWear` `Stencil/EdgeWear_mask`, `Iridescence` `thinfilm`, `Detail`
  `GreyAlpha`, `Overlay` `Grey_SRGB`, `HAL` `hal`, `Env` `gray_cm`, `3D`
  `white_3D`, and every other use (`Albedo`, `Specular`, `Gloss`, `Mask`,
  `Other`, a name the engine does not know, or no `TexUsage`, WOR-1239)
  `White`. The name of the engine slot does not count. Until WOR-4784 the
  slots that the public CryEngine names (`$Diffuse`, `$Height`, `$Detail`)
  had the defaults of the Lumberyard source, such as the grey
  `ReplaceMeRelease` for `$Diffuse`; a capture of the running game shows the
  switch there too (WOR-3877).
- **An entry with no usable file.** An entry whose file is empty or not in the
  game data reads the same default, except in `$Diffuse`: that slot reads
  `ReplaceMeRelease` (`binding::failed_load_default`). A capture shows this
  for a layer of `Organic` (WOR-4759); for a material slot it is not proven.
- **Defaults that are not one value.** A default that is a 2-D image
  (`EdgeWear_mask`, `thinfilm`) is bound as that engine texture. A cube map
  with one value on all its faces and mips (`gray_cm`) is that constant,
  because no direction changes the read (WOR-2577). Another cube map has no
  2-D image to bind: the slot keeps the table's `absent` value, or refuses
  with "the engine default … of `$…` is a cube map with more than one value".
  A default file that does not read refuses the same way.
- **Blended decals.** A compiled shader with the runtime flag of the table's
  `alpha_blend_flag`, or a material with the generation flag of the table's
  `decal_flag` (a technique that always blends: Eye
  `%EYE_CARUNCLE_BLEND_OVERLAY`), blends the surface onto the surface below
  (`SetGBufferBlending` in `common`). The fourth channel of each target is
  then an opacity, not the lighting model, the self shadow or the red chroma
  of the reflectance. The graph has:
  - `alpha`: the opacity of the colour (the opacity times the material's
    `DecalDiffuseOpacity`). Blender draws the decal as one surface with one
    alpha. The game blends the normal and the reflectance with the opacity,
    so where `DecalDiffuseOpacity` is below 1 they show less in Blender than
    in the game. The hand-made shader does the same. A relief decal that the
    add-on multiplies over the surface below (`decal_rules.rs`; the
    exporter's `relief_decal.rs` has the same rules) has the opacity of its
    normal instead, without `DecalDiffuseOpacity`: many hull decals with
    vents and panel lines have 0 there and showed nothing (WOR-3465). If the reflectance has
    another opacity than the normal, the material has no graph.
  - `reflectance`: the value before the encode, proven on the luma and the
    blue chroma. The engine keeps the red chroma of the surface below; the
    graph has the decal's own. A constant reflectance folds to a constant
    luma and blue chroma with no root left: the graph has the grey of that
    luma if its blue chroma fits (a `MeshDecal` with a stencil only keeps the
    reflectance (1, 1, 1) of `LayerAttribs_Default`; `EncodeColorYCC` stores
    its blue chroma a little above the zero point, as its blue weights add
    up to 0.0001). With no proven form the material has no graph.
  - `lighting_type`: the type of lighting model 0. The decal writes no
    lighting model; the engine lights it with the model of the surface below.
- **Texture reads.** Before the tidy pass, one pass on the scalar graph
  (`reads.rs`) makes each read a plain 2-D read of the exported image. It
  does the next three items.
- **Channels.** A channel of the shader's texture can be another channel of
  the image: the gloss of a normal map is the alpha of the normal map image.
- **Clamp samplers.** For a read with a sampler that does not repeat, the
  graph keeps the coordinate inside the image: by half a pixel for an engine
  texture, and in 0 to 1 for a material texture (the images of one variant
  differ in size). This is for each read, not for each texture.
- **3-D textures.** The image is an atlas of the slices. The graph reads the
  two nearest slices and mixes them.
- **Cube maps (WOR-4623).** A cube map in the material's own slot that the
  shader reads by a direction (the room pictures `RoomMap1` to `RoomMap4` of
  `HardSurface` `%INTERIOR_MAPPING`) is an EXR image of its six faces, one
  below the other: +X, -X, +Y, -Y, +Z, -Z. The graph finds the face and the
  point in it from the direction, and makes one 2-D read, half a pixel inside
  the face. The game filters across the edge of a face; the graph does not.
  Only BC6H cube maps, which is every room picture in the game. Another format
  keeps the refusal "texture with 3 coordinates".
- **Point samplers (WOR-4623).** Blender filters each image. For an image that
  only the samplers in `point_samplers` of the binding table read (`RoomLayoutMap`
  of `HardSurface`: two bits for each size of a room, one texel for each cell of
  the window), the graph reads the centre of the texel. An 8-bit linear channel
  is rounded back to the stored number, plus 1/64 of a step: `n / 255 * 255`
  can be just below `n` on a GPU, and the shader takes the floor of it. The
  image is exported at full size
  whatever mip the export asks for, and its size is in the graph.
- **Image arrays.** The `LayerBlend_V2` shader reads the images of its layers
  from three image arrays (diffuse, normal, gloss) that the game makes at
  run time, at an index from a packed word of the material
  (`baseTexIDs`, `wearTexIDs`). Blender has no image array. The game data
  does not give the indices, so the exporter chooses them: each byte of the
  word is the index of the layer in `layer_names` (`texture_ids`). These
  fields are constants, also where the shader only converts them to a float
  (`Binding::structural`). The read of element `k` is then a 2-D read of
  the image of layer `k` (`texture_arrays`, for example
  `BaseLayer1_Diffuse`), and that image has the same slot rules as a layer
  texture of `HardSurface`.
- **Missing layers.** A `LayerBlend_V2` material can have fewer layers than
  the shader reads (for example only `BaseLayer1`, only a wear layer, or no
  layer). A layer entry with `Path=""` has no layer material, and the
  export reads it as no layer. The rule is the engine's, read statically
  from the LIVE `StarCitizen.exe` of 2026-11-25 (WOR-1421; it replaced the
  assumed copy rules of WOR-923):
  - The layer packer finds `BaseLayer1` to `BaseLayer4` by the CRC of the
    name in the material's layers. A base layer that is not there is packed
    from an empty layer entry (`TintColor`, `WearTint`, `GlossMult`,
    `UVTiling`, `WearGloss`, `HeightScale` 1, `HeightBias` 0, `PaletteTint`
    0) over the engine's default layer parameters (diffuse 1, specular 0,
    wear diffuse 1, wear specular 0, gloss 0, wear gloss 0, falloff 1, SSS
    0, detail diffuse, bump and gloss 0.5, tilings 1, shading model 0, tint
    mode 0, no texture). The table holds these as `default_layer` (sources
    with the names of the `layer_words` factors); a `missing_layers` rule
    with no `copy` uses it. The layer keeps the weight that `BlendMap`
    gives it: the engine does not change the blend map.
  - A layer with no texture gets the image index 0 (`CTextureLibrary` finds
    no texture), as an empty slot of a layer that is there. The graph gives
    a default layer its own images, each the `absent` value of its
    `layer_textures` slot.
  - A wear layer whose entry has no `Path` and no `Submtl` (or no entry) is
    a copy of the packed base layer of its index, words and image indices
    (`copy` of `WearLayerN` is `BaseLayerN`).
  - The report names a missing layer only when its rule is assumed (note
    `assumed`); the `LayerBlend_V2` and `HardSurface` rules are the
    engine's (note `engine`).
  - Not modelled: a base entry with `Path=""` but authored attributes (the
    engine applies its `TintColor`, `GlossMult` and so on over the default
    parameters; the export drops the entry, so the graph uses the empty
    entry's values), and a layer whose file is not in the game data (the
    packer takes the default parameters whenever the entry has no loaded
    material, so this is probably the same; not checked: the graph keeps
    the cause `layer_file`).
  `HardSurface` has its own engine rule, read statically from the LIVE
  `StarCitizen.exe` 5.0.205.33738 of 2026-12-18 (WOR-2705):
  `SRenderShaderResources::MT_UpdateConstants` zeroes each layer slot of
  the material block (`Primary`, `Wear`, `Secondary`), packs it only when
  the material has a layer of that name (by CRC), and stores it either
  way. A missing layer therefore has 8 zero words: not the `LayerBlend_V2`
  default layer, not a copy. The table holds this as a `default_layer`
  whose sources are all 0, with a `missing_layers` rule (no `copy`) for
  each slot. Its images are the `absent` values of `layer_textures`, as
  for any default layer; the image rule of this family was not read.
  A `HardSurface` layer that names a file absent from the archive is not a
  missing layer (WOR-2759, same build, read statically, no captured draw).
  The engine keeps the layer: its own attributes (`TintColor`, `GlossMult`,
  `UVTiling` and so on) apply over a constant default block (diffuse 1,
  specular 0, gloss 0, falloff 1, detail 0.5, tilings 1), and each texture
  slot takes the renderer's default image. The table holds this as
  `missing_layer_file`. Where such a layer shows, it is matte in its tint.
  The report names the authored file (`missing_layer_files`). A layer file
  that is there and does not read stays a refusal.
  `Organic` has the same rule, also for an entry with `Path=""` (`no_path`,
  WOR-4759): a captured frame has the 8 words of two such entries, and they
  are the default block under the attributes of the entry. Their `Diffuse`
  image is `ReplaceMeRelease.dds`, not `White`. For an `Organic` layer with no
  entry at all there is no rule: no captured draw has one, and the decision is
  with the owner ([WOR-924](/WOR/issues/WOR-924)). For the other families the
  export reads an entry with `Path=""` as no layer.
- **Spec map average (WOR-2136).** When a layer material has a `TexSlot6`
  spec map, the engine bakes the average brightness in that file's
  CryEngine DDS header (`fAvgBrightness`, `reserved1[2]`, valid with the
  `CRYF` marker) into the packed layer words: `Spec = Specular × avg` and
  `WearSpec = WearSpecularColor × avg`. A layer with no `TexSlot6` file
  keeps the constant alone. Proven by the Gladius hull capture of WOR-2129
  (wear layer: avg 0.0293, packed 0x2C; primary layer with no spec map:
  0x32 from `Specular` 0.0382). The factor is `texture_average.TexSlot<N>`,
  allowed only in a layer word. `HardSurface` and `LayerBlend_V2` share the
  CPU packer, so both have it; `Organic` has the same words and has it too,
  not proven by a capture. A slot that names a file whose average is not
  known (virtual input, file not in the game data, no `CRYF` header) refuses
  the word; it does not fall back to 1.
- **Metal tint of a layer (WOR-2860).** The CPU packer (`0x14066bc90`, LIVE
  5.0.205.33738, read statically) multiplies `Spec` by the layer's
  `TintColor`, and `WearSpec` by its `WearTint`, when the `TintMode` of the
  layer material is 0 or 2. With `ShadingModel` 4 the factor is the full
  tint. With each other model it is the tint over its largest channel, and
  only if the largest channel of the specular constant (before the spec map
  average) is above 0.25 and the tint is not black. The table field is
  `metal_tint` (`specular`, `tint`). `HardSurface` and `Organic` layers reach
  the packer from the `PER_MATERIAL` layer slots (`0x140c3b68f`), and
  `LayerBlend_V2` base and wear layers from `0x140c4377c` and `0x140c438a5`.
  A scan of the executable for direct calls found only these call sites, so
  these three tables have the rule. The scan does not see indirect calls.
  A layer with no tint value refuses the word only if the tint can change it.
- **Diffuse tint of a layer (WOR-2877).** The same packer (`0x14066bd09`)
  multiplies `Diff` by the layer's `TintColor`, and `WearDiff` by its
  `WearTint`, only when the `TintMode` of the layer material is 0 or 1. With
  each other mode the factor is 1. Mode 2 is "Specular only", so this agrees
  with bit 2 of the palette word. The table field is `diffuse_tint`, in the
  same three tables. A layer with a tint that is not 1 and no `TintMode`
  refuses the word.
- **Detail tiling of a layer (WOR-2861).** The same packer (`0x14066c04c`,
  `0x14066c051`) packs `DetailTiling` as `LayerTiling × UVTiling ×
  DetailTiling`, so the same three tables have the rule. The shaders do not
  multiply it again: `HardSurface` and `Organic` give
  `LayerAttribs_ReadDetail` the UV before the layer tiling. `LayerBlend_V2`
  packs the word too, but its shader does not read the detail half.
- **Linked glow (WOR-1397).** `LayerBlend_V2` adds the instance glow
  (`Instance Glow`, the live vector input of WOR-1381) only when bit 0
  (`MISC_FLAG_LINKED_GLOW`) of `pomDispl_miscFlags` / `iridStrength_miscFlags`
  is set, and multiplies it by the low half of `mtlGlow_glowFactor`, not by
  `GetPerInstanceGlowFactor()`. A field factor `mtl_flags.0x<mask>` is 1 when
  the material's authored `MtlFlags` has a bit of the mask; the flag is
  `mtl_flags.0x8000`. That bit is the game editor's
  `MATERIAL_PROPERTY_LINKED_GLOW` (WOR-1471; every `*_Linked` /
  `*_Unlinked` submaterial pair differs only by it), and the engine's CPU
  tests the same bit in `SRenderShaderResources::MT_UpdateConstants`
  (WOR-1466). The glow factor is the material value `$GlowFactor`
  (`material.$GlowFactor`): the engine's LayerBlend_V2 packer stores there the
  value that `GetPerInstanceGlowFactor()` reads in the other families (WOR-1466;
  `docs/engine-light-ambient-exposure-rule.md`): 0 without the flag, 1 with
  it, 2 with it and a `TexSlot1` texture. A `mtl_flags.` or `virtual.`
  factor is for a word of the material itself; a layer word with one is
  refused when the table loads. The
  flag is a constant of the graph, so a linked and an unlinked material have
  different variants; `Instance Glow` is a name that is already valid, so the
  version stays.
- **Members with two values.** A member of the `LayerBlend_V2` material
  block with two names holds two values, for example
  `pomBias_pomDispl` (5.0.0) and `pomDispl_miscFlags` (4.10). The first
  name is in the high bits. The proof is in the 4.10 shader: its parallax
  reads the height bias and the depth only, and it reads bits 16 to 31 of
  `pomBias_pomSelfShadow` only. The layer words follow the same order
  (`DiffRGB_DetailDiff` has red in bits 24 to 31). The table has a field
  rule for each value (`material_words`). In 4.10 three of these members
  are declared as floats, and the shader converts them to an integer word
  (`uint(x)`, not a bit cast). The exporter takes such a member as its word
  (`Binding::packed_float`): it assumes that the game stores the word as a
  float number. In 5.0.0 the same members are integers. A float read of
  such a member that is not converted to an integer has a value only if
  the word is at most 2^24 (a float is exact up to there); above, it has no
  value and the material no graph (WOR-961).
- **Refused.** The exporter writes no graph when the shader needs something
  that has no node: an integer operation on an input, a base 2 logarithm, a
  screen derivative that is not for a texture read (when the table has no
  `screen_derivative` and no `mesh_steps` for it), a texel fetch that is not of a `dither_textures`
  texture or of an image of known size at level 0.
- **Proof.** The exporter computes each new graph file and its scalar graph
  on 40 pseudo-random inputs (`tidy::check`). If one value differs by more
  than 0.001 (relative), it writes no file and the material has no graph.
  A trial where the two sides differ is set aside when a value is not
  finite or a `SmoothStep` has edges outside the SPIR-V domain
  (`edge0 >= edge1`); the next seed takes its place. All 40 trials must be
  compared: no mismatch is not enough. The report has the result for each file. Pixel inputs that the vertex
  shader fills with one value (one input of the graph, for example the
  depth written two times) get one pseudo-random value on both sides.
- **Translated share.** The submaterials of each family that get a graph
  on the export path (`shader_variants --families`, all material files of
  the p4k; LIVE data of 4 Dec 2026). The census counts only the result of
  the export: it binds the texture slots, checks the surface and proves the
  tidy graph. The census before 4 Dec 2026 checked the G-buffer surface
  without the texture slots. Its shares are not comparable: some are
  higher (for example `Layer` 2084 of 2223), some are lower (for example
  `MeshDecal` 265, against 5887 in the first census of 4 Dec 2026; also
  `Illum` and `HardSurface`).

  | Family | Graph | Share | Most frequent reasons of the others |
  |---|---|---|---|
  | `Cloth` | 101 of 101 | 100 % | None. Recounted after the texture slot rules (WOR-891) |
  | `DisplayScreen` | 2256 of 2686 | 84.0 % | See below |
  | `Eye` | 316 of 319 | 99.1 % | A blended caruncle overlay: lighting model 0 has no lighting type (2; translated since 9 Dec 2026, see below); no `DiffuseTex` file for an eyeball (1). The wet and AO overlays draw `EyePS` (WOR-944) |
  | `GlassPBR` | 8057 of 8391 | 96.0 % | See below |
  | `HairPBR` | 3620 of 3770 | 96.0 % | No opacity file (133); no `ColorMap` file for a cap (8); no vertex shader of a static mesh links (6); instance values (2); no `HairIDMap` file (1). The caps draw `HairPS` (WOR-944). The 78 with no compiled `HairPS` had two hair type flags; the source keeps one ([Engine flags](#engine-flags), WOR-952) |
  | `HardSurface` | 23532 of 24584 | 95.7 % | See below. Recounted after the clear coat (WOR-934) |
  | `Hologram` | 327 of 328 | 99.7 % | A texture file that is not in the game data (1) |
  | `HologramCIG` | 281 of 294 | 95.6 % | A texture file that is not in the game data (12) |
  | `HolographicProjection` | 0 of 39 | 0 % | The volume pixel shader `HolographicProjectionPS` reads `RTTTexture`, the render target of the holographic volume that the engine draws at run time; the particle pass reads it before the pixel stage, to place each particle (`CalculateParticlePosition`), and `HolographicProjection2DPS` does not (34, shared missing-data graph, cause `runtime_value`); `%PARTICLE_PROJECTION` has a geometry shader (5, cause `per_vertex_value`). LIVE, 9 Dec 2026 (WOR-1125) |
  | `Shield` | 0 of 3 | 0 % | `ShieldDS` displaces each vertex in a loop whose trip count depends on the vertex and the time (3, shared missing-data graph, cause `per_vertex_value`). LIVE, 9 Dec 2026 (WOR-1133) |
  | `Shield_FromConcept2` | 0 of 3 | 0 % | The shader cache has no shader of the family (3, cause `shader_variant`). LIVE, 9 Dec 2026 (WOR-1133) |
  | `Shield_Holo` | 0 of 5 | 0 % | The vertex shaders read `TEXCOORD1..3`, which no mesh file has (5, cause `per_vertex_value`). LIVE, 9 Dec 2026 (WOR-1133) |
  | `Shield_UVWVolume` | 0 of 2 | 0 % | The shader cache has no shader of the family (2, cause `shader_variant`). LIVE, 9 Dec 2026 (WOR-1133) |
  | `AuxMesh` | 0 of 1 | 0 % | `AuxMeshPS` multiplies by the frame's eye adaptation, `ExposureState` (1, shared missing-data graph, cause `runtime_value`). LIVE, 9 Dec 2026 (WOR-1135) |
  | `CharCustomizerHighlighting` | 1 of 2 | 50 % | The rim light scales the UV by `UVTiling`/`UVOffset` before the texture matrix; the affine UV proof takes only matrix cells (1, cause `per_vertex_value`). LIVE, 9 Dec 2026 (WOR-1135) |
  | `JumpPointTunnel` | 0 of 3 | 0 % | `JumpPointTunnelPS` reads the atmosphere's scattering at the point, `ScatteringQueryResults` (3, cause `runtime_value`). The vertex shaders have the bit of `%PN_TESSELLATION`, which the source defines and the empty flag file has no bit for. LIVE, 9 Dec 2026 (WOR-1135) |
  | `Lensoptics.Enable` | 0 of 1 | 0 % | The shader cache has no shader of the family (1, cause `shader_variant`). LIVE, 9 Dec 2026 (WOR-1135) |
  | `Lightning` | 0 of 5 | 0 % | `LightningVS` reads the out-scattering from the run-time buffer `ScatteringQueryResults` (5, cause `per_vertex_value`). LIVE, 9 Dec 2026 (WOR-1135) |
  | `QuantumDriveInternal` | 0 of 1 | 0 % | `MainPS` blurs a picture of the frame along the streak direction that the engine sets each frame, `PER_BATCH.vBlurDirectionCS` (1, cause `runtime_value`). LIVE, 9 Dec 2026 (WOR-1135) |
  | `SDFImpactGlow` | 0 of 8 | 0 % | `SDFImpactGlowPS` loops over the particle emitter's SDF fields, `PerEmitterConstBuffer.g_sdfNodeCount` (8, cause `runtime_value`). LIVE, 9 Dec 2026 (WOR-1135) |
  | `HumanSkin_V2` | 630 of 649 | 97.1 % | Texture files (19). The 81 body materials with no linked vertex shader have one since WOR-956 ([twin pixel shaders](#the-exporters-writer), compute-skinned vertex) |
  | `Illum` | 63585 of 67117 | 94.7 % | The material's uniform values refuse 260 graphs that the default vertex probe kept; see "Uniforms of the vertex probe" above. Recounted on LIVE, 5 Dec 2026 (WOR-988), against `981e95a25` (63845 before these uniform checks). The other 16 families are unchanged |
  | `Layer` | 2138 of 2241 | 95.4 % | See below. Recounted after the clear coat (WOR-934) |
  | `LayerBlend_V2` | 46821 of 47440 | 98.7 % | See below. Recounted after the [engine flags](#engine-flags) (WOR-952) |
  | `MeshDecal` | 6646 of 7138 | 93.1 % | The reflectance of a blended decal has no known form (200); a palette decal word with no value (172); texture slots with no file (106); the massive-instance word `matInfo.x` of the pixel shader with `_RT_MASSIVE_INSTANCING_ATTR` (12; before WOR-956 the vertex shaders disagreed on `TEXCOORD0.w`; since WOR-973 11 have a graph, see "Run-time inputs"). Recounted after the rule for `RenderToTextureSizeParams[0]` (WOR-894) |
  | `Monitor` | 1474 of 1484 | 99.3 % | See below |
  | `Organic` | 520 of 2434 | 21.4 % | See below. LIVE, 9 Dec 2026 (WOR-1128) |
  | `Vegetation` | 172 of 319 | 53.9 % | All others get the shared missing-data graph: wind bending and `%TERRAIN_BLENDING` (102 before WOR-1335, `per_vertex_value`; its last vertex probe `Fallback::Textured` lets a material translate when its graph does not read the planet value, and 21 do: 236 graph, 81 `per_vertex_value`, 0 refused, LIVE, 10 Dec 2026. A vertex shader that the translator does not support yet, `VegetationZPassVS` with a dynamic index, is not taken by that probe and keeps `per_vertex_value`); an empty engine slot, `$TexSlot1` `AlbedoLUT` or `$TexSlot3` ColourIndex (43, `engine_slot`; since WOR-1239 they take `White`, the default of a declaration with no `TexUsage`, and 40 translate, 3 stop on an empty `$TexSlot5` DetailMap); texture files (2). The season at the camera, `g_PlanetData.y`, that the albedo reads without `%DISABLE_SEASON`, is the `view` input `season` (`view_fields` of the table): its 89 rows were `runtime_value` (WOR-1130) and are now 41 graph, 43 `engine_slot`, 5 `per_vertex_value`. LIVE, 9 Dec 2026 (WOR-1269) |
  | `UIMesh` | 238 of 600 | 39.7 % | `InterferenceAmount` with no value (158); no interference image (80); exposure (40); instance values (55) |
  | `UIPlane` | 1010 of 1015 | 99.5 % | `%RTT_COMPOSITE` lens composites with no pixel shader of the pass (3, `shader_variant`); a texture file (1); `rtt_area_map_material` refused, its `$RenderToTexture` size is set at run time (1). LIVE, 9 Dec 2026 (WOR-1239) |

- **`HardSurface` materials with no graph** (1052 of 24584 in the LIVE data
  of 4 Dec 2026, after the clear coat of WOR-934; before it 1685). The
  add-on's hand-made shader stays for these, and the report of the export
  names each one:
  - A material that does not have a layer that its shader reads, or whose
    layer file is not in the game data (466, "input without a value" for a
    word of `Primary`, `Secondary` or `Wear`; WOR-923): no `Wear` layer
    (152), no layer at all (133), a layer file that the p4k does not have
    (about 128), the flag `SECONDARY_LAYER` with no secondary layer (15). The
    game data does not say what the layer block holds then. The hand-made
    shader takes its layers by position and gives no value for a missing
    layer, so a rule as for `LayerBlend_V2` is the owner's decision
    ([WOR-924](/WOR/issues/WOR-924)).
  - Flag `TERRAIN_BLENDING` (454 before WOR-1335, "no vertex shader of a
    static mesh links to the pixel shader"). The vertex shader reads the
    ground colour of the planet from planet textures (some with a gather
    instruction). An export has no planet, so it has no value for that
    colour. Since WOR-1335 a last vertex probe (`Fallback::Textured`)
    takes such a vertex shader: each output it reads from a texture
    (sample or gather) becomes a `Component::VertexTexture` input, which
    no binding gives a value. The material's own values then decide. The
    engine blends `lerp(albedo, Planet_ApplyGroundColor(..),
    BlendEcoSystemColor)`, so with `BlendEcoSystemColor` 0 the graph does
    not read the planet value and the material translates. Only a
    material whose graph still reads it stays `per_vertex_value`. Census
    after WOR-1335 (LIVE, 10 Dec 2026): 377 rows move from
    `per_vertex_value` to a graph and 30 to `layer` (their layer has the
    same flag); HardSurface is 24020 graph, 564 shared (45
    `per_vertex_value`), 0 refused. On the Clipper every
    `Panel_Tile_Grip_Ramp` translates.
  - A texture file that is not in the game data, or an empty slot with no
    `absent` value (57).
  - A screen derivative that is not the detail level of a texture read
    (34).
  - No compiled G-buffer shader for the flags of the material (23).
  - The proof (14): one surface value differs on one seed. All 14 are the
    `emission` of `trim_greeble` (lowtech alpha exteriors).
  - A value of massive instancing (`MassiveInstancing.matInfo`) with no
    rule (4). Since WOR-973 all 4 have a graph (see "Run-time inputs").
- **`Cloth` texture slots.** The shader reads three textures: `diffuseMap`
  (`$Diffuse`, `TexSlot1`), `normalMap` (`$Normal`, `TexSlot2`, flag
  `NORMAL_MAP`) and `detailMap` (`$Detail`, `TexSlot6`, flag
  `DETAIL_MAPPING`). `normalMap` is a two-channel texture: the shader reads
  no gloss from it, and the smoothness is `FiberSmoothness` (with the detail
  gloss). An empty `TexSlot1` is white and an empty `TexSlot2` is flat
  (assumed, as for `Illum`); an empty `TexSlot6` has no value. All 101
  submaterials have a graph (LIVE data of 4 Dec 2026). The census before 4
  Dec 2026 found no compiled G-buffer shader for the flags of 29 of them;
  the export path finds one for each.
- **`Layer` texture slots.** An empty detail slot (`TexSlot7`,
  `LayerDetailSampler`) has the neutral value of each channel: 0.5 for red
  (colour) and blue (gloss), 128/255 for green and alpha (normal x and y),
  so the detail changes nothing (`UnpackDetailMap`; assumed, see
  `runtime/detail_utils.py` of the add-on at the tag `last-material-builder`). An empty blend
  slot (`TexSlot8`, `LayerBlendSampler`) is 1, so the layer has no wear
  (assumed, as for `HardSurface`). Before these rules 1194 submaterials with
  an empty detail slot and 375 with an empty blend slot had no graph.
- **`Layer` materials with no graph** (103 of 2241 in the LIVE data of 4
  Dec 2026, after the clear coat of WOR-934; before it 202):
  - A material whose texture files are not in the game data: the shader
    always reads the size of the height texture, and the material file
    names a height file that the p4k does not have (54, "input without a
    value: size(LayerHeightSampler).x"). The export does not give an
    assumed value to a file that is missing. (Superseded by WOR-2311: a
    file that is not in the game data now binds as an empty slot. The
    counts here are the 4 Dec 2026 snapshot.)
  - Another texture file that is not in the game data (49, "texture without
    a file": diffuse 39, specular 5, blend 2, normal 2, detail 1).
- **`GlassPBR` materials with no graph.** The add-on's hand-made glass stays
  for these (LIVE data of 4 Dec 2026: 334 of 8391 submaterials):
  - Flag `EMISSIVE_MAP` (191). The emissive image is a screen or a sign on
    the glass. With a glow, the shader needs values that the game data does
    not give: the image of the
    empty slot `PixelGridMap` (`$TexSlot17`, the pixel grid of the screen;
    no material sets it), the interference of the screen
    (`InterferenceAmount`), and
    the exposure of the scene (`ExposureState`). Historically, a material with a `TexMod`
    has no texture matrix (see above). WOR-953 gave `PixelGridMap` and
    `ExposureState` the rules of `DisplayScreen` (see "Run-time inputs"
    below).
  - Flag `SCREENSPACE_LIGHTING` ("no boundary value fits the normal rule",
    40). The forward pass has no lighting (`LightingResult lighting = 0`).
    No other shader of the cache reads the flag (all 376 shader files,
    WOR-973): the flag only makes the material `Refractive`. So the pass
    is the whole picture of the glass: the lit picture behind it (the
    refraction read of `backBufferTex`) times the glass opacity, plus the
    emission (the helmet's visor display). The cut finds no light term, so
    no role. The `glass` surface needs a normal and a smoothness for
    Blender's Refraction BSDF; this pass does not read them in that form
    (it refracts in tangent space from the view and the curvature, and
    blurs by `layer.Scattering`). The owner's decision, [WOR-924](/WOR/issues/WOR-924).
  - No compiled shader for the flags of the material ("the shader cache has
    no GlassPBR_PS with the flags of the material"). No pass of `GlassPBR`
    in the cache has the exact flags. On an exact miss for `GlassPBR_PS`,
    the selector can clear `MONITOREFFECTS_VIDEO` when it can prove the
    flag unreachable and the cache has the exact reduced key. The proof
    searches every decoded branch, including runtime branches. It skips
    includes only under the exact positive `#if %EMISSIVE_MAP` gate, when
    the flag is off and the material has no emissive texture. Any reachable
    use of the video flag or unsupported directive preserves the refusal.
    The export report lists the removed flag and compiled key in
    `reduced_generation_keys`. Runtime selection and reporting still apply
    within the compiled key.
  - A texture whose file is not in the game data, or an empty slot that the
    shader reads and the table has no `absent` value for (`frostTexture`,
    `decalTexture`, `blendTexture`, `frostMaskTexture`): the engine's
    default image for an empty slot is not in the game data.
  - `GlassTiling` 0 ("the constant inf is not finite"): the shader divides
    by it.
  - The `Nasty_water_2` proof failure is fixed in WOR-980. The first
    differing scalar node was `SmoothStep`, not the height search: random
    zero `RefractionMinPixels` inputs made its edges equal. Such trials are
    now set aside when the sides differ. `Nasty_Water` (equal edges on every
    trial, both sides the same) keeps its graph.
- **`Monitor` materials with no graph** (10 of 1484): the material names a
  diffuse file that is not in the game data.
- **`DisplayScreen`.** The table has the G-buffer pass
  (`DisplayScreenZPassPS`): the shader says `SupportsDeferredShading`, and
  this pass writes the screen image as emission (`glassLib`, flag
  `EMISSIVE_MAP`). The image is `$RenderToTexture` in `TexSlot9` (the UI
  image of the object, as for `UIPlane`) or an image file. The size of the
  render target (`RenderToTextureSizeParams`) has the values of the
  `UIPlane` table: the read of the image is `uv * size + offset` and the
  bias and the exposure fit come from the same engine helpers
  (`renderToTextureLib`). Materials with no graph (430 of 2686 in the LIVE
  data of 4 Dec 2026):
  The four materials cached only as `DisplayScreenPS` now select the
  `General` fallback if the G-buffer cache entry is absent. Its own vertex
  entry is `DisplayScreenVS`, its requested runtime flags are
  `%_RT_TILED_SHADING %_RT_FOG`, and its blend is opaque regardless of
  material opacity or additive state (`IgnoreMaterialState`). It uses
  `GlassShared` and `frag_basic`, with the same normal, smoothness and
  reflectance roles as `GlassPBR`, no background image, and forced layer
  opacity 1. The graph keeps the diffuse weights and screen emission; it
  does not manufacture a glow. Counts above predate this change.
  - The shader multiplies the screen image by the sum of
    `MatEmissiveColor.a` (from `Glow`) and instance glow. The engine sets
    instance glow from entity state at run time. The `screen_emission`
    table rule identifies the image binding and its generation flag. If
    the slot is empty, the effective flags omit the image branch, and
    the emission output is absent or folds to zero, the exporter keeps
    the surface and its authored inputs (WOR-2761). Otherwise it checks
    for nonzero emission with the material's values and representative
    samples. A screen that fails that check gets the `runtime_value`
    diagnostic. When the slot is `$RenderToTexture`, the image belongs to
    the object and not to the material: every object keeps the graph
    (dark glass), and the diagnostic is only reported, for an object with a
    UI (`ui_image_missing_data` in `docs/decomposed-export-contract.md`). An object with no UI reads a
    target with all channels 0, which no glow can light.
  - Historical `TexMod` matrix refusals (55): WOR-987 replaces the global
    matrix with per-slot static matrices; animated matrices remain unavailable.
  - No compiled shader for the flags of the material (24).
  - A texture file that is not in the game data (5).
- **Families with no table.** The add-on's hand-made shader stays:
  - `ScopePBR` (the lenses of weapon sights and binoculars; 105
    submaterials in the LIVE data of 4 Dec 2026). Its G-buffer pass writes
    zeros. The technique `General` draws one forward pass for each material:
    - Flag `%MASK` (42): `ScopePBRMaskPS` returns 0 for each channel, with
      no blend state and the script `WriteStencilMask`. The pass marks the
      stencil for the lens. The technique does not say if the game writes
      its colour (the colour write mask is pipeline state, not in the
      shader cache). Since WOR-1272 (the owner's rule on WOR-1268) such a
      material has no graph: its record has `stencil_only` and the add-on
      makes it invisible, as NoDraw (`docs/decomposed-export-contract.md`,
      "Stencil only"). The graph file format does not change.
    - No flag (63): `ScopePBRPS` is opaque (no blend), lit, with a second
      specular lobe. Its colour is the picture through the scope
      (`envMapRefr`, zoomed) and the reticle (`diffuseMap`; 62 of 63 name
      `$RenderToTexture`, an image that the game renders at run time),
      times a vignette. The vignette needs the camera position in the frame
      of the object, the ideal eye point that the engine sets for the sight
      (`PER_INSTANCE.IdealViewPosOS_LightAmp`) and the screen position of
      the lens centre. The format has none of these view inputs. Off the
      axis of the scope the vignette is 0 (with `VignetteParallax` 24 and
      `VignetteOffAxisDarkening` 0.65, at more than about 1.6 degrees), so
      the game shows a black lens with reflections. The pass
      `ScopePBRPS_UI` (dual source) adds only the glow of the reticle.
- **`Organic` materials with no graph.** Since WOR-1128 `Organic` is
  retired: these get the shared missing-data graph, not the hand-made
  shader (LIVE census of 9 Dec 2026: 520 graph, 1914 shared of 2434;
  per_vertex_value 1733, layer_file 106, layer 57, texture_file 16,
  engine_slot 1, shader_variant 1, refused 0). The causes as counted on
  4 Dec 2026 (1924 of 2434 submaterials):
  - Flag `PLANET_DRIVEN_SHADING` (1721, "no vertex shader of a static mesh
    links to the pixel shader"). The vertex shader reads the planet's
    terrain, climate and ecosystem images (`PlanetTerrainSplat`,
    `PlanetClimate`, `AlbedoEcoSystem` and more), that the game binds for
    each planet at run time. An export has no planet, as for the
    `HardSurface` flag `TERRAIN_BLENDING`. Since WOR-1335 the same last
    vertex probe (`Fallback::Textured`) applies: a material translates
    when its graph does not read a `Component::VertexTexture` value, and
    stays `per_vertex_value` only when it does. 1721 is the count before
    WOR-1335. Census after it (LIVE, 10 Dec 2026): no Organic row gets a
    graph from it. 258 rows that link now stop at the planet's
    surface-group parameters, `SurfaceParamsBuffer` `isZUp`
    (`SRV_PlanetSurfaceGroups`), which the engine fills from the planet:
    a `runtime_values` entry of the table, cause `runtime_value` (until WOR-4771:
    they are now values of the object, see "The cover of a second
    material"). The rest
    stay `per_vertex_value` (1475). Organic is 521 graph, 1913 shared,
    0 refused. The domain-shader probe (`OrganicDS`) still reads a texture
    as 0; only the last vertex probe names a texture read
    `VertexTexture`.
  - A material that does not have a layer that its shader reads (165, "input
    without a value" for a word of `Layer1` to `Layer4`): most name a layer
    file that the p4k does not have (about 120), and about 41 do not have
    `Layer2`, `Layer3` or `Layer4`. The hand-made shader has no layer blend
    for `Organic`, so a rule for a missing layer is the owner's decision
    ([WOR-924](/WOR/issues/WOR-924)).
  - A texture with no file (33, "texture without a file"). The material
    has no file in the slot of the blend map (`TexSlot1`) or of the macro
    diffuse map (`TexSlot3`, flag `LAYERS_AS_DETAIL`): which default image
    the engine binds for an empty slot is engine code, so these slots have
    no assumed value. Or a layer names a diffuse map that the p4k does not
    have.
  - A material that can write lighting model 8 (4, "lighting model 8 has no
    lighting type").
  - One material whose flags have no cached G-buffer shader.
- **`LayerBlend_V2` decals (flag `DECALS`).** The vertex shader decodes the
  decal coordinates (`DECAL_TC`) from the 24 bits of the vertex colour, for
  each vertex. The mesh attributes of this contract have no such value, and
  a decode of the interpolated colour in the pixel graph is wrong inside a
  triangle. So the table gives `DECAL_TC` the assumed value 0
  (`uniform_sources`): no decal branch of the shader runs (stencil, POM
  decal, diffuse decal), and the translator removes them. The hand-made
  shader of this family has no decal either. A decal needs a new mesh
  attribute that the exporter writes for each vertex
  ([WOR-924](/WOR/issues/WOR-924), the owner's decision).
- **`LayerBlend_V2` materials with no graph** (694 of 47440 in the LIVE
  data of 4 Dec 2026, after the missing layer rule of WOR-923, the
  `DECAL_TC` rule of WOR-927, the cloth mix of WOR-932 and the clear coat of
  WOR-934; before them 25681). The census gives the first reason of each
  material. The add-on's hand-made shader stays for these:
  - A layer with no value (411, "input without a value" for a word of
    `layerDefinition[k]`): no layer at all (382), a layer file that is not
    in the game data (about 22), only wear layers (5). See "Missing layers".
  - A texture file that is not in the game data (206; most of them the wear
    map, 168).
  - No compiled G-buffer shader for the flags of the material (1; 76
    before the [engine flags](#engine-flags) of WOR-952:
    `%STENCIL_AS_STICKER` with no `%DECALS`).
  - A packed field of `stainParams` with no rule (1).
- **Causes left after the final audit** (WOR-914, LIVE data of 4 Dec
  2026). 158707 of 170591 submaterials have a graph (93.0 %); 11884 have
  none. After the hair caps and the eye overlays (WOR-944): 160381 of
  170591 (94.0 %). After the engine flags (WOR-952): 161719 of 170591
  (94.8 %). After the transparent pass fallback (WOR-964): 161733 of
  170591 (94.8 %). The owner stopped the audit at this point (WOR-931, option A): each
  cause left gives less than 1.5 points, and the add-on's hand-made shader
  renders each material that has no graph. This is a historical stop report,
  not one census snapshot: the cause estimates mix the first audit census
  with later family recounts and need not add to 11884. Each census counts
  only the first reason of each material. The later retirement inventory in
  `docs/retirement/` is the source for exact non-planet totals.

  | Cause | Materials | Reason not fixed |
  |---|---|---|
  | No vertex shader of a static mesh links to the pixel shader | 3452 | `Organic` `PLANET_DRIVEN_SHADING` (1721) and `HardSurface` `TERRAIN_BLENDING` (454): the vertex shader reads planet images that an export does not have. `Illum` (1172): also flag `TERRAIN_BLENDING` (73 of 78 in a 1/16 sample; WOR-938). Each of its 726 `IlluminationVS` shaders with the flag reads 8 planet images (`PlanetTerrainSplat`, `PlanetClimate`, `AlbedoEcoSystem` and more), so it is not the shader of a static mesh. Not a link error: an export has no planet. Since WOR-1335 the last vertex probe (`Fallback::Textured`) links these vertex shaders, with each value read from a planet texture as a `Component::VertexTexture` input that has no binding; only a material whose graph still reads such a value stays here (counts in this row are from before WOR-1335; after it, LIVE 10 Dec 2026: HardSurface 45, Organic 1475, and 258 Organic rows are `runtime_value` for `SurfaceParamsBuffer` `isZUp`; Illum not re-counted). `HumanSkin_V2` (81): fixed in WOR-956 (twin pixel shaders, compute-skinned vertex). Others (24): not investigated |
  | A texture with no file (split on WOR-951, see below) | 2738 | Empty slot with no `absent` value 1722; file not in the game data 626; a texture that the table has no slot for 390 (engine and run-time images) |
  | Forward-only pass: the cache has only `HairPS` or `EyePS` for the flags | 1677 | Done in WOR-944 (1674 have a graph now; see [Flag-selected forward passes](#flag-selected-forward-passes)). Before: `HairPBR`: 104 of 105 in a 1/16 sample have `%HAIR_CAP`; the script declares that material a `Decal`, not `SupportsDeferredShading`, so it is a lit scalp decal over the skin. `Eye`: `%EYE_AO_OVERLAY` and `%EYE_SPECULAR_OVERLAY`; the specular overlay is `Refractive` and reads the picture behind (`BackBufferTex`). Each needs (1) a pass selected by a flag beside the G-buffer pass, (2) the blend state of the pass, which the decoded source does not give (the technique is not decoded), (3) lit roles for a hair cap and an eye cornea, (4) a decal or refraction contract in the add-on |
  | No compiled shader for the flags | 145 before WOR-1006 (159 before WOR-964, about 1330 before WOR-952) | WOR-952 applied the [engine flags](#engine-flags): 1211 materials have a graph now (`Illum` 1056, `HairPBR` 78, `LayerBlend_V2` 75, `HardSurface` 2). WOR-964: 14 `Illum` materials with `%TRANSMITTANCE_LIGHTING` and only `IlluminationPS` in the cache draw in the [transparent pass](#the-transparent-pass-of-a-g-buffer-family) now. Left: another pass draws the material (27, from the techniques decoded with `reconstruct` and the runtime flags of the cached shaders, LIVE 4 Dec 2026): `Illum` 9 not in the main view: 8 plant pots with `%BLENDLAYER %PN_TESSELLATION` have only `CustomRenderPassPS` and `ShadowGenPS`, and the Hornet F7C-S `glow` (`%BLENDLAYER %PAINT_MASK`) has only `ShadowGenPS` (its `IlluminationZPassVS` is there, no pixel shader); `UIMesh` 9 with neither `%DEPTHPASS` nor `%SINGLE_PASS_ADDITIVE_BLENDING`: the technique draws two passes, `UIMeshAlphaPS` (`ONE, INV_SRC_ALPHA`, colour 0 and the alpha `a`) then `UIMeshAdditivePS` (`ONE, ONE`, `rgb * a`), so together an alpha blend of `ComputeColourAndAlpha`; the exporter now composes the colour and alpha modules (WOR-1006), with remaining geometry/texture refusals reported separately; `DisplayScreen` 4 drawn in the main view only by the lit forward pass `DisplayScreenPS` (`%_RT_TILED_SHADING`; no blend, `IgnoreMaterialState`), now handled by the family lit fallback (WOR-1006); `HardSurface` 2 with only `HardSurfacePS` without tiled lights (`%_RT_GLOBAL_ILLUMINATION` or none), not in the main view; `UIPlane` 3 lens composites with `%RTT_COMPOSITE`: that branch of the source has only the technique `FullScreenPass` (`UIPlaneCompPS` over the whole screen), so no mesh draws it. No compiled variant in the cache (118: `GlassPBR` 65, of which `%MONITOREFFECTS_VIDEO` 27; `DisplayScreen` 20, most with a render target that sets `%EMISSIVE_MAP` at run time; `HardSurface` 21; others). The cache holds the variants that the game drew when it was made. A variant that is not there needs another source: see [WOR-924](/WOR/issues/WOR-924) |
  | A layer with no value (split on WOR-951, see below) | 1041 | No layer entry 711; layer file not in the game data 258; the layer material has no value 72. A rule for a missing `HardSurface` or `Organic` layer is the owner's decision ([WOR-924](/WOR/issues/WOR-924)) |
  | Size of a height texture with no file | 602 | Empty slot 506 (`Illum` `heightMapTexture` with `PARALLAX_OCCLUSION_MAPPING`, not a missing file); file not in the game data 96 (`Layer` 54, `Illum` 42) |
  | Screen glow set at run time | 346 | `DisplayScreen`: see above (no value in the game data) |
  | Reflectance of a blended decal | 201 | `MeshDecal`: no known form. Not investigated (option A) |
  | Palette decal word with no value | 172 | `MeshDecal` (`PackedTintPaletteBuffer`): not investigated (option A) |
  | `InterferenceAmount` with no value | 158 | Done in WOR-953: the default is 0 in the shader include `Interference`; the decoder lost all `UIMesh` defaults (see "Run-time inputs") |
  | Small causes, each under 100 | about 600 | Fewer than 50 materials each, or not investigated (option A): `TexMod` matrix, `ExposureState`, instance values, screen derivative, proof failures and others |

- **Kept on the hand port after WOR-980** (WOR-1028; counts from
  the historical 4 December refusal snapshot, non-planet; the current dated
  snapshot and exact counts are indexed in `docs/retirement/README.md`). Each cause
  needs a new mechanism (a contract version, a pattern or a mesh stream) for
  at most 34 materials, 69 of some 175000 in total (0.04 %). WOR-980
  added one graph. By the rule of option A (WOR-931) none is worth the
  mechanism. The add-on's hand-made shader draws each of them. Do them only
  if a material of this list shows a visible fault.
  - `HardSurface` (34) and `GlassPBR` (4): a screen derivative that is not
    the detail level of a texture read. In `HardSurface` with
    `USE_UV2_FOR_MACRO_MAPS` and POM, `cross(ddx_fine(PosCR), N)` and
    `ddx_fine(secondUV)` make the tangent frame of the second UV set. Done
    for `HardSurface` in WOR-1219 (Tom's option A of WOR-1204 D1): the mesh
    steps of contract version 10 ([Mesh steps](#mesh-steps)).
  - `UIPlane` (10): no vertex shader of a static mesh links to the pixel
    shader. All 10 have `%ANTI_ALIASED_BORDERS`; its vertex shaders read an
    extra stream `AACOORDS` that the probe does not know. WOR-1123: no mesh
    file has that stream (LIVE stream census). Done in WOR-1239: the engine
    binds no buffer to a stream the mesh does not have, so it reads 0
    (`CRenderMesh::BindStreamsToRenderPipeline`); the cached vertex shaders
    are rigid-skinned and their bone `RIGIDSKIN` reads 0 too (bone 0, not
    moved). When no vertex shader of a static mesh links, the exporter
    probes them so (`vertex::Probed::with_absent_streams`): 8 translate
    with no edge fade; the other 2 read an empty `$TexSlot9` and translate
    with its `White` default (no `TexUsage`, WOR-1239).
  - `Illum` (10): no vertex shader of a static mesh links to the pixel
    shader (6 with `%BLENDLAYER %VERTCOLORS %DECAL %PAINT_MASK`, 4 with
    `%TRANSMITTANCE_LIGHTING`, tessellation or wind bending). Not
    investigated.
  - `Organic` (4): the material can write lighting model 8, and the table
    had no lighting type for it. All 4 are crafting icons
    (`Objects/UI/Crafting/icons/`). Done in WOR-1128: models 8 and 11 are
    `standard` (see "Transmittance lighting"); 3 translate, 1 gets the
    shared missing-data graph (`texture_file`).
  - `UIPlane` (3, `%EDGE_HIGHLIGHT`): a texel offset with a detail level
    that is not an explicit constant. The texel size at the implicit level
    comes from the screen derivatives of the UV. Done in WOR-1239 (owner's
    decision): the offset is taken at level 0, `offset / size`; 1
    translates, 1 is `texture_file`, and 1 still refuses: its image is
    `$RenderToTexture`, whose size is set per object at run time (accepted
    by the owner).
  - `Eye` (2): the caruncle overlay (`EYE_CARUNCLE_BLEND_OVERLAY`) blends
    only the colour (`SetGBufferBlending(…, 0, fDiffuseBlend, 0)`); a
    material flag turns the blend on, not `%_RT_ALPHABLEND`. A graph needs
    a colour-only overlay form. Done in the WOR-633 retirement (9 Dec 2026): `data/Eye.json`
    names the flag as the table's `decal_flag` and maps lighting model 0 to
    `standard`, so both translate as blended decals (see "Blended decals").
    LIVE regression: `crates/starbreaker-3d/tests/eye_caruncle.rs`.
  - `GlassPBR` (1): `GlassTiling` 0, "the constant inf is not finite".
  - `LayerBlend_V2` (1): a packed field of `stainParams` with no rule.

- **Missing data and missing rules** (WOR-951, LIVE data of 4 Dec 2026,
  after WOR-950; counts are the first reason of each non-planet material).
  Each refusal for a texture or a layer now says why in brackets: `the slot
  is empty`, `the slot has the virtual input <file>`, `<file> is not in the
  game data`, `<file>: <read error>`, `the export has no image of <file>`,
  `<file> has no attached gloss image`, `the binding table has no slot for
  it`; for a layer `the material has no layer <name>`, `the layer <name> has
  no file`, `the layer file <file> is not in the game data`, `the layer file
  <file> is not read`, `the layer material <file> has no value for it`.
  - Missing data (broken source data, no fix): 722 material refusals name a
    texture file absent from the game data: 626 texture-input refusals in
    the table above plus 96 height-size refusals. Another 258 material
    refusals name a missing layer file. These are material counts, not a
    count of distinct paths. No file was found but not read (no resolver or
    exporter fault). In the separate check of 718 texture paths, 660
    have no file of that name in the p4k, and 58 have a file of that name
    only in another folder (the asset moved; the engine looks up the path
    that the material names). Of the 258 layer files, 49 are only in
    another folder, and one path starts with a space
    (` materials/layers/synthetic/plastic_scratched_01.mtl`).
  - Missing rules, empty slots (2228): `Illum` `BlendMapTexture` 574,
    `heightMapTexture` 506, `DetailMap2Texture` 414, `HeightMap2Texture`
    184; `MeshDecal` `StencilMap` 259, `TintModeTexture` 59; `HairPBR`
    `OpacityMap` 120; others under 40. The flag files have
    `DependencySet`/`DependencyReset` rules (a flag that a slot sets or
    clears), but none for these slots, so the shader reads the slot. The
    engine binds a default image then. Star Engine's own default images are
    in the p4k (`Engine/EngineAssets/Textures/White.dds`, `Grey.dds`,
    `White_ddn.dds`, `flatHeight_displ.dds`, `hal.dds`), but which one it
    binds for each slot is code in the game executable, not game data. The
    Lumberyard table (`TextureManager.cpp`, height white, detail grey) is
    not Star Engine's: Star Engine has a flat height image that Lumberyard
    does not have. So no default is verified, and these slots have no
    `absent` value. The decision is with the owner ([WOR-924](/WOR/issues/WOR-924)).
    Superseded by WOR-1107/WOR-1109 (8 Dec 2026): slots with a CryEngine
    slot name now read its default (see "Empty slots read the engine
    default"); the `$TexSlotN` and `$BlendDetail` slots still refuse.
  - Missing rules, no slot in the table (390): `PixelGridMap` 161,
    `InterferenceTexture` 118, `screenNoiseMap` 48, `ScanlinesMap` 30,
    `AnimGlowPulseTexture` 14, `InteriorLightTintMap` 10, `frostMaskTexture`
    8. These are screen and run-time images that the engine makes or binds
    (`CDirectRTTStage::UpdatePixelGridTexture`); retirement step 5. WOR-953
    gave rules to `PixelGridMap` (`GlassPBR`), `InterferenceTexture` and
    `ScanlinesMap` (see "Run-time inputs").
- **Run-time inputs** (WOR-953, retirement step 5, LIVE data of 4 Dec 2026).
  Inputs that the game sets for each frame or each entity. Each rule is in
  the binding table with an `assumed` note that says what a still Blender
  render shows.
  - Game time `g_Time`. `DisplayScreen` uses 0.25 s: its interference noise
    steps with `k = floor(4 * g_Time.x)` and divides 0 by 0 at `k = 0` and
    `k = 4` (mod 8), so 0 gives a NaN constant; 0.25 is the first defined
    step. `UIPlane` uses 0 for `x` and `y`, as `UIMesh`, `Monitor` and the
    holograms. Before, the export wrote a `view` input `g_Time` and the
    add-on refused the graph (428 `DisplayScreen`).
  - Parameter defaults of `UIMesh`. The decoder broke the line
    `#if defined %DEPTH_AS_COLOR` after `defined` (a word after a word is
    code joined onto the line, except the operand of `defined`). The
    defaults walker then failed on the whole family, so no `UIMesh`
    parameter had a default (`InterferenceAmount` 158). `SELECT_VERSION` 4.
  - Engine images of the include `Interference` and of `MonitorEffects`:
    `InterferenceTexture` (`UIMesh`, `UIPlane`) and `ScanlinesMap`
    (`UIPlane`), with the files that the source names. `PixelGridMap`
    (`GlassPBR`): `$TexSlot17` (declared in `MonitorEffects`), 0.5 when the
    slot is empty, as for `DisplayScreen`.
  - Fog (`VolFog_Texture`, `UIMesh` and `UIPlane`): no fog, as for
    `GlassPBR`. Exposure (`ExposureState.adaptedLuminance`, `UIMesh` and
    `GlassPBR`): 0.18, multiplier 1, as for `DisplayScreen` and `UIPlane`
    (WOR-1547 replaced that constant with the `view` input `adapted_luminance`
    in each of these families: at an interior exposure of ~67 the constant
    made each `DBA_GLOBAL` screen ~67 times too bright).
    Instance word `wearFrostDamageInterference` (`UIMesh`): 0, as for
    `DisplayScreen`. `NoiseTexture` (`UIMesh` `%BOUNDARY_AREA`): `$TexSlot2`.
  - Result (add-on decision on the full inventory, as WOR-949): 766 more
    materials build from the graph (`DisplayScreen` 428, `UIMesh` 269,
    `UIPlane` 69). No other family changed. The `GlassPBR` rules came
    after that count: the export now has a graph for 8215 of 8391
    `GlassPBR` submaterials (before: 8057), 158 more.
  - Massive instances (WOR-973). With `%_RT_MASSIVE_INSTANCING_ATTR` the
    instance data is `SMassiveInstanceData` (shader include
    `FXConstantDefs`), float members that the shader reads by their bits
    (`asuint`): `matInfo.x` is the object tint (`unpackColour`, the same
    packing as `nonMassInstData.objectTint`), `matInfo.w` the dissolve
    bias (high half, `UnpackHalf2(..).x`) and a random phase of the vertex
    modifiers (low half), `vtData.y` the palette index
    (`GetTintPaletteIndex_MassiveInstancing`, as
    `nonMassInstData.tintPaletteIndex`). The `MeshDecal` and `HardSurface`
    tables give them the rules of the words that they match: word 0 (no
    tint, no dissolve, as the non-massive word 32768 gives bias 0 and scale
    1) and `has_palette`. The variant reads a float member with a word rule
    as that integer word (`Binding::packed_word`, beside `packed_float`).
    Result: 15 more graphs (`MeshDecal` 11, `HardSurface` 4); no material
    lost its graph. One `MeshDecal` then stops at an empty `StencilMap`.
  - The non-massive word `glowB_dissolveBiasScale_skinningExtraWeights_projEffects_unused`
    (WOR-1461). Its bits, as `FXConstantDefs` unpacks them: 16 to 31 the
    blue glow (`unpackGlow`, a half float), 15 the dissolve scale
    (`unpackDissolveBiasScale`: set +1, clear -1), 8 to 14 the dissolve bias
    (`/ 127`), 7 the extra skin weights (`unpackSkinningExtraWeights`), 6
    the projected effects (`unpackProjEffects`). Bits 7 and 6 are read only
    by vertex code (`ModificatorVT`: the second set of bone weights, the
    decal UVs of the projected effects), never by a translated pixel shader.
    The rule is word 32768: scale +1 and bias 0, so `Dissolve`
    (`common`: `clip(scale * (dither - bias))`) clips nothing, the state of
    an object that does not fade in or out. The blue glow is the live
    input `Instance Glow` (component 2, WOR-1381). The 5.0 PTU cache gives the
    `HumanSkin_V2` G-buffer pixel shader with `%_RT_DISSOLVE`, which calls
    `Dissolve` in `frag_get_vert_inputs` (`vertexLib`); the table now has
    the rule of `HardSurface` and `HairPBR`. PTU 5.0.204: the 58 refused
    body materials have a graph.
  - Left: screen glow (346, the owner's decision, [WOR-924](/WOR/issues/WOR-924)
    item 3); `ScopePBR` (105, no table); `GlassPBR` `SCREENSPACE_LIGHTING`
    (40, see "`GlassPBR` materials with no graph"); `UIMesh`: empty
    `NoiseTexture` slot (22), and the scene depth for the intersection glow
    of `%BOUNDARY_AREA` (13; the slot is `$DeferredGBufferLinearDepth`, the
    depth of the scene behind the boundary). `UIMesh` with
    `%OPAQUE_WIREFRAME` or `%VERT_DOTS` (27, "input without a rule:
    `generalInstData.matWorld`"): the wireframe and the dots are drawn in
    screen space from the three corners of the triangle (a geometry shader
    gives them, `UIMeshGS`), with `g_ViewProjMatrix` and the render size.
    An object matrix alone does not help: with one, all 27 stop at the
    view matrix (24) or need it too. A compatibility graph (Blender's
    Wireframe node) is the way, [WOR-924](/WOR/issues/WOR-924). Since
    WOR-1122 the export names the inputs that the geometry shader makes
    (its outputs at a location it has no input for); a graph that still
    reads one with the material's values gets the shared missing-data
    graph (cause `per_vertex_value`). The scene depth rows get it too
    (`runtime_value`, `runtime_textures` of the table).
  - Missing rules, layers (711 with no layer entry): `LayerBlend_V2`
    `BaseLayer1` 346 (no layer at all), `BaseLayer4` 41; `HardSurface`
    `Primary` 133, `Wear` 119, `Secondary` 15; `Organic` 57. No flag file
    or game data gives a rule; the hand-made shader gives no value. See
    "Missing layers" and [WOR-924](/WOR/issues/WOR-924) item 1.

### The cover of a second material

With `%PLANET_DRIVEN_SHADING` the shader `Organic` can put the ground of the
planet (snow, sand) on an object. The textures are those of a second material,
which depends on the place. In the game they are elements of texture arrays,
and the instance says which element.

- The caller names the second material (`SubMaterial::cover`). The table entry
  `cover` has the generation flag, the words of the engine that switch the
  code on and select element 0, and the slot of the second material for each
  array. So the element is fixed when the graph is made, and one material with
  two covers gives two graphs or two sets of images.
- Without a cover the words are 0. Then the shader's own switch is off, and
  the material has its graph without that code.
- The sidecar record of the submaterial has the slots of the cover in
  `cover_texture_slots`, in the form of `texture_slots`.
- The numbers of the cover are [values of the object](#values-of-the-object).
  The shader reads them from the buffer `SurfaceParamsBuffer` with the index of the
  surface group. The translator does not keep that index (`[*]`); it is always
  the group of the object, so one set of numbers is enough.

### Rocks that can carry ore

With `%MINABLE_TINT_PALETTES` the shader `Organic` reads the palette number of
the object (`tintPaletteIndex`) as the kind of ore, not as a tint palette: 0 and
34 are no ore, 2 to 33 are the ore palettes (`IsMinableTintPaletteIndex`).

- **The colour of ore is not supported.** The table gives the number 0
  (`view_constants`), so each graph is the rock with no ore, also for an object
  that has a tint palette. A caller that places a rock with ore must say so
  itself: the graph does not show it.
- Source of the 0: in two captured frames all 1351 rocks that keep the number
  have 0 (WOR-4745). For `%CONFORM_TO_TERRAIN` the shader sets 0 itself.

## The translator's tidy pass

This section is not part of the format. It says what the translator writes.
Code: `crates/starbreaker-shadergraph/src/tidy`.

- **Top level.** Only `call` and `sample`. Each `sample` at the top level
  reads a `texture` input. All other operations are in regions.
- **Regions.** `Base Color`, `Normal`, `Smoothness`, `Reflectance`,
  `Emission`, `Alpha`, `Alpha Test`: the operations that only that surface
  value needs. `Layer <name>`: one material layer. `Blend`: more than one
  layer. `Coordinates` and `Coordinates <texture>`: operations that only make
  texture coordinates. `Inputs`: the rest. A name has a number (`Normal 2`)
  when a material texture is read between two parts of it.
- **Shared.** A region with equal content is written one time and called
  from each place. The steps of a parallax search are one region.
- **Names in a region.** An input that carries a graph input has its name.
  An input that carries a texture read is `<texture> Color` or
  `<texture> Alpha`. An input that carries a value of another region is
  `<region> <output>`. An output is the name of its surface value, or
  `Value <n>` (float) or `Vector <n>`.
- **Inputs.** The file lists only the inputs that the graph reads.
- **Constant chains.** A chain of "multiply by a constant" and "add a
  constant" is one `madd`, but a step that adds a constant ends the chain:
  in f32 the add rounds, and the next step works on the rounded value.
  `1 - (1 - x)` is 0 for `0 < x <= 2^-25`, not `x`; `HardSurface` with
  `%WEAR_LAYER` compares it with 0 (`wearAlpha > 0`), and the fused chain
  took the other side (WOR-956, `tidy-15`).
- **Surface values.** They are the values before the G-buffer encode where
  the translator finds a known encode and proves it on numbers. If not, the
  graph holds the encode and the decode: it is larger, not wrong.
- **Refused.** A graph with a bit operation (other than a mask of low bits or
  a signed right shift by a constant) or an unsigned compare on a
  value that is not a constant, a screen derivative that is not
  the detail level of a texture read, a logarithm, a constant that is not
  finite, or a texture that is read with three coordinates and is no volume
  texture and no BC6H cube map.
- **Check.** `tidy::check` compares the file with the scalar graph on
  pseudo-random inputs. The exporter runs it for each graph file that it
  writes, and the report of the export (`shader_graphs.json`, field `graphs`)
  has the node counts and the result. That report is the survey of the tidy
  pass on the user's own shaders.

## Not in version 18

- Two parts of the light on plants, because a Blender material does not know the
  direction of a light.
  - From a lamp or the sun, the light through a thin sheet wraps round its edge
    (`dot(-N, L) + 0.2`); the light of a Translucent BSDF ends where `dot(-N, L)`
    is 0.
  - Grass (lighting model 6) has its own lobes for a lamp or the sun:
    `GrassShadingModel` in `ShadeLib`, with the normal as the direction of the
    blade. The decoded source shows no call, but the compiled deferred pass
    (`TiledDeferredShadingCS`) has it. With `t = saturate(dot(N, L))`, the half
    vector `H`, `F = (1 - |dot(N, V)|)^5`, `n = 2 / 0.36 - 2` and the reflectance
    `R` (the colour of the blade), for a share of 1:
    - diffuse, times the albedo:
      `1.5 t^4 + 1.5 t R (1 - t^3 + F |dot(N, H)|^n (n + 2))`. The pass does not
      take `1 - luma(R)` of it, as it does for other models;
    - shine: `0.45 t R F (1 - dot(N, H)^2)^n (n + 2)`: only where the normal is
      near a right angle to the view.

    The sky and its mirror light are those of a standard surface, but the pass does
    not take `1 - luma(R)` of the sky light either. This rule gives the grass of a
    captured frame within 0.4 % (median of 1.18 million pixels, WOR-5007). Here
    grass is a standard surface that is lit from both sides of its flat face
    (`translucent.rs` in `starbreaker-nodes`). On the same inputs, with no screen
    effect, the standard surface gives 1 % more light than the grass lobes at 3 to
    6 m and 10 % less at 100 to 250 m.
  - Near the camera the game also dims grass with a screen effect
    (`DirectionalOccRT`): from 0.49 to 0.32 of the sun at 3 to 6 m. That is not a
    part of the material, so near grass is brighter here.

- The game lights the clear coat only for the light of the environment
  (`MergedTiledShading`); Blender's coat also has the direct lights.
- The colour of the light through thin skin (`exp((1 - saturate(4 *
  transmittance)) * (-8, -40, -64))` in the game's deferred pass). Blender's
  subsurface has no input for it; `transmittance` widens the subsurface
  distance instead.
- Three-dimensional textures, and a texture that does not repeat. The exporter
  writes operations that give the same result (see "The exporter's writer").
- The source of a `view` input other than `view_distance`, `view_depth`,
  `view_tangent`, `screen_position`, `view_dither`, `camera_right`,
  `view_object`, `object_x`, `object_y`, `object_z` and `time`.
- The fourth component of a tangent (the handedness sign).
