"""The camera fade of a lamp in Blender: kept when it is right, built again when it is not (WOR-4444).

    blender -b --factory-startup --python-exit-code 1 --python tests/lamp_camera_fade_blender_probe.py

Values are synthetic.
"""

import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.runtime import lamp_camera_fade as fade
from starbreaker_addon.runtime.lamp_game_terms import apply_lamp_game_terms

RECORD = {"fade_min_distance_m": 0.1, "fade_min_fade_m": 7.3, "fade_max_distance_m": 90.7, "fade_max_fade_m": 30.1}
MARK = "probe mark"


def new_lamp(name, x):
    lamp = bpy.data.objects.new(name, bpy.data.lights.new(name, "POINT"))
    bpy.context.scene.collection.objects.link(lamp)
    lamp.location.x = x
    lamp.data.use_nodes = True
    return lamp


def curve(lamp):
    found, = [c for c in lamp.data.node_tree.animation_data.drivers if c.data_path == fade._DISTANCE_PATH]
    return found


def apply(lamp, record, kept, what):
    """Run the pass. A mark on the factor node shows if the nodes stayed; the result must be right in both cases."""
    nodes = lamp.data.node_tree.nodes
    nodes[fade.CAMERA_FADE_NODE][MARK] = True
    assert fade.apply_camera_fade(lamp, record)
    tree = lamp.data.node_tree
    assert (MARK in tree.nodes[fade.CAMERA_FADE_NODE]) == kept, f"{what}: kept must be {kept}"
    assert fade._has_camera_fade(lamp, fade.fade_window(record)), what
    assert sum(node.name.startswith("camera ") for node in tree.nodes) == 3 + sum(
        side is not None for side in fade.fade_window(record)), what
    print("OK", what)


def evaluated(lamp):
    """(camera distance, muted) of the lamp as the depsgraph has it."""
    bpy.context.view_layer.update()
    tree = lamp.evaluated_get(bpy.context.evaluated_depsgraph_get()).data.node_tree
    muted, = [link.is_muted for link in tree.links if link.from_node.name == fade.CAMERA_FADE_NODE]
    return round(tree.nodes[fade.DISTANCE_NODE].outputs[0].default_value, 4), muted


def main():
    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete(use_global=False)
    camera = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
    bpy.context.scene.collection.objects.link(camera)
    bpy.context.scene.camera = camera
    lamp = new_lamp("Lamp", 3.0)
    assert fade.apply_camera_fade(lamp, RECORD)
    apply(lamp, RECORD, True, "same window")

    apply_lamp_game_terms([lamp], False)
    assert evaluated(lamp) == (3.0, True)
    apply_lamp_game_terms([lamp], True)
    apply(lamp, RECORD, True, "Realistic and back")
    assert evaluated(lamp) == (3.0, False)
    camera.location.x = -1.0
    assert evaluated(lamp) == (4.0, False), "a kept driver follows the camera"

    changed = {**RECORD, "fade_max_distance_m": 80.0}
    apply(lamp, changed, False, "changed distance")
    near_only = {**RECORD, "fade_max_fade_m": 0.0}
    apply(lamp, near_only, False, "far side gone")
    apply(lamp, near_only, True, "near side only")
    apply(lamp, RECORD, False, "far side back")

    tree = lamp.data.node_tree
    tree.links.remove(tree.nodes[fade.APPLY_NODE].inputs[1].links[0])
    apply(lamp, RECORD, False, "cut link")
    curve(lamp).driver.variables["cx"].targets[0].use_fallback_value = False
    apply(lamp, RECORD, False, "driver from before WOR-2040")
    lamp.data.node_tree.animation_data.drivers.remove(curve(lamp))
    apply(lamp, RECORD, False, "no driver")

    copy = new_lamp("Copy", 9.0)
    copy.data = lamp.data
    apply(copy, RECORD, False, "shared data")
    assert copy.data != lamp.data
    assert fade.apply_camera_fade(lamp, RECORD)  # the pass took the fade out of the shared data
    copy.data = lamp.data.copy()
    apply(copy, RECORD, False, "copy that reads the first lamp")
    assert evaluated(copy) == (10.0, False) and evaluated(lamp) == (4.0, False)

    assert not fade.apply_camera_fade(lamp, {})
    assert not any(node.name.startswith("camera ") for node in lamp.data.node_tree.nodes)
    print("ALL OK")


main()
