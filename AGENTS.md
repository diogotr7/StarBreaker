# StarBreaker - AI Agent Instructions

This file covers the overall StarBreaker project (Rust crates, CLI, MCP
server, export pipeline). Blender-addon-specific guidance lives in
[blender_addon/AGENTS.md](blender_addon/AGENTS.md).

## Repository Layout

- `Cargo.toml` — workspace root. Crates live under `crates/`.
- `crates/starbreaker-3d/` — scene graph, `.soc` / light / interior
  parsing, entity / character / armour assembly, GLB and decomposed
  export (`src/decomposed.rs`, `src/socpak.rs`, `src/types.rs`).
- `crates/starbreaker-blend/` — `.blend` library writer used by the
  decomposed export.
- `crates/starbreaker-ui/` — SWF atom extractor and BuildingBlocks canvas
  composer for ship screens (its own `AGENTS.md` and `docs/`).
- `crates/starbreaker-shadergraph/` — shader graph contract: serde
  types, reader and validator (`docs/shader-graph-contract.md`). Also
  the translator: SPIR-V to a scalar expression graph, with a reference
  interpreter and a difference test
  (`cargo run -p starbreaker-shadergraph --example difftest -- <Data.p4k>`),
  the variant of one material (constants, live inputs, variant key), the
  binding tables (`data/<family>.json`) and the writer of the graph file.
  The decomposed export calls it from `crates/starbreaker-3d/src/shader_graph/`
  (`--shader-graphs`; survey:
  `cargo run -p starbreaker-3d --example shader_variants -- <Data.p4k> <material file>`).
  Family census with a base diff: `scripts/shader_census.py`; ship import
  proof: `scripts/shader_import_probe.sh` (see `docs/retirement/README.md`, "Tools").
- `crates/starbreaker-p4k/`, `-chunks/`, `-cryxml/`, `-datacore/`,
  `-dds/`, `-wem/`, `-wwise/`, `-chf/`, `-dna/`, `-gfx/`, `-common/` —
  format decoders.
- `crates/starbreaker-shadercache/` — the game's Vulkan shader cache
  (permutations, SPIR-V, reflection, decoded source).
- `cli/` — package name is `starbreaker` (binary `starbreaker`), NOT
  `starbreaker-cli`.
- `mcp/` — MCP server (see §MCP).
- `blender_addon/` — Python addon + tests. See its own AGENTS.md. Every Blender render
  follows its render rule: GPU denoise on, 64 samples default, 256 max.
- `app/` — Tauri + React app (scripts in `app/package.json`).
- `docs/` — in-repo reference: export contract, material authoring,
  research notes, ledgers.

## Building

Use `cargo build` (debug) for iteration, NOT `cargo build --release`.
The dev profile is optimized in this workspace (`opt-level = 1`,
dependencies at 3) — fast enough for testing. Release
builds take much longer and are only needed for deployment (MCP
server, final binaries, CLI re-exports).

Dev debug info is kept small on purpose (WOR-1681): workspace crates use
`debug = "line-tables-only"` (backtraces keep file:line, no variable/type
DWARF) and dependencies use `debug = false`. Together that is about −55%
on a clean `target/debug`. If you need a full debugger session, override
it for one build (`CARGO_PROFILE_DEV_DEBUG=true`) rather than changing
`Cargo.toml`. Incremental compilation stays on: `sb-cargo` touches every
workspace source each call, and an incremental rebuild of `starbreaker-3d`
takes ~50 s against ~150 s without it. `cargo test` always builds every
example (Cargo does this regardless of `test = false`); they stay in the
sweep as a compile check for the documented survey tools.

### Disk retention policy

`target/` and generated caches regrow; keep them bounded without a blind
`cargo clean` (the old hashed release binaries under `target/release/deps`
are the time-travel-bisect ladder — see `docs/optimisation-ledger.md` item 4):

