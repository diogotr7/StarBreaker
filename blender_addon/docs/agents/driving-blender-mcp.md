# Driving Blender from an agent (MCP)

Reset, reload, export-and-open, animation tools. Moved from `blender_addon/AGENTS.md` (WOR-2068); paths are relative to `blender_addon/` unless they start with `../`.

The Blender MCP's `execute_blender_code` tool runs Python inside a
connected Blender instance. A few rules that have burned us:

### Reset the scene

Always reset between experiments in a live session — even if the scene
looks empty.
Leftover `SB_*` / `POM_*` / `StarBreaker*` node groups and `__host_*`
materials silently poison the new import.

```python
import bpy
bpy.ops.wm.read_homefile(app_template="")
```

**Do NOT** try to clear the scene by hand (`bpy.data.objects.remove`
loops, `bpy.ops.wm.read_factory_settings`, scene unlinks, etc.).
`read_homefile(app_template="")` is the only path that reliably
restores a clean Blender default without leaving orphaned data,
broken templates, or unregistered addons. Everything else either
leaves residue (lights, world, view layers, node groups) or crashes
Blender outright.

### Reload the addon after deploy

When iterating, modules get cached:

```python
import sys, bpy
for name in [n for n in sys.modules if n.startswith("starbreaker_addon")]:
    del sys.modules[name]
try:
    bpy.ops.preferences.addon_disable(module="starbreaker_addon")
except Exception:
    pass
bpy.ops.wm.read_homefile(app_template="")
bpy.ops.preferences.addon_enable(module="starbreaker_addon")
```

Without the `sys.modules` purge, `importlib.reload` is not enough —
sub-modules keep serving stale code.

### Export and open a ship

Export with the wrapper from the root [AGENTS.md](../../../AGENTS.md#cli-re-export)
(decomposed, `--lod 0 --mip 0 --materials all` by default; `Data.p4k`
is auto-detected — do not set `SC_DATA_P4K`):

```bash
scripts/export_ship.sh aurora_mk2 ships
```

The output argument is the **shared export root** (the parent that
holds `Packages/` and the deduplicated `Data/` tree), **not** the
package folder. The package folder is named `<entity>_LOD<n>_TEX<n>`,
so Aurora lands at `ships/Packages/RSI Aurora Mk2_LOD0_TEX0/scene.json`
and shared meshes/textures/materials land in `ships/Data/...` for reuse
across ships. Passing a package folder as the root produces a
double-nested `Packages/.../Packages/...` layout.

The exporter also assembles `scene.blend` next to `scene.json`. There is
no import operator: open that file (`bpy.ops.wm.open_mainfile`), and with
the addon enabled its load-post handler rebuilds the package materials
(preference "Refresh unloaded materials after file load", on by default;
the N-panel's **Refresh Materials** does the same on demand).

**Default test target: LOD 0, TEX0.** Validate against the
`<entity>_LOD0_TEX0` package; TEX0 is the canonical test baseline, not
TEX2.

### MCP animation tools

`starbreaker_addon/runtime/animation_tools.py` provides MCP-friendly
wrappers — no window-manager context or active-object selection required.

```python
from starbreaker_addon.runtime import animation_tools
root = "StarBreaker RSI Scorpius_LOD0_TEX0"
```

**`get_animation_list(context, root)`** → list of dicts, one per clip.
Each entry: `short_name` (e.g. `"Canopy"`), `long_name`
(`"Canopy — canopy_open"`), `fragment`, `clip_names`, `clip_fps`,
`frame_count`, `bone_count`, `modes`
(`["none", "snap_first", "snap_last", "action"]`).

**`apply_animation_mode(context, root, animation_name, mode)`**
Resolves a human name (fragment or clip name) to the internal
`fragment:<idx>:<clip>` key and applies it. Modes: `"none"`,
`"snap_first"`, `"snap_last"`, `"action"`. Returns
`{"status": "ok", "updated_count": N}`.

```python
animation_tools.apply_animation_mode(bpy.context, root, "Canopy", "snap_first")
animation_tools.apply_animation_mode(bpy.context, root, "landing_gear_extend", "snap_last")
```

**`resolve_animation_key(context, root, animation_name)`** — low-level
helper; returns the raw `fragment:<idx>:<clip>` key for use with
`apply_animation_mode_to_package_root` directly.

**`apply_fragment_pose(context, root, fragment, frag_tag, mode)`** — snaps a
Mannequin fragment in every scope (each scope's option by its `scope_defs` tags,
by layer; `runtime/mannequin_scopes.py`, WOR-1407). One-option `apply_animation_mode`
leaves gears with a per-scope body clip folded.

**`apply_animation_layer(context, root, clip, mode)`** — snaps a clip on top of the
current pose (a higher engine layer: it wins shared bones); `apply_animation_mode` instead
drops an applied clip that shares a bone. For a clip an interaction state plays while
landed (the Hyun's `cargo_deploy`, WOR-1684).

**`landing_gear.apply_flight_pose(context, root)`** — takes the root *object* and poses the
whole ship for flight: gear up, VTOL off, mining or tractor arm in, wings and fins out, cargo tray in, support legs in,
ladder folded, turret doors closed, engine nozzles half open (the panel's **Flight Pose**).
It raises, with the ship back in bind, if any step fails. An arm that the package does not
have (the MPUV's, by default) is skipped, and `arm_clip` stays `None`.
Gear with `always_visible` false is hidden while it is stowed; the next pose or clip shows it again.
`apply_landing_gear_pose(context, root, "bind")` resets.

**`clear_animation_mode(context, root, animation_name)`** — shorthand
for `apply_animation_mode(..., mode="none")`.

To apply using the lower-level API directly (e.g. when you already have
the fragment key from `scene.json`):

```python
from starbreaker_addon.runtime.package_ops import apply_animation_mode_to_package_root
obj = bpy.data.objects.get("StarBreaker RSI Scorpius_LOD0_TEX0")
apply_animation_mode_to_package_root(bpy.context, obj, "fragment:4:canopy_close", "action")
```

### MCP output size

`execute_blender_code` will spill to a temp JSON file if stdout is
big. Keep probes targeted; filter with list comprehensions before
printing.
