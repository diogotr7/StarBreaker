# Authored projector record preservation

WOR-1064 starts at `8e93a2c78`, containing `b71174b1c`. It extends the existing
IncludedObjects reader, which skipped type 16 by 136 bytes. It does not enable a
Decal shader binding, change a builder or claim additional supported shading rows.

## Evidence and scope

The explicit LIVE archive has size 162451169280 bytes and mtime
2026-11-25 12:35:00 UTC. The validation command reads it directly; no decoded game
content or extracted fixture is checked in. Synthetic unit-test values are
arbitrary and marked as synthetic.

Two independent container scenes support the field layout:

- `admin_small_orison_a`: 287 geometry records and five type-16 records.
- `orison_ind_lz_int`: 3,851 geometry records and 1,019 type-16 records.

Both sections consume exactly to their declared ends. Their editor indexes
contain five and 1,019 Decal entries respectively. The indexes carry names,
classes and GUIDs, not transforms or projector parameters. The shop layer path
in its editor index is absent from LIVE. No per-record editor GUID mapping is
claimed. Material references are checked against each chunk's own table and the
archive, not against asset names in production code.

All 1,024 rotations have squared norm within 4.45e-16 of one. With XYZW
quaternion rotation R and scalar s, every stored AABB half extent agrees with
`s * abs(R) * [1,1,1]` within 3e-14 metres. Transposing R instead produces up to
2.733 metres error. This checks the transform convention across tilted and
non-axis rotations rather than relying on identity rotations. Bounds centres
minus position have one constant offset per scene (roundoff within 3e-14).
The position remains in the container-local frame, inside its declared bounds;
the original AABB uses the authoring frame. No world placement is inferred by
subtracting a guessed scene-specific offset.

For these two samples, this establishes position storage, quaternion order/basis,
the source-size scalar, boundaries and material references. It does not establish the projector's UV/depth axes, render ordering or the meaning of
the remaining render-node/tail bytes. Those bytes are retained exactly. The
source-record order is preserved without assigning draw-order semantics.

## Verification

Run the reproducible validator with the explicit archive path and one or more
SOC archive paths. It prints hashes, counts and numeric residuals, not decoded
records or material names:

```sh
cargo run -p starbreaker-3d --example projector_records -- \
  "$HOME/projects/scorg_tools/StarBreaker/.game-data/StarCitizen_LIVE/Data.p4k" \
  'Data/ObjectContainers/PU/Shops/admin/admin_small_orison_a.socpak' \
  'Data/ObjectContainers/PU/loc/flagship/stanton/orison/orison_ind/orison_ind_lz_int.socpak'
```

The regression suite covers every truncated projector length, declared-section
bounds, invalid transforms/material indices, exact unknown-byte retention,
source order, scene/manifest propagation and explicit refusals. Unknown section
boundaries refuse projectors while retaining the existing geometry recovery.
A separate failing-before regression checks that a
projector-containing container cannot enter the old light-only parenting path
and lose its authored container transform.
The pre-fix run reproduced both a slice panic and silent acceptance of a
truncated type-16 record. See the issue report for exact commands, final heads
and build/export/Blender outcomes.

## Next composition step

Prove the remaining type-16 header/tail fields against the engine's projector
setup and authored visibility/projection settings. Establish receiver exclusions,
UV/depth axes and draw order without inferring them from array position. Then
add an explicit projector-to-receiver contract with separate colour, normal and
specular/gloss composition weights. The current retained records provide source
identity and placement for that work; their refusals remain active.

The pre-existing light proxy constants in `socpak.rs` remain tracked by
WOR-1049 and `retained-input-provenance.json`. They are not copied into this
route. Repeated type-16 inspection would benefit from an MCP record inspection
tool; adding it is a follow-up, not a renderer capability in this increment.

## Review correction: record framing and failure scope

The original review found that treating the legacy geometry cursor as a trusted
record boundary discarded 943 complete IncludedObjects chunks. Its apparent
168/184-byte geometry variants are minimum scan strides, not full record sizes.
The word before the section's float AABB is an internal render-node serialization
version. It varies independently of the CrCh chunk-table version, which is 1.
Observed geometry strides are 176 bytes for versions 8–11, 184 for version 12,
192 for version 13, 200 for version 14 and 208 for version 15. Nonzero bytes after
byte 184 in version 15 are geometry trailer data, not new record tags.

`included_projector_section.rs` walks these boundaries independently. It never
resynchronises to find projectors. An unrecognised tag, unsupported internal
version or truncated framed record explicitly refuses the section. One invalid
fixed-size projector refuses only that record. The legacy geometry recovery
scan remains in place so this increment cannot remove previously exported mesh
placements. Correcting that geometry scan and interpreting the additional
trailer fields remain follow-up work; its recovered tags are not evidence for
projector records. Unsupported chunk-table versions or byte order refuse only
the IncludedObjects chunk, preserving independent CryXML entities/lights/rooms.

The additive scene `projector_refusals` array preserves SOC/chunk identity,
record offset and reason through discovery and decomposed export. MCP inspection
also exposes parser refusals. Receiver composition remains unavailable.

Run the complete LIVE guard (a separate command from the two-scene validator):

```sh
cargo run -p starbreaker-3d --example projector_corpus -- \
  "$HOME/projects/scorg_tools/StarBreaker/.game-data/StarCitizen_LIVE/Data.p4k"
```

It compares every chunk's geometry count to a frozen base cursor from
`8e93a2c78`, reports the previous rejected head's projector set, and checks every
accepted projector's material, quaternion, rotated extent and exact byte
roundtrip. It prints aggregate results and refusal reasons, never game records.

The corpus check also corrects the earlier size interpretation. The scalar at
+120 is preserved as `source_size`, not a universal `half_extent`: 114,151 of
409,940 structurally framed records do not satisfy the two-sample uniform-box
hypothesis. All 409,940 have unit quaternions within 1.34e-15 squared-norm error
and reconstruct byte for byte. Every one of the rejected head's 298,298 records
occurs at the same boundary in the independent walk. This is boundary and raw
field evidence, not a universal projector-volume model. No bounds are derived
from that hypothesis in production.

There are 1,409 distinct authored material paths. Of these, 23 are absent from
LIVE (1,056 record references), and 37 existing files contain no `Decal` shader
row (40,669 references). Paths and table indices remain source data; neither
file absence nor shader-family membership is repaired or used to guess a
projector shape. For the previous head's records, 808 references lack a file,
39,388 reference a file without a `Decal` row, and 105,739 fail the uniform-box
hypothesis. The guard reports these limits instead of using them as an export
geometry filter. Receiver composition and source-volume interpretation remain
refused for all preserved records.

The full walk explicitly refuses 12 sections containing as-yet unframed record
types 9 or 26. Their geometry counts remain identical to base. These formats
must be proved before projector preservation can be extended to those sections.
