"""Run in Blender: choosing a System Sky meters the view (WOR-2591).

``blender -b --factory-startup --python system_sky_exposure_blender_probe.py -- <dir> <result.json>``

A fixture export in ``<dir>``: one package and a ``Data/skyboxes.json`` with one dim sky.
The factory cube and light are removed (a sky-only view, as WOR-2573 metered). The probe
sets an AgX view at 0 stops, chooses the system, and records the view exposure against
the shared ``auto_exposure`` of a render of its own; then sets +3 stops and chooses the
package world again, which must not meter.
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path

import bpy
import numpy as np

ADDON = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON))

import starbreaker_addon  # noqa: E402

args = sys.argv[sys.argv.index("--") + 1:]
root, result_path = Path(args[0]), Path(args[1])
SKY_RADIANCE = 1e-4  # deep space: the game lifts this ~6 stops (EV compensation -4.5)

sky_image = "Data/Skies/fixture.world.exr"
(root / sky_image).parent.mkdir(parents=True)
image = bpy.data.images.new("fixture sky", 32, 16, alpha=True, float_buffer=True)
image.pixels.foreach_set(np.full(32 * 16 * 4, SKY_RADIANCE, dtype=np.float32))
image.filepath_raw = str(root / sky_image)
image.file_format = "OPEN_EXR"
image.save()
bpy.data.images.remove(image)

world = {"kind": "skybox", "projection": "equirectangular", "environment": sky_image, "strength": 1.0}
(root / "Data/skyboxes.json").write_text(json.dumps({"skyboxes": [{"system": "fixture", "world": world}]}),
                                         encoding="utf-8")
package_path = root / "Packages/Fixture/scene.json"
package_path.parent.mkdir(parents=True)
package_path.write_text(json.dumps({"version": 2, "package_rule": {"package_dir": "Packages/Fixture"},
                                    "root_entity": {"entity_name": "Fixture"}}), encoding="utf-8")
for name in ("palettes.json", "liveries.json"):
    package_path.with_name(name).write_text("{}", encoding="utf-8")

for name in ("Cube", "Light"):
    bpy.data.objects.remove(bpy.data.objects[name])

starbreaker_addon.register()
from starbreaker_addon.runtime.auto_exposure import auto_exposure  # noqa: E402
from starbreaker_addon.runtime.constants import SCENE_SYSTEM_SKY_PROP  # noqa: E402
from starbreaker_addon.runtime.package_ops import import_package  # noqa: E402
from starbreaker_addon.runtime.system_sky import PACKAGE_WORLD  # noqa: E402
from starbreaker_addon.runtime.view_exposure import camera_fov_deg  # noqa: E402

package_root = import_package(bpy.context, package_path)
bpy.context.view_layer.objects.active = package_root
scene = bpy.context.scene
scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = 4
scene.cycles.use_denoising = False  # a 96x54 metering of a flat sky: values, not a picture
scene.render.resolution_x, scene.render.resolution_y = 96, 54
scene.render.resolution_percentage = 100

scene.view_settings.view_transform = "AgX"
scene.view_settings.exposure = 0.0
setattr(scene, SCENE_SYSTEM_SKY_PROP, "fixture")
chosen = {"stops": scene.view_settings.exposure, "view_transform": scene.view_settings.view_transform,
          "look": scene.view_settings.look, "world": scene.world.name,
          "sky_strength": [n.inputs["Strength"].default_value for n in scene.world.node_tree.nodes
                           if n.type == "BACKGROUND"]}

bpy.ops.render.render()
settings = scene.render.image_settings
settings.file_format, settings.color_mode, settings.color_depth = "OPEN_EXR", "RGBA", "32"
with tempfile.TemporaryDirectory() as directory:
    path = Path(directory) / "probe.exr"
    bpy.data.images["Render Result"].save_render(str(path), scene=scene)
    render = bpy.data.images.load(str(path))
    width, height = render.size
    rgba = np.empty(width * height * 4, dtype=np.float32)
    render.pixels.foreach_get(rgba)
    bpy.data.images.remove(render)
metering = auto_exposure(rgba.reshape(height, width, 4)[..., :3], camera_fov_deg(scene))
chosen["want_stops"] = float(np.log2(metering.exposure))

scene.view_settings.exposure = 3.0
setattr(scene, SCENE_SYSTEM_SKY_PROP, PACKAGE_WORLD)
result_path.write_text(json.dumps({"chosen": chosen, "package_world_stops": scene.view_settings.exposure},
                                  indent=2), encoding="utf-8")
