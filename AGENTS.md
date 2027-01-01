# StarBreaker - AI Agent Instructions

This file covers the overall StarBreaker project (Rust crates, CLI, MCP
server, export pipeline). Blender-addon guidance lives in
[blender_addon/AGENTS.md](blender_addon/AGENTS.md). It holds only what most
tasks need; detail lives in `docs/agents/` — open a file when its "read when"
applies:

- `docs/agents/hardcoding-rules.md` — read before adding any constant, fallback, colour, size or name match.
- `docs/agents/testing.md` — read when a test result looks wrong, a guard skips, or you run from a worktree.
- `docs/agents/building-and-disk.md` — read when changing build profiles or freeing disk.
- `docs/agents/mcp-server.md` — read when deploying the MCP server, adding a tool, or picking a tool.
- `docs/agents/graphify.md` — read when using the code knowledge graph (`graphify-out/`).
- `docs/agents/reference-docs.md` — index of contracts, naming rules and UI process docs.

## Repository Layout

- `Cargo.toml` — workspace root. Crates live under `crates/`.
- `crates/starbreaker-3d/` — scene graph, `.soc` / light / interior
  parsing, entity / character / armour assembly, GLB and decomposed
  export (`src/decomposed.rs`, `src/socpak.rs`, `src/types.rs`).
  Planet and star packages (`planet export`): `src/planet/` (the light of the air: `air.rs`, its low fog: `ground_fog.rs`, the sea: `sea.rs`, the clouds: `clouds.rs`, `cloud_map.rs`, the colour chart of the game: `chart.rs`, the ground near the surface: `ground.rs`, that of a tech v5 body: `ground/v5.rs`, with the images of its small cells `ground/v5/cells.rs`, `area_cells.rs`, one area of it with rings around it: `ground/rings.rs`, `area_export.rs`, the textures of an area as one image: `ground/texture_atlas.rs`, where the rocks, trees and large plants of a body stand: `objects.rs`, and its grass and small stones: `objects/ground_cover.rs`, both for a tech v5 body: `objects/v5.rs`, its plants and rocks in the colour of the ground far away: `objects/v5/far_cover.rs`, the rule of either kind with its ground: `objects/body.rs`, which of them a package gets and their limit: `objects/plan.rs`, `object_export.rs`, the list of them for the scene: `placed.rs`, the game's simpler models and where each starts: `detail.rs`; the box of a far model that is a grid of pictures of the plant: `src/picture_box.rs`, the cards of a far tree: `src/picture_cards.rs`; their models: `src/pipeline/model_library.rs`, their points in the scene: `src/pipeline/blend_assembly/placed_objects.rs`, checked in Blender with `tests/data/placed_objects_roundtrip.py`), contract chapters "Planet packages", "Star packages".
- `crates/starbreaker-blend/` — `.blend` library writer used by the decomposed export.
  A file of datablocks only, for append (the finished materials of an outfit): `src/datablock_file.rs`.
  Shader node trees and shared groups go through `src/node_tree/`; check a change in
  Blender with `tests/data/node_tree_roundtrip.py`.
  Blender's own geometry arithmetic, bit for bit (ray tree, tessellation, edge and face splits,
  corner normals): `src/blender_{bvh,mesh,bmesh}.rs`, `src/custom_normals/corner.rs`; the fixtures in
  `tests/data/*.txt` come from the `*_fixture.py` beside them.
  World matrices of the objects of a `scene.blend`, also bit for bit: `src/scene_matrices.rs`
  (arithmetic: `src/blender_matrix.rs`; ships only, a character is an error).
  The hosts and cuts of relief decals over another object: `src/relief_hosts.rs` (plain data of one paint in, new meshes and
  slots out). `starbreaker-3d` makes the input (`pipeline/blend_assembly/foreign_hosts.rs`,
  `relief_facts.rs`) and writes the answer to `scene.blend` (`foreign_meshes.rs`), for every
  paint. The meshes of projected decals:
  `src/projected_decals.rs` (a projector's box and the evaluated object in, a cut mesh out; it models the
  NoDraw and glass modifiers, and an armature at rest: `rest_pose.rs`). `starbreaker-3d` finds the objects and writes them
  (`pipeline/blend_assembly/projected_decals.rs`, `decal_receiver.rs`, `projected_decal_objects.rs`,
  `projected_decal_material.rs`).
  Both were ports of add-on code that is gone (WOR-3924): their fixtures `tests/data/relief_hosts.*` and
  `projected_decals.txt` were recorded with the add-on of the tag `last-material-builder` (`*_fixture.py` beside them).
  The lamps in the Realistic mode, a port of the Realistic part of the add-on's `area_lights.py` and
  `lamp_blockers.py`: `starbreaker-3d` `pipeline/blend_assembly/lamp_state.rs`, `lamp_blockers.rs`, with the
  rays of `src/scene_rays.rs` (`Scene.ray_cast`), for every paint (`paint_table/lamps.rs`, add-on `paint_lamps.py`). Change both sides together.
  A mesh datablock as arrays and back: `src/mesh_file.rs`.
  The compression of the files (zstd frames of 1 MiB and a seek table): `src/compression.rs`.
  Custom properties (also material pointers and nested groups): `src/idprop.rs`, and a text that has them, so that the
  render does not get what they point at: `src/text.rs`. Checked in Blender with `tests/data/paint_registry_roundtrip.py`.
