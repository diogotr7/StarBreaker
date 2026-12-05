# Retirement inventory (WOR-949)

The material inventory for the retirement of the hand-made material builders
(plan: WOR-924, section 1). LIVE data of 4 Dec 2026, `feature/shader-graph`
`85a848862` plus the inventory tool of WOR-949. Recounted after WOR-950
(MeshDecal: the palette entry chosen at run time and the constant grey
reflectance): non-planet graph 159,993, hand port 14,759. Recounted after
WOR-956 (on `feature/shader-graph` with WOR-951 to WOR-964): non-planet graph
162,240, hand port 12,512; no material that had a graph lost it.

Recounted after WOR-973 (massive-instance words and the probe of a massive
instance): non-planet graph 162,255, hand port 12,497 (15 more graphs, none
lost).

Recounted after WOR-980 (proof of `SmoothStep` trials) against
`feature/shader-graph` `241921d9c`: non-planet graph 160,474 against
160,473, hand port 14,278 against 14,279. The one new graph is
`Nasty_water_2` (GlassPBR); no material lost its graph. The lower total
against WOR-973 was already on the base.
WOR-1028 kept the source gaps left after WOR-980 (about 67 materials) on
the hand port; see "Kept on the hand port after WOR-980" in
`docs/shader-graph-contract.md`. No code changed, so the counts are the same.
WOR-951 gave each texture and layer refusal its reason in brackets (empty
slot, file not in the game data, no layer, and more; see "Missing data and
missing rules" in `docs/shader-graph-contract.md`). The counts did not change. `fixtures.tsv` is
still the list of WOR-949.

Generated character materials are a separate check from the archived `.mtl`
inventory. See [CHF head inputs and retained skin provenance](chf-head-inputs.md)
for WOR-1008 and the existing Eye caruncle refusal.

See [paired UI passes and forward screens](uimesh-screen-passes.md) for
WOR-1006, its two-family census and the nine retained UI source refusals.

- `result-LIVE-2026-12-04.json`: counts (planet or not; graph, hand port or
  no draw), the causes of each shader, and the materials that have a graph only
  when the object has a palette.
- `refusals-LIVE-2026-12-04.tsv.gz`: one line for each material that a
  hand-made builder builds: planet input, shader, builder, material file,
  index, submaterial, flags, cause.
- `fixtures.tsv`: up to 3 materials (different files) for each non-planet
  shader and cause. `fixture-files.txt`: their material files.

## Run again

```text
cargo build --release -p starbreaker-3d --example shader_variants
# 28 shards (k = 0 to 27), 14 at a time: about 2 minutes for each batch of 14
CENSUS_SHARD=k/28 shader_variants <Data.p4k> --inventory <dir>
python3 blender_addon/tests/translation_inventory.py <dir> <dir>/result.json <dir>/refusals.tsv
```

For one fix, check only its fixtures (a few seconds):

```text
shader_variants <Data.p4k> --families <Family> docs/retirement/fixture-files.txt
```

The import decision is the add-on's own code (`template_plan_for_submaterial`,
`TranslatedMixin._translation_for`), run with the test suite's stub `bpy`.
Texture files of a graph count as exported. The palette has every part, and a
second run with no palette gives the palette-only count.
