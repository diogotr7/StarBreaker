"""Face choices probe (WOR-1671): style swap, pattern swap, the head-wear rule and a render of three styles.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- \
    <package scene.blend> <bare result.json> <helmet result.json> <output folder> [<style> ...]

The package is a character exported with `character build --choices selected
--style ...`. The two results are `character build --outfit --json` calls on
the same package with the same options: one with no `--wear` (the bare head),
one wearing a helmet whose head wear selects a cut (its `outfit` block is what
`armour_scene.apply_outfit` takes). The first item slot with three exported
styles or more is the style slot; the first pattern slot with an exported image
of an empty slot is the pattern slot (both from the package's `character.choices`). Checks:

a. A style swap shows exactly the chosen style's base mesh among the slot's
   objects, its linked objects take the style's material file, and it is one
   undo step.
b. A pattern swap changes images only in the slot's target materials.
c. With the helmet on, a chosen style's covered objects stay hidden and its cuts
   that the helmet does not cover show; the bare outfit shows the chosen style.
d. A Cycles render (CPU, 64 samples, no denoiser, 512 px, front 3/4) of the head
   with each of `<style> ...` (default: the first three exported styles), and
   one image of them side by side.
e. A render with each empty pattern slot empty, and one with its first exported
   image in each (makeup and tattoo): the two differ (`patterns_off_on.png`).

Game data: never in the repository. Prints `RESULT <json>`; exit 1 on a failed check.
"""

import json
import math
import sys
from pathlib import Path

import bpy
import numpy as np
from mathutils import Vector

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
package_blend, bare_path, helmet_path, out_dir = argv[0], argv[1], argv[2], Path(argv[3])
render_styles = argv[4:]
out_dir.mkdir(parents=True, exist_ok=True)
failures: list[str] = []
result: dict = {}

import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_ENTITY_NAME,
    PROP_MATERIAL_SIDECAR,
    PROP_PACKAGE_ROOT,
)

bpy.ops.wm.open_mainfile(filepath=package_blend)
starbreaker_addon.register()
from starbreaker_addon.character import armour_scene, choices, choices_scene, state  # noqa: E402
from starbreaker_addon.runtime.package_ops import refresh_materials_for_package_root  # noqa: E402

ROOT_NAME = next(o.name for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT) and o.parent is None)


def root_object():
    return bpy.data.objects[ROOT_NAME]  # undo gives new objects: look up by name each time


root = root_object()
root["starbreaker_export_root"] = str(Path(package_blend).parents[2])
state.get(bpy.context.scene).package_root = root
refresh_materials_for_package_root(bpy.context, root)
armour_scene.apply_outfit(bpy.context, root, None)
bare = json.loads(Path(bare_path).read_text())["outfit"]
helmet = json.loads(Path(helmet_path).read_text())["outfit"]
scene_raw, block = choices_scene.package_scene(root)
assert block is not None, "the package has no character.choices block"

style_slot = next(s for s in block.slots if s.kind == choices.ITEM and sum(o.exported and bool(o.objects) for o in s.options) >= 3)
# A pattern slot that the file leaves empty and that offers an exported image.
pattern_slot = next(s for s in block.slots if s.kind == choices.PATTERN and s.current == ""
                    and any(o.exported and o.image for o in s.options))
styles = [o.id for o in style_slot.options if o.exported and o.objects]
slot_names = sorted({n for o in style_slot.options for n in o.objects})
result["style_slot"], result["styles"], result["pattern_slot"] = style_slot.id, styles, pattern_slot.id


def meshes(name: str) -> list:
    return [o for o in bpy.data.objects if o.type == "MESH" and o.get(PROP_ENTITY_NAME) == name]


def missing_names() -> list[str]:
    return [n for n in slot_names if not meshes(n)]


def visible() -> list[str]:
    """The objects of the style slot that show (in the view and the render)."""
    return [n for n in slot_names if any(not o.hide_get() and not o.hide_render for o in meshes(n))]


def sidecar(name: str) -> str:
    return str(meshes(name)[0].get(PROP_MATERIAL_SIDECAR)) if meshes(name) else ""


def child_sidecar(name: str) -> str:
    return next(str(c.get("material_sidecar")) for c in scene_raw["children"] if c["entity_name"] == name)


def choose(slot_id: str, option_id: str) -> set:
    return bpy.ops.starbreaker.character_choice(slot=slot_id, choice="o:" + option_id)


if missing_names():
    failures.append(f"objects of {style_slot.id} not in scene.blend: {missing_names()}")
