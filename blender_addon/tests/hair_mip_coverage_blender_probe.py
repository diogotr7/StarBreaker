"""Hair card coverage at the game's opacity mip (WOR-2664): headless Blender probe.

The HairPBR card discard keeps a fragment when ``opacity * gain > noise^1.5``, with the
opacity map sampled at its implicit mip level. Cycles sampled mip 0, so thin strands
dropped out and the top of the head showed too much scalp (WOR-2633). This probe
imports a character export, renders it from a camera fitted to an in-game shot and
measures the fraction of dark pixels (hair) in a box on the top-back of the head.

Usage (snap Blender: set ``TMPDIR`` under your home)::

    blender -b --factory-startup --python-exit-code 1 \\
      --python tests/hair_mip_coverage_blender_probe.py -- \\
      <export root> <package scene.json, relative to the root> <build-result.json> \\
      <camera.json> <output dir>

The camera is ``reference/in-game/Me/cams/me_1.json`` (fit 28.75 px rms). The box, the
dark threshold and the game value come from WOR-2633: game 0.621, mip 0 0.461,
mip 2 0.509, mip 3 0.528; with the WOR-2671 crown fix 0.593. The probe fails under ``PASS_FRACTION``; it writes
``result.json`` and ``frame.png`` to the output dir.
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.runtime.render_rule import apply_render_rule  # noqa: E402

# Full-frame pixel box (x0, y0, x1, y1), rows from the top, at the camera's resolution.
BOX = (532, 200, 932, 450)
# A pixel is "dark" (hair, not lit scalp or background) when its largest 8-bit sRGB
# channel is below this.
DARK_BELOW = 40
GAME_FRACTION = 0.621
MIP0_FRACTION = 0.461
# The mip 0 render (0.461) fails; the per-pixel level with the view-angle bias of the
# scalp read (mix(0, -1.5, f)) measured 0.494 (WOR-2664). The rest of the gap was the
# crown sitting about 30 px low: the hair did not follow the identity joint offsets
# (WOR-2670). With WOR-2671 the export measures 0.593 (CPU and GPU agree to 4 places on
# the WOR-2664 export). An export without WOR-2671 (0.494) fails. The 0.028 left to the
# game is the strand density at the silhouette.
PASS_FRACTION = 0.57
# Render region (fractions of the frame, Blender's bottom-up y) around the box.
BORDER = (0.15, 0.55, 0.75, 1.0)
WORLD_GREY = 0.25


def main() -> None:
    args = sys.argv[sys.argv.index("--") + 1:]
    export_root, scene_rel, build_result, camera_path, out_dir = args
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)

    import starbreaker_addon

    starbreaker_addon.register()
    from starbreaker_addon.character.armour_scene import apply_outfit
    from starbreaker_addon.character.scene_import import import_character

    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete(use_global=False)
    scene = bpy.context.scene
    root = import_character(bpy.context, scene, export_root, scene_rel)
    outfit = json.loads(Path(build_result).read_text(encoding="utf-8")).get("outfit")
    apply_outfit(bpy.context, root, outfit)
    bpy.context.view_layer.update()

    spec = json.loads(Path(camera_path).read_text(encoding="utf-8"))
    data = bpy.data.cameras.new("hair_probe")
    camera = bpy.data.objects.new("hair_probe", data)
    scene.collection.objects.link(camera)
    scene.camera = camera
    camera.location = spec["location"]
    camera.rotation_euler = spec["rotation_euler"]
    data.sensor_fit = "HORIZONTAL"
    data.angle_x = math.radians(spec["fov_deg"])
    width, height = spec["width"], spec["height"]

    render = scene.render
    render.resolution_x, render.resolution_y, render.resolution_percentage = width, height, 100
    render.use_border = True
    render.use_crop_to_border = True
    render.border_min_x, render.border_min_y, render.border_max_x, render.border_max_y = BORDER
    render.engine = "CYCLES"
    render.image_settings.file_format = "PNG"
    render.image_settings.color_depth = "8"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    prefs.compute_device_type = "OPTIX"
    prefs.get_devices()
    for device in prefs.devices:
        device.use = True
    scene.cycles.device = "GPU"
    apply_render_rule(scene.cycles, 64, prefs)
    if scene.world is None:
        scene.world = bpy.data.worlds.new("hair_probe")
    scene.world.use_nodes = True
    scene.world.node_tree.nodes["Background"].inputs[0].default_value = (WORLD_GREY, WORLD_GREY, WORLD_GREY, 1.0)

    frame = out / "frame.png"
    render.filepath = str(frame)
    bpy.ops.render.render(write_still=True)

    image = bpy.data.images.load(str(frame))
    crop_w, crop_h = image.size
    pixels = list(image.pixels)
    # Blender's border starts at int(min * size); the crop's top row is the frame's
    # row height - (top edge of the border).
    left = int(BORDER[0] * width)
    top = height - (int(BORDER[1] * height) + crop_h)
    x0, y0, x1, y1 = BOX
    dark = total = 0
    for row in range(y0, y1):
        flipped = crop_h - 1 - (row - top)
        for col in range(x0, x1):
            base = 4 * (flipped * crop_w + (col - left))
            peak = max(pixels[base], pixels[base + 1], pixels[base + 2])
            total += 1
            dark += round(peak * 255.0) < DARK_BELOW
    fraction = dark / total
    result = {
        "blender": bpy.app.version_string,
        "dark_fraction": fraction,
        "pass_fraction": PASS_FRACTION,
        "game_fraction": GAME_FRACTION,
        "mip0_fraction": MIP0_FRACTION,
        "crop": [crop_w, crop_h, left, top],
        "box": list(BOX),
        "camera": str(camera_path),
    }
    (out / "result.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    print("HAIR_DARK_FRACTION", f"{fraction:.4f}", "pass" if fraction >= PASS_FRACTION else "FAIL")
    if fraction < PASS_FRACTION:
        raise SystemExit(f"hair dark fraction {fraction:.3f} < {PASS_FRACTION} (game {GAME_FRACTION})")


main()
