# Shader replacement owner handoff (WOR-1057)

Prepared 6 December 2026 from reviewed step 5 head
`d34b6ca3857b324d363a1209a8cd09b567153b89`. This is a source and evidence
handoff. Replacement, acceptance of retained limits, final whole-branch
approval, integration and release parity remain open. **Removal list: NONE.**

## Refs and integration

The owner chose `feature/ui`, **no PR**, owner merge on
[WOR-937](/WOR/issues/WOR-937#comment-2b0b960a-a563-4270-9354-b273163f813b).
No merge target is pushed by this task. At preparation:

| Ref or reviewed issue branch | Exact head | Disposition |
| --- | --- | --- |
| Local `feature/shader-graph`, local tracking ref and live `backup/feature/shader-graph` | `aafe9cb4e2a2b8a394c6403587f0f6f03b7470d8` | Step 1 integrated |
| `backup/WOR-1048-hair-decal` | `f5ef15328f108290865670ad7bb632cd158a5f44` | Step 2 reviewed; owner integration pending |
| `backup/WOR-1049-prove-inputs` | `5e32615066d04c87b3ad555f79c304521f2f02c6` | Step 3 reviewed; owner integration pending |
| `backup/WOR-1054-family-readiness` | `d34b6ca3857b324d363a1209a8cd09b567153b89` | Step 5 approved; owner integration pending |
| Local `feature/ui` and live `origin/feature/ui` | `010789cd8abf4902990a76a10ef15de9522817f1` | Chosen final destination |
| `backup/WOR-1057-census-handoff` | See the source-linked WOR-1057 report | This snapshot/handoff; native source review before integration |

Step 5 contains step 1 and both reviewed step 2/3 heads. Do not apply their
ancestor changes twice. Step 4 was policy only. Before this refresh the
candidate differs from the recorded `feature/ui` base by 247 files,
+49,568/-472. This is a scope measurement, not whole-branch approval.
Re-read live refs and check the final integrated diff before merge.

The existing human-only readiness interaction
`7e527d1b-267a-40a0-87a8-4762e87fc5f0` on WOR-937 is pending. Its answer
precedes Elrond's final whole-branch tests/scope review unless the owner
chooses to omit that check. Native review of this prepared source does not
answer the card or replace that gate. No card was recreated or answered.

## Snapshot and validation scope

See [the inventory](README.md) for counts and machine-readable evidence.
LIVE identity: 162,451,169,280 bytes, 1,399,137 archive entries,
central-directory SHA-256
`e7a2af85345a20cf79fb7d662fecccb1061afd8658b92a147405b3cdb2489f73`.
All 26,335 material paths and 203,956 keys match the saved step 5 rows and
transitions. Step 5 verified the baseline keys, no duplicates and no unreadable
files. This refresh checks saved evidence, not every material from LIVE.

Sources: [WOR-1054 report](/WOR/issues/WOR-1054#document-report), revision
`7f80a577-827a-4e86-8abe-2d6ee72f153e`,
[census bundle](/api/attachments/fd4d4cb3-8160-4c1f-9401-d7e0b01f975a/content)
and [final validation bundle](/api/attachments/090f1f7e-33a5-4e25-b09a-72008cb97f79/content).
Use the final validation bundle's family table, not the earlier census table.
All 97 listed source-file digests were checked during this refresh.

The census ran at `56f85fb3ea4cfef03070ffecfdb4f24eab6200b5`.
Binding, translation, parsing and import-decision sources match the reviewed
head. Root geometry selection and paint operations are outside that census.
Rust checks ran at `d802b3e28abbb1e87670716eaa2e0553a70404b0`, whose `cli/`
and `crates/` trees match the reviewed head. Later paint/probe changes had
their affected gates rerun. These are reused receipts, not new runs at
`d34b6ca38` or the documentation refresh head.

| Gate | Applicable step 5 result and limit |
| --- | --- |
| Debug build / workspace | Passed; 2,761 passed, zero failed, 68 ignored with explicit LIVE test input |
| Fixture-complete add-on | 652 tests, zero errors/failures, 39 skips on Blender 5.3.0 and 5.2.2 LTS |
| Elrond independent checks | 1,038 Rust tests passed; same three external-layout add-on errors occur on base |
| Formatting / clippy | Inherited red |
| Synthetic strict lifecycle | Import, two refreshes, palette, wear, paint/restore and distinct object RTT images pass on both versions; synthetic EEVEE smoke passes |
| Normal LIVE ship lifecycle | 326 translated / 15 hand-port datablocks, 341 identities, 2,612 slots; two refreshes and both paint paths restore identity/images |
| Strict whole ship and geometry paint | Refuse missing object UI image on `Serial_Number`; no replacement supplied |
| Normal/strict generated character | 16 translated / one hand port; generated skin exports, but strict caruncle refuses `lighting model 0 has no lighting type` |
| Numerical subset | 398 keys, 372 built, 6,724 comparisons, zero mismatches; 26 context refusals (14 RTT, five decal palette textures, seven glass palette fields) |
| Old scene | Opens and refreshes twice; uses hand ports and incomplete old palette metadata |
| Screens / CRT / game parity | Terminal/door content observed; HUD sample blank; CRT/game matching unproved; turret IR negative-size refusals retained |
| POM / normal frame / micro-detail | Regression and synthetic checks pass; full LIVE skin micro-detail and engine-reference lighting parity unproved |
| GPU glass / whole-ship LIVE EEVEE | **NOT PASSED**; no GPU exposed; whole ship run cancelled with no result, exit 130 |

Lifecycle restoration and scalar/node agreement do not prove full family
lighting parity. Synthetic, CPU and character smoke cannot replace GPU proof.
[WOR-1055](/WOR/issues/WOR-1055) is now in progress with Glorfindel on the
GPU-capable runner, per its live 6 December update. No pass is posted yet.
Step 5's missing-device receipt describes that run's sandbox only, not the
whole host. The capability path remains open; no owner action is inferred.

## Retained dispositions

All 64 exact non-planet family dispositions remain. Keep every builder,
shared translated RTT/glow and decal helpers, dispatch, identity, palettes
and NoDraw. Old Hair lacks a multi-lobe, lighting and ordered-pass route;
Source1Alpha remains inactive. Projected Decal composes by default under the
owner's named compatibility rule (WOR-1078, built in WOR-1100):
instance opacity 1 and source order for overlapping boxes. Each decal draws on
its own decal mesh, the receiver faces inside its box (WOR-1630, the owner's
option B on WOR-1627), not in the shared receiver material. These decals are
counted apart from proved routes (`proved` 0), and the scene setting
`starbreaker_projected_decals` switches them off; see
[projector-composition.md](projector-composition.md). ScopePBR, effect, sky,
water and beam stay low priority, not accepted exclusions.

[WOR-924](/WOR/issues/WOR-924) retains the human-only eight-item interaction
`a13a2f78-0545-4d88-919c-6dabe4118a5e`, pending at preparation. Apart from
the projected-decal rule above, no new compatibility rule or retained quality
limit is accepted. Silence and the old
blanket card grant no acceptance. Read authenticated answers before dependent
activation. This refresh adds no quality choice. Existing builder/light
literals remain unproved preview debt.

[WOR-960](/WOR/issues/WOR-960#comment-ef5a0434-7115-4f1a-8ad2-92a35ce2c59f)
retains review nits: arithmetic probe versus managed routing coverage,
unobserved same-palette/different-sidecar case, formatting and disk pressure.
Resolver-normalization duplication and provenance TODO placement also remain
tracked. These are not newly established bugs.

Owner integration and readiness stay on WOR-937. WOR-1042 tracks the sequence.
WOR-633 stays open until implementation, retained limits and handoff all have
valid dispositions. This source may complete its own review while those
independent gates remain open.
