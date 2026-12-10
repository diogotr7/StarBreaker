# chf_manual_names.tsv — provenance notes

Companion to `chf_manual_names.tsv` (read by `src/name_hash.rs`). Update this
file in the SAME commit as any change to the table.

A CHF file names its material slots, submaterials, parameters and colours by
a 32-bit hash. Most are the CRC32C of a string that we know (the
`KNOWN_NAMES` list in `src/name_hash.rs`: shader parameter names and
submaterial names from the game's `.mtl` files). The rows of this table are
the hashes that are not. Before WOR-1437 they were a hand-written list in
`name_hash.rs` and a second hand-written map in
`starbreaker-3d/src/character/material_overrides.rs`.

## Kinds

| Kind | What the game data holds | What is ours |
|---|---|---|
| `slot` | The attachment name (the `attachmentName` of `CharacterSerializationSettingsPreset.materialSettings` and of `EntityComponentCharacterCustomizerParams.customizableMaterials`). The hash is `CRC32(lower(attachment))` (IEEE, not CRC32C). | The label (`Head Material`, `HairDyeMaterial`, …). It is only a display name for `chf to-json`; the exporter binds slots by hash. |
| `colour` | Nothing (see "Search"). The shader parameter that each key sets is inferred, see "Evidence". | The label and the parameter. |
| `label` | Nothing. These are submaterial names of entries in real CHF files whose string is unknown. | The label only. The exporter applies a slot's entries by the customizer's submaterial index, not by this name. |

`0x4bf04996` (`universal_scalp_itemport_skinitemport`) was cracked in
WOR-1437: it is the CRC32 of that attachment name (A0 audit, WOR-1435, listed
it as unknown). The first run of the validator found that the label
`BeardDye` (`0x8792319b`) is the CRC32C of the DataCore string
`facial_hair_001`; the row moved to `KNOWN_NAMES` (`BeardDye` still parses,
`LEGACY_NAMES`).

## Search (why the colour keys are not derived at run time)

- `cli/examples/crack_chf_hashes.rs` (before WOR-1437; the count is from the old code comment): the CRC32C of each DataCore
  string (463,829 strings in game build 4.10), as is and lower case, matches
  no colour key.
- WOR-1437: CRC32 and CRC32C of the candidate parameter names (`FinalSkinTone`,
  `IrisColor`, `DyeColor`, `BaseTintColor`, `Makeup1DiffuseR`, …), as is and
  lower case, match no colour key.
- The validator (below) repeats the DataCore search with both CRC32 and
  CRC32C each time it runs with game data.

## Evidence for each colour's parameter

- The only colour of the head and body presets is `FinalSkinTone`
  (`shaderParamsToExport`), and `BodyColor` is the only colour of the body
  slot: `BodyColor` = `FinalSkinTone`.
- The eye preset (`CharacterSerializationParams_EyeColor`) exports one
  parameter, `IrisColor`: `EyeColor` = `IrisColor`.
- The makeup: the head presets export `MakeupNDiffuseR/G/B` for layers 1, 2
  and 3, and `textureSlotsToExport` names the layers (`Makeup_1` slot 13,
  `Makeup_2` slot 14, `Makeup_3` slot 15). The default female CHF has the
  eye texture in slot 13 (`makeup_eyes_01`), the cheek texture in slot 14
  (`makeup_blush_4x8_01`) and the lip texture in slot 15 (`makeup_lips_05`):
  `Eye` = layer 1, `Cheek` = layer 2, `Lip` = layer 3. Colour 1, 2, 3 of a
  region = the mask's red, green, blue channel.
- Hair: colour 1 of the stock beard equals its `.mtl` `DyeColor` (same
  `DyeAmount`), colour 2 is white where the `.mtl` `BaseTintColor` is
  `1,1,1` (test `hair_dye_colours_are_named_after_their_shader_params`).

Not verified against the game: the makeup channel order and the makeup region
to layer map were not checked in game screenshots.

## Validator

`crates/starbreaker-3d/tests/chf_manual_names.rs`:

- always: each `slot` row's hash is the CRC32 of its attachment name; each
  `colour` row has a parameter.
- with game data (`SC_DATA_P4K`): each slot's attachment is an attachment
  name of a preset or of the customizer; each colour's parameter is exported
  by a preset; and no DataCore string hashes (CRC32 or CRC32C, as is or lower
  case) to a `colour` or `label` row. If that last check fails, the game data
  now holds the name: derive it from the data and delete the row.

## Sunset

Delete a row when the game data gives its name (the validator fails first).
