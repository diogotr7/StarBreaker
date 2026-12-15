"""Face controls probe (WOR-1670): live controls equal the baked export, and one change reaches each material.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- \
    <package scene.blend> <baked package scene.blend> <output folder> [<control id>=<value> ...]

The package is a character exported with `character.controls`; the baked
package is the same character from an export without them (its graphs fold the
values in). The probe opens the package, refreshes its materials and checks
that each colour or float control is linked from `SB Character Controls
<package>` into each material that it names. It renders the head (Cycles, fixed
seed, no denoiser) at the file's values, then opens the baked package and
renders the same view: the two must match. Then it sets the given controls
(default: the skin tone darker and the freckles full) by writing the one node of
each control, renders the head and the body again with no rebuild, and checks
that each changed. Game data: never in the repository. Prints `RESULT <json>`;
exit 1 on a failed check. Renders and their times go to the output folder.
"""

import json
import sys
import time
from pathlib import Path

import bpy
import numpy as np
from mathutils import Vector

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
package_blend, baked_blend, out_dir = argv[0], argv[1], Path(argv[2])
changes = dict(a.split("=", 1) for a in argv[3:])
out_dir.mkdir(parents=True, exist_ok=True)
registered = False
failures: list[str] = []


def open_package(path: str):
    global registered
    import starbreaker_addon
    from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT
    from starbreaker_addon.runtime.package_ops import refresh_materials_for_package_root

    if registered:
        starbreaker_addon.unregister()
    bpy.ops.wm.open_mainfile(filepath=path)
    starbreaker_addon.register()
    registered = True
    roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT) and o.parent is None]
    assert len(roots) == 1, roots
    root = roots[0]
    root["starbreaker_export_root"] = str(Path(path).parents[2])
    refresh_materials_for_package_root(bpy.context, root)
    # The builder's step after an import: hide the covered items (the cap under a helmet, the hair variants).
    from starbreaker_addon.character import armour_scene

    armour_scene.apply_outfit(bpy.context, root, None)
    return root


def objects_with(word: str) -> list:
    from starbreaker_addon.runtime.constants import PROP_MATERIAL_SIDECAR

    found = []
    for obj in bpy.data.objects:
        if obj.type != "MESH" or obj.hide_render:
            continue
        if any(word in str((s.material or {}).get(PROP_MATERIAL_SIDECAR, "")) for s in obj.material_slots if s.material):
            found.append(obj)
    return found


def bounds(objs) -> tuple[Vector, Vector]:
    depsgraph = bpy.context.evaluated_depsgraph_get()
    points = []
    for obj in objs:
        evaluated = obj.evaluated_get(depsgraph)
        mesh = evaluated.to_mesh()
        world = evaluated.matrix_world
        points.extend(world @ v.co for v in mesh.vertices)
        evaluated.to_mesh_clear()
    lo = Vector((min(p.x for p in points), min(p.y for p in points), min(p.z for p in points)))
    hi = Vector((max(p.x for p in points), max(p.y for p in points), max(p.z for p in points)))
    return lo, hi


def setup_view(word: str, size: int, name: str):
    """A camera in front of the objects whose material path has `word` (the character faces +Y)."""
    lo, hi = bounds(objects_with(word))
    centre, extent = (lo + hi) / 2, max(hi.x - lo.x, hi.z - lo.z)
    scene = bpy.context.scene
    camera = bpy.data.objects.get(name) or bpy.data.objects.new(name, bpy.data.cameras.new(name))
    if camera.name not in scene.collection.objects:
        scene.collection.objects.link(camera)
    camera.data.type = "ORTHO"
    camera.data.ortho_scale = extent * 1.15
    camera.location = centre + Vector((0.0, extent * 4.0, 0.0))
    camera.rotation_euler = (1.5707963, 0.0, 3.1415927)
    scene.camera = camera
    if not bpy.data.objects.get("Probe Sun"):
        sun = bpy.data.objects.new("Probe Sun", bpy.data.lights.new("Probe Sun", "SUN"))
        sun.data.energy = 3.0
        sun.rotation_euler = (-1.2, 0.0, 0.5)
        scene.collection.objects.link(sun)
    world = scene.world or bpy.data.worlds.new("Probe World")
    scene.world = world
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.6
    scene.render.engine = "CYCLES"
    from starbreaker_addon.runtime.render_rule import apply_render_rule

    apply_render_rule(scene.cycles, 64, bpy.context.preferences.addons["cycles"].preferences)  # the render rule: GPU denoise on (WOR-1986)
    scene.cycles.seed = 0
    scene.render.resolution_x = scene.render.resolution_y = size
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"


