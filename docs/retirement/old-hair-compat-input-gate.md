# Old Hair compatibility graph: input gates (history of the opt-in prototype)

> **Since WOR-1137** the prototype is the shipped table `data/Hair.json`: there
> is no opt-in option and no lab state any more. The table uses the values of
> every other forward table (no fog, instance opacity 1) and adds the strand
> pass `HairTransparentPS`. See `docs/decomposed-export-contract.md`. The
> sections below are the history of the gates.

Gate 1 (instance opacity) was resolved by the owner's lab value on WOR-1069.
Gate 2 (scene/instance lighting state, below) was resolved by the owner's lab
state on WOR-1105. Both values are supplied test inputs for the witness, not
game data. The approved two-lobe recipe remains unchanged; the opt-in
prototype is built on them (see the issue report).

## Reproduction and scope

Base: reviewed integration `8e93a2c78`. The read-only research example takes
an explicit archive path and prints metadata and graph dependencies. It never
prints decoded shader source, writes an export or installs a binding table.

```sh
cargo run -p starbreaker-shadergraph --example hair_compat_gate -- \
  <absolute-LIVE-Data.p4k>
```

The 6 December 2026 LIVE run reads all 26,335 material files without a read
failure. Of 4,234 old Hair records, 1,572 select the cap branch after texture
dependency rules and source flag normalisation. The remaining 2,662 select the
sorted branch. There are no unsorted records. Of the cap records, 1,492 have
the matching cached HairPS generation key; 80 do not. These counts describe
pass candidates, not usable complete materials or new coverage.

The decoded General technique's cap branch selects HairVS/HairPS, enables
alpha blending and ignores material state. Its blend is SRC1_ALPHA /
ONE_MINUS_SRC1_ALPHA. Thus material opacity cannot change this pass into a
different blend. The source's unsorted branch uses the same blend; its sorted
branch requires separate opaque/backface/frontface passes and remains excluded.
The example checks the actual source branch and the flag files rather than
using the authored HAIR_CAP count as proof of a pass.

## Compiled missing-input evidence

The witness material is the archive-relative path
`Data/Objects/Characters/Human/heads/shared/hair/mtl_var/f_undercut_hair_01/f_undercut_hair_27.mtl`,
submaterial `cap_m`. Its authored SoftIntersection is zero and all four source
texture slots are present. This is a dependency witness, not a claim that every
image, vertex stream and lobe input has passed binding.

Its source-normalised pixel key is `a40`. One matching cached module has
runtime flags SAMPLE0, TILED_SHADING and ALPHABLEND, with neither fog nor
forward deferred-data enabled:

`Hair@HairPS(GLa40)(RT40004004).shcb`

SPIR-V SHA-256:
`ca3feee911354a777a5bb1b465b4d68538778e57def0cdb7e7b0656ecf6b1495`.

The audit visits all 60 cached cap permutations (33 distinct pixel modules).
After specialising target one's alpha with the witness's supplied
SoftIntersection, every one has the same dependency set:

- `PER_MATERIAL.AlphaBlendMultiplier`
- `PER_MATERIAL.MatDifColor.w`
- `PER_MATERIAL._TintOverWrite_Opacity_fAlphaRef_GlowFactor.z`
- `cbInstanceBuffer.InstanceBuffer[*].forwardInstData.opacity`
- the two base texture-coordinate components
- `diffuseMap`

The depth image and its view inputs disappear after this supplied zero is
applied. The instance opacity remains. The audit also asks the existing
specialiser to bind this cone without instance opacity and requires a refusal
that names that field. Target zero's depth metadata is never used as opacity.

Material opacity and instance opacity are distinct factors in this cone.
Supplying the material's opacity cannot satisfy the instance input.
`SceneInstanceRecord` and `scene_instance_json` in
`crates/starbreaker-3d/src/decomposed.rs` carry no forward-instance opacity.
`ShaderGraphOptions` currently supplies no per-instance shader state either.
The task has no supplied instance-opacity capture. A source declaration of
an instance-buffer member supplies its type and use, not its current value.

The first missing input is therefore the per-instance value/state for
`forwardInstData.opacity`. An explicit state with provenance or a verified
static engine binding resolves this gate. This is not a request to change the
accepted closure fit. Other input and role proofs still have to pass after
this first gate is resolved.

