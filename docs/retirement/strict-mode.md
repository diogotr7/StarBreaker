# Strict material verification

Set `STARBREAKER_STRICT_TRANSLATED=1` in the environment of the Blender
process before opening a package. It stays active across imports, material
refresh, paint rebuilds and changes to wear. It does not change the saved
material-source setting. A request for `Hand port` therefore fails too.

All hand-made family entry points in `BuildersMixin`, `SkinMixin` and
`HairMixin` raise `LegacyBuilderError` before shading work. The error names
the method, material and translation refusal (when a decision was recorded).
Cached hand-port materials are stale in this mode, so reusing a previous
material cannot bypass verification. Missing object render-target images
also fail instead of silently using the screen builder.

NoDraw is common visibility handling rather than family shading. It remains
available in strict mode. The mode has no silent exemptions for planets or
unsupported families. Select non-planet inputs for retirement checks; a
full package can fail when any of its records is unsupported.

Shared dispatch, material identity, palette scopes and NoDraw live in
`runtime/importer/material_build.py`. Blend/shadow/backface settings already
live in `MaterialsMixin._configure_material`, and surface output wiring in
`DecalsMixin`. Keep those when removing builders. Translated decal host
composition and RTT/glow helpers still share `builders.py`; deleting that
whole module is not safe.

Use a fresh Blender process for each package, refresh it twice, switch to a
paint with another sidecar, change the palette and wear, and check each
object render-target image. A passing subset or a numerical graph proof
is not proof that every material of a family can retire. The owner decides
family removal on WOR-924. This step does not remove family builders.

## Current proof status (WOR-1054 / WOR-1057, 6 December 2026)

**Removal list: NONE.** The [current inventory](README.md) records 159,278
exporter-translated / 15,474 hand-port rows. The [owner handoff](owner-handoff.md)
links exact receipts, all 64 family dispositions and open gates. Strict whole
ship still refuses the missing object UI image on `Serial_Number`. Generated
skin now exports, but strict character still refuses the Eye caruncle:
`lighting model 0 has no lighting type`. (Fixed 9 December 2026: the
caruncle translates as a blended decal, see
[chf-head-inputs.md](chf-head-inputs.md).)

Synthetic lifecycle, normal LIVE identity/paint restoration and the numerical
subset pass. GPU glass and whole-ship LIVE EEVEE are NOT PASSED. These passes
do not prove full family lighting parity or permit builder removal. WOR-937's
readiness choice and final whole-branch review remain.

## Historical proof from WOR-1005 (5 December 2026)

The following is the earlier WOR-1005 receipt, not current coverage or current
blockers. The generated TattooNumTilesU blocker described here was later fixed.

The synthetic probe `tests/strict_lifecycle_blender_probe.py` passes in
Blender 5.3.0 and 4.5.17 LTS using Cycles. It checks public import, two
refreshes, palette change, wear rebuild, paint sidecar switch and paint
restore. Two screens share a graph and keep distinct render-target images.
The numerical graph test also passes on both versions. A separate 5.3.0
EEVEE smoke run passes the same lifecycle and renders all six test planes.
These checks establish lifecycle routing, not visual parity with the game.

Fresh LOD0/TEX0 LIVE Cycles smoke renders cover an Aurora package, screen,
glass and decal, and the shipped masculine-default character, body skin,
brows and eye overlay. Complete-package imports still need hand ports:

- Aurora initially uses 339 translated materials and two hand ports;
  each refresh uses 340 translated materials and two hand ports. Strict
  import stops at the serial-number MeshDecal because its object has no
  render-target image. The other hand port has no exported graph.
- The character uses 15 translated materials and two hand ports. Strict
  refresh stops at the generated head, whose graph export refuses
  `PER_MATERIAL.TattooNumTilesU`. The eye caruncle also has no graph.
  WOR-1008 tracks the source gaps.

These low-sample CPU images show that rendering completes. They do not
establish game parity, glass GPU cost, or full EEVEE parity. The saved
WOR-954 review-audit checklist remains part of the release handoff.
The inspected screen sample shows a plain panel, so it does not prove
authored screen content or CRT pixel layout.

The LIVE refresh check found that mutable display names entered generated
decal-host identity hashes. A regression first failed in all five variant
paths. Identities now use semantic base/host keys. A fresh Aurora import
and two refreshes preserve the complete identity set. RTT_Screen and
Decal_Glow_Linked can change display-name suffixes without changing identity.

The add-on suite passes 642 tests, with 64 skips; the three existing shared
export fixture tests were pointed at the real fixture in the test process.
The full workspace tests pass (2,680 passed, 65 ignored). Rust formatting
and clippy still fail in unchanged Rust files; clippy stops at the existing
approximate constant in `starbreaker-blend/src/custom_normals.rs`.

TODO (WOR-1008): audit the retained skin builder's literal melanin endpoints
and blemish luminance constants against extracted, live-validated fixtures.
TODO (WOR-1015): audit the retained virtual-tint decal helper's literal
colour and opacity defaults. The retained screen builder's glow value is
already on the WOR-924 decision card.

WOR-1007's capacity repair allowed the interrupted checks to resume. The
completed LIVE census covers all 26,335 material files and 203,956 unique
rows. Of these, 161,995 non-planet rows have graphs, 12,757 need hand ports,
25,726 are NoDraw, and 3,478 are planet refusals. Its file list matches an
independent archive-directory read; all chunk and refusal counts validate.
The WOR-1005 proof document records the scope and downloadable evidence.
Import-decision inventory counts assume a complete palette and exported
texture files; they cannot prove object RTT bindings or generated CHF
material coverage. The separate character proof records the latter.

At WOR-1005 the removal list was also none. All family builders remain.
Strict mode can be disabled by unsetting its environment variable. Normal
version control retains the prior behaviour. Current integration authority
and source readiness are recorded in the owner handoff above.
