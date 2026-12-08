# Old Hair and projected Decal feasibility

This investigation starts at integration `aafe9cb4e` (WOR-1048).
It does not enable either family or change the audited baseline:
160,474 translated / 174,752 non-planet shading rows. No builder is removed.
Both families retain their `no binding table` refusal. The source-backed
implementation in this change is the missing `SRC1_ALPHA` blend operation.

## LIVE evidence

The material-input survey reads the archive supplied on its command line:

```sh
cargo run -p starbreaker-3d --example shader_family_inputs -- \
  "$HOME/projects/scorg_tools/StarBreaker/.game-data/StarCitizen_LIVE/Data.p4k" Hair,Decal
```

All 26,335 material files load. There are 4,234 Hair rows and 1,731 Decal
rows. Three Decal rows have `PLANET_DRIVEN_SHADING`; the non-planet opportunity
remains 1,728. These are material-file/submaterial records, not used-object
counts. The input survey preserves authored strings, including invalid values;
it does not apply defaults or claim that a compiled variant exists.

Current Vulkan source descriptors have cache version `0x00b222be`. The
`reconstruct` and `reflect` examples read `Hair`, `Decal` and `decalLib` directly
from LIVE. Decoded game source and compiled modules stay outside version control.

## Hair: a clean scalar cut needs a different lighting interface

Using the guarded production light cut and HairPBR's existing light-resource
list, the `litcut` survey finds:

| Entry | Cached permutations | Distinct modules sampled | Translated with light leaves |
| --- | ---: | ---: | ---: |
| HairPS | 64 | 36 | 36 |
| HairOpaquePS | 164 | 99 | 99 |
| HairTransparentPS | 184 | 117 | 117 |

The example's sample argument was 150 per entry. This visits every permutation
here (integer sampling stride is one), then deduplicates module bytes within
each entry. The 252 results are scalar translations with opaque lighting leaves,
not exported graphs or successful Blender materials. No experiment shim was used.

The probe previously searched only for uppercase target names. Hair writes
`SV_Target0`, so it printed an empty boundary. A failing regression reproduced
that error. Role checks and dumps now use the same case-insensitive semantic
lookup and reject a missing RGB target explicitly.

The current boundary contains source expressions for albedo, capped primary
reflectance, perturbed normal, both shifted tangents, both specular exponents,
diffuse wrap and secondary highlight colour. Direction-map and vertex-colour
variants add their authored dependencies. Parameter defaults must continue to
come from the active source declarations, not a copied table.

The engine's direct-light callback combines a wrapped diffuse term with two
shifted Kajiya-Kay highlights. Gloss and secondary width produce different
exponents. The secondary highlight uses secondary colour times hair albedo.
The normal and the vertex normal both participate in diffuse lighting. The
ambient/probe path also contributes. Extracting albedo and one smoothness value
cannot preserve these operations.

`tidy::lit::Roles` and `LitCut` describe one standard smoothness/reflectance
pair. Contract v8 has no outputs for two tangents, two exponents or diffuse wrap.
`runtime/importer/to_principled.py` maps lighting type `hair` to `_standard`.
This adapter is not an implementation of the old Hair callback.

The older assertion that a Hair BSDF is usable only on curves is too broad:
the current HairPBR hand port already connects `ShaderNodeBsdfHair` to a mesh
card's explicit tangent (`runtime/importer/hair.py`). That establishes a native
closure option, not equivalence to the old Kajiya-Kay and wrapped-diffuse model.

The default Hair technique is an opaque pass followed by separately culled
back/front transparent passes. `HAIR_CAP` and `UNSORTED` select a single pass.
The authored inventory has 1,572 `HAIR_CAP` rows and no `UNSORTED` rows; an
authored flag count does not prove the final engine-normalised pass selection.
Transparent opacity is **target one's alpha**. Target zero alpha can hold
signed depth metadata. The new internal `source1_alpha` blend selects the
correct scalar and implements `a * colour + (1 - a) * background`, including
scaling lit weights and emission. It lowers to existing contract outputs.

`SoftIntersection` is authored as zero on 3,957 rows and positive on 277.
Positive soft intersection reads `sceneDepthMap` in transparent passes; it
must refuse when that input is unavailable. Sorted multipass composition,
deformation, object opacity, fog and occlusion need their own valid bindings.
These counts are not promised recoveries.