current = style_slot.current
other = next(s for s in reversed(styles) if s != current)
base = {o.id: o.objects[0] for o in style_slot.options if o.objects}
linked = choices.linked_swaps(style_slot, other)
result["a_before"] = visible()
bpy.ops.ed.undo_push(message="probe start")  # `ed.undo` needs two steps

# a. the style swap, one undo step
outcome = choose(style_slot.id, other)
result["a_operator"] = sorted(outcome)
result["a_after"] = visible()
shown_bases = [n for n in result["a_after"] if n in base.values()]
if shown_bases != [base[other]]:
    failures.append(f"a: style meshes shown after the swap {shown_bases}, wanted [{base[other]}]")
result["a_linked"] = {name: sidecar(name) for name, _ in linked}
for name, source in linked:
    if sidecar(name) != child_sidecar(source):
        failures.append(f"a: {name} has {sidecar(name)}, wanted the material file of {source}")
bpy.ops.ed.undo()
result["a_undo"] = visible()
result["a_undo_linked"] = {name: sidecar(name) for name, _ in linked}
if result["a_undo"] != result["a_before"]:
    failures.append(f"a: undo shows {result['a_undo']}, before it was {result['a_before']}")
root = root_object()
state.get(bpy.context.scene).package_root = root


# b. the pattern swap
def images() -> dict[tuple[str, str], str]:
    return {(m.name, n.name): (n.image.name if n.image else "")
            for m in bpy.data.materials if m.node_tree for n in m.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage"}


option = next(o for o in pattern_slot.options if o.exported and o.image)
before = images()
try:
    outcome = choose(pattern_slot.id, option.id)
except RuntimeError as exc:  # the operator's ERROR report
    outcome = {"CANCELLED"}
    result["b_error"] = str(exc).strip()
after = images()
changed = sorted({key[0] for key in after if before.get(key) != after[key]})
result["b_operator"], result["b_changed_materials"] = sorted(outcome), changed
result["b_changed_nodes"] = sum(1 for k in after if before.get(k) != after[k])
targets = [m.name for m in bpy.data.materials if m.get(PROP_MATERIAL_SIDECAR) and m.get("starbreaker_submaterial_json")
           and choices.targets_material(pattern_slot, choices_scene._source_material(root, str(m[PROP_MATERIAL_SIDECAR])),
                                        int(json.loads(m["starbreaker_submaterial_json"]).get("index", -1)))]
result["b_target_materials"] = sorted(targets)
result["b_slot_nodes"] = {m: [n.name for n in bpy.data.materials[m].node_tree.nodes
                              if n.get(choices.PROP_TEXTURE_SLOT, "").lower() == pattern_slot.input.lower()] for m in targets}
if "FINISHED" not in outcome or not changed:
    failures.append(f"b: the pattern swap changed no image ({result.get('b_error', outcome)})")
elif set(changed) - set(targets):
    failures.append(f"b: images changed outside the target materials: {sorted(set(changed) - set(targets))}")

# c. the head-wear rule
pick = next(s for s in styles if s != current)
armour_scene.apply_outfit(bpy.context, root_object(), helmet)
choose(style_slot.id, pick)
covered = set(helmet.get("covered_objects") or [])
wanted = sorted(n for n in next(o for o in style_slot.options if o.id == pick).objects if n not in covered)
result["c_helmet_style"], result["c_helmet_visible"], result["c_helmet_wanted"] = pick, visible(), wanted
if visible() != wanted:
    failures.append(f"c: with the helmet {visible()} show, wanted {wanted}")
armour_scene.apply_outfit(bpy.context, root_object(), bare)
result["c_bare_visible"] = visible()
bare_wanted = sorted(n for n in next(o for o in style_slot.options if o.id == pick).objects
                     if n not in set(bare.get("covered_objects") or []))
if visible() != bare_wanted:
    failures.append(f"c: bare head {visible()} show, wanted {bare_wanted}")


# d. renders
def head_bounds() -> tuple[Vector, Vector]:
    objs = [o for o in bpy.data.objects if o.type == "MESH" and not o.hide_render and any(
        "head_material" in str((s.material or {}).get(PROP_MATERIAL_SIDECAR, "")) for s in o.material_slots if s.material)]
    depsgraph = bpy.context.evaluated_depsgraph_get()
    points = []
    for obj in objs:
        evaluated = obj.evaluated_get(depsgraph)
        mesh = evaluated.to_mesh()
        points += [evaluated.matrix_world @ v.co for v in mesh.vertices]
        evaluated.to_mesh_clear()
    lo = Vector([min(p[i] for p in points) for i in range(3)])
    hi = Vector([max(p[i] for p in points) for i in range(3)])
    return lo, hi


def setup_render() -> None:
    scene = bpy.context.scene
    cube = bpy.data.objects.get("Cube")
    if cube is not None:
        bpy.data.objects.remove(cube, do_unlink=True)
    lo, hi = head_bounds()
    centre = (lo + hi) / 2 + Vector((0.0, 0.0, (hi.z - lo.z) * 0.1))
    size = max(hi.x - lo.x, hi.z - lo.z) * 1.7
    camera = bpy.data.objects.new("Probe Camera", bpy.data.cameras.new("Probe Camera"))
    scene.collection.objects.link(camera)
    camera.data.lens = 85.0
    distance = size / 2 / math.tan(camera.data.angle / 2)
    turn = math.radians(35.0)  # front 3/4: the character faces +Y
    camera.location = centre + Vector((math.sin(turn) * distance, math.cos(turn) * distance, 0.0))
    camera.rotation_euler = (math.pi / 2, 0.0, math.pi - turn)  # looks back at the centre
    scene.camera = camera
    sun = bpy.data.objects.new("Probe Sun", bpy.data.lights.new("Probe Sun", "SUN"))
    sun.data.energy = 3.0
    sun.rotation_euler = (math.radians(-50), 0.0, math.radians(150))
    scene.collection.objects.link(sun)
    world = scene.world or bpy.data.worlds.new("Probe World")
    scene.world = world
    world.use_nodes = True
    world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.6
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    from starbreaker_addon.runtime.render_rule import apply_render_rule

    apply_render_rule(scene.cycles, 64, bpy.context.preferences.addons["cycles"].preferences)  # the render rule: GPU denoise on (WOR-1986)
    scene.cycles.seed = 0
    scene.render.resolution_x = scene.render.resolution_y = 512
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"


def render(name: str) -> np.ndarray:
    path = out_dir / f"{name}.png"
    bpy.context.scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(str(path), check_existing=False)
    width, height = image.size
    pixels = np.zeros(width * height * 4, dtype=np.float32)
    image.pixels.foreach_get(pixels)
    bpy.data.images.remove(image)
    return pixels.reshape(height, width, 4)


render_styles = render_styles or styles[:3]
setup_render()
shots, result["d_renders"] = [], []
for style in render_styles:
    choose(style_slot.id, style)
    shots.append(render(f"style_{style}"))
    result["d_renders"].append(str(out_dir / f"style_{style}.png"))
row = np.concatenate(shots, axis=1)
strip = bpy.data.images.new("styles", row.shape[1], row.shape[0], alpha=True)
strip.pixels.foreach_set(row.ravel())
strip.filepath_raw = str(out_dir / "styles_side_by_side.png")
strip.file_format = "PNG"
strip.save()
result["d_side_by_side"] = strip.filepath_raw
differences = [float(np.abs(shots[i][..., :3] - shots[i + 1][..., :3]).mean()) for i in range(len(shots) - 1)]
result["d_differences"] = differences
if any(d < 1e-3 for d in differences):
    failures.append(f"d: two style renders are the same ({differences})")

# e. the patterns render: each pattern slot that the file leaves empty, empty and then with its
# first exported image (makeup and tattoo on the skin; the shader variant must show them).
empty_slots = [s for s in block.slots if s.kind == choices.PATTERN and s.current == "" and s.allows_none
               and any(o.exported and o.image for o in s.options)]
for slot in empty_slots:
    choose(slot.id, "")
off = render("patterns_off")
result["e_patterns"] = {}
for slot in empty_slots:
    option = next(o for o in slot.options if o.exported and o.image)
    choose(slot.id, option.id)
    result["e_patterns"][slot.id] = option.id
on = render("patterns_on")
pair = np.concatenate([off, on], axis=1)
both = bpy.data.images.new("patterns", pair.shape[1], pair.shape[0], alpha=True)
both.pixels.foreach_set(pair.ravel())
both.filepath_raw = str(out_dir / "patterns_off_on.png")
both.file_format = "PNG"
both.save()
result["e_off_on"] = both.filepath_raw
result["e_difference"] = float(np.abs(on[..., :3] - off[..., :3]).mean())
if result["e_difference"] < 1e-3:
    failures.append(f"e: the patterns do not show in the render ({result['e_difference']})")

result["failures"] = failures
(out_dir / "result.json").write_text(json.dumps(result, indent=1))
print("RESULT " + json.dumps(result))
if failures:
    sys.exit(1)
