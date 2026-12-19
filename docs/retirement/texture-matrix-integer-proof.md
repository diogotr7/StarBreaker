# Texture, matrix and integer input proof (WOR-1049)

Base: `f5ef15328f108290865670ad7bb632cd158a5f44` (reviewed WOR-1048).
The issue report pins the final pushed head and validation receipts. This work
adds no Hair or projected Decal backend and removes no builder. Keep the audited
baseline: 160,474 translated / 174,752 non-planet shading rows, 14,278 hand ports.
These are material-file/submaterial rows, not used materials or unique variants.

## Evidence and reproduction

The LIVE archive is passed explicitly. Its size is 162,451,169,280 bytes; the
WOR-1032 archive-directory identity is retained in the evidence. Indexed rows
come from that issue's final refusal attachment. No full-head census is claimed.

`shader_input_audit <Data.p4k> <rows.json>` replays the full exporter and records
raw authored modifiers, current refusals and integer dependencies. Input rows
use `path`, `index` and optional `cause`; archived rows can use `material file`.
`--resources <comma-separated identifiers>` searches LIVE descriptors, including
includes. Its text is game content: keep it outside version control. The issue
bundle carries derived resource facts, file hashes and row results, not decoded
shader text. A reusable MCP resource-declaration/format audit remains useful;
this run could not use interactive MCP access approval.

The first replay covers 4,348 indexed rows: 2,308 empty-slot first refusals,
1,468 diffuse-matrix/vertex first refusals, 120 integer first refusals, 89 missing
texture-table rules and 363 other vertex/instance/decal inputs. An additional
348 rows cover screen glow and packed instance glow. These groups are disjoint.
Missing layer entries, unavailable layer files and missing texture files remain
separate causes. Their audited 1,041 and 706 counts are not added to this replay.

## Empty slots: no new default is proved

There are 1,801 sampled-texture first refusals and 507 height-size queries.
The existing table slots and matching LIVE declarations are listed below. A
resource alias identifies the binding, not the fallback image for an empty slot.
An actual white/black/normal DDS file in the archive does not prove slot selection.

| Family | Resource | Existing slot | Rows |
| --- | --- | --- | ---: |
| Illum | BlendMapTexture | TexSlot12 | 628 |
| Illum | DetailMap2Texture | TexSlot13 | 415 |
| Illum | HeightMap2Texture | TexSlot11 | 184 |
| MeshDecal | StencilMap | TexSlot7 | 261 |
| MeshDecal | TintModeTexture | TexSlot6 | 59 |
| MeshDecal | HeightTexture | TexSlot4 | 16 |
| HairPBR | OpacityMap / ColorMap / HairIDMap | TexSlot1 / TexSlot1 / TexSlot4 | 122 / 6 / 1 |
| UIPlane | emissiveTextureMat | TexSlot9 | 37 |
| UIMesh | NoiseTexture | TexSlot2 | 22 |
| HologramCIG | diffuseMap | TexSlot1 | 11 |
| Organic | MacroDiffuseMap / BlendMap | TexSlot3 / TexSlot1 | 11 / 8 |
| HumanSkin_V2 | wrinkleDiffuseAtlas / wrinkleNormalAtlas | TexSlot3 / TexSlot8 | 9 / 1 |
| HumanSkin_V2 | toneAdjustmentMaskTex | TexSlot7 | 6 |
| GlassPBR | decalTexture | TexSlot13 | 3 |
| LayerBlend_V2 | EmissiveMap | TexSlot15 | 1 |

The declarations are in the family descriptors and `MeshDecalParams`,
`OrganicBlendParams`, `HumanSkinWrinkleBlend_V2`, `glassLib`, and
`LayerBlendParams`. They provide texture usage, sampling and slot aliases.
They do not establish per-slot engine fallback pixels or dimensions. Retain all
2,308 refusals. No missing layer is copied or assigned a value.

Two resolver defects have failing-before regressions and fixes:

- An `absent` rule is used only when the slot has no authored source. A named
  missing export or unsupported virtual source keeps its own cause. A file-read
  failure already refused and continues to refuse.
- Constant channels no longer create an assumed 1 x 1 source size. Constant
  samples do not prove dimensions or aspect ratio. One replayed Layer row now
  exposes an unavailable height-size query. This is a stricter refusal, not a gain.

Existing absent-channel assumptions are not expanded or reclassified as
source-backed defaults. Their compatibility policy belongs to WOR-924/step 4.

## Matrices and instance inputs

Of the 1,468 indexed diffuse-matrix first refusals, 1,456 have no static diffuse
matrix. Authored oscillator/rotation modes require time or runtime state. The
remaining 12 are Organic affine/world-space combinations that depend on instance
world-transform rows. The current material record supplies no proven equivalent
binding. Retain these refusals; no identity matrix, zero time or object scale is
substituted. `ModificatorTC`'s matrix enable cell does not license an identity
when the authored modifier is animated. Invalid authored values stay invalid.

