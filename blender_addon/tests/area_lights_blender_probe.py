"""Render an area lamp with an empty, then populated, room in real Cycles."""

import sys
from pathlib import Path
from types import SimpleNamespace

import bpy
from mathutils import Matrix, Vector

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.manifest import SceneManifest
from starbreaker_addon.runtime.constants import SCENE_AXIS_CONVERSION
from starbreaker_addon.runtime.importer.area_lights import AreaLightsMixin, remove_area_lights


def main(directory):
    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete(use_global=False)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 16
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.use_denoising = False
    scene.cycles.max_bounces = 0
    scene.render.resolution_x = scene.render.resolution_y = 16
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.world.use_nodes = True
    scene.world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0

    def new_object(name, data=None, parent=None):
        obj = bpy.data.objects.new(name, data)
        scene.collection.objects.link(obj)
        obj.parent = parent
        return obj

    root = new_object("Package")
    anchor = new_object("Interior", parent=root)
    anchor.matrix_basis = SCENE_AXIS_CONVERSION.inverted()
    bpy.ops.mesh.primitive_plane_add(size=4)
    bpy.context.object.parent = root
    lamp_data = bpy.data.lights.new("Lamp", "POINT")
    lamp_data.energy = 100  # Synthetic light intensity.
    lamp = new_object("Lamp", lamp_data, anchor)
    lamp.location = SCENE_AXIS_CONVERSION @ Vector((0, 0, 2))
    camera_data = bpy.data.cameras.new("Camera")
    camera_data.type = "ORTHO"
    camera_data.ortho_scale = 2
    camera = new_object("Camera", camera_data)
    camera.location.z = 7
    scene.camera = camera

    manifest = SceneManifest.from_value({
        "interiors": [{
            "name": anchor.name,
            "lights": [{"name": lamp.name, "shadow_casting": False, "affects_this_area_only": True}],
            "room_volumes": [{
                "kind": "box",
                "room": "Synthetic",
                "transform": [list(row) for row in Matrix.Identity(4)],
                "box_min": [-1, -1, 1],
                "box_max": [1, 1, 3],
            }],
        }],
    })

    class Importer(AreaLightsMixin):
        def _interior_anchor(self, objects, index, interior):
            return anchor

    importer = Importer()
    importer.context = bpy.context
    importer.package_root = root
    importer.package = SimpleNamespace(scene=manifest)

    def render(name):
        path = directory / f"{name}.exr"
        scene.render.filepath = str(path)
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(str(path))
        value = image.pixels[4 * (8 * 16 + 8)]
        bpy.data.images.remove(image)
        return value

    baseline = render("baseline")
    assert baseline > 0.1, baseline

    report = importer.apply_area_lights()
    assert report["receivers_per_room"] == {"Interior/Synthetic": 0}, report
    empty = render("empty")
    assert empty < 1e-5, f"Empty room leaked {empty:.5f} (baseline {baseline:.5f})"
    marker_name = lamp.light_linking.receiver_collection.objects[0].name
    saved = directory / "empty_room.blend"
    bpy.ops.wm.save_as_mainfile(filepath=str(saved))
    bpy.ops.wm.open_mainfile(filepath=str(saved))
    scene = bpy.context.scene
    root, anchor, lamp = (bpy.data.objects[name] for name in ("Package", "Interior", "Lamp"))
    importer.context = bpy.context
    importer.package_root = root
    assert render("reopened") < 1e-5, "The empty room leaked after reopening"

    root.name = "Renamed Package"
    manifest.interiors[0].raw["room_volumes"][0]["box_min"][2] = -1
    report = importer.apply_area_lights()
    assert report["receivers_per_room"] == {"Interior/Synthetic": 1}, report
    assert marker_name not in bpy.data.objects, "Refresh left the old receiver marker behind"
    populated = render("populated")
    assert abs(populated - baseline) < 1e-5, (populated, baseline)
    remove_area_lights(root)
    assert lamp.light_linking.receiver_collection is None


if __name__ == "__main__":
    main(Path(sys.argv[sys.argv.index("--") + 1]))
