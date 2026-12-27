"""Run in Blender: the sliders, Auto Exposure and the file give a shader one value (WOR-4100).

``blender -b --factory-startup --python scene_values_blender_probe.py -- <folder>``

Each check renders a plane whose glow is the season, the adapted luminance and minus the mean log
luminance, read by View Layer Attribute nodes as the shaders read them.
"""

from __future__ import annotations

import json
import math
import sys
import unittest
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    SCENE_ADAPTED_LUMINANCE_PROP as ADAPTED, SCENE_MEAN_LOG_LUMINANCE_PROP as MEAN, SCENE_SEASON_PROP as SEASON)
from starbreaker_addon.runtime.view_exposure import set_exposure_state  # noqa: E402

OUT = Path(sys.argv[sys.argv.index("--") + 1])
START = {SEASON: 0.0, ADAPTED: 0.18, MEAN: math.log2(0.18)}


def make_scene() -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    camera.location = (0.0, 0.0, 3.0)
    scene.collection.objects.link(camera)
    scene.camera = camera
    bpy.ops.mesh.primitive_plane_add(size=20)
    material = bpy.data.materials.new("glow")
    material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    combine, glow, output = (tree.nodes.new(f"ShaderNode{kind}") for kind in ("CombineXYZ", "Emission", "OutputMaterial"))
    for index, name in enumerate((SEASON, ADAPTED, MEAN)):
        node = tree.nodes.new("ShaderNodeAttribute")
        node.attribute_type, node.attribute_name = "VIEW_LAYER", name
        sign = tree.nodes.new("ShaderNodeMath")
        sign.operation, sign.inputs[1].default_value = "MULTIPLY", -1.0 if name == MEAN else 1.0
        tree.links.new(node.outputs["Fac"], sign.inputs[0])
        tree.links.new(sign.outputs[0], combine.inputs[index])
    tree.links.new(combine.outputs[0], glow.inputs[0])
    tree.links.new(glow.outputs[0], output.inputs[0])
    bpy.context.object.data.materials.append(material)
    render = scene.render
    render.engine, scene.cycles.samples, scene.cycles.use_denoising = "CYCLES", 1, False
    render.resolution_x = render.resolution_y = 8
    render.image_settings.file_format = "OPEN_EXR"
    render.image_settings.color_depth = "32"


def reopen() -> None:
    path = str(OUT / "scene.blend")
    bpy.ops.wm.save_as_mainfile(filepath=path)
    bpy.ops.wm.open_mainfile(filepath=path)


class SceneValueTests(unittest.TestCase):
    def setUp(self) -> None:
        starbreaker_addon.register()
        self.registered = True
        self.addCleanup(self.turn_off)
        make_scene()

    def turn_off(self) -> None:
        if self.registered:
            starbreaker_addon.unregister()
            self.registered = False

    def write_as_the_exporter(self) -> None:
        for name, value in START.items():
            bpy.context.scene[name] = value

    def assert_seen(self, season: float, adapted: float, mean: float) -> None:
        scene = bpy.context.scene
        scene.render.filepath = str(OUT / "seen.exr")
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(scene.render.filepath)
        seen = list(image.pixels[:3])
        bpy.data.images.remove(image)
        for got, wanted in zip(seen, (season, adapted, -mean)):
            self.assertAlmostEqual(got, wanted, places=4)
        if self.registered:
            for name, wanted in ((SEASON, season), (ADAPTED, adapted), (MEAN, mean)):
                self.assertAlmostEqual(getattr(scene, name), wanted, places=4)

    def test_the_file_is_right_with_the_add_on_off_and_on(self) -> None:
        self.write_as_the_exporter()
        reopen()
        self.assert_seen(*START.values())
        self.turn_off()
        self.assert_seen(*START.values())

    def test_a_slider_changes_the_picture_of_an_exported_file(self) -> None:
        self.write_as_the_exporter()
        scene = bpy.context.scene
        scene.starbreaker_season, scene.starbreaker_adapted_luminance, scene.starbreaker_mean_log_luminance = 0.5, 0.7, -4.0
        self.assert_seen(0.5, 0.7, -4.0)
        reopen()
        self.turn_off()
        self.assert_seen(0.5, 0.7, -4.0)

    def test_auto_exposure_and_the_sliders_follow_each_other(self) -> None:
        self.write_as_the_exporter()
        set_exposure_state(bpy.context.scene, 0.4, -3.0)
        self.assert_seen(0.0, 0.4, -3.0)
        bpy.context.scene.starbreaker_adapted_luminance = 0.9
        self.assert_seen(0.0, 0.9, -3.0)

    def test_a_scene_with_no_values_has_the_defaults_of_the_add_on(self) -> None:
        self.assert_seen(*START.values())

    def test_an_old_file_keeps_the_values_that_the_user_gave_the_sliders(self) -> None:
        self.turn_off()
        for name, value in START.items():
            setattr(bpy.types.Scene, name, bpy.props.FloatProperty(default=value))
        bpy.context.scene.starbreaker_season, bpy.context.scene.starbreaker_adapted_luminance = 0.3, 0.6
        reopen()
        starbreaker_addon.register()
        self.registered = True
        self.assertEqual([name for name in START if name in bpy.context.scene], [])
        self.assert_seen(0.3, 0.6, START[MEAN])

    def test_a_rendered_view_gets_the_new_value(self) -> None:
        self.write_as_the_exporter()
        scene = bpy.context.scene
        graph = bpy.context.evaluated_depsgraph_get()
        for write in (lambda: setattr(scene, ADAPTED, 0.5), lambda: set_exposure_state(scene, 0.5, -1.0)):
            scene[ADAPTED] = 0.18
            scene.update_tag()
            bpy.context.view_layer.update()
            write()
            bpy.context.view_layer.update()
            self.assertAlmostEqual(scene.evaluated_get(graph)[ADAPTED], 0.5, places=6)

    def test_a_key_frame_on_a_slider_changes_the_picture(self) -> None:
        self.write_as_the_exporter()
        scene = bpy.context.scene
        for frame, value in ((1, 0.2), (11, 0.8)):
            scene.starbreaker_adapted_luminance = value
            scene.keyframe_insert(ADAPTED, frame=frame)
        for frame, value in ((1, 0.2), (11, 0.8)):
            scene.frame_set(frame)
            self.assert_seen(0.0, value, START[MEAN])


outcome = unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(SceneValueTests))
(OUT / "result.json").write_text(json.dumps({"good": outcome.wasSuccessful(), "run": outcome.testsRun, "blender": bpy.app.version_string}), encoding="utf-8")