The feasible source-backed portion is extraction of lighting-free expressions
and the exact blend. A complete route additionally needs a versioned multi-lobe
surface interface, per-variant role proofs and a Blender lighting adapter.
Native hair closures are a possible approximation; exact light evaluation is
not supplied by the current stock node interface. No Hair table is added until
that distinction and the missing inputs are handled.

## Projected Decal: receiver evaluation and scene placement are required

All 197 distinct sampled `ProjectedDecalPS` modules (212 permutations, sample
150, stride one) first refuse `ImageGather`. Implementing that instruction alone
would not make these materials exportable.

Reflection and `decalLib` establish these dependencies:

- `GBufferDepth` and neighbouring depths reconstruct the receiver position and
  projection derivatives. The shader clips the reconstructed point to a volume.
- `GBufferNormal` supplies the receiver's normal and lighting-model category.
  `ClipVolumeIndexRT`, instance visibility-area data, `IndoorCull` and
  `ObjectTypeCullMask` restrict which receivers are affected.
- The vertex stage supplies projector rotation, position, inverse scale and
  material information from `MassiveInstancing_DecalCB`. Ordinary mesh UVs are
  not equivalent to these inputs.
- With blending active, non-over albedo modes read `GBufferColor`, detail-normal
  blending reads the receiver normal, and specular/gloss overlay reads
  `GBufferGloss`. Colour, normal and specular/gloss have separate blend weights.
- Biplanar projection, sprite animation and POM introduce further dependencies.
  Planet-driven inputs remain separately classified.

The authored inventory includes 28 non-over albedo modes, 40 detail-normal
modes and 34 specular/gloss overlays. These counts overlap, exclude absent
parameter values, and precede source-default and runtime-flag evaluation.
They cannot be added to obtain a supported subset.

A sampled `admin_small_orison_a.socpak` has five editor Decal records but no
Decal class among its 30 CryXML entity records. Its IncludedObjects chunk has
287 type-1 records and five type-16 records, consumed exactly to section end.
The latter reference the decal-material portion of the material table and
are skipped by `included_objects.rs`. This is a concrete decoding lead, not
proof of every projector field. In particular, do not transplant an upstream
serialization layout: the historical
[CryEngine enum](https://www.cryengine.com/docs/static/engines/cryengine-3/categories/17399809/pages/17074494)
uses a different decal tag, and
[Lumberyard's serializer](https://github.com/aws/lumberyard/blob/master/dev/Code/CryEngine/Cry3DEngine/ObjectsTree_Serialize.cpp)
has a different field layout. Current Star Engine records need direct validation.

A valid static route would decode projector placement and order, evaluate the
projector over actual receiver points, apply volume/receiver exclusions, and
compose encoded receiver channels with their separate weights before lighting.
The importer must retain receiver identity through refresh and paint changes.
Depth-derived sampling and animated cases need explicit retained limitations.
Exporting a plane or a volume proxy with an ordinary alpha material does not
implement this route. Neither the scene contract nor the importer currently
provides the required projector-to-receiver composition path.

## Quality decisions and retained work

WOR-924 holds any proposed compatibility rule. No closure fit, flat decal plane,
invented depth/visibility value or missing texture default is selected here.
Compatibility results must have separate provenance and counts.

The remaining technical work is multi-lobe Hair extraction/interface/lighting
and sorted-pass composition; projector-record decoding; receiver composition
with independent G-buffer blend weights; and exact gather/filtering support or
an accepted static sampling rule. There are no new fully supported subsets in
this change. Existing named animated-input refusals remain intact.

Existing constants found during this work remain outside this change:
`builders.py`'s generic fallback alpha/roughness/anisotropy values and
`socpak.rs`'s light intensity/proxy factors. Their source provenance needs a
separate audit. They are not evidence for new Hair or Decal defaults and must
not be copied into a new adapter. The repository's current hardcoding guard is
UI-specific; an addon/exporter provenance guard is still needed for these
categories. A reusable MCP family-input inventory would also avoid repeating
the new example's full material scan for future research.

Validation logs, exact head and review disposition are recorded on WOR-1048.
Full family support and removal eligibility are not claimed by this feasibility
report or by the blend regression tests.
