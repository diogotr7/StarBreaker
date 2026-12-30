"""Run in Blender: choosing a System Sky leaves the exposure and lights a sunless scene (WOR-2621).

``blender -b --factory-startup --python system_sky_exposure_blender_probe.py -- <dir> <result.json>``

A fixture export in ``<dir>``: one package, whose root empty the probe makes, and a ``Data/skyboxes.json`` with one dim sky.
The factory cube and point light are removed: the scene has no sun. The probe sets an AgX
view at 0 stops and chooses the system (``no_sun``); then turns the Star Lamp off, adds a
sun lamp of the scene's own and chooses the system again (``with_sun``).
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy
import numpy as np

ADDON = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ADDON), str(Path(__file__).resolve().parent)]

import probe_package  # noqa: E402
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
from starbreaker_addon.runtime.constants import SCENE_STAR_LAMP_PROP, SCENE_SYSTEM_SKY_PROP  # noqa: E402
from starbreaker_addon.runtime.system_sky import PACKAGE_WORLD, STAR_LAMP_NAME  # noqa: E402

bpy.context.view_layer.objects.active = probe_package.package_root(package_path, "Fixture")
scene = bpy.context.scene


def choose(system: str) -> dict:
    setattr(scene, SCENE_SYSTEM_SKY_PROP, system)
    lamp = bpy.data.objects.get(STAR_LAMP_NAME)
    return {"stops": scene.view_settings.exposure, "world": scene.world.name,
            "star_lamp": getattr(scene, SCENE_STAR_LAMP_PROP),
            "lamp_in_scene": lamp is not None and lamp.name in scene.objects,
            "sky_strength": [n.inputs["Strength"].default_value for n in scene.world.node_tree.nodes
                             if n.type == "BACKGROUND"]}


scene.view_settings.view_transform = "AgX"
scene.view_settings.exposure = 0.0
no_sun = choose("fixture")

choose(PACKAGE_WORLD)
setattr(scene, SCENE_STAR_LAMP_PROP, False)
sun = bpy.data.objects.new("scene sun", bpy.data.lights.new("scene sun", type="SUN"))
scene.collection.objects.link(sun)
with_sun = choose("fixture")

result_path.write_text(json.dumps({"no_sun": no_sun, "with_sun": with_sun}, indent=2), encoding="utf-8")
