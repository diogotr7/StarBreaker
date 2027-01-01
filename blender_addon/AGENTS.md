# StarBreaker Blender Addon — AI Agent Instructions

Project-wide notes live in [../AGENTS.md](../AGENTS.md). This file holds what
most add-on tasks need: hard rules, layout, deploy, tests. Reference detail and
lessons live in `docs/agents/` — read a file when its line below matches the task.

## Agent Self-Maintenance Rule

If you hit a problem during a session that cost real time and isn't already
covered here or in `docs/agents/` — wrong operator name, confusing CLI output path, a
Blender API pitfall — **document the fix before committing**. Put it in the
matching `docs/agents/<topic>.md` (one short, factual bullet); only a rule that
most add-on tasks need goes in this file. Keep this file under 15 KB: it is read
on every add-on task and stays in context for the whole run.

## Reference docs (read when ...)

- [docs/agents/testing-and-probes.md](docs/agents/testing-and-probes.md) — read when
  writing or running a headless Blender probe or a `*_blender.py` test, fixture
  exports (`STARBREAKER_TEST_WORKSPACE`), UI screenshots with `tests/window_probe.py` (no GPU).
- [docs/agents/cycles-and-bpy-pitfalls.md](docs/agents/cycles-and-bpy-pitfalls.md) — read when
  a render is black or wrong for no clear reason (SVM stack, transparent bounces, light-link
  limits), or when saving/linking `.blend` files and meshes.
- [docs/agents/importer-pipeline.md](docs/agents/importer-pipeline.md) — read when touching
  the passes that run after a file opens, scene settings, glow, wear or projected decals.
- [docs/agents/material-pipeline.md](docs/agents/material-pipeline.md) — read when touching
  finished materials, the paint table, old exports, glass, sidedness, relief decals or emission sampling.
- [docs/agents/light-pipeline.md](docs/agents/light-pipeline.md) — read when touching lamps,
  light power, light states, lighting modes, environment probes or fog volumes.
- [docs/agents/character-builder.md](docs/agents/character-builder.md) — read when touching
  `character/` (builds, outfits, armour/gear, face and body controls, CLI server, app link).
- [docs/agents/driving-blender-mcp.md](docs/agents/driving-blender-mcp.md) — read when driving
  a live Blender over MCP, exporting and opening a ship, or using the animation tools.
- `../docs/blender-pom-parallax-occlusion.md` — read before changing POM relief.
- `../docs/blender-material-contract-naming-rules.md` — the material contract.
- `../docs/decomposed-export-contract.md` — the export the add-on consumes (Durin owns it).

## Hard rules

- **Render rule** (the owner, WOR-1317/WOR-1986): every Cycles render has denoise on with a GPU denoiser,
  64 samples by default, 256 at most: `runtime/render_rule.apply_render_rule(scene.cycles, n, prefs)`
  (`prefs` = `bpy.context.preferences.addons["cycles"].preferences`: with no GPU device on there,
  `denoising_use_gpu` denoises on the CPU without a message; a CPU render can denoise on the GPU).
  Noise left at 256 with denoise is a scene or light-sampling fault: do not raise samples. The only
  exception is a data render (1-sample position/normal/ID passes, a probe that reads pixel values;
  see `docs/agents/testing-and-probes.md`).
- **Lighting mode** (the owner, WOR-1317 / WOR-1994; scene setting `starbreaker_lighting_mode`,
  `runtime/lighting_mode.py`, detail in `docs/agents/light-pipeline.md`): a change to shaders, lights or
  effects that makes the render less physically real only to look like the game (an engine
  shortcut: probe fill, no shadow, light linking, a light cut-off, glow that lights nothing) goes
  in `GAME_MATCH` only. A real engine rule, missing data or a bug fix goes in both. Then check
  `REALISTIC` for the side effect and compensate there in a realistic way: one rule for all
  ships, from game data where possible, never so far that it looks wrong (a glowing strip must
  still look lit). Not sure it is "less real"? Keep it in `GAME_MATCH` only and ask.
- **The add-on makes no material** (the owner, WOR-3924). The exporter makes every material, node group and lamp
  of `scene.blend` (`../crates/starbreaker-nodes`, `../crates/starbreaker-3d/src/pipeline/blend_assembly/`). A fault in a
  material needs a fix there and a new export: never repair it here. `tests/test_no_material_builder.py`
  fails on add-on code that makes a material, a shader group or a shader node; only the trees of a light and of the world
  are allowed. The add-on may pick a finished material, change values in a copy, and show or hide objects.
  The old code is at the tag `last-material-builder`.
- **Headless validation** (`blender -b --factory-startup --python x.py`): the work after a
  file load is timer-driven and never runs. `sys.path.insert(0, blender_addon)`,
  `bpy.ops.wm.open_mainfile(<package>/scene.blend)`, *then* `starbreaker_addon.register()`
  (opening a file drops it), then `runtime.package_passes.complete_package(bpy.context, root)`.
  Use `--python-exit-code 1`. More in `docs/agents/testing-and-probes.md`.
- **Reset a live scene only with** `bpy.ops.wm.read_homefile(app_template="")`; never clear it
  by hand (see `docs/agents/driving-blender-mcp.md`).
- **Default test target: LOD 0, TEX0** (`<entity>_LOD0_TEX0`), not TEX2.

## Target Blender

- **Latest LTS** and **latest release**. Record the versions used for each release check.
  Cycles is the priority renderer; EEVEE parity should be considered
  where it's cheap, but do not compromise Cycles output for it.