The exact 17 WOR-1036 path/index pairs are checked separately. All retain their
animated `MatDecalOverlayTCMatrix` refusal. They are not recovery candidates.
A different group of 17 HologramCIG diffuse-animation rows must not be confused
with these pairs merely because its size is also 17.

The additional vertex/instance rows need authored wind/view deformation,
instance world transforms, view-angle opacity or animated decal coordinates.
The 346 DisplayScreen glow rows still have no source value for entity runtime
glow. Two more rows need the packed instance glow word. Source shader arithmetic
is known; that does not supply the missing entity state. No preview brightness,
view vector, depth or state is invented.

## Source-declared resources

`glassLib` declares `frostMaskTexture` as `$TexSlot14`; `UITexSlot=12` is editor
ordering, not the resource slot. Bind TexSlot14 with no absent value. All eight
indexed rows then expose an empty-slot refusal.

`InteriorParams` declares `InteriorLightTintMap` as `$TexSlot13`. Bind the real
slot with no absent value. The companion room/layout/tint/mask declarations supply their real slots too;
all are bound without defaults. Its ten indexed rows expose further interior
inputs and finally the unavailable `envMapCUBE` probe input. No static
environment cube is invented. The final replay records that named refusal.

Illum includes `HologramDevice`, which declares `screenNoiseMap` at
`Engine/EngineAssets/Textures/interference.dds`. Bind that actual engine file.
All 47 indexed rows then expose the unsupported fourth view component
`CB_PER_VIEW_COMMON.g_RenderOffsetAndScale.w`.

`AnimGlowPulseTexture` has a `$Custom5` alias in Illum. Its 16 first refusals
remain until the resource-slot alias is proved. An editor UI index or a similar
HardSurface declaration is not that proof. UIMesh's eight `sceneDepthMap` rows
need the live deferred-depth target; no static depth image is substituted.

## Integer bounds

All 120 indexed MeshDecal tint maps have UNORM formats: 117 BC1 and three BC3.
The source wear expression is `1 - floor(alpha)`. Its range is [0, 1] for these
textures. Source-format metadata now reaches the numeric range pass. Only known
unsigned normalized BC formats establish [0, 1]. Signed, floating-point,
unknown and runtime images supply no new proof. Normal/gloss repacks are also
conservative: a primary header alone does not prove attached-alpha bounds.

The existing integer guard remains. It still checks every emitted intermediate
and comparison operand against the exact f32 integer interval, with separate
unsigned conversion and wrap checks. The new test compares the lowered result
against the scalar interpreter at texture endpoints and interior samples; unknown
image bounds still refuse. No clamp is added to the shader expression.

Eight indexed rows now produce exporter graphs (four unique variants), all with
legacy absent-texture assumptions: GlossTexture and both wear textures on all
eight; BlendTexture on six; SpecularTexture on two. They are eight unaccepted
compatibility candidates and zero assumption-free compiled additions. WOR-924
records the exact rules; this issue does not accept them. The remaining 112 refuse:
86 indices come from float-to-integer UV paths before bounded tint selection;
26 come from a vertex-colour input with no supplied format-bound proof. An
unbounded UV or unproved vertex-colour interval does not prove the intermediate
conversion exact. SPIR-V float inputs alone do not establish a vertex format. Source
UI ranges and finite proof trials are not runtime bounds. Further recovery needs
an exact conditional lowering or a genuine mesh-input bound, not a weaker guard.
The issue report separates exporter success from legacy compatibility assumptions.
`tidy-19` invalidates old graph/refusal caches. Contract v8 has no new fields.
WOR-1116 (`tidy-21`) recovers the 112 with a conditional bound and the export's
u8 vertex colour, not a weaker guard: see the shader graph contract, "Integer
logic on mesh floats". The LIVE MeshDecal census then has 0 `integer_range` rows.

## Step 2 carry-forward and provenance triage

Workspace testing now executes the litcut example's case-insensitive semantic
lookup regression, including missing, partial and falsely prefixed targets.
Fixture helpers use the DataCore name `ARGO_MOLE`; a failing regression checks
both helpers without running an export during test import.

`retained-input-provenance.json` is extracted from the base source. It tracks
legacy fallback alpha, roughness and anisotropy, plus the bump, IOR, transmission,
emission and subsurface values in the same route. It also tracks the exporter
light intensity scale and ambient proxy factor. Radagast owns source/calibration
triage. Exact TODOs are at both production sites. No value is copied into a new
route or represented as an engine default. WOR-924 records the owner-quality
choice; no new compatibility value is accepted here.

`test_input_provenance.py` guards the registered fallback function's literal
socket writes/roughness selection and the exporter's intensity/proxy constants.
This is scoped coverage, not a repository-wide provenance proof. Moving a rule,
adding a different route or registering another category still requires source
review. The sunset is source-backed bindings/calibrated units or route retirement.

Source1Alpha has no production Hair binding. Future activation must test the
real selected pass's blend state, including target-one alpha and pass ordering.
Full old Hair still needs the multi-lobe interface and lighting adapter. Projected
Decal still needs projector decoding and receiver composition. Step 5 retains
combined-head lifecycle and removal proof; no family gains removal eligibility.