- `crates/starbreaker-nodes/` — makes every Blender material; the add-on makes none (WOR-3924). The node tree of a translated material (`plan.rs` stage cut, `emit.rs` operations, `material.rs` tree; `support.rs` says
  what it cannot write yet), of the light through leaves and on grass (`translucent.rs`), of the sun on the cards of far trees (`card_light.rs`), of the relief decals (`relief.rs`), of the projected decals
  (`projector.rs`), of the families with no graph (`surface.rs`, `glow_surface.rs`), and of the fog volumes and radar
  holograms (`fog.rs`, `card.rs`, `mesh_object.rs`), of the planets (`planet.rs`, their air `planet_air.rs`, with the shadow of the clouds in it `planet_air_shadow.rs`, its low fog `planet_air_fog.rs`, with the length of the steps in it `planet_air_steps.rs` and the light under it `planet_air_fog_sky.rs`, and the light that it gives to everything in an area `planet_sky_light.rs`, the textures of their ground near the camera `planet_ground_texture.rs`, with their bumps and gloss `planet_ground_bumps.rs`, those of a tech v5 body `planet_ground_cells.rs`, their sea `planet_sea.rs` and `planet_water.rs`, the display of the game for their scene `display.rs`, their clouds `planet_clouds.rs`, as a volume for the camera `planet_clouds_volume.rs` with the density `planet_clouds_density.rs` and the depth to the sun `planet_clouds_sun.rs`, the part of the ray that each mesh draws `planet_clouds_way.rs` and the meshes that follow the camera `planet_clouds_camera.rs`, with the sphere, camera and sun of `view.rs`) and stars (`star.rs`), and the modifiers for NoDraw faces and glass panes (`face_modifiers.rs`) and for placed objects (`placed_objects.rs`, their simpler models by the distance from the camera: `model_levels.rs`, their smaller textures: `far_texture.rs`, the gap in the shadows of far trees: `shadow_gap.rs`, the haze in front of them: `object_air.rs`). `starbreaker-3d` puts them into `scene.blend`
  (`pipeline/blend_assembly/scene_materials.rs`, `item_materials.rs`, `fog_volumes.rs`, `holo_volumes.rs`, `scene_world.rs`, `face_modifiers.rs`). `data/` was recorded
  in Blender 5.1 with the add-on of the tag `last-material-builder`: never edit it by hand, see its `README.md`.
- `crates/starbreaker-ui/` — SWF atom extractor and BuildingBlocks canvas
  composer for ship screens (its own `AGENTS.md` and `docs/`).
- `crates/starbreaker-shadergraph/` — shader graph contract (serde types,
  reader, validator; `docs/shader-graph-contract.md`) and the translator:
  SPIR-V to a scalar expression graph, reference interpreter, difference test
  (`cargo run -p starbreaker-shadergraph --example difftest -- <Data.p4k>`),
  per-material variant, binding tables (`data/<family>.json`), a grid of pictures of an object (`src/picture.rs`) and graph
  writer. The decomposed export calls it from
  `crates/starbreaker-3d/src/shader_graph/` (always on; survey:
  `cargo run -p starbreaker-3d --example shader_variants -- <Data.p4k> <material file>`).
  Family census: `scripts/shader_census.py`; ship import proof:
  `scripts/shader_import_probe.sh` (see `docs/retirement/README.md`, "Tools").