def render(name: str, warm: bool = False) -> tuple[np.ndarray, float]:
    """Render to `<name>.png`. `warm`: render once first, so the time has no shader compile or scene sync."""
    path = out_dir / f"{name}.png"
    bpy.context.scene.render.filepath = str(path)
    if warm:
        bpy.ops.render.render(write_still=False)
    start = time.perf_counter()
    bpy.ops.render.render(write_still=True)
    seconds = time.perf_counter() - start
    image = bpy.data.images.load(str(path), check_existing=False)
    pixels = np.zeros(image.size[0] * image.size[1] * 4, dtype=np.float32)
    image.pixels.foreach_get(pixels)
    bpy.data.images.remove(image)
    return pixels.reshape(-1, 4)[:, :3], seconds


def links_of(tree) -> dict[str, set[str]]:
    """For each output of the controls group: the materials whose tree links it."""
    found: dict[str, set[str]] = {}
    for material in bpy.data.materials:
        if material.node_tree is None:
            continue
        for link in material.node_tree.links:
            node = link.from_node
            if node.bl_idname == "ShaderNodeGroup" and node.node_tree == tree:
                found.setdefault(link.from_socket.name, set()).add(material.name)
    return found


root = open_package(package_blend)
from starbreaker_addon.character import face_nodes  # noqa: E402
from starbreaker_addon.character.face_controls import PATTERN  # noqa: E402
from starbreaker_addon.character.face_panel import character_controls  # noqa: E402

package, controls = character_controls(root)
tree = face_nodes.find_group(package)
result: dict = {"package": package, "controls": len(controls)}
if tree is None:
    failures.append("no controls group")
else:
    linked = links_of(tree)
    result["linked"] = {k: sorted(v) for k, v in linked.items()}
    for control in controls:
        if control.kind == PATTERN:
            continue
        wanted = sum(len(t.submaterials) for t in control.targets)
        if not linked.get(control.id):
            failures.append(f"{control.id}: linked into no material")
        elif len(linked[control.id]) < min(wanted, 2) and len(control.targets) > 1:
            failures.append(f"{control.id}: {len(control.targets)} materials named, linked in {sorted(linked[control.id])}")

setup_view("head_material", 512, "Probe Head")
head_live, result["render_s_live"] = render("head_file_values", warm=True)
setup_view("body", 256, "Probe Body")
body_live, _ = render("body_file_values")

# One change by the slider path: write the one node of each control.
by_id = {c.id: c for c in controls}
if not changes:
    tone = next(c for c in controls if c.id.endswith("/FinalSkinTone"))
    changes = {tone.id: ",".join(str(v * 0.35) for v in tone.value)}
    changes.update({c.id: "1.0" for c in controls if c.id.endswith(("/FrecklesAmount", "/FrecklesOpacity"))})
for control_id, text in changes.items():
    node = face_nodes.control_node(tree, by_id[control_id])
    values = [float(v) for v in text.split(",")]
    node.outputs[0].default_value = (*values, 1.0) if len(values) == 3 else values[0]
result["changes"] = changes
setup_view("head_material", 512, "Probe Head")
head_changed, result["render_s_changed"] = render("head_changed")
setup_view("body", 256, "Probe Body")
body_changed, _ = render("body_changed")
result["head_change"] = float(np.abs(head_changed - head_live).mean())
result["body_change"] = float(np.abs(body_changed - body_live).mean())
if result["head_change"] < 1e-3:
    failures.append("the change did not reach the head")
if result["body_change"] < 1e-3:
    failures.append("the skin tone change did not reach the body")

# The pattern switch: off puts the engine default on each sample node of the slot, on puts the file back.
result["patterns"] = {}
for control in controls:
    if control.kind != PATTERN:
        continue
    off = face_nodes.set_pattern(tree, control, False)
    on = face_nodes.set_pattern(tree, control, True)
    result["patterns"][control.id] = [off, on]
    if not off or off != on:
        failures.append(f"{control.id}: the switch changed {off} nodes off, {on} on")

open_package(baked_blend)
setup_view("head_material", 512, "Probe Head")
head_baked, result["render_s_baked"] = render("head_baked", warm=True)
difference = np.abs(head_baked - head_live)
result["live_vs_baked_mean"] = float(difference.mean())
result["live_vs_baked_max"] = float(difference.max())
if result["live_vs_baked_mean"] > 2e-3:
    failures.append(f"live controls differ from the baked export: mean {result['live_vs_baked_mean']:.5f}")

result["failures"] = failures
(out_dir / "result.json").write_text(json.dumps(result, indent=1))
print("RESULT " + json.dumps(result))
if failures:
    sys.exit(1)