## Gate 2: runtime scene/instance state after the supplied opacity

The owner supplied `forwardInstData.opacity = 1.0` on WOR-1069 as a lab input
for the `cap_m` / `a40` witness only. It is not game data and not an engine
rule. The example folds it as a labelled constant (`LAB_OPACITY`); no export
route, scene record, serializer or binding table carries it.

With it folded, the example cuts each of the 60 cached cap modules at the
light (the HairPBR light-resource list) and lists the colour boundary's
sources that are not light, mesh interpolators, material constants or the
four material textures. The 7 December 2026 LIVE run:

| Runtime input (source field) | Meaning in the decoded source | Modules |
|---|---|---|
| `ScatteringQueryResults[*].inscatterPtoV` / `outscatterPtoV` | atmosphere light added / kept between surface and camera, selected by `forwardInstData.scatteringQueryIndex` | 60 / 60 |
| `forwardInstData.instanceFlags` (bit `0x2`) | `IsAffectedBySunlight`: gates the sun term | 60 / 60 |
| `forwardInstData.nClipVolumeId` (+ `g_TiledForwardLightingResolution`) | clip-volume filter and tile address of the tiled light list | 44 / 60 (`%_RT_TILED_SHADING`) |
| `VolFog_Texture` + `g_VolFog_SamplingParams` | volumetric fog | 36 / 60 (`%_RT_FOG`) |

The witness module `Hair@HairPS(GLa40)(RT40004004)` needs the first three
rows (no fog). The existing specialiser refuses it at
`nClipVolumeId` ("mesh or view input in integer logic"); 16 modules without
tiled shading refuse at `instanceFlags`.

Other forward tables (HairPBR, GlassPBR, Illum, UIMesh, DisplayScreen) fold
scattering to an "assumed" no-fog constant. Accepted decision 7 keeps
unavailable runtime inputs refused for new routes, so these are not copied.
The second missing input is therefore this scene/instance state:
scattering, sun membership and clip-volume membership for the witness
instance. A supplied lab state or a verified engine rule resolves it.

**Decision (WOR-1105, owner, option A).** The witness uses a lab lighting
state, labelled as a supplied test input: in-scatter 0, out-scatter 1
(no atmosphere), `instanceFlags` bit `0x2` set (sun on), and every lab light
in the instance's clip volume. The decoded `DeferredClipVolumes` include
makes the binary weight `nClipVolumeId == light.stencilID` and defines
`RootVolumeStencilRef 0` (`IsOutsidePixel`). The lab state therefore uses
clip volume 0, the root (outdoor) volume: every lab light has stencil 0 and
sky irradiance applies, which Blender's world light stands for. No export
route, scene record or binding table gets a default for any of these values;
only the explicit prototype option supplies them.

After gate 2, the export route proves the rest on the witness. The vertex
stage binds `TEXCOORD1..4` through the existing vertex binding (no new
assumption). `tidy::hair::cut` splits the specular terms into two lobes by
structure. Contract v9 carries the lobes.

## The prototype (after both gates)

Opt-in only: `--shader-graphs --shader-graph-hair-prototype` (CLI) or
`ShaderGraphOptions::hair_prototype`. Without it, no `Hair` table exists and
nothing changes. The table `crates/starbreaker-shadergraph/data/Hair.prototype.json`
holds format rules only. `binding::hair_prototype::hair_prototype_table` adds
the lab state in code, and every lab value carries its provenance note.

- **Cut** (`crates/starbreaker-shadergraph/src/tidy/hair.rs`). A lobe is a lit
  `pow` whose exponent is the lobe's exponent node and whose base reads only
  that lobe's tangent. The lobe colour is the chain of light-free factors up
  to the sum of the two lobes. After the sum, only light may multiply. Each
  light kind (the tiled lights and the sun) must give the same colours. Terms
  without lobes are diffuse light, and they must share one albedo. On LIVE
  `Hair@HairPS(GLa40)(RT40004004)` the cut gives: primary colour =
  `specularMap * MatSpecColor` (min 0.045) times out-scatter; secondary colour =
  `SecondaryHighlightColor * diffuse albedo` times out-scatter; exponents =
  `2^(10 clamp(g) + 1)` and `2^(10 clamp(g) / SecondaryHighlightWidth + 1)`;
  rest = in-scatter. Check: `hair_compat_gate -- <Data.p4k> --cut 'GLa40)(RT40004004)'`.