- **Stale generations — `scripts/sweep_stale_deps.sh`:** a feature, flag,
  profile or toolchain change gives a crate a new hash, and cargo never
  deletes the old copy. No config stops that, so sweep it: the script keeps
  the newest file per crate name and kind in `target/debug/deps`,
  `target/release/deps` and `target/debug/examples`, and deletes the rest.
  It never deletes the bare `starbreaker-<hash>` CLI binaries in
  `release/deps` (the bisect ladder, ~0.5 G), and it does nothing while a
  cargo/rustc process uses this repo or its target. `--dry-run` lists the
  files and the bytes it would free. Run from the daily branch sweep and the
  hourly check, so it follows merges without a hook in each worktree. A
  crate that legitimately has two live versions (e.g. `syn` 1 and 2) loses
  the older one and is rebuilt next build — a rebuild, never a broken build.
- **Debug tree, time-based:** `cargo sweep --time 30` from the repo root
  (install `cargo-sweep` first) drops whole artifacts unused for 30 days,
  including `incremental/` sessions. Never blind-`clean`. It is
  atime/mtime-based, so an actively used tree reclaims little — use the
  script above for generations. Do NOT `cargo sweep` `release/deps`: its
  time cutoff would delete old ladder binaries.
- **`graphify-out/`** (only if graphify is in use): keep the live
  `graph.json` (plus `cache/`, `cost.json`, `manifest.json`) and the 3
  newest dated snapshot dirs; delete older ones:
  `ls -d 20*/ | sort | head -n -3 | xargs -r rm -rf`.
- **`ships/dcb_canvas`:** do NOT delete — several starbreaker-ui guards read it
  (`crates/starbreaker-ui/tests/live_records/mod.rs` resolves it for the
  live-IR harness, the element-presence guard, and the brand-palette fixture
  guard). It sits in the workspace `ships/` tree, a SIBLING of this repo, not
  inside it. Deleting it does not red-line the default suite — the guards skip
  when it is missing, which is why `--full` requires it (§Testing).

## Coding Practices

Shared across every language in the repo:

- **Keep files small.** A source file that grows past ~500 lines is a
  strong signal it wants to be split. Monolithic modules make diffs
  noisier, searches slower, and tests harder to target.
- **Split by responsibility, not by arbitrary line count.** Prefer
  cohesive modules (one type of concern per file) over sprawling
  "grab-bag" modules. Examples already in the tree:
  - Rust: each CryEngine format lives in its own crate under
    `crates/starbreaker-*`.
  - Python: `runtime/importer/` is split into mixins
    (`palette.py`, `decals.py`, `layers.py`, `materials.py`,
    `builders.py`, `groups.py`, `orchestration.py`) rather than one
    giant `importer.py`.
- **Fix the root cause, not the symptom.** Do not add `.max(small
  number)` style floors, clamp floors, fallback defaults, `.unwrap_or(0)`
  silencers, or try/except-pass around broken data. If the data is
  wrong, trace back to where it is written or parsed and fix it there;
  if the exporter is wrong, fix the exporter.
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
- **Match existing conventions.** Read the neighbours before
  inventing a new pattern. Dataclass style in `manifest.py`, naming
  in `blender-material-contract-naming-rules.md`, error taxonomy in
  `starbreaker-common` — all of these exist so new code doesn't have
  to make them up again.
- **Don't over-engineer.** Only make changes that are directly
  requested or clearly necessary. Avoid speculative abstractions,
  "just in case" helpers, and refactors bundled into feature work.
- **Tests track behaviour, not lines.** Add or update tests when a
  behaviour changes; don't add tests just to bump coverage on
  trivial getters.
- **Every new Rust source file needs a `//!` module-doc header.** The
  first lines of every `.rs` file must be a `//!` block (one or more
  lines) describing the file's responsibility, key functions, and
  public types. This allows agents and developers to understand a
  file's purpose from its first line without reading it in full.
  When you significantly change a file's responsibility — adding a
  new group of functions, moving functions out, or changing the
  primary type it owns — update the `//!` header to reflect the
  current state. Stale headers mislead future readers.

## Testing

