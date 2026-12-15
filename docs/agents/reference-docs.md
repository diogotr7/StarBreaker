# Reference docs index

Moved from `AGENTS.md` §Reference Docs (WOR-2067). Read when you need the
contract, naming rules or UI process for the area you are changing.

- `docs/decomposed-export-contract.md` — scene.json / palettes.json /
  liveries.json / material-sidecar contract. Update when adding new
  fields to the exporter.
- `docs/shader-graph-contract.md` — the versioned graph file for one
  translated shader variant (exporter to add-on), its refusal codes and
  the fixtures that both sides run. A change to it needs a new version.
- `docs/blender-material-contract-naming-rules.md` — how shader
  families and slots are named and reconstructed.
- `docs/blender-material-slot-evidence.md` — evidence dumps used to
  derive the naming rules.
- `docs/blender-pom-parallax-occlusion.md` — POM (parallax-occlusion)
  relief runbook: the `POM_Vector` ray-march pipeline, its
  `Scale`/`Bias`/`Layers` parameters, and the failure modes (REPEAT vs
  CLIP, background-referenced reference plane, mirrored-UV bitangent
  sign). Read before changing POM.
- `docs/blender-shader-family-inventory.json` — a generated snapshot of
  shader-family usage across one export root's material sidecars,
  written by `blender_addon/starbreaker_addon/shader_inventory.py`. Not
  an exhaustive family list; regenerate it rather than editing by hand.
- `crates/starbreaker-ui/docs/ui-workflow.md` — THE UI parity process (TDD loop, review
  phase, guard adjudication, freezes); read before any UI matching work.
- `crates/starbreaker-ui/docs/ui-reference.md` — UI commands, MCP usage, probes, data
  locations, and the per-screen dossier. Validation entry point:
  `scripts/ui_check.sh` (add `--full` at workstream boundaries).
- `crates/starbreaker-ui/docs/ui-fallback-register.md` — active and retired UI fallback
  register with owner, trigger signal, and sunset target.
- `crates/starbreaker-ui/docs/ui-architecture-runbook.md` — UI pipeline architecture and
  troubleshooting flow for source->IR->render drift.
- `crates/starbreaker-ui/docs/ui-regression-policy.md` — required regression coverage,
  contributor guardrails, and CI checks for UI changes.
- `crates/starbreaker-ui/docs/ui-font-size-harness.md` — `SB_UI_FONT_DUMP` + `scripts/font_size_check.py`
  for auditing per-element rendered font sizes against the platinum/gold baseline.
  Run it whenever you touch anything affecting text size.
