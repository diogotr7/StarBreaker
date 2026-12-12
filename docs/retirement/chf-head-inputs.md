# Generated CHF head inputs (WOR-1008)

The shipped `Libs/CharacterCustomizer/masculinedefault.chf` failed to
translate its customized `HumanSkin_V2` head on LIVE, 5 December 2026:
`not supported: input without a value: PER_MATERIAL.TattooNumTilesU`.

The CHF merge was not missing a tile override. Its DataCore customizer
adds `%CUSTOMISATION_ADVANCED`, which includes `HumanSkinMakeup`. That
include declares tattoo and makeup tile defaults using an object macro.
The defaults reader parsed only numeric literals and dropped the macro
initializers. The body graphs reported by WOR-1005 did not establish that
the generated head had all its required inputs.

The generic fix expands object-like macros at each parameter declaration,
using the definitions active at that point and following includes. It
rejects cycles and leaves unsupported expressions unbound. It neither
invents tile counts nor selects a rule by asset name. Binding selection
version 11 invalidates earlier cached graph/refusal results.

Regression evidence:

- `defaults_expand_object_macros_at_the_declaration` failed before the fix.
  Its synthetic values check aliases, redefinition, includes, vector
  initializers, undefined macros and cycles.
- `customized_default_heads_have_shader_graphs` failed before the fix with
  the exact LIVE refusal. It checks the shipped masculine and feminine
  defaults through DataCore flag resolution, CHF merge and graph emission.
- `skin_blemish_v1.json` moves the retained skin builder's literal melanin
  endpoints and luminance limits into an extracted resource. Its adjacent
  provenance note gives the live validator and flags the remaining hand-port
  algorithm/default copies. The offline guard failed before that move.

Fresh LIVE export and Blender evidence, 5 December 2026:

- The masculine default was exported at LOD0/TEX0 with shader graphs.
  All four `HumanSkin_V2` records translated. The generated head's variant
  was `2bac0f7fd2660c17`.
- Blender 5.3.0 imported and refreshed 17 used materials: 16 translated,
  with only the Eye caruncle using its retained hand port (translated since
  9 December 2026; see the update below).
- The head graph passed the Cycles probe at three points: 33 scalar
  comparisons, worst relative error `3.58e-7`, and a finite complete
  material. One probe result was set aside; this is not evidence that
  every output or every customization state has been checked.
- The add-on stub suite passed 633 tests with 64 skips when the existing
  shared export fixtures were supplied to the test process.

Retirement residue on 5 December 2026: `Eye` submaterial
`shader_caruncleblend` in the same character had the refusal
`lighting model 0 has no lighting type`.

Update, 9 December 2026 (WOR-633 retirement): the caruncle now translates.
`data/Eye.json` names `EYE_CARUNCLE_BLEND_OVERLAY` as the table's
`decal_flag`: the G-buffer pass always blends it onto the eye below
(`SetGBufferBlending(.., 0, fDiffuseBlend, 0)`), so the fourth channel is an
opacity, and lighting model 0 maps to `standard`. The graph is a blended
decal with an `alpha` output. LIVE regression:
`crates/starbreaker-3d/tests/eye_caruncle.rs`. The generated head check
still does not establish full-character strict-mode readiness. No family
builder was removed here. DisplayScreen glow provenance remains on WOR-924.