**TDD rule:** When a bug is found, write a failing test that reproduces it
*before* changing any code. Verify the test fails. Then fix the code.
Verify the test passes. This ensures tests are genuine regressions, not
written to match an already-known fix.

How to run tests:

```bash
# Rust — all workspace tests. Two starbreaker-ui guards are coupled to an
# export: on a machine that HAS the workspace export tree, they fail with
# "STALE EXPORT" after any rebuild until a ship is re-exported (~50s). So
# re-export first, or skip them the way ui_check.sh does — plain
# `cargo test --workspace` is red by construction there:
UI_SKIP_VISUAL_GUARD=1 cargo test --workspace

# Rust — UI / renderer work: THE entrypoint for that (ui-workflow.md). Not a
# substitute for the workspace sweep — its default tier runs the starbreaker-ui
# suite only, not starbreaker-3d / p4k / datacore.
scripts/ui_check.sh                        # --full at workstream boundaries

# Rust — targeted (faster during iteration)
cargo test -p starbreaker-3d --lib

# Blender addon (stubs bpy — runs on system Python)
cd blender_addon && python3 -m unittest discover -s tests -q
```

Two traps that cost a run each if you meet them cold:

- **Never pipe a test run into `tail` / `grep`.** The pipeline reports the
  FILTER's exit status, so a failing run reads as exit 0 — including in
  background-task notifications (ledger 89). Trust `ui_check.sh`'s
  `ALL GREEN` marker, check `PIPESTATUS`, or do not pipe.
- **Some fixtures live OUTSIDE this repo.** The decompiled record mirror
  several starbreaker-ui guards read (`ships/dcb_canvas/...`) and the export
  tree `--full` reads are both in the workspace `ships/` tree — a *sibling* of
  this repo (`scorg_tools/ships/`), not part of it. The guards resolve it
  relative to their crate (`../../..`), so in a StarBreaker-only clone, or in a
  git worktree, it is absent and they skip. `scripts/ui_check.sh --full` sets
  `UI_REQUIRE_LIVE_RECORDS=1` whenever the workspace tree exists, so a deleted
  or mis-sited mirror FAILS there rather than passing vacuously, and
  `UI_WORKSPACE_ROOT` relocates the whole out-of-repo input set when the
  relative walk cannot reach it. Override the workspace, never one input: these
  guards read several workspace-relative paths (the mirror, the extracted
  localization INI), and a half-resolved set makes them report drift that is an
  artifact of the environment, not a regression.

## Sub-Agent Delegation

When splitting work across sub-agents:

- **Builds are sequential.** Agents share one `target/` dir — concurrent
  `cargo build` runs race it. Run build/test phases one at a time; only
  read-only research is parallel-safe.
- **Sub-agents default to Opus** (fewer tokens than Sonnet for the same
  result).
- **Self-review before reporting done.** Each agent checks its own work
  against the conventions in this file (root-cause fixes, no
  hard-coding, `//!` headers, matched neighbours) before claiming
  completion.
- **Completion check:** `cargo build` (debug) + `UI_SKIP_VISUAL_GUARD=1 cargo
  test --workspace` both green — NOT `--release`. The env var (or a fresh
  re-export) is what makes the sweep passable at all; plain `cargo test
  --workspace` is red by construction on a machine with an export tree — see
  §Testing. For UI / renderer changes, `scripts/ui_check.sh` green too (and
  `--full` at a workstream boundary).
- **No `Co-Authored-By` trailers** on any commit (see §Git).

## Troubleshooting

When a bug is found or something behaves unexpectedly, apply the
root-cause and no-hard-coding rules in §Coding Practices, and:

- **Ask: how does the game engine handle this?** Star Citizen runs on
  Star Engine, Cloud Imperium's fork of CryEngine / Lumberyard. It
  shares most CryEngine conventions but diverges in places. When the
  fix is ambiguous — a channel remapping, a coordinate space, a
  material slot ordering, a light unit — look at how Star Engine
  would process the same data. The canonical source is the
  `.chrparams`, `.dba`, `.mtl`, and shader definitions extracted from
  `Data.p4k`. Mirroring the engine's own logic is almost always more
  correct and more robust than a derived heuristic.

