# No hard-coding: full rules

Moved from `AGENTS.md` §Coding Practices (WOR-2067). `AGENTS.md` keeps the
short form; this is the complete text. Read it before adding any constant,
fallback, colour, size or name match, and before any UI matching work.

- **Never hard-code workarounds for specific assets.** Do not gate
  logic on a particular object name, mesh name, material name, ship
  name, texture path, socpak, item ID, exact instance suffix, or magic
  number. If one asset misbehaves, find the generic property of its
  category (NMC node metadata, transform basis, geometry flags, shader
  family, blend mode flag, alpha usage, chrparams event type, etc.) and
  fix the rule for the whole category. If the structural rule is not
  known yet, stop and investigate it; do not commit a name-matched
  workaround as a "temporary" fix. Named-asset branches rot the moment
  upstream renames or adds siblings, and they are not acceptable
  production fixes.
- **Hard-coded game DATA VALUES are hard-coding too.** Copying a value
  that exists in (or should come from) game data — a palette colour
  (`RgbaColor { r: 240, g: 168, b: 104, .. }`), a font size, a layout
  constant, a font-family list — into source code is banned in
  production code, including "documented fallbacks": an invented
  fallback palette is still invented. Derive the value from DataCore/P4K
  at run time, or, where unit tests need real values without game data,
  check in an EXTRACTED fixture with a provenance note and a validator
  that re-checks it against live data when data is present (the
  `default_value_registry_v1.json` + `.notes.md` pattern). Test-only
  colours/values that are genuinely arbitrary must be visibly synthetic
  and annotated where a guard requires it — never copies of real game
  values. The discriminator between a LICENSED host-side fallback and a
  banned copy is EVIDENCE LEVEL, not kind: a numeric constant is a
  licensed host constant only when it is (a) proven absent from
  DataCore/P4K/AVM1 by an exhausted, blocker-grade search AND (b)
  registered in `crates/starbreaker-ui/docs/ui-fallback-register.md`
  with owner, trigger signal, and sunset target. Anything plausibly
  data-sourced — or unregistered — is a violation to fix or flag. A
  blessed host constant (the MFD 44px inset, the annunciator 25px frame)
  and a flagged hard-coded table (the heading font-size table) are the
  same rule at two evidence levels, not two rules.
- **The ban is self-correcting.** Finding existing hard-coded values
  while working is part of the task: replace them with the data-derived
  source, or — when out of scope — flag them explicitly (a tracking
  entry/todo and a note in your handoff), in the same change. NEVER
  extend an existing hard-coded pattern because it is already there;
  "the file already does this" is evidence the file needs fixing, not
  permission. Guards that detect hard-coding (e.g.
  `scripts/check_ui_hardcoding.sh`, the starbreaker-ui hardcoding guard
  test) must be extended alongside any newly discovered category.