- Use the Python bundled with the Blender version under test.
- The addon is a legacy `bl_info` addon (not a Blender extension — there
  is no `blender_manifest.toml`). It installs into the user addons folder:
  - Windows: `%APPDATA%\Blender Foundation\Blender\5.1\scripts\addons\starbreaker_addon\`
  - Linux: `~/.config/blender/5.1/scripts/addons/starbreaker_addon/`
  - macOS: `~/Library/Application Support/Blender/5.1/scripts/addons/starbreaker_addon/`

  The 5.1 paths above are examples. Point-version bumps change the path; update the deploy
  commands below if the user moves to a newer Blender.

## Repository Layout

```
blender_addon/
├── starbreaker_addon/          # the addon itself (what gets deployed)
│   ├── __init__.py             # bl_info, register/unregister
│   ├── manifest.py             # scene.json → dataclass parsers

│   ├── shader_inventory.py     # CLI: shader-family usage summary of an export root
│   ├── ui.py                   # N-panel + operators, the timers after a load or an append
│   ├── planet_clouds.py        # cloud time of a planet scene: panel rows and buttons
│   ├── old_export_ui.py        # the message for an old or unfinished export
│   ├── preferences.py          # add-on preferences (incl. starbreaker program, Data.p4k)
│   ├── character/              # character builder: link to `starbreaker character build`
│   │                           #   (cli_command / cli_job / cli_result / source / app_link bpy-free;
│   │                           #   operators, state, scene_import, panel; armour*, gear*,
│   │                           #   face_*, choices*, face_shape*, body_shape*, clips*: sections 2 to 6)
│   └── runtime/
│       ├── constants.py        # tuning knobs (light gain, cd→W, …)
│       ├── package_ops.py      # apply_paint, apply_light_state, glow, animations
│       ├── animation_tools.py  # MCP-friendly animation wrappers
│       ├── package_passes.py   # the passes after a load, an append or a change of the outfit
│       ├── material_handoff.py # bpy-free: what the exporter finished (`starbreaker_ready`)
│       ├── paint_table.py      # the paint switch
│       ├── validators.py       # purge of unused data
│       ├── render_rule.py      # bpy-free: the render rule (GPU denoise, 64 / 256 samples)
│       └── importer/           # the passes themselves: probes, fog, lamps, glow sampling, modifiers
├── docs/agents/                # agent reference notes (see "Reference docs")
├── tests/                      # unittest suite (stubs bpy)
└── scripts/                    # headless verification scripts
```

### The passes (runtime/package_passes.py)

`PackagePasses` is composed from `EnvironmentProbesMixin`, `FogVolumesMixin` and `AreaLightsMixin`; the other passes are
functions. On a finished export in a new scene none runs. Detail and the scene settings:
`docs/agents/importer-pipeline.md`.

## Coding Practices

See the project-wide `Coding Practices` and `Troubleshooting` sections in
[../AGENTS.md](../AGENTS.md) (root cause, no hard-coding, ask how Star
Engine handles it). Addon-specific reinforcements:

- **Keep module files small.** The addon already splits its passes into
  mixins and runtime helpers; when a file passes ~500 lines, extract
  a sibling module (`runtime/<thing>_utils.py`) or a new mixin
  instead of letting it grow.
- **Tune via `runtime/constants.py`.** Visible knobs
  (light gain, custom-property names) live there. Never hard-code a
  magic number inside a mixin.
- **Never leave the scene dirty for the next test.** If an operator
  mutates `bpy.data` in a way that another test might observe, unwind
  it or reset between fixtures (see "Reset the scene" in `docs/agents/driving-blender-mcp.md`).

## Deploy

The installed copy must stay in lockstep with the source tree or the
MCP bridge will execute stale code. **Always sync the live Blender
install before asking the user to test** — Blender keeps running the
installed copy until its addon directory is updated. From the repo root:

```bash
# Linux
rsync -a --delete blender_addon/starbreaker_addon/ \
  "$HOME/.config/blender/5.1/scripts/addons/starbreaker_addon/"
```

```powershell
# Windows
robocopy blender_addon\starbreaker_addon "$env:APPDATA\Blender Foundation\Blender\5.1\scripts\addons\starbreaker_addon" /MIR
```

Mirroring (`--delete` / `/MIR`) is important: it removes stray stale
`.py` files (deleted modules, renamed files) that would otherwise
shadow the new code.

After syncing, force-reload the addon in Blender before validating
behaviour (see "Reload the addon after deploy" in `docs/agents/driving-blender-mcp.md`); Python module caching
keeps stale function objects alive otherwise.

## Running the Tests

The suite stubs `bpy` so it runs on system Python, not inside Blender:

```bash
cd blender_addon
python3 -m unittest discover -s tests -q
```

The suite must pass with **zero failures** after every change; the
skips are bpy-only tests that require a real `bpy` and run only under
Blender — do not try to make them pass headless. Some tests in `test_manifest.py`
read a decomposed export at `../../ships/` and skip when it is absent.
CI (`.github/workflows/ci.yml`, job `addon`) runs this suite on Ubuntu and Windows,
and on Windows also `test_character_cli_blender.py` in a downloaded Blender. That test
compiles its fake `starbreaker` from `tests/fake_starbreaker.rs` with `rustc`.

**TDD rule:** When a bug is found, write a failing test that reproduces
it *before* changing any code. Verify the test fails. Then fix the code.
Verify the test passes. Pure-Python tests (no `bpy` calls) live in
`tests/` and run immediately. Tests that require a live Blender session
are decorated with `@unittest.skipUnless(HAVE_BPY, "requires bpy")`.
Do not mark a test as skip-unless-bpy if it can be tested with stubs.
