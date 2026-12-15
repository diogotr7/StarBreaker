# StarBreaker MCP server: deploy and tool list

Moved from `AGENTS.md` §MCP Server (WOR-2067). Read when you deploy the
server, add a tool, or want to know which tool answers a question.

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

## When to add MCP tools

If you find yourself doing a task that MCP would be a good fit for
(e.g., repeatedly querying game data, inspecting files, or doing
lookups that shell commands are awkward for), add a new tool to the
MCP server or note it as a task for later.

## Available MCP tools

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
  - Use these to answer "how does the engine handle this" from the game's own shader source (`AGENTS.md` §Troubleshooting). Decoded source is game content: never commit it.
- **Blender `.blend`:**
  - `blend_sdna`, `blend_block_inspect` — SDNA struct layouts and block hex dumps
  - `blend_python_diff` — binary diff of the `.blend` files a before/after script pair saves
  - `blend_run_script` — run a Python script against a `.blend` in headless Blender
- **UI:**
  - `ui_variant_styles` — authored-vs-applied style entries for a node; run it first when a font/size/colour looks wrong
  - `ui_canvas_style_inventory`, `ui_scene_style_probe`, `ui_kit_sheet_entries`, `ui_tag_lookup` — style containers, matched styles, kit-sheet entries, style tags
  - `ui_ir_query` — canonical IR nodes with layout/draw rects and resolved colours
  - `ui_regression_registry`, `ui_regression_validate` — regression target registry and baseline validation

## When to use MCP vs CLI

- **MCP tools** return raw/lightly-processed data for research. Use
  them to investigate DataCore records, browse files, inspect
  textures, and understand game data structure.
- **CLI** (`cargo run --bin starbreaker` or the release binary) is for
  export operations and testing the full export pipeline. Use it when
  you need to actually export a GLB or test changes to the export code.
- For raw DataCore loadout data, use `datacore_query` with path
  `Components[SEntityComponentDefaultLoadoutParams]`. The
  `entity_loadout` tool returns StarBreaker's processed/resolved tree
  instead.
