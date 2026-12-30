"""Render the synthetic sky of a package with separate RGB axes, then set the same sky again."""

import json
import math
from pathlib import Path
import sys

import bpy
from mathutils import Vector
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.manifest import PackageBundle
from starbreaker_addon.runtime.env_probe_utils import equirect_directions
from starbreaker_addon.runtime.skybox_world import apply_package_world

root = Path(sys.argv[sys.argv.index("--") + 1])
relative_image = "Data/fixture.world.exr"
image_path = root / relative_image
image_path.parent.mkdir()
width, height = 64, 32
directions = equirect_directions(width, height)
rgba = np.ones((height, width, 4), dtype=np.float32)
rgba[:, :, :3] = np.maximum(directions, 0.0) ** 8
image = bpy.data.images.new("synthetic axis colors", width, height, alpha=True, float_buffer=True)
image.pixels.foreach_set(rgba.ravel())
image.filepath_raw = str(image_path)
image.file_format = "OPEN_EXR"
image.save()
bpy.data.images.remove(image)

package_path = root / "Packages/Fixture/scene.json"
package_path.parent.mkdir(parents=True)
package_path.write_text(json.dumps({
    "version": 2,
    "package_rule": {"package_dir": "Packages/Fixture"},
    "root_entity": {"entity_name": "Fixture"},
    "world": {
        "kind": "skybox", "projection": "equirectangular",
        "environment": relative_image, "strength": 0.25,
    },
}), encoding="utf-8")
for name in ("palettes.json", "liveries.json"):
    package_path.with_name(name).write_text("{}", encoding="utf-8")

package = PackageBundle.load(package_path)
apply_package_world(bpy.context, package)
scene = bpy.context.scene
scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = 4
scene.cycles.use_denoising = False
scene.render.resolution_x = 1
scene.render.resolution_y = 1
scene.render.resolution_percentage = 100
scene.render.image_settings.file_format = "OPEN_EXR"
scene.render.image_settings.color_depth = "32"
scene.render.filepath = str(root / "sample.exr")
scene.camera.data.angle = math.radians(1)


def rgb_in_direction(direction):
    scene.camera.rotation_euler = Vector(direction).to_track_quat("-Z", "Y").to_euler()
    bpy.ops.render.render(write_still=True)
    result = bpy.data.images.load(scene.render.filepath, check_existing=False)
    rgb = result.pixels[:3]
    bpy.data.images.remove(result)
    return np.asarray(rgb)


# Stay inside the first complete texel ring for the north probe. At the
# pole, Blender's environment sampler can filter across the EXR's V seam.
for direction in np.array([(1, 0, 0), (0, 1, 0), (0.1, 0, math.sqrt(0.99))]):
    expected = np.maximum(direction, 0.0) ** 8 * 0.25
    np.testing.assert_allclose(rgb_in_direction(direction), expected, atol=0.008)

world = scene.world
rotation = world.node_tree.nodes["StarBreaker Skybox Rotation"].inputs["Rotation"]
rotation.default_value.z = math.pi / 2
apply_package_world(bpy.context, package)  # keeps the rotation that the user set
assert scene.world == world
np.testing.assert_allclose(rotation.default_value.z, math.pi / 2, atol=1e-6)
np.testing.assert_allclose(rgb_in_direction((1, 0, 0)), (0, 0.25, 0), atol=0.008)
print("Skybox axes and second set verified")