- `crates/starbreaker-p4k/`, `-chunks/`, `-cryxml/`, `-datacore/`,
  `-dds/`, `-wem/`, `-wwise/`, `-chf/`, `-dna/`, `-gfx/`, `-common/` — format decoders.
- `crates/starbreaker-shadercache/` — the game's Vulkan shader cache
  (permutations, SPIR-V, reflection, decoded source).
- `cli/` — package name is `starbreaker` (binary `starbreaker`), NOT `starbreaker-cli`.
- `mcp/` — MCP server (see §MCP).
- `blender_addon/` — Python addon + tests. See its own AGENTS.md. Every Blender render
  follows its render rule: GPU denoise on, 64 samples default, 256 max.
- `app/` — Tauri + React app (scripts in `app/package.json`).
- `docs/` — in-repo reference: export contract, material authoring, research notes, ledgers.

## Building

- Use `cargo build` (debug) for iteration, NOT `--release`. The dev profile
  is optimized (`opt-level = 1`, deps at 3). Release only for deployment
  (MCP server, final binaries, CLI re-exports).
- Dev debug info is `line-tables-only` on purpose (WOR-1681). For a full
  debugger session use `CARGO_PROFILE_DEV_DEBUG=true` for one build; do not
  change `Cargo.toml`.
- Disk: never blind-`cargo clean`. Use `scripts/sweep_stale_deps.sh` and
  `cargo sweep --time 30` (never on `release/deps` — the bisect ladder).
  Never delete `ships/dcb_canvas`. Full policy: `docs/agents/building-and-disk.md`.

## Coding Practices

- **Keep files small.** Past ~500 lines, split by responsibility (one concern
  per module), like the per-format crates and the `runtime/importer/` mixins.
- **Fix the root cause, not the symptom.** No `.max(small number)` floors,
  clamps, fallback defaults, `.unwrap_or(0)` silencers or try/except-pass
  around broken data. Fix where the data is written or parsed.
- **Never hard-code workarounds for specific assets** (object/mesh/material/
  ship name, texture path, socpak, item ID, instance suffix, magic number).
  Find the generic property of the category and fix the rule; if it is not
  known, investigate — no "temporary" name-matched fix.
- **Hard-coded game DATA VALUES are hard-coding too** (palette colours, font
  sizes, layout constants, font lists), including "documented fallbacks".
  Derive from DataCore/P4K, or use an extracted fixture with provenance and a
  live validator. A host constant is licensed only when proven absent from
  game data AND registered in `crates/starbreaker-ui/docs/ui-fallback-register.md`.
- **The ban is self-correcting.** Fix or flag existing hard-coded values you
  meet, in the same change; never extend the pattern; extend the hard-coding
  guards with any new category. Full text: `docs/agents/hardcoding-rules.md`.
- **Match existing conventions.** Read the neighbours first (`manifest.py`
  dataclasses, `blender-material-contract-naming-rules.md`, the
  `starbreaker-common` error taxonomy).
- **Don't over-engineer.** Only requested or clearly necessary changes; no
  speculative abstractions or bundled refactors.
- **Tests track behaviour, not lines.**
- **Every Rust source file starts with a `//!` module-doc header** describing
  its responsibility, key functions and public types. Update it when the
  file's responsibility changes.

## Testing

**TDD rule:** for a bug, write a failing test first, see it fail, fix, see it pass.

```bash
# Rust — all workspace tests. Plain `cargo test --workspace` is red by
# construction on a machine with the export tree (STALE EXPORT guards):
UI_SKIP_VISUAL_GUARD=1 cargo test --workspace

# Rust — UI / renderer work: THE entrypoint (ui-workflow.md); runs the
# starbreaker-ui suite only, not a substitute for the workspace sweep.
scripts/ui_check.sh                        # --full at workstream boundaries

# Rust — targeted (faster during iteration)
cargo test -p starbreaker-3d --lib

# Blender addon (stubs bpy — runs on system Python)
cd blender_addon && python3 -m unittest discover -s tests -q
```