## Reading files in agent sessions

Use the harness's Read/Grep tools, not `sed -n '<range>p'` or `grep -rn`
via Bash — the dedicated tools are faster for the user to audit and
transcript mining shows the shell forms dominate wasted calls. Reach for
shell text tools only when a dedicated tool genuinely can't do the job
(e.g. piping into another command).

## Python

Always use `uv run python` instead of `python`, `python3`, or `py`
when running Python scripts or one-liners. This project uses `uv` for
Python tooling.

Exception: the Blender addon test suite runs with the system
`python3` (see `blender_addon/AGENTS.md`), because it stubs `bpy`.

## CLI re-export

After changing the Rust exporter, re-export a ship and reimport it in
Blender to verify behaviour. The binary is `target/release/starbreaker`
(package name `starbreaker`, not `starbreaker-cli`). Build it with
`scripts/build-release-cli.sh` (don't hand-type the cargo invocation),
then export with the wrapper:

```bash
scripts/export_ship.sh <entity_name> <export_root>   # --lod N --mip N to override
```

Do NOT set `SC_DATA_P4K`. The CLI, tests, examples and the MCP server
all auto-discover `Data.p4k` in the standard RSI install locations;
the variable only forces a non-default archive (a PTU/EPTU build or a
copy elsewhere), and setting it by hand risks pointing at the wrong
build. The wrapper refuses to run a stale binary (older than the newest cli/crates commit)
so timings and artifact comparisons aren't poisoned by an old build.
`--kind decomposed` (the wrapper's default) emits the reusable layout
documented in `docs/decomposed-export-contract.md`:
`Packages/<name>/scene.json` (plus `palettes.json` / `liveries.json`)
and a shared `Data/` tree of mesh, material and texture assets that
later exports to the same root reuse.

## Naming & paths in repo content

- **Never refer to the maintainer by name** in code, comments, docs,
  commit messages, or freeze/audit metadata. Use the role word instead:
  prose says "the owner"; audit fields use `--approver owner`.
- **No machine-specific home prefixes** in repo content. Shell scripts
  use `$HOME/...`; runnable command examples in docs use
  `"$HOME/..."` (tilde does not expand inside quotes); prose path
  mentions use `~/...`; Rust diagnostics/tests derive defaults from
  `std::env::var("HOME")`; checked-in fixtures record workspace-relative
  paths.

## Git

The StarBreaker repo is self-contained (root = `StarBreaker/`); the
parent workspace is not a git repo. Commit with whatever author identity is already configured in your
environment. If git complains that `user.name` / `user.email` are
unset, configure them via `git config` rather than inlining `-c
user.name=... -c user.email=...` on every commit — doing that leaks
whatever placeholder you happen to use into the repo history.

- **Changes land on `main` through pull requests** (squash merge only).
  Branch from `main` in the main checkout; avoid worktrees — a fresh
  worktree has its own `target/` and rebuilds everything, which makes
  Rust iteration slow.
- **No trailers.** Do not append `Co-Authored-By` or any other
  generated trailer to commit messages.

## MCP Server

The StarBreaker MCP server provides DataCore, P4k, geometry,
animation, `.blend` and UI inspection tools for Claude Code. To deploy
after making changes:

```bash
# Windows
taskkill //F //IM starbreaker-mcp.exe 2>/dev/null; cargo build --release -p starbreaker-mcp && cp target/release/starbreaker-mcp.exe mcp/starbreaker-mcp.exe

# Linux
pkill -x starbreaker-mcp || true   # -x = exact process NAME; -f would match this very command line and kill the shell
cargo build --release -p starbreaker-mcp && cp target/release/starbreaker-mcp mcp/starbreaker-mcp
```

You must kill the running MCP process before copying, or the file
will be locked / busy. Then restart the client to pick up the new
binary. Your local `.mcp.json` (gitignored, so each checkout writes
its own) should point at the deployed copy, not the build artifact, so
the running server isn't locked by workspace builds. The deployed copy
only exposes the tools it was built with: redeploy after tools are
added to `mcp/src/tools.rs`, or they will be missing from the client.

### When to Add MCP Tools

If you find yourself doing a task that MCP would be a good fit for
(e.g., repeatedly querying game data, inspecting files, or doing
lookups that shell commands are awkward for), add a new tool to the
MCP server or note it as a task for later.

### Available MCP Tools

Use these tools (via ToolSearch for `starbreaker`) to research game
data without shelling out to the CLI. The registered set is the
`#[tool(...)]` functions in `mcp/src/tools.rs`:

- **DataCore / P4k:**
  - `search_entities` — EntityClassDefinition records by name substring
  - `search_records` — ALL DataCore record types, optionally filtered by struct type
  - `entity_loadout` — resolved loadout tree (processed — resolves entity references and geometry paths)
  - `datacore_record` — full record as JSON (by GUID or name substring)
  - `datacore_query` — one property path (e.g. `Components[VehicleComponentParams].vehicleDefinition`)
  - `datacore_struct_def`, `datacore_enum_def`, `datacore_type_search` — DataCore schema: struct fields, enum values, type-name search
  - `p4k_list`, `p4k_search`, `p4k_read` — browse, search and read P4k files (CryXML auto-decoded)
  - `p4k_data_status`, `p4k_set_data_path` — show or switch the active `Data.p4k`
  - `image_preview` — decode and view DDS/PNG/JPG textures (multimodal — you can see the image)
  - `socpak_inspect`, `socpak_read_entry` — `.socpak` entries and chunk summaries; read one entry
  - `mtl_summary` — compact `.mtl` sub-material / shader / texture-slot summary
- **Geometry / animation:**
  - `chunk_list`, `chunk_read` — IVO/CrCh chunk table (with NMC node summary) and chunk hex dumps
  - `dba_dump` — `.dba` / `.caf` clips and channels, optionally resolved against a skeleton
  - `animation_binding_report` — why exported clips fail to bind in Blender (report-only)
  - `mannequin_dump` — an entity's Mannequin ADB + ControllerDef fragments
  - `riglogic_dump` — a `.RigLogic` file or a `.skin` RigLogic chunk as JSON
- **Shaders** (the game's Vulkan shader cache, `starbreaker-shadercache`):
  - `shader_list` — shader bins: effects (`.cfxb`, one per family) and includes (`.cfib`)
  - `shader_source` — one bin decoded to HLSL, one statement per line; `grep` with context, or page with `start`
  - `shader_search` — text across every decoded bin (find where a function or uniform is defined or used)
  - `shader_reflect` — a family's entry points, or one entry's permutations and a variant's SPIR-V reflection (bindings, inputs, outputs)
  - Use these to answer "how does the engine handle this" from the game's own shader source (see §Troubleshooting). Decoded source is game content: never commit it.
- **Blender `.blend`:**
  - `blend_sdna`, `blend_block_inspect` — SDNA struct layouts and block hex dumps
  - `blend_python_diff` — binary diff of the `.blend` files a before/after script pair saves
  - `blend_run_script` — run a Python script against a `.blend` in headless Blender
- **UI:**
  - `ui_variant_styles` — authored-vs-applied style entries for a node; run it first when a font/size/colour looks wrong
  - `ui_canvas_style_inventory`, `ui_scene_style_probe`, `ui_kit_sheet_entries`, `ui_tag_lookup` — style containers, matched styles, kit-sheet entries, style tags
  - `ui_ir_query` — canonical IR nodes with layout/draw rects and resolved colours
  - `ui_regression_registry`, `ui_regression_validate` — regression target registry and baseline validation

### When to Use MCP vs CLI

- **MCP tools** return raw/lightly-processed data for research. Use
  them to investigate DataCore records, browse files, inspect
  textures, and understand game data structure.
- **CLI** (`cargo run --bin starbreaker` or the release binary
  above) is for export operations and testing the full export
  pipeline. Use it when you need to actually export a GLB or test
  changes to the export code.
- For raw DataCore loadout data, use `datacore_query` with path
  `Components[SEntityComponentDefaultLoadoutParams]`. The
  `entity_loadout` tool returns StarBreaker's processed/resolved tree
  instead.

## Code Knowledge Graph (graphify, optional)

If [graphify](https://github.com/safishamsi/graphify) is installed, it
builds a knowledge graph of the repo — an AST + semantic map of the
codebase (functions, types, calls, cross-file relationships, plus
concepts mined from the docs and the UI render screenshots). Use it to answer "where does X connect / what calls Y / trace
the data flow through Z" instead of grepping blind. It is not part of
the build and a checkout may not have it; build it with `/graphify .`
first. The graph lives in `graphify-out/` at the repo root:

- `graph.json` — the graph data (queried by the CLI and MCP server below)
- `GRAPH_REPORT.md` — god nodes, communities, surprising connections,
  suggested questions, and the EXTRACTED/INFERRED/AMBIGUOUS confidence audit
- `graph.html` — interactive community-level visualization (open in a browser)

`graphify-out/` is a generated artifact and is git-ignored — do not commit it.
The semantic edges are model-reasoned (INFERRED/AMBIGUOUS); treat them as leads
to verify, not ground truth — the report flags which edges need checking.

### Skill (`/graphify`)

In Claude Code (and other assistants) the `/graphify` skill drives the graph:

- `/graphify <question>` — ask a natural-language question; once
  `graphify-out/graph.json` exists it answers as a graph query (fast
  path, no rebuild)
- `/graphify .` — (re)build the whole-repo graph from scratch
- `/graphify . --update` — incremental rebuild (only new/changed files; this
  is the path to use when **docs or images** change, since their extraction
  needs LLM subagents)
- `/graphify path "A" "B"` — shortest path between two nodes
- `/graphify explain "X"` — plain-language explanation of a node + neighbours

### CLI (`graphify`)

The `graphify` binary (installed with `uv tool install graphifyy`) operates on
`graphify-out/graph.json` directly — **no LLM/API key is needed for queries**:

```bash
graphify query "how does the UI cascade resolve a brand style?"  # BFS Q&A over the graph
graphify path "MaterialsMixin" "SubmaterialRecord"               # shortest path between nodes
graphify explain "compile_ir_for_binding"                        # node + its neighbours
graphify affected "load_material_textures"                       # reverse traversal: impact of a change
graphify update .                                                # re-extract CODE (AST-only, free, no API)
graphify export html                                             # regenerate graph.html
graphify tree                                                    # collapsible-tree HTML view
```

A **post-commit git hook**, if installed with `graphify hook install`, keeps the
graph fresh automatically: after every commit it re-extracts the changed CODE
files and rebuilds `graph.json` — AST-only, no API cost. So the code graph
tracks source as you commit, with nothing to remember. To refresh mid-arc before
committing, run `graphify update .` by hand. Doc/image (semantic) changes are
NOT covered by the hook — run `/graphify . --update` in an assistant for those
(it dispatches extraction subagents). The UI-engine core is fully indexed since
the 2026-07-02 review-F1 conversion of the former `engine_parts/*.part`
include-splices to real `engine_NN.rs` submodules (ledger 104).

### MCP server (`graphify-mcp`)

`graphify-mcp` serves the graph to agents over MCP, exposing graph search
(BFS/DFS), node details, neighbour lookup, community lookup, god-nodes, summary
stats, and shortest-path tools, plus the report/stats/surprises/audit/questions
as MCP resources. This is **separate** from the StarBreaker MCP server (§MCP
Server). Point an MCP client entry at the binary:

```bash
graphify-mcp --graph graphify-out/graph.json     # stdio (default per-dev transport)
graphify-mcp --transport http --port 8080        # or Streamable HTTP
```

## Reference Docs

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
