"""Run in Blender: ``uv_pixel_x`` / ``uv_pixel_y`` of contract version 12 (WOR-2102), in Cycles.

``blender -b --factory-startup --python uv_pixel_blender_probe.py -- <result.json>``

A tilted, turned and scaled plane carries a skewed UV map and the UV metric that the
exporter writes (``starbreaker_uv_metric``, computed here with the exporter's formula).
The probe renders, for the front face and for the back face, three float images: the game's UV (``u``, ``1 - v``), and the nodes of
``graph_emit_pixel.uv_pixel`` for x and y. The UV change from one pixel to the next of
the first image is the real screen derivative; ``test_translated_uv_pixel.py`` compares
it with the other two at pixels inside the plane. This is a data render (box filter,
no denoise, 256 samples so that each pixel is the mean UV over its area; the
difference spans 4 pixels). All values are
synthetic.
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent)]

from starbreaker_addon.runtime.importer.graph_emit_pixel import UV_METRIC_ATTRIBUTE, uv_pixel  # noqa: E402

SIZE = 64
#: UV of a plane corner (x, y in -1..1): skewed and stretched, Blender's V up.
def uv_of(x: float, y: float) -> tuple[float, float]:
    return 0.3 * x + 0.1 * y + 0.5, -0.05 * x + 0.8 * y + 0.5


class Emitter:
    """The part of ``GraphEmitter`` that ``uv_pixel`` uses."""

    def __init__(self, tree):
        self.tree, self.nodes, self.links, self.shared = tree, tree.nodes, tree.links, {}

    def node(self, node_type, label=None, **properties):
        node = self.nodes.new(node_type)
        for name, value in properties.items():
            setattr(node, name, value)
        if label:
            node.label = label
        return node

    def link(self, value, socket):
        self.links.new(value, socket)

    def once(self, key, node_type, **properties):
        if key not in self.shared:
            self.shared[key] = self.node(node_type, **properties)
        return self.shared[key]

    def math(self, operation, *operands, label=None):
        node = self.node("ShaderNodeMath", label, operation=operation, use_clamp=False)
        for index, operand in enumerate(operands):
            if isinstance(operand, (int, float)):
                node.inputs[index].default_value = float(operand)
            else:
                self.link(operand, node.inputs[index])
        return node.outputs[0]


def plane():
    mesh = bpy.data.meshes.new("plane")
    corners = [(-1, -1), (1, -1), (1, 1), (-1, 1)]
    mesh.from_pydata([(x, y, 0.0) for x, y in corners], [], [(0, 1, 2, 3)])
    layer = mesh.uv_layers.new(name="UVMap")
    for loop in mesh.loops:
        x, y = corners[loop.vertex_index]
        layer.data[loop.index].uv = uv_of(x, y)
    # The exporter's metric (game V down): Pu, Pv from the affine UV.
    (a, b), (c, d) = (0.3, 0.1), (0.05, -0.8)  # d(u, v_game) / d(x, y)
    det = a * d - b * c
    pu, pv = Vector((d / det, -c / det, 0.0)), Vector((-b / det, a / det, 0.0))
    metric = mesh.attributes.new(UV_METRIC_ATTRIBUTE, "FLOAT_VECTOR", "POINT")
    for item in metric.data:
        item.vector = (pu.dot(pu), pu.dot(pv), pv.dot(pv))
    obj = bpy.data.objects.new("plane", mesh)
    obj.matrix_world = Matrix.Rotation(math.radians(25.0), 4, "Z") @ Matrix.Rotation(math.radians(-35.0), 4, "X") @ Matrix.Scale(1.7, 4)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def material(kind: str):
    mat = bpy.data.materials.new(kind)
    mat.use_nodes = True
    tree = mat.node_tree
    tree.nodes.clear()
    emit = Emitter(tree)
    if kind == "uv":
        uv = emit.node("ShaderNodeUVMap", uv_map="UVMap").outputs[0]
        flip = emit.node("ShaderNodeVectorMath", operation="MULTIPLY_ADD")
        emit.link(uv, flip.inputs[0])
        flip.inputs[1].default_value, flip.inputs[2].default_value = (1.0, -1.0, 1.0), (0.0, 1.0, 0.0)
        value = flip.outputs[0]
    else:
        # Plus 1: an emission colour is kept positive.
        shift = emit.node("ShaderNodeVectorMath", operation="ADD")
        emit.link(uv_pixel(emit, 0 if kind == "x" else 1), shift.inputs[0])
        shift.inputs[1].default_value = (1.0, 1.0, 1.0)
        value = shift.outputs[0]
    shader = emit.node("ShaderNodeEmission")
    shader.inputs["Strength"].default_value = 1.0
    emit.link(value, shader.inputs["Color"])
    out = emit.node("ShaderNodeOutputMaterial")
    emit.link(shader.outputs[0], out.inputs["Surface"])
    return mat


def render(obj, kind: str, directory: Path) -> list[list[float]]:
    obj.data.materials.clear()
    obj.data.materials.append(material(kind))
    scene = bpy.context.scene
    path = directory / f"{kind}.exr"
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(str(path))
    pixels = list(image.pixels)
    return [pixels[i:i + 4] for i in range(0, len(pixels), 4)]


def main() -> None:
    result = Path(sys.argv[sys.argv.index("--") + 1])
    bpy.ops.wm.read_homefile(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.samples, scene.cycles.use_denoising = 256, False
    scene.cycles.pixel_filter_type, scene.cycles.filter_width = "BOX", 1.0
    scene.render.resolution_x = scene.render.resolution_y = 2 * SIZE
    scene.render.resolution_percentage = 50
    scene.render.film_transparent = True
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_depth = "32"
    scene.view_settings.view_transform = "Standard"
    scene.world = bpy.data.worlds.new("w")
    camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    camera.data.lens, camera.data.sensor_width = 50.0, 36.0
    camera.location = (0.4, -0.3, 6.0)
    scene.collection.objects.link(camera)
    obj = plane()
    check_viewport_drivers(scene, obj, camera)
    front = obj.matrix_world.copy()
    rows = []
    # The front face, then the back face (the plane turned half a turn about its x axis).
    for case, matrix in (("front", front), ("back", front @ Matrix.Rotation(math.pi, 4, "X"))):
        obj.matrix_world = matrix
        with tempfile.TemporaryDirectory() as directory:
            images = {kind: render(obj, kind, Path(directory)) for kind in ("uv", "x", "y")}
        at = lambda px, py: images["uv"][py * SIZE + px]
        for py in range(3, SIZE - 3, 3):
            for px in range(3, SIZE - 3, 3):
                # Inside the plane only: all neighbours have UV.
                near = [at(px + dx, py + dy) for dx in (-2, 0, 2) for dy in (-2, 0, 2)]
                if any(n[3] < 0.999 for n in near):
                    continue
                # Image rows go up; the screen's y axis (camera Y) goes up too.
                want_x = [(at(px + 2, py)[c] - at(px - 2, py)[c]) / 4 for c in (0, 1)]
                want_y = [(at(px, py + 2)[c] - at(px, py - 2)[c]) / 4 for c in (0, 1)]
                got_x = [v - 1.0 for v in images["x"][py * SIZE + px][:2]]
                got_y = [v - 1.0 for v in images["y"][py * SIZE + px][:2]]
                rows.append({"case": case, "pixel": [px, py], "want_x": want_x, "got_x": got_x, "want_y": want_y, "got_y": got_y})
    result.write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows}, indent=1), encoding="utf-8")


def check_viewport_drivers(scene, obj, camera):
    from starbreaker_addon.runtime import viewport_pixel

    viewport_pixel.register()
    for axis in ("x", "y"):
        obj.data.materials.append(material(axis))
    projection = Matrix.Diagonal((2.0, 4.0, 1.0, 1.0))

    def pixel_sizes():
        graph = bpy.context.evaluated_depsgraph_get()
        sizes = []
        for material_slot in obj.material_slots:
            tree = material_slot.material.node_tree
            evaluated = tree.evaluated_get(graph)
            for mode in ("persp", "ortho"):
                for curve in tree.animation_data.drivers:
                    socket = tree.path_resolve(curve.data_path.rsplit(".", 1)[0])
                    if mode in socket.node.label:
                        sizes.append(evaluated.path_resolve(curve.data_path))
        return sizes

    def check_sizes(expected):
        sizes = pixel_sizes()
        assert len(sizes) == len(expected), sizes
        assert all(math.isclose(value, want, rel_tol=1e-6) for value, want in zip(sizes, expected)), sizes

    # A synthetic 200 x 50 viewport has different horizontal and vertical steps.
    viewport_pixel._set_footprint(scene, viewport_pixel._footprint(projection, 200, 50, True))
    check_sizes((1 / 200, 0, 1 / 100, 0))
    scene.camera = camera
    check_sizes((1 / 200, 0, 1 / 100, 0))
    viewport_pixel._set_footprint(scene, viewport_pixel._footprint(projection, 400, 50, False))
    check_sizes((0, 1 / 400, 0, 1 / 100))
    # Leave the viewport values active. The numerical camera render below must
    # still use its own 64 x 64 frame and lens.


def check_saved_pixel_groups():
    from starbreaker_addon.runtime.constants import MATERIAL_BUILT_TRANSLATED, PROP_MATERIAL_SOURCE
    from starbreaker_addon.runtime.importer.graph_emit import (
        EMITTER_VERSION, PROP_EMITTER_VERSION, PROP_VARIANT_KEY,
    )
    from starbreaker_addon.runtime.importer.graph_emit_pixel import PIXEL_EXPRESSIONS
    from starbreaker_addon.runtime.package_ops import _material_slot_needs_refresh

    mat = material("uv")
    mat[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_TRANSLATED
    tree = mat.node_tree
    for name in ("stage", "region"):
        group = bpy.data.node_groups.new(name, "ShaderNodeTree")
        group[PROP_VARIANT_KEY] = name
        group[PROP_EMITTER_VERSION] = EMITTER_VERSION - 1
        tree.nodes.new("ShaderNodeGroup").node_tree = group
        tree = group
    assert not _material_slot_needs_refresh(mat)
    value = tree.nodes.new("ShaderNodeValue")
    value.outputs[0].driver_add("default_value").driver.expression = PIXEL_EXPRESSIONS["persp"]
    assert _material_slot_needs_refresh(mat)


check_saved_pixel_groups()
main()
