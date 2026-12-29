# Retirement inventory (WOR-1057)

Current derived snapshot: 6 December 2026, from reviewed WOR-1054 source
head `d34b6ca3857b324d363a1209a8cd09b567153b89`. **Removal list: NONE.**
This refresh reuses step 5 evidence; it is not a new game-data run.
See [owner handoff](owner-handoff.md) for refs, validation and open gates.

| Non-planet shading rows | Count |
| --- | ---: |
| Denominator | 174,752 |
| Exporter-translated | 159,278 (91.145%) |
| Hand port | 15,474 |
| Emitted with recorded unaccepted assumptions/runtime gaps | 155,106 |
| Remaining emitted output: UNPROVED | 4,172 |

The two emitted classes are disjoint and sum to 159,278. The global proved
compiled-only total remains unmeasured. There are zero newly proved
assumption-free additions and zero accepted new compatibility rows. Eight
unaccepted MeshDecal candidate rows use four main variants. The 19,042 distinct
main keys and 2,262 no-parallax keys are variant units, not material rows.

NoDraw (25,726) and planet refusals (3,478) stay separate. These are archived
material-file/submaterial records, not used ship or character material counts.
Inventory decisions assume exported textures and a complete palette. They
cannot prove object RTT images or generated CHF material coverage.

The audited historical baseline was 160,474 translated / 14,278 hand ports.
Transitions: 159,270 translated unchanged, 1,204 losses, eight gains, 14,169
refusals with the same first cause and 101 with a changed first cause.
Of the losses, 1,202 Layer rows now refuse missing `size(LayerHeightSampler).x`
table slots (since WOR-1218 they translate again: `$TexSlot3` is `TexUsage = Height` and takes
the `$Height` default). Two GlassPBR rows refuse unsupported `$OceanNormalMap` (since WOR-1115 they get the
shared missing-data graph, cause `runtime_value`; still no translation).
Preserve these guards.

- [result-LIVE-2026-12-06.json](result-LIVE-2026-12-06.json): counts, every
  first refusal cause, family counts, transitions and assumption classes.
  Palette-only graph counts were not measured by the compact step 5 artifacts;
  old palette-only values are not carried forward.
- [refusals-LIVE-2026-12-06.tsv.gz](refusals-LIVE-2026-12-06.tsv.gz): exact
  step 5 compressed refusals, including planets (18,952 total).
- [family-readiness-LIVE-2026-12-06.json](family-readiness-LIVE-2026-12-06.json)
  and [TSV](family-readiness-LIVE-2026-12-06.tsv): final validation bundle's
  64 exact non-planet family dispositions. JSON is byte-identical; TSV uses
  LF line endings with unchanged records. All removals
  remain refused. `first_refusal_causes` lists up to three largest causes per
  family; the result file contains all causes.
- [gains-LIVE-2026-12-06.json](gains-LIVE-2026-12-06.json): exact eight
  unaccepted candidate keys and their four main variants from step 5.
- [snapshot-LIVE-2026-12-06.json](snapshot-LIVE-2026-12-06.json): archive
  identity, source applicability, attachment IDs, input/output SHA-256 values
  and the canonical digest of all 203,956 keys.
- `fixtures.tsv` and `fixture-files.txt`: historical WOR-949 sampling inputs,
  not the current complete refusal list.

The obsolete 4 December result/refusal pair is replaced by this dated pair.
Earlier inventory totals (159,993, 162,240, 162,255) and the later 160,474
baseline describe earlier source. Git retains those historical snapshots.
[CHF head inputs](chf-head-inputs.md) and [paired UI passes](uimesh-screen-passes.md)
retain their own dated evidence.

Exact reproduction commands are in the
[step 5 census bundle](/api/attachments/fd4d4cb3-8160-4c1f-9401-d7e0b01f975a/content)
and [final validation bundle](/api/attachments/090f1f7e-33a5-4e25-b09a-72008cb97f79/content).
Read `source-applicability.json` and `REPRODUCE.md` first. The census ran at
`56f85fb3e`; Rust validation ran at `d802b3e28`. Source equivalence makes
those receipts applicable to the reviewed head. This documentation refresh
changes no runtime source and requires no release build or re-export.

## Tools for a family retirement task

Use these instead of hand-written shard loops and probe scripts (WOR-1209).

| Need | Command | Time |
| --- | --- | --- |
| Census of one or more families, with the rows that changed against the base | `uv run python scripts/shader_census.py <Family> --base feature/shader-graph` | 1–6 min; a cached tree is instant |
| Census of every family (does my change touch other families?) | `uv run python scripts/shader_census.py --base feature/shader-graph` | about 5 min |
| New game build: refusals that the stored baseline does not have | `uv run python scripts/shader_census.py --p4k <Data.p4k> --baseline` | instant if the archive did not change, else 15 min (`--shards 6`) |
| Ship import proof: export (always with shader graphs), headless Blender, count per family | `scripts/build-release-cli.sh`, then `bash scripts/shader_import_probe.sh aurora_mk2 "$PAPERCLIP_RUN_SCRATCH_DIR/ships" <Family>` | 3–5 min |

- The census caches each result in `target/shader-census/`, keyed by the git tree
  of `crates/` (uncommitted changes included), `Cargo.lock`, the family list and the
  p4k. A squash merge keeps the tree, so the base census of the next task is the
  head census of the last one. Run the same family list on head and base.
- The census builds the base itself in a temporary worktree when it has no cached
  result. Do not revert your files to measure the base.
- `--baseline` compares with `shader-census-baseline.json` in this folder and lists
  each new class of refusal (family and reason) with an example material and the
  path of the refused shader. Exit code 3: there is a new class. After its issues
  are filed, `--write-baseline` stores the new state. Commit only that JSON file:
  the shaders (`target/shader-census/<key>/spirv/`) are game content.
- `shader_import_probe.sh` prints `PROBE {json}` (translated / missing_data /
  hand_port for each family, hand-port names, the translation report) and
  `HAND_PORT: <n>`. A retired family is done when its `hand_port` count is 0.
- Blender: `$BLENDER_BIN`, else `blender` on `PATH`, else `/snap/bin/blender`.
- `Data.p4k`: both tools take `--p4k`. Without it they use `SC_DATA_P4K`, then the
  standard Linux install root under the account's home folder.