- **Never pipe a test run into `tail` / `grep`** — the pipe reports the
  filter's exit status. Trust `ALL GREEN`, check `PIPESTATUS`, or don't pipe.
- **Some fixtures live outside this repo** (`ships/dcb_canvas`, the export
  tree, in the sibling `scorg_tools/ships/`). In a worktree or bare clone the
  guards skip; `--full` makes them fail instead. Relocate with
  `UI_WORKSPACE_ROOT` (the whole set, never one input). Detail:
  `docs/agents/testing.md`.

## Sub-Agent Delegation

- **Builds are sequential** — agents share one `target/`. Only read-only
  research is parallel-safe.
- **Sub-agents default to Opus** (fewer tokens than Sonnet for the same result).
- **Self-review before reporting done** against this file's conventions.
- **Completion check:** `cargo build` (debug) + `UI_SKIP_VISUAL_GUARD=1 cargo
  test --workspace` green (not `--release`); for UI / renderer changes also
  `scripts/ui_check.sh` (`--full` at a workstream boundary).
- **No `Co-Authored-By` trailers** (see §Git).

## Troubleshooting

Apply the root-cause and no-hard-coding rules, and ask: **how does the game
engine handle this?** Star Engine is CIG's fork of CryEngine / Lumberyard.
When a fix is ambiguous (channel remap, coordinate space, material slot order,
light unit), mirror the engine's logic from the `.chrparams`, `.dba`, `.mtl`
and shader definitions in `Data.p4k` (shader MCP tools: §MCP).

## Tools and Python

- Use the Read/Grep tools, not `sed -n` / `grep -rn` via Bash, unless you
  must pipe into another command.
- Always `uv run python`, never bare `python` / `python3` / `py`. Exception:
  the Blender addon tests use system `python3` (they stub `bpy`).

## CLI re-export

After changing the Rust exporter, re-export a ship and reimport it in Blender.
Build the binary with `scripts/build-release-cli.sh` (output
`target/release/starbreaker`; don't hand-type cargo), then:

```bash
scripts/export_ship.sh <entity_name> <export_root>   # --lod N --mip N to override
```

Do NOT set `SC_DATA_P4K` — everything auto-discovers `Data.p4k`; the variable
only forces a non-default archive (PTU/EPTU or a copy) and risks the wrong
build. The wrapper refuses a binary older than the newest cli/crates commit.
`--kind decomposed` (default) writes `Packages/<name>/scene.json` (+
`palettes.json` / `liveries.json`) and a shared `Data/` tree, per
`docs/decomposed-export-contract.md`.

## Naming & paths in repo content

- **Never name the maintainer** in code, comments, docs, commits or audit
  metadata: prose says "the owner"; audit fields use `--approver owner`.
- **No machine-specific home prefixes.** Shell scripts use `$HOME/...`; doc
  commands use `"$HOME/..."`; prose uses `~/...`; Rust derives from
  `std::env::var("HOME")`; fixtures record workspace-relative paths.

## Git

The repo root is `StarBreaker/`; the parent workspace is not a git repo. Use
the configured author identity; if unset, `git config` it — never inline
`-c user.name=...`.

- **Changes land on `main` through pull requests** (squash merge only).
  Branch from `main` in the main checkout; avoid worktrees — a fresh worktree
  has its own `target/` and rebuilds everything.
- **No trailers.** No `Co-Authored-By` or other generated trailer.

## MCP

The StarBreaker MCP server (`mcp/`, tools in `mcp/src/tools.rs`) answers
DataCore, P4k, geometry, animation, shader-cache, `.blend` and UI questions
— find them with ToolSearch `starbreaker`. Use MCP for research, the CLI for
exports. Decoded shader source is game content: never commit it. If you keep
doing a lookup by hand that MCP would suit, add a tool or note a task.
Deploy steps (kill the server first; `pkill -x`, never `-f`) and the full tool
list: `docs/agents/mcp-server.md`.
