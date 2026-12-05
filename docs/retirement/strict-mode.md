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

## Proof status from WOR-1005

The synthetic Blender 5.3 probe `tests/strict_lifecycle_blender_probe.py`
checks the public import, two refreshes, palette change, wear rebuild,
paint sidecar switch and paint restore paths. Two screens share a graph
and use distinct render-target images. It checks the updated wear value
and renders the skin, ship surface, screen, glass and decal test planes.
These synthetic renders establish lifecycle behaviour. LIVE visual parity
and the full-family removal decision remain open.

The fresh shipped masculine-default CHF export exposes a generated head
refusal for `PER_MATERIAL.TattooNumTilesU`. WOR-1008 tracks the investigation.
TODO (WOR-1008): audit the retained skin builder's literal melanin endpoints
and blemish luminance constants against extracted, live-validated fixtures.
The retained screen builder's glow value is already on the WOR-924 card.

WOR-1007 tracks write quota errors that interrupted workspace tests, the
full LIVE census and the Aurora export. No completed fresh denominator or
LIVE ship render is claimed. All family builders remain. Resume those
checks before proposing a family for removal.