- **Contract v9**: lighting type `hair_lobes`, outputs `hair_tangent`,
  `hair_exponent`, `hair_colour` and the three `_secondary` outputs.
  Translator `tidy-20`.
- **Blend**: SRC1_ALPHA. The opacity root is target-one alpha. The albedo, the
  lobe colours and the emission are multiplied by it, and
  `transmission = 1 - alpha`.
- **Refusals**: sorted and unsorted Hair have no pass (the table's only pass
  has `HAIR_CAP`). Any other blend, a term with one lobe, a lobe on both
  tangents, or a surface factor after the lobe sum is refused.
- **Add-on**: one Diffuse BSDF, two Reflection Hair BSDFs (longitudinal
  roughness `sqrt(2/(e+2))`, azimuthal 1, offset 0, each with its own tangent
  and colour), Emission and a Transparent BSDF coloured by `transmission`. The
  material property `starbreaker_translated_class` names it a compatibility
  prototype. The report class is `compatibility_prototype`, separate from
  `compiled_translation`.

What changes against the game: the highlight shape (the Hair BSDF lobe is
energy-normalised; Kajiya-Kay `pow(sin, e)` is not), the diffuse wrap (a
Diffuse BSDF instead of the wrapped N.L that averages the normal and the
vertex normal), and the probe light (Blender's world light instead of the
game's probes and sky irradiance).

## Validation

- Regressions written before the code, each seen failing first:
  `crates/starbreaker-shadergraph/tests/hair.rs` (cut and surface, 6 tests),
  `tests/hair_prototype_table.rs` (3 tests),
  `crates/starbreaker-3d/src/shader_graph/hair_prototype_tests.rs` (option,
  classification, LIVE witness graph, LIVE sorted refusal), a CLI flag test,
  `blender_addon/tests/test_translated_hair_lobes.py` (9 stub tests), and the
  headless Blender probe `translated_hair_lobes_blender_probe.py` (import, two
  refreshes, save and reopen, roughness checked in a Cycles pixel).
- Lab renders of the witness: `crates/starbreaker-3d/examples/hair_compat_lab.rs`
  writes the graph, the sidecar and the textures.
  `blender_addon/tests/hair_compat_lab_scene.py` imports them through
  `PackageImporter.import_scene` and renders. No game reference exists: no
  DataCore item or `.chf` uses this hair (character hair items use
  `hair_v2`), so there is no comparison with a game picture.
- The scope is the witness only. The cut was not run over the other 59 cap
  modules. The scope makes no family-support claim.

## Validation limits and retained work

The gate example builds in debug mode and runs against explicit LIVE. Its
checks require target-one alpha, preserve the instance dependency after the
supplied SoftIntersection fold, reject a residual depth dependency, and
require the existing specialiser to refuse the missing instance value.
WOR-1048's scalar-cut and source-one-alpha evidence remains applicable only
within its original scope.

TODO (input provenance; owner: shader binding maintainer): audit existing
`instance_floats` constants for forward-instance opacity in the GlassPBR,
Cloth, DisplayScreen, Layer, Hologram, UIPlane, Illum, Organic, UIMesh and
Monitor tables. They currently supply one without per-instance state. Track
the source binding or explicit preview-state replacement through WOR-1069 and
the controlling retirement work. They are not a licence for a new Hair
default and were not copied. The existing UI hardcoding guard does not cover
shader binding tables; a corresponding provenance guard remains required
before extending that category. This change introduces no such default.

The source loader also selects include descriptors by `.cfib` extension:
`Common.cfxb` and `common.cfib` are different files. The existing general
source loader's extension-free include lookup deserves separate follow-up;
no production lookup rule changes in this investigation.

Sorted passes, positive SoftIntersection, deferred occlusion and unsupplied
runtime inputs retain their refusals. Normal production routing, family
builders and defaults remain unchanged. Rendered owner acceptance and a
separate activation decision still follow prototype review.
