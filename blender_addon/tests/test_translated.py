"""Translated shaders: a material from the shader graph of its variant.

Stub suite (no Blender). ``fake_nodes`` stands in for Blender's node API and
computes the value of the nodes that the add-on makes; ``shader_graph_eval``
computes the value of the graph. They must agree on sample points, for
synthetic graphs (``shader_graph_samples``). ``test_translated_blender.py``
does the same comparison in Cycles.
"""

from __future__ import annotations

import contextlib
import gc
import io
import json
import math
import tempfile
import types
import unittest
import weakref
from typing import Any
from unittest import mock
from pathlib import Path

import fake_nodes
import shader_graph_samples as samples
from shader_graph_eval import evaluate as evaluate_graph
from shader_graph_eval import vec

bpy = fake_nodes.install()

from starbreaker_addon.runtime import shader_graph  # noqa: E402
from starbreaker_addon.runtime import shader_graph_plan as planning  # noqa: E402
from starbreaker_addon.runtime import validators  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_TRANSLATION_REPORT,
    SCENE_ADAPTED_LUMINANCE_PROP,
    SCENE_MEAN_LOG_LUMINANCE_PROP,
    SCENE_SEASON_PROP,
    SCENE_TRANSLATED_PARALLAX_PROP,
    SCENE_WEAR_STRENGTH_PROP,
)
from starbreaker_addon.runtime.importer import graph_emit, translated  # noqa: E402
from starbreaker_addon.runtime.importer.decals import DecalsMixin  # noqa: E402
from starbreaker_addon.runtime.importer.layers import LayersMixin  # noqa: E402
from starbreaker_addon.runtime.importer.materials import MaterialsMixin  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    SKIN_SUBSURFACE_METHOD,
    SKIN_SUBSURFACE_RADIUS,
    SKIN_SUBSURFACE_SCALE,
    SKIN_TRANSMITTANCE_SCALE_GAIN,
    SKIN_SUBSURFACE_WEIGHT,
    TO_PRINCIPLED_COAT_IOR,
    TO_PRINCIPLED_COAT_ROUGHNESS,
)
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import TO_PRINCIPLED_INPUTS, to_principled_name  # noqa: E402
from starbreaker_addon.runtime.importer.translated import NO_GRAPH_REASON, TranslatedMixin  # noqa: E402

FIXTURES = Path(__file__).resolve().parents[2] / "crates" / "starbreaker-shadergraph" / "tests" / "fixtures" / "contract_v13"
PALETTE = {
    "Primary": (0.8, 0.2, 0.1),
    "Primary SpecColor": (0.3, 0.4, 0.5),
    "Primary Glossiness": 0.6,
    "Glass Color": (0.5, 0.6, 0.7),
    "Decal Red": (0.9, 0.1, 0.2),
    "Decal Green": (0.1, 0.7, 0.3),
    "Decal Blue": (0.2, 0.3, 0.6),
}
#: The palette record of ``PALETTE``, as the add-on reads it.
DECALS = {"decal_red": PALETTE["Decal Red"], "decal_green": PALETTE["Decal Green"], "decal_blue": PALETTE["Decal Blue"]}


def plan_for(template_key: str = "physical_surface", blend_method: str = "OPAQUE", shadow_method: str = "OPAQUE") -> types.SimpleNamespace:
    """The part of a template plan that the translated builder reads."""
    return types.SimpleNamespace(template_key=template_key, blend_method=blend_method, shadow_method=shadow_method)


def stored_texel(path: str, uv: tuple) -> tuple:
    """A synthetic texture: a value that changes with the file and with the coordinate."""
    k = (sum(map(ord, Path(path).name)) % 7 + 1) / 10.0
    frac = lambda x: x - math.floor(x)  # noqa: E731
    return (frac(k + uv[0]), frac(2 * k + uv[1]), frac(3 * k + uv[0] + uv[1])), frac(4 * k + 0.5 * uv[0])


def linear_to_srgb(c: float) -> float:
    return 12.92 * c if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055


def game_attributes(context: fake_nodes.FakeContext) -> dict[str, object]:
    """The mesh attributes as the pixel shader gets them (the contract's table), from Blender's values."""
    facing = 1.0 - 2.0 * context.backfacing
    flip = lambda uv: (uv[0], 1.0 - uv[1], 0.0)  # noqa: E731
    return {
        "uv": flip(context.uv["UVMap"]),
        "uv2": flip(context.uv["UVMap.001"]),
        "tangent": context.tangent,
        "bitangent": tuple(-facing * c for c in context.bitangent),
        "normal": tuple(facing * c for c in context.normal),
        "position": tuple(-context.view_distance * c for c in context.incoming),
        "color": tuple(linear_to_srgb(c) for c in context.vertex_color),
        "color_alpha": context.vertex_alpha,
        "front_facing": 1.0 - context.backfacing,
    }


def view_input(name: str, context: fake_nodes.FakeContext) -> object:
    """A ``view`` input as the contract defines it, from Blender's values."""
    if name == "screen_position":  # before the divide by the clip-space w (the depth)
        x, y, _ = context.window
        return (x * context.view_z_depth, (1.0 - y) * context.view_z_depth, 0.0)
    if name == "view_depth":
        return context.view_z_depth
    if name == "view_dither":
        return context.dither
    if name == "camera_right":
        return context.camera_right
    if name == "time":  # seconds from the first frame
        return (context.frame - context.frame_start) * context.fps_base / context.fps
    if name == "season":  # the scene setting, as the user set it
        return context.scene[SCENE_SEASON_PROP]
    if name == "adapted_luminance":  # the scene setting, from the exposure metering
        return context.scene[SCENE_ADAPTED_LUMINANCE_PROP]
    if name == "mean_log_luminance":
        return context.scene[SCENE_MEAN_LOG_LUMINANCE_PROP]
    if name == "view_tangent":  # camera - point, in the frame of the mesh attributes
        attributes = game_attributes(context)
        to_camera = tuple(context.view_distance * c for c in context.incoming)
        return tuple(sum(a * b for a, b in zip(attributes[axis], to_camera)) for axis in ("tangent", "bitangent", "normal"))
    return context.view_distance


def region_groups(region: str) -> list:
    """The groups of a region: ``SB <family> <content key> <region>``."""
    return [tree for tree in bpy.data.node_groups if tree.name.startswith("SB Synthetic ") and tree.name.endswith(f" {region}")]


class Importer(TranslatedMixin, DecalsMixin):
    """The mixin, the real decal wiring, and the importer methods that it uses from other mixins."""

    # The real methods of the importer: the wear slider and the material settings.
    _wear_strength = LayersMixin._wear_strength
    _configure_material = MaterialsMixin._configure_material

    def __init__(
        self, export_root: Path, wear: float | None = None, parallax: bool | None = None
    ) -> None:
        self.package = types.SimpleNamespace(export_root=export_root, resolve_path=lambda relative: export_root / relative)
        scene = {}
        if wear is not None:
            scene[SCENE_WEAR_STRENGTH_PROP] = wear
        if parallax is not None:
            scene[SCENE_TRANSLATED_PARALLAX_PROP] = parallax
        self.context = types.SimpleNamespace(scene=types.SimpleNamespace(**scene))
        self.package_root: dict = {}

    def _ensure_runtime_shadowless_wrapper_group(self):
        """A group with the sockets of the real wrapper (its nodes are not under test)."""
        return self._wrapper_stub("StarBreaker Runtime Shadowless Wrapper")

    def _ensure_runtime_backface_cull_group(self):
        return self._wrapper_stub("StarBreaker Runtime Backface Cull")

    def _ensure_runtime_decal_card_edge_group(self):
        return self._wrapper_stub("StarBreaker Runtime Decal Card Edge")

    @staticmethod
    def _wrapper_stub(name: str):
        tree = bpy.data.node_groups.get(name)
        if tree is None:
            tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
            tree.interface.new_socket(name="Shader", in_out="INPUT", socket_type="NodeSocketShader")
            tree.interface.new_socket(name="Shader", in_out="OUTPUT", socket_type="NodeSocketShader")
        return tree

    def _load_image_for_color_space(self, path: str, *, is_color: bool, stored_values: bool = False) -> object:
        return types.SimpleNamespace(path=path, is_color=is_color, stored_values=stored_values)

    def _palette_group_node(self, nodes, links, palette, *, x, y):
        tree = bpy.data.node_groups.get("StarBreaker Palette test")
        if tree is None:
            tree = bpy.data.node_groups.new("StarBreaker Palette test", "ShaderNodeTree")
            for name in PALETTE:
                tree.interface.new_socket(name=name, in_out="OUTPUT", socket_type="NodeSocketFloat" if name.endswith("Glossiness") else "NodeSocketColor")
            output = tree.nodes.new("NodeGroupOutput")
            for socket, value in zip(output.inputs, PALETTE.values()):
                socket.default_value = value
        node = nodes.new("ShaderNodeGroup")
        node.node_tree = tree
        return node


class TranslatedCase(unittest.TestCase):
    def setUp(self) -> None:
        fake_nodes.install(self)
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.palette = types.SimpleNamespace(id="palette/test", raw={"finish": {"primary": {"specular": [0.3, 0.4, 0.5], "glossiness": 0.6}}}, **DECALS)

    def record(self, document: dict, values: dict | None = None, textures: dict | None = None) -> types.SimpleNamespace:
        """Write the graph file and the texture files. Returns the submaterial record."""
        path = self.root / planning.graph_relative_path(document["variant_key"])
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(document), encoding="utf-8")
        textures = {i["name"]: f"Data/Textures/{i['name'].replace(' ', '_')}.png" for i in document["inputs"] if "encoding" in i} if textures is None else textures
        for relative in textures.values():
            (self.root / relative).parent.mkdir(parents=True, exist_ok=True)
            (self.root / relative).touch()
        binding = {"variant_key": document["variant_key"], "values": values or {}, "textures": textures}
        return types.SimpleNamespace(raw={planning.SIDECAR_FIELD: binding}, submaterial_name="sub", shader_family=document["family"])

    def build(self, importer: Importer, record, name: str = "material", palette=None, plan=None):
        material = fake_nodes.Material(name)
        plan = plan or plan_for()
        built = importer._build_translated_material(material, record, palette, plan)
        return material, built

    def surface_values(self, material, context: fake_nodes.FakeContext) -> dict[str, object]:
        """What goes into ``SB To Principled``: the value of each input, by surface output."""
        tree = material.node_tree
        lighting = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree.name.startswith("SB To Principled"))
        values = {}
        for output, socket_name in TO_PRINCIPLED_INPUTS.items():
            socket = lighting.inputs[socket_name]
            if socket.links:
                source = socket.links[0].from_socket
                values[output] = fake_nodes._convert(fake_nodes.evaluate(source, context), source.type, socket.type)
            else:
                values[output] = socket.default_value
        return values

    def assert_same_as_graph(self, document: dict, values: dict, context: fake_nodes.FakeContext | None = None, palette=None) -> None:
        context = context or fake_nodes.FakeContext()
        context.image = lambda image, uv: stored_texel(image.path, uv)
        record = self.record(document, values)
        material, built = self.build(Importer(self.root), record, palette=palette)
        self.assertTrue(built)
        graph = shader_graph.parse_graph(document)
        encodings = {i.name: i.encoding for i in graph.inputs}
        files = record.raw[planning.SIDECAR_FIELD]["textures"]

        def sample(texture: str, uv: tuple) -> tuple:
            color, alpha = stored_texel(files[texture], (uv[0], 1.0 - uv[1], uv[2]))
            return (tuple(2.0 * c - 1.0 for c in color) if encodings[texture] == "signed" else color), alpha

        inputs = dict(values)
        attributes = game_attributes(context)
        for item in graph.inputs:
            if item.attribute:
                inputs[item.name] = attributes[item.attribute]
            if item.input_class == "view":
                inputs[item.name] = view_input(item.name, context)
            if item.input_class == "palette_entry":
                inputs[item.name] = PALETTE[planning.palette_output(item.entry, item.part)]
        expected = evaluate_graph(graph, inputs, sample)
        got = self.surface_values(material, context)
        for name, value in expected.items():
            want = vec(value) if shader_graph.SURFACE_OUTPUTS[name] == "vector" else value
            for a, b in zip(vec(got[name]), vec(want)):
                self.assertAlmostEqual(a, b, places=6, msg=f"{document['variant_key']}: {name}")


class SameValuesTests(TranslatedCase):
    def test_each_operation_gives_the_value_of_the_graph(self) -> None:
        self.assertEqual(set(samples.OPERANDS) | {"sample", "sample_level", "call"}, set(shader_graph.OPERATIONS))
        for op in samples.OPERANDS:
            with self.subTest(op=op):
                self.assert_same_as_graph(samples.one_op(op), samples.OP_VALUES)

    def test_compare_uses_float32_epsilon_at_a_zero_epsilon_socket(self) -> None:
        from shader_graph_eval import FLOAT_OPS

        # IEEE f32 machine epsilon, a host arithmetic constant.
        epsilon = 2.0 ** -23
        for other, want in ((epsilon, 1.0), (2.0 * epsilon, 0.0)):
            self.assertEqual(FLOAT_OPS["compare"](0.0, other, 0.0), want)
            self.assert_same_as_graph(samples.one_op("compare"), {"A": 0.0, "B": other, "C": 0.0})

    def test_the_remainder_has_the_sign_of_the_first_operand(self) -> None:
        from shader_graph_eval import FLOAT_OPS

        cases = (((7.5, 2.0), 1.5), ((-7.5, 2.0), -1.5), ((7.5, -2.0), 1.5), ((-7.5, -2.0), -1.5), ((1.0, 0.0), 0.0))
        for (a, b), want in cases:
            self.assertEqual(FLOAT_OPS["frem"](a, b), want)
            self.assert_same_as_graph(samples.one_op("frem"), {**samples.OP_VALUES, "A": a, "B": b})

    def test_the_logarithm_of_a_value_that_is_not_positive_is_zero(self) -> None:
        from shader_graph_eval import FLOAT_OPS

        self.assertEqual(FLOAT_OPS["log"](8.0, 2.0), 3.0)
        for a, base in ((0.0, 2.0), (-1.0, 2.0), (2.0, -1.0), (2.0, 1.0)):
            self.assertEqual(FLOAT_OPS["log"](a, base), 0.0)

    def test_constants_in_each_place(self) -> None:
        self.assert_same_as_graph(samples.constants(), {})

    def test_mesh_attributes_on_a_front_and_a_back_face(self) -> None:
        for backfacing in (0.0, 1.0):
            with self.subTest(backfacing=backfacing):
                fake_nodes.install(self)
                self.assert_same_as_graph(samples.attributes(), {}, fake_nodes.FakeContext(backfacing=backfacing))

    def test_the_distance_from_the_camera_is_the_view_distance_of_the_camera_data(self) -> None:
        self.assert_same_as_graph(samples.view_distance(), {"Fade": 0.1}, fake_nodes.FakeContext(view_distance=3.5))

    def test_the_screen_position_is_the_window_coordinate_from_the_top_times_the_depth(self) -> None:
        self.assert_same_as_graph(samples.screen_position(), {}, fake_nodes.FakeContext(window=(0.25, 0.8, 0.0), view_z_depth=2.5))
        kinds = self.group_node_kinds(samples.screen_position())
        self.assertEqual(kinds.count("ShaderNodeTexCoord"), 1)
        self.assertEqual(kinds.count("ShaderNodeCameraData"), 1)

    def test_the_camera_right_is_the_camera_x_axis_in_the_world(self) -> None:
        self.assert_same_as_graph(samples.camera_right(), {}, fake_nodes.FakeContext(camera_right=(0.0, -0.6, 0.8)))
        self.assertEqual(self.group_node_kinds(samples.camera_right()).count("ShaderNodeVectorTransform"), 1)

    def test_camera_front_binds_the_world_direction_toward_the_camera(self) -> None:
        name = "CB_PER_VIEW_COMMON.g_CameraFront"
        raw = samples.document(
            "camera-front",
            [{"name": name, "class": "view", "type": "vector"}],
            [],
            {"albedo": {"input": name}},
        )
        graph = shader_graph.parse_graph(raw)
        planning.check_binding(graph, planning.MaterialBinding(graph.variant_key, {}, {}), None)
        transform, = (node for node in self.group_nodes(raw) if node.bl_idname == "ShaderNodeVectorTransform")
        self.assertEqual((transform.vector_type, transform.convert_from, transform.convert_to), ("VECTOR", "CAMERA", "WORLD"))
        self.assertEqual(tuple(transform.inputs["Vector"].default_value), (0.0, 0.0, -1.0))

    def test_the_view_depth_is_the_view_z_depth_of_the_camera_data(self) -> None:
        self.assert_same_as_graph(samples.view_depth(), {}, fake_nodes.FakeContext(view_z_depth=3.25))
        self.assertEqual(self.group_node_kinds(samples.view_depth()).count("ShaderNodeCameraData"), 1)

    def test_the_view_tangent_is_the_vector_to_the_camera_in_the_frame_of_the_mesh_attributes(self) -> None:
        frame = {"tangent": (0.6, 0.8, 0.0), "bitangent": (-0.8, 0.6, 0.0), "normal": (0.0, 0.0, 1.0), "incoming": (0.36, 0.48, 0.8)}
        for backfacing in (0.0, 1.0):
            with self.subTest(backfacing=backfacing):
                fake_nodes.install(self)
                self.assert_same_as_graph(samples.view_tangent(), {}, fake_nodes.FakeContext(**frame, backfacing=backfacing, view_distance=2.0))
        nodes = self.group_nodes(samples.view_tangent())
        kinds = [n.bl_idname for n in nodes]
        # One camera, one geometry, and the mesh attributes' own nodes for the frame.
        for kind in ("ShaderNodeCameraData", "ShaderNodeNewGeometry", "ShaderNodeTangent", "ShaderNodeNormalMap"):
            self.assertEqual(kinds.count(kind), 1, kind)
        self.assertEqual(sum(getattr(n, "operation", None) == "DOT_PRODUCT" for n in nodes), 3)

    def group_nodes(self, document: dict) -> list:
        """The nodes in the stage group of a graph."""
        material, _ = self.build(Importer(self.root), self.record(document, {}))
        group = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeGroup" and "Synthetic" in n.node_tree.name)
        return list(group.node_tree.nodes)

    def group_node_kinds(self, document: dict) -> list[str]:
        """The node types in the stage group of a graph."""
        return [n.bl_idname for n in self.group_nodes(document)]

    def test_the_season_is_the_scene_setting_read_by_one_view_layer_attribute(self) -> None:
        for season in (0.0, 0.6, 0.9):
            with self.subTest(season=season):
                fake_nodes.install(self)
                self.assert_same_as_graph(samples.season(), {}, fake_nodes.FakeContext(scene={SCENE_SEASON_PROP: season}))
        nodes = [n for n in self.group_nodes(samples.season()) if n.bl_idname == "ShaderNodeAttribute"]
        self.assertEqual([(n.attribute_type, n.attribute_name) for n in nodes], [("VIEW_LAYER", SCENE_SEASON_PROP)])

    def test_the_exposure_state_is_the_scene_settings_read_by_view_layer_attributes(self) -> None:
        # WOR-1547: the DBA multipliers follow the metered exposure, set on the scene.
        for adapted, mean in ((0.18, -2.47), (0.0027, -8.5), (3.0, 1.0)):
            with self.subTest(adapted=adapted):
                fake_nodes.install(self)
                scene = {SCENE_ADAPTED_LUMINANCE_PROP: adapted, SCENE_MEAN_LOG_LUMINANCE_PROP: mean}
                self.assert_same_as_graph(samples.exposure_state(), {}, fake_nodes.FakeContext(scene=scene))
        nodes = [n for n in self.group_nodes(samples.exposure_state()) if n.bl_idname == "ShaderNodeAttribute"]
        self.assertEqual(sorted((n.attribute_type, n.attribute_name) for n in nodes),
                         sorted([("VIEW_LAYER", SCENE_ADAPTED_LUMINANCE_PROP), ("VIEW_LAYER", SCENE_MEAN_LOG_LUMINANCE_PROP)]))

    def test_the_random_number_of_a_pixel_is_the_white_noise_of_the_position(self) -> None:
        self.assert_same_as_graph(samples.view_dither(), {"Cut": 0.9}, fake_nodes.FakeContext(dither=0.35))

    def test_the_time_is_seconds_from_the_first_frame_of_the_scene(self) -> None:
        self.assert_same_as_graph(samples.view_time(), {"Speed": 0.4}, fake_nodes.FakeContext(frame=37.5, frame_start=11))
        self.assert_same_as_graph(samples.view_time(), {"Speed": 0.4}, fake_nodes.FakeContext(frame=11.0, frame_start=11))

    def test_exported_game_time_x_uses_the_scene_clock(self) -> None:
        name = "CB_PER_VIEW_COMMON.g_Time"
        document = samples.view_time()
        document["inputs"][1] = {"name": name, "class": "view", "type": "vector"}
        for body in (document, document["regions"][0]):
            op = body["ops"][-1]
            op["args"][-1] = {"op": "clock", "output": "x"}
            body["ops"].insert(0, {"id": "clock", "op": "separate", "args": [{"input": name}]})
        record = self.record(document, {"Speed": 0.4})
        _, built = self.build(Importer(self.root), record)
        self.assertTrue(built)
        trees = [t for t in bpy.data.node_groups if t.name.startswith("SB Synthetic ")]
        self.assertEqual(len(trees), 2)
        for tree in trees:
            values = [n for n in tree.nodes if n.bl_idname == "ShaderNodeValue"]
            self.assertEqual(len(values), 1)
            self.assertEqual([f.socket for f in tree.animation_data.drivers], [values[0].outputs[0]])

    def test_game_time_parameter_keeps_its_bound_vector_components(self) -> None:
        name = "CB_PER_VIEW_COMMON.g_Time"
        for component in ("x", "y"):
            with self.subTest(component=component):
                document = samples.document(
                    f"clock_parameter_{component}", [samples.parameter(name, "vector")],
                    [{"id": "split", "op": "separate", "args": [{"input": name}]}],
                    {"smoothness": {"op": "split", "output": component}},
                )
                self.assert_same_as_graph(document, {name: [0.25, 0.75, 0.5]})

    def test_the_time_is_one_driven_value_in_each_group_that_reads_it(self) -> None:
        self.build(Importer(self.root), self.record(samples.view_time(), {"Speed": 0.4}))
        trees = [t for t in bpy.data.node_groups if t.name.startswith("SB Synthetic ")]
        self.assertEqual(len(trees), 2)  # the stage and the region
        for tree in trees:
            values = [n for n in tree.nodes if n.bl_idname == "ShaderNodeValue"]
            drivers = tree.animation_data.drivers if tree.animation_data else []
            with self.subTest(tree=tree.name):
                self.assertEqual(len(values), 1)
                self.assertEqual([f.socket for f in drivers], [values[0].outputs[0]])

    def test_chained_texture_reads(self) -> None:
        for steps in (1, 3):
            with self.subTest(steps=steps):
                self.assert_same_as_graph(samples.parallax(steps), {"Tiling": 2.0, "Depth": 0.3}, palette=self.palette)

    def test_contract_fixture_with_regions_and_an_engine_texture(self) -> None:
        document = json.loads((FIXTURES / "valid" / "full.json").read_text(encoding="utf-8"))
        document["inputs"] = [i for i in document["inputs"] if i["class"] != "view"]
        document["inputs"][2]["entry"] = 1
        del document["outputs"]["emission"]
        self.assert_same_as_graph(document, {"Test Amount": 0.4, "Test Field": [0.2, 0.5, 0.9]}, palette=self.palette)


class PlanTests(unittest.TestCase):
    def plan(self, document: dict) -> planning.GraphPlan:
        return planning.plan_graph(shader_graph.parse_graph(document))

    def test_a_graph_with_no_dependent_read_is_one_stage(self) -> None:
        plan = self.plan(samples.one_op("add"))
        self.assertEqual(len(plan.stages), 1)
        self.assertEqual([s.name for s in plan.stages[0].inputs], ["A", "B"])

    def test_each_dependent_read_adds_a_stage(self) -> None:
        plan = self.plan(samples.parallax(3))
        # start | step 0 | step 1 | step 2 | after the last reads
        self.assertEqual(len(plan.stages), 5)
        self.assertEqual([s.op.id for s in plan.samples], ["height0", "height1", "height2", "base", "bump"])
        self.assertEqual([s.uv for s in plan.samples[:2]], [planning.Source("stage", 0, 0), planning.Source("stage", 1, 0)])

    def test_an_operation_goes_into_the_latest_stage_that_its_users_permit(self) -> None:
        plan = self.plan(samples.parallax(3))
        # `Depth` is a parameter of each step and of the last stage, and of no other.
        with_depth = [index for index, stage in enumerate(plan.stages) if any(s.key == ("data", "Depth") for s in stage.inputs)]
        self.assertEqual(with_depth, [1, 2, 3, 4])
        self.assertEqual([op.id for op in plan.stages[0].ops], ["start"])

    def test_a_read_that_no_output_needs_is_not_made(self) -> None:
        self.assertNotIn("unused", [s.op.id for s in self.plan(samples.parallax(1)).samples])

    def test_a_read_at_the_mesh_coordinate_needs_no_stage(self) -> None:
        document = samples.document("direct", [samples.UV, samples.texture("Map", "srgb")],
                                    [{"id": "read", "op": "sample", "args": [{"input": "UV"}], "texture": "Map"}],
                                    {"albedo": {"op": "read", "output": "color"}})
        plan = self.plan(document)
        self.assertEqual(plan.stages, ())
        self.assertEqual(plan.samples[0].uv, planning.Source("attribute", "uv"))
        self.assertEqual(plan.outputs["albedo"], planning.Source("sample", "read", 0))

    def test_a_signed_colour_is_decoded_in_a_group(self) -> None:
        document = samples.document("signed", [samples.UV, samples.texture("Map", "signed")],
                                    [{"id": "read", "op": "sample", "args": [{"input": "UV"}], "texture": "Map"}],
                                    {"normal": {"op": "read", "output": "color"}, "alpha": {"op": "read", "output": "alpha"}})
        plan = self.plan(document)
        self.assertEqual(plan.outputs["normal"], planning.Source("stage", 0, 0))
        self.assertEqual(plan.outputs["alpha"], planning.Source("sample", "read", 1))

    def test_a_read_at_a_level_gets_its_level_from_a_stage_as_its_coordinate(self) -> None:
        # WOR-2664: the footprint level of a `sample_level` read is computed in a stage and
        # exported from it as the coordinate is; a constant level needs no stage.
        def level_document(level: Any) -> dict:
            ops = [{"id": "lod", "op": "mul", "args": [{"input": "Bias"}, 2.0]}] if level is None else []
            arg = {"op": "lod"} if level is None else level
            return samples.document("level", [samples.UV, samples.parameter("Bias"), samples.texture("Map")],
                                    ops + [{"id": "read", "op": "sample_level", "args": [{"input": "UV"}, arg], "texture": "Map"}],
                                    {"alpha": {"op": "read", "output": "alpha"}})

        plan = self.plan(level_document(None))
        self.assertEqual(plan.samples[0].uv, planning.Source("attribute", "uv"))
        self.assertEqual(plan.samples[0].level, planning.Source("stage", 0, 0))
        self.assertEqual([(s.key, s.name, s.value_type) for s in plan.stages[0].outputs],
                         [(("level", "read"), "Map Level", "float")])
        constant = self.plan(level_document(-3.5))
        self.assertEqual((constant.stages, constant.samples[0].level), ((), planning.Source("const", -3.5)))
        self.assertIsNone(self.plan(samples.parallax(1)).samples[0].level)


class BindingTests(unittest.TestCase):
    def refusal(self, document: dict, binding: dict, palette_parts=None) -> str:
        graph = shader_graph.parse_graph(document)
        with self.assertRaises(planning.TranslationRefused) as caught:
            planning.check_binding(graph, planning.material_binding({planning.SIDECAR_FIELD: binding}), palette_parts)
        return caught.exception.reason

    def test_a_record_with_no_field_has_no_binding(self) -> None:
        self.assertIsNone(planning.material_binding({"shader": "x"}))

    def test_refusals(self) -> None:
        add = samples.one_op("add")
        tinted = samples.parallax(1)
        full = {"variant_key": tinted["variant_key"], "values": {"Tiling": 1, "Depth": 0.5},
                "textures": {"Height Map": "h.png", "Base Map": "b.png", "Normal Map": "n.png"}}
        view = samples.document("view", [{"name": "Eye", "class": "view", "type": "vector"}], [], {})
        no_normal = samples.document("no-normal", [], [], {})
        del no_normal["outputs"]["normal"]
        entry = samples.document("entry", [{"name": "Tint", "class": "palette_entry", "type": "vector", "entry": 9, "part": "diffuse"}], [], {})
        cases = [
            (add, {"variant_key": "op-add", "values": {"A": 1.0}}, None, "input `B` has no float value"),
            (add, {"variant_key": "op-add", "values": {"A": 1.0, "B": [1, 2, 3]}}, None, "input `B` has no float value"),
            (add, {"variant_key": "op-add", "values": {"A": 1.0, "B": True}}, None, "input `B` has no float value"),
            (add, {"variant_key": "other", "values": {"A": 1.0, "B": 2.0}}, None, "the graph file is for variant"),
            (tinted, {**full, "textures": {}}, {"primary": {"diffuse"}}, "texture `Height Map` has no file"),
            (tinted, full, None, "the material has no palette"),
            (samples.one_op("vadd"), {"variant_key": "op-vadd", "values": {"VA": [1, 2, 3], "VB": 2.0}}, None, "input `VB` has no vector value"),
            (view, {"variant_key": "view"}, None, "view input `Eye`"),
            (no_normal, {"variant_key": "no-normal"}, None, "needs the output `normal`"),
            (entry, {"variant_key": "entry"}, {"primary": {"diffuse"}}, "palette entry 9"),
        ]
        for document, binding, parts, text in cases:
            with self.subTest(text=text):
                self.assertIn(text, self.refusal(document, binding, parts))

    def test_the_view_inputs_with_a_source_have_their_type(self) -> None:
        for name, value_type in (("view_distance", "float"), ("view_depth", "float"), ("view_tangent", "vector"), ("view_dither", "float"), ("camera_right", "vector"), ("time", "float"), ("season", "float"), ("adapted_luminance", "float"), ("mean_log_luminance", "float")):
            with self.subTest(name=name):
                view = {"name": name, "class": "view", "type": value_type}
                planning.check_binding(shader_graph.parse_graph(samples.document(name, [view], [], {})),
                                       planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": name}}), None)
                other_type = "vector" if value_type == "float" else "float"
                wrong = samples.document(f"{name}-wrong", [{**view, "type": other_type}], [], {})
                self.assertIn(f"view input `{name}`", self.refusal(wrong, {"variant_key": f"{name}-wrong"}))
        other = samples.document("height", [{"name": "view_height", "class": "view", "type": "float"}], [], {})
        self.assertIn("view input `view_height`", self.refusal(other, {"variant_key": "height"}))

    def test_exported_game_time_refuses_an_unsupported_component(self) -> None:
        name = "CB_PER_VIEW_COMMON.g_Time"
        document = samples.document(
            "clock", [{"name": name, "class": "view", "type": "vector"}],
            [{"id": "clock", "op": "separate", "args": [{"input": name}]}],
            {"smoothness": {"op": "clock", "output": "y"}},
        )
        self.assertIn("only g_Time.x", self.refusal(document, {"variant_key": "clock"}))

    def test_screen_position_is_a_view_input_with_a_source_when_it_is_a_vector(self) -> None:
        position = {"name": "screen_position", "class": "view", "type": "vector"}
        document = samples.document("position", [position], [], {})
        planning.check_binding(shader_graph.parse_graph(document), planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "position"}}), None)
        as_float = samples.document("position-float", [{**position, "type": "float"}], [], {})
        self.assertIn("view input `screen_position`", self.refusal(as_float, {"variant_key": "position-float"}))

    def test_an_unlit_graph_needs_only_the_emission(self) -> None:
        binding = planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "unlit"}})
        planning.check_binding(shader_graph.parse_graph(samples.unlit()), binding, None)
        planning.check_binding(shader_graph.parse_graph(samples.unlit({"emission": [1, 1, 1]})), binding, None)
        self.assertIn("needs the output `emission`", self.refusal(samples.unlit({"alpha": 0.5}), {"variant_key": "unlit"}))

    def test_the_character_lighting_types_are_accepted(self) -> None:
        for lighting_type in ("skin", "eye", "hair", "cloth", "clear_coat"):
            with self.subTest(lighting_type=lighting_type):
                document = samples.document(lighting_type, [], [], {})
                document["outputs"]["lighting_type"] = lighting_type
                graph = shader_graph.parse_graph(document)
                planning.check_binding(graph, planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": lighting_type}}), None)
                self.assertEqual(to_principled_name(graph.lighting_type), f"SB To Principled {lighting_type.title()}")

    def test_a_gloss_that_is_not_a_fraction_is_not_a_part_of_the_palette(self) -> None:
        # The DataCore byte of an older exporter: the palette group has no value for it.
        palette = types.SimpleNamespace(id="palette/old", raw={"finish": {"primary": {"specular": [0.3, 0.4, 0.5], "glossiness": 153.0}}}, decal_red=None, decal_green=None, decal_blue=None)
        self.assertEqual(translated._palette_parts(palette)["primary"], {"diffuse", "specular"})
        palette.raw["finish"]["primary"]["glossiness"] = 0.6
        self.assertEqual(translated._palette_parts(palette)["primary"], {"diffuse", "specular", "gloss"})

    def test_a_palette_with_no_finish_refuses_a_graph_that_reads_the_gloss(self) -> None:
        document = samples.document("gloss", [{"name": "Gloss", "class": "palette_entry", "type": "float", "entry": 1, "part": "gloss"}], [], {"smoothness": {"input": "Gloss"}})
        binding = {"variant_key": "gloss"}
        self.assertIn("the palette has no primary gloss", self.refusal(document, binding, {"primary": {"diffuse"}}))
        planning.check_binding(shader_graph.parse_graph(document), planning.material_binding({planning.SIDECAR_FIELD: binding}), {"primary": {"diffuse", "gloss"}})

    def test_malformed_field(self) -> None:
        for field in ("text", {"variant_key": ""}, {"variant_key": "../x"}, {"variant_key": "k", "values": []}):
            with self.subTest(field=field), self.assertRaises(planning.TranslationRefused):
                planning.material_binding({planning.SIDECAR_FIELD: field})


class ParallaxBindingTests(unittest.TestCase):
    RECORD = {
        "variant_key": "with",
        "values": {"Depth": 0.3},
        "textures": {"Map": "a.png"},
        "without_parallax": {"variant_key": "without", "values": {"Depth": 0.0}, "textures": {"Map": "b.png"}},
    }

    def binding(self, field: dict, **kwargs):
        return planning.material_binding({planning.SIDECAR_FIELD: field}, **kwargs)

    def test_parallax_selects_the_outer_record_by_default(self) -> None:
        for kwargs in ({}, {"parallax": True}):
            self.assertEqual(self.binding(self.RECORD, **kwargs).variant_key, "with")

    def test_no_parallax_selects_the_inner_record(self) -> None:
        binding = self.binding(self.RECORD, parallax=False)
        self.assertEqual((binding.variant_key, binding.values, binding.textures), ("without", {"Depth": 0.0}, {"Map": "b.png"}))

    def test_no_parallax_without_the_field_is_the_outer_record(self) -> None:
        field = {k: v for k, v in self.RECORD.items() if k != "without_parallax"}
        self.assertEqual(self.binding(field, parallax=False).variant_key, "with")

    def test_a_malformed_inner_record_is_refused_only_without_parallax(self) -> None:
        for inner in ("text", {"variant_key": ""}, {"variant_key": "../x"}, {"variant_key": "k", "values": []}):
            field = {**self.RECORD, "without_parallax": inner}
            with self.subTest(inner=inner):
                self.assertEqual(self.binding(field, parallax=True).variant_key, "with")
                with self.assertRaises(planning.TranslationRefused):
                    self.binding(field, parallax=False)


class MaterialTreeTests(TranslatedCase):
    def test_tree_of_the_material(self) -> None:
        record = self.record(samples.parallax(1), {"Tiling": 2.0, "Depth": 0.3})
        material, built = self.build(Importer(self.root), record, palette=self.palette)
        self.assertTrue(built)
        nodes = material.node_tree.nodes
        kinds = sorted(n.node_tree.name if n.bl_idname == "ShaderNodeGroup" else n.bl_idname for n in nodes)
        self.assertEqual(kinds, [
            "SB Synthetic parallax [1/3]", "SB Synthetic parallax [2/3]", "SB Synthetic parallax [3/3]",
            "SB To Principled Standard", "ShaderNodeOutputMaterial",
            "ShaderNodeTexImage", "ShaderNodeTexImage", "ShaderNodeTexImage", "StarBreaker Palette test",
        ])
        # A value of the material is on the group node, under the game's parameter name.
        first = next(n for n in nodes if getattr(n.node_tree, "name", "") == "SB Synthetic parallax [1/3]")
        self.assertEqual(first.inputs["Tiling"].default_value, 2.0)
        # The palette group gives the palette entry: a palette switch needs no rebuild.
        last = next(n for n in nodes if getattr(n.node_tree, "name", "") == "SB Synthetic parallax [3/3]")
        tint = last.inputs["Tint"].links[0].from_socket
        self.assertEqual((tint.node.node_tree.name, tint.name), ("StarBreaker Palette test", "Primary"))
        images = {n.label: n.image for n in nodes if n.bl_idname == "ShaderNodeTexImage"}
        self.assertEqual({label: image.is_color for label, image in images.items()}, {"Height 0": False, "Base Map": True, "Normal Map": False})
        self.assertEqual({image.stored_values for image in images.values()}, {True})
        output = next(n for n in nodes if n.bl_idname == "ShaderNodeOutputMaterial")
        self.assertEqual(output.inputs["Surface"].links[0].from_node.node_tree.name, "SB To Principled Standard")

    def test_materials_of_one_variant_share_the_groups(self) -> None:
        importer = Importer(self.root)
        record = self.record(samples.parallax(2), {"Tiling": 2.0, "Depth": 0.3})
        other = self.record(samples.parallax(2), {"Tiling": 4.0, "Depth": 0.1})
        first, _ = self.build(importer, record, "first", self.palette)
        groups = {tree.name: (tree, tree.created, [n.location for n in tree.nodes]) for tree in bpy.data.node_groups}
        second, _ = self.build(importer, other, "second", self.palette)
        # A new importer (a paint rebuild, a material refresh) finds the groups also.
        third, _ = self.build(Importer(self.root), other, "third", self.palette)
        after = {tree.name: (tree, tree.created, [n.location for n in tree.nodes]) for tree in bpy.data.node_groups}
        self.assertEqual(groups, after)  # no new group, no new node, no new layout
        trees = lambda m: [n.node_tree for n in m.node_tree.nodes if n.bl_idname == "ShaderNodeGroup"]  # noqa: E731
        self.assertEqual(trees(first), trees(second))
        self.assertEqual(trees(first), trees(third))
        self.assertEqual(len(region_groups("Step")), 1)

    def test_one_importer_looks_for_the_image_of_a_file_one_time(self) -> None:
        importer = Importer(self.root)
        loads: list[tuple[str, bool]] = []
        load = importer._load_image_for_color_space

        def counted(path: str, *, is_color: bool, stored_values: bool = False) -> object:
            loads.append((path, is_color))
            return load(path, is_color=is_color, stored_values=stored_values)

        importer._load_image_for_color_space = counted
        record = self.record(samples.parallax(2), {"Tiling": 2.0, "Depth": 0.3})
        other = self.record(samples.parallax(2), {"Tiling": 4.0, "Depth": 0.1})
        first, _ = self.build(importer, record, "first", self.palette)
        self.assertTrue(loads)
        self.assertEqual(len(loads), len(set(loads)))
        count = len(loads)
        second, _ = self.build(importer, other, "second", self.palette)
        self.assertEqual(len(loads), count)
        images = lambda m: [n.image for n in m.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage"]  # noqa: E731
        self.assertEqual(images(first), images(second))

    def test_the_palette_decal_texture_is_the_image_of_the_palette(self) -> None:
        document = samples.parallax(1)
        textures = {"Height Map": "Data/Textures/Height_Map.png", "Base Map": "$TintPaletteDecal", "Normal Map": "Data/Textures/Normal_Map.png"}
        record = self.record(document, {"Tiling": 2.0, "Depth": 0.3}, {k: v for k, v in textures.items() if not v.startswith("$")})
        record.raw[planning.SIDECAR_FIELD]["textures"] = textures
        decal = "Data/Textures/emblem_stencil_TEX0.png"
        (self.root / decal).touch()
        importer = Importer(self.root)
        material, built = self.build(importer, record, "with decal", types.SimpleNamespace(**{**vars(self.palette), "id": "palette/a", "decal_texture": decal}))
        self.assertTrue(built)
        images = {n.label: n.image.path for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage"}
        self.assertEqual(images["Base Map"], str(self.root / decal))
        # A palette with no decal texture: the hand port builds the material.
        _, built = self.build(importer, record, "no decal", types.SimpleNamespace(**{**vars(self.palette), "id": "palette/b", "decal_texture": None}))
        self.assertFalse(built)
        self.assertEqual(importer.translation_report()["fallbacks"][0]["reason"], "the palette has no decal texture")

    def palette_decal_build(self, decal: dict, decal_texture: str | None, state: str = "active"):
        """Build a decal with its own Normal Map and the palette's decal as Base Map (WOR-3106)."""
        record = self.record(samples.parallax(1), {"Tiling": 2.0, "Depth": 0.3})
        record.raw[planning.SIDECAR_FIELD]["textures"]["Base Map"] = "$TintPaletteDecal"
        record.activation_state = state
        palette = types.SimpleNamespace(**{
            **vars(self.palette), "id": "palette/decal", "decal_texture": decal_texture,
            "raw": {**self.palette.raw, "decal": decal},
        })
        importer = Importer(self.root)
        material, built = self.build(importer, record, "decal", palette)
        return importer, material, built

    def test_a_palette_that_authors_no_decal_gives_an_active_decal_an_empty_stencil(self) -> None:
        # The Nova: its logo decal has its own texture, and the paint names no decal texture.
        with mock.patch.object(bpy.data, "images", FakeImages(), create=True):
            importer, material, built = self.palette_decal_build({"source_path": "", "export_path": None}, None)
        self.assertTrue(built)
        images = {n.label: n.image for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage"}
        self.assertTrue(images["Base Map"].get(translated.PROP_IMAGE_NO_IMAGE))
        self.assertEqual(tuple(images["Base Map"].generated_color), (0.0, 0.0, 0.0, 0.0))
        self.assertEqual(images["Normal Map"].path, str(self.root / "Data/Textures/Normal_Map.png"))
        self.assertEqual(importer.translation_report()["fallbacks"], [])

    def test_a_decal_texture_that_the_export_lost_is_still_refused(self) -> None:
        lost = "Data/Textures/lost_stencil.png"
        for decal, texture in (
            ({"source_path": lost, "export_path": None}, lost),  # named, no exported file
            ({"source_path": lost, "export_path": lost}, lost),  # exported, file gone
            ({}, None),  # a record that does not say
        ):
            with self.subTest(decal=decal):
                self.assertFalse(self.palette_decal_build(decal, texture)[2])

    def test_an_inactive_decal_with_no_palette_decal_stays_untranslated(self) -> None:
        # Refused here, so the build makes it NoDraw (`hidden_when_untranslated`).
        self.assertFalse(self.palette_decal_build({"source_path": "", "export_path": None}, None, "inactive")[2])

    def test_a_region_is_one_group_that_each_call_uses(self) -> None:
        self.build(Importer(self.root), self.record(samples.parallax(3), {"Tiling": 1.0, "Depth": 0.3}), palette=self.palette)
        (step,) = region_groups("Step")
        self.assertEqual(step.users, 3)

    def test_new_groups_are_arranged(self) -> None:
        self.build(Importer(self.root), self.record(samples.one_op("madd"), samples.OP_VALUES))
        tree = bpy.data.node_groups.get("SB Synthetic op-madd")
        self.assertEqual(len({node.location for node in tree.nodes}), len(tree.nodes))
        for link in tree.links:
            self.assertLess(link.from_node.location[0], link.to_node.location[0])

    def test_the_positions_of_a_group_are_written_with_one_call(self) -> None:
        # Blender does work for each write of a node position. A ship has many thousand nodes.
        self.build(Importer(self.root), self.record(samples.parallax(2), {"Tiling": 1.0, "Depth": 0.3}), palette=self.palette)
        for tree in bpy.data.node_groups:
            if tree.name.startswith("SB Synthetic"):
                self.assertEqual(getattr(tree, "location_writes", 0), 1, tree.name)
                self.assertEqual(len({node.location for node in tree.nodes}), len(tree.nodes))

    def test_a_group_has_one_group_input_node(self) -> None:
        self.build(Importer(self.root), self.record(samples.parallax(1), {"Tiling": 1.0, "Depth": 0.3}), palette=self.palette)
        for tree in bpy.data.node_groups:
            if tree.name.startswith("SB Synthetic"):
                self.assertEqual(sum(n.bl_idname == "NodeGroupInput" for n in tree.nodes), 1, tree.name)

    def test_the_group_input_node_shows_only_the_sockets_in_use(self) -> None:
        document = samples.parallax(1)
        document["regions"][0]["inputs"].append({"name": "Spare", "type": "float"})
        next(op for op in document["ops"] if op["op"] == "call")["args"].append(0.5)
        self.build(Importer(self.root), self.record(document, {"Tiling": 1.0, "Depth": 0.3}), palette=self.palette)
        hidden = {}
        for tree in bpy.data.node_groups:
            if tree.name.startswith("SB Synthetic"):
                group_input = next(n for n in tree.nodes if n.bl_idname == "NodeGroupInput")
                for socket in group_input.outputs:
                    self.assertEqual(socket.hide, not socket.is_linked, f"{tree.name}: {socket.name}")
                    hidden[tree.name, socket.name] = socket.hide
        (step,) = region_groups("Step")
        self.assertTrue(hidden[step.name, "Spare"])
        self.assertFalse(hidden[step.name, "Height"])

    def test_two_variants_with_the_same_short_key_get_different_groups(self) -> None:
        importer = Importer(self.root)
        for key in ("0123456789abcdef-one", "0123456789abcdef-two", "01234567-three"):
            document = samples.one_op("add")
            document["variant_key"] = key
            self.assertTrue(self.build(importer, self.record(document, samples.OP_VALUES), key)[1])
        names = sorted(tree.name for tree in bpy.data.node_groups if tree.name.startswith("SB Synthetic"))
        self.assertEqual(names, ["SB Synthetic 01234567", "SB Synthetic 01234567-three", "SB Synthetic 0123456789abcdef"])

    def test_a_group_of_an_older_emitter_is_built_again_in_place(self) -> None:
        importer = Importer(self.root)
        record = self.record(samples.one_op("add"), samples.OP_VALUES)
        self.build(importer, record)
        tree = bpy.data.node_groups.get("SB Synthetic op-add")
        tree[graph_emit.PROP_EMITTER_VERSION] = graph_emit.EMITTER_VERSION - 1
        count = len(tree.nodes)
        self.build(Importer(self.root), record, "again")
        self.assertIs(bpy.data.node_groups.get("SB Synthetic op-add"), tree)
        self.assertEqual((len(tree.nodes), tree[graph_emit.PROP_EMITTER_VERSION]), (count, graph_emit.EMITTER_VERSION))

    def test_a_group_built_again_keeps_only_the_drivers_of_its_new_nodes(self) -> None:
        record = self.record(samples.view_time(), {"Speed": 0.4})
        self.build(Importer(self.root), record)
        tree = bpy.data.node_groups.get("SB Synthetic view-tim")
        tree[graph_emit.PROP_EMITTER_VERSION] = graph_emit.EMITTER_VERSION - 1
        self.build(Importer(self.root), record, "again")
        nodes = list(tree.nodes)
        self.assertEqual(len(tree.animation_data.drivers), 1)
        self.assertIn(tree.animation_data.drivers[0].socket.node, nodes)

    @staticmethod
    def group_parts(prefix: str) -> dict[str, tuple[list, list[str]]]:
        """Group name after the prefix -> (interface, sorted node types)."""
        return {
            tree.name[len(prefix) + 1:]: (
                [(i.in_out, i.name, i.socket_type) for i in tree.interface.items_tree],
                sorted(n.bl_idname for n in tree.nodes),
            )
            for tree in bpy.data.node_groups
            if tree.name.startswith(prefix + " ")
        }

    def test_a_group_with_the_sockets_of_another_group_is_a_copy_of_its_interface(self) -> None:
        # In Blender each new interface socket updates the users of the group in the whole file
        # (about 1 ms in a ship). A ship has about 4 times more new groups than socket lists.
        importer = Importer(self.root)
        other = samples.parallax(2)
        other["variant_key"] = "parallax-other"
        self.build(importer, self.record(samples.parallax(2), {"Tiling": 2.0, "Depth": 0.3}), "first", self.palette)
        calls = fake_nodes.Interface.new_socket_calls
        _, built = self.build(importer, self.record(other, {"Tiling": 2.0, "Depth": 0.3}), "second", self.palette)
        self.assertTrue(built)
        self.assertEqual(fake_nodes.Interface.new_socket_calls, calls)
        # The same sockets and the same nodes: the nodes of the copied group are not kept.
        first, second = self.group_parts("SB Synthetic parallax"), self.group_parts("SB Synthetic parallax-other")
        self.assertEqual(sorted(second), ["[1/4]", "[2/4]", "[3/4]", "[4/4]"])  # the region is shared
        self.assertEqual(second, {name: first[name] for name in second})
        for name in second:
            self.assertEqual(bpy.data.node_groups.get(f"SB Synthetic parallax-other {name}")[graph_emit.PROP_VARIANT_KEY], "parallax-other")
        self.assertFalse([tree.name for tree in bpy.data.node_groups if ".0" in tree.name])

    def test_variants_with_the_same_region_share_its_group(self) -> None:
        importer = Importer(self.root)
        other = samples.parallax(2)
        other["variant_key"] = "parallax-other"
        first, _ = self.build(importer, self.record(samples.parallax(2), {"Tiling": 2.0, "Depth": 0.3}), "first", self.palette)
        second, _ = self.build(importer, self.record(other, {"Tiling": 2.0, "Depth": 0.3}), "second", self.palette)
        (step,) = region_groups("Step")
        calls = lambda m: {  # noqa: E731
            n.node_tree for g in m.node_tree.nodes if g.bl_idname == "ShaderNodeGroup" and g.node_tree.name.startswith("SB Synthetic parallax")
            for n in g.node_tree.nodes if n.bl_idname == "ShaderNodeGroup"
        }
        self.assertEqual(calls(first), {step})
        self.assertEqual(calls(second), {step})

    def test_finished_stage_groups_are_used_before_a_region_is_made(self) -> None:
        # The exporter's region keys are not the add-on's (WOR-3338): with all stages finished no region is made.
        record = self.record(samples.parallax(2), {"Tiling": 2.0, "Depth": 0.3})
        first, _ = self.build(Importer(self.root), record, "first", self.palette)
        (step,) = region_groups("Step")
        step.name = "SB region of the exporter"
        second, _ = self.build(Importer(self.root), record, "second", self.palette)
        self.assertEqual(region_groups("Step"), [])
        stages = lambda m: [  # noqa: E731
            n.node_tree for n in m.node_tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.node_tree.name.startswith("SB Synthetic")
        ]
        self.assertEqual(len(stages(first)), 4)
        self.assertEqual([id(tree) for tree in stages(second)], [id(tree) for tree in stages(first)])

        # One old stage: the add-on makes it again, with its own region.
        stages(first)[0][graph_emit.PROP_EMITTER_VERSION] = graph_emit.EMITTER_VERSION - 1
        self.build(Importer(self.root), record, "third", self.palette)
        self.assertEqual(len(region_groups("Step")), 1)
        self.assertEqual(stages(first)[0][graph_emit.PROP_EMITTER_VERSION], graph_emit.EMITTER_VERSION)

    def test_a_region_that_reads_another_input_definition_has_its_own_group(self) -> None:
        importer = Importer(self.root)
        other = samples.constants()
        other["variant_key"] = "constants-srgb"
        next(i for i in other["inputs"] if i["name"] == "Table")["encoding"] = "srgb"
        self.build(importer, self.record(samples.constants()), "first")
        self.build(importer, self.record(other), "second")
        self.assertEqual(len(region_groups("Fixed")), 2)

    def test_a_long_region_name_is_cut_after_the_content_key(self) -> None:
        key = "0123456789ab" + "f" * 52
        name = graph_emit.region_group_name("DisplayScreen", key, "Coordinates wearSmoothnessTexture and more")
        self.assertEqual(len(name.encode()), graph_emit.ID_NAME_BYTES)
        self.assertTrue(name.startswith("SB DisplayScreen 0123456789ab Coordinates"))

    def test_a_copied_group_is_not_up_to_date_until_it_is_filled(self) -> None:
        # ID.copy keeps the custom properties. If the fill fails, the copy must not carry the
        # "up to date" tags of its source, or the next build reuses an empty group.
        importer = Importer(self.root)
        self.build(importer, self.record(samples.parallax(2), {"Tiling": 2.0, "Depth": 0.3}), "first", self.palette)
        other = samples.parallax(2)
        other["variant_key"] = "parallax-other"
        record = self.record(other, {"Tiling": 2.0, "Depth": 0.3})
        with mock.patch.object(graph_emit._Body, "emit_ops", side_effect=RuntimeError("fill failed")):
            with self.assertRaises(RuntimeError):
                self.build(importer, record, "second", self.palette)
        failed = [tree for tree in bpy.data.node_groups if tree.name.startswith("SB Synthetic parallax-other ")]
        self.assertTrue(failed)
        for tree in failed:
            self.assertNotIn(graph_emit.PROP_VARIANT_KEY, tree)
            self.assertNotIn(graph_emit.PROP_EMITTER_VERSION, tree)
        _, built = self.build(importer, record, "second", self.palette)
        self.assertTrue(built)
        first, second = self.group_parts("SB Synthetic parallax"), self.group_parts("SB Synthetic parallax-other")
        self.assertEqual(second, {name: first[name] for name in second})

    def test_a_group_is_not_copied_from_a_group_with_other_sockets(self) -> None:
        importer = Importer(self.root)
        self.build(importer, self.record(samples.one_op("add"), samples.OP_VALUES), "first")
        bpy.data.node_groups.get("SB Synthetic op-add").interface.items_tree[0].name = "Changed by the user"
        other = samples.one_op("add")
        other["variant_key"] = "op-add-other"
        calls = fake_nodes.Interface.new_socket_calls
        self.build(importer, self.record(other, samples.OP_VALUES), "second")
        self.assertGreater(fake_nodes.Interface.new_socket_calls, calls)
        names = [i.name for i in bpy.data.node_groups.get("SB Synthetic op-add-o").interface.items_tree]
        self.assertNotIn("Changed by the user", names)


class RenderTargetTests(TranslatedCase):
    def test_the_render_target_is_the_ui_image_of_the_object(self) -> None:
        document = samples.constants()
        # The exporter gives a render target the encoding of the UI images: sRGB.
        next(i for i in document["inputs"] if i["name"] == "Map")["encoding"] = "srgb"
        textures = {"Map": planning.RENDER_TO_TEXTURE, "Table": "Data/Textures/Table.png"}
        (self.root / "Data/Textures").mkdir(parents=True)
        (self.root / "Data/Textures/Table.png").touch()
        (self.root / "Data/UI").mkdir(parents=True)
        for name in ("screen_a.png", "screen_b.png"):
            (self.root / "Data/UI" / name).touch()
        record = self.record(document, {}, textures)
        importer = Importer(self.root)
        images = {}
        for name in ("screen_a.png", "screen_b.png"):
            material = fake_nodes.Material(name)
            self.assertTrue(importer._build_translated_material(material, record, None, plan_for(), f"Data/UI/{name}"))
            read = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage" and n.label == "Map")
            images[name] = (read.image.path, read.image.is_color)
        # Two objects of one material: each shows its own UI image, as sRGB colour.
        self.assertEqual(images, {name: (str(self.root / "Data/UI" / name), True) for name in images})

        # No UI image for the object (WOR-1416): the graph is built, and its render target is
        # the image with all four channels 0 ("no image"), the same image for each such object.
        no_image = []
        with mock.patch.object(bpy.data, "images", FakeImages(), create=True):
            for name in ("no ui", "no ui either"):
                material = fake_nodes.Material(name)
                self.assertTrue(importer._build_translated_material(material, record, None, plan_for()))
                read = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage" and n.label == "Map")
                no_image.append(read.image)
        self.assertEqual(tuple(no_image[0].generated_color), (0.0, 0.0, 0.0, 0.0))
        self.assertIs(no_image[0], no_image[1])
        with contextlib.redirect_stdout(io.StringIO()):
            report = importer.publish_translation_report()
        self.assertEqual(report["fallbacks"], [])
        self.assertEqual(report["translated"], 4)

    def test_the_no_image_is_one_blank_image_with_all_channels_zero(self) -> None:
        images = FakeImages()
        with mock.patch.object(bpy.data, "images", images, create=True):
            first = translated.render_target_no_image()
            second = translated.render_target_no_image()
        self.assertIs(first, second)
        self.assertEqual(len(images.made), 1)
        self.assertEqual((first.size, first.alpha, first.generated_type), ((1, 1), True, "BLANK"))
        self.assertEqual(tuple(first.generated_color), (0.0, 0.0, 0.0, 0.0))
        self.assertEqual((first.alpha_mode, first.colorspace_settings.name), ("CHANNEL_PACKED", "Non-Color"))


class FakeImage(dict):
    """A generated image of ``bpy.data.images.new``, with the values of a new Blender image."""

    def __init__(self, name: str, width: int, height: int, alpha: bool) -> None:
        super().__init__()
        self.name, self.size, self.alpha = name, (width, height), alpha
        self.generated_type, self.generated_color = "BLANK", (0.0, 0.0, 0.0, 1.0)
        self.alpha_mode, self.colorspace_settings = "STRAIGHT", types.SimpleNamespace(name="sRGB")


class FakeImages(list):
    """``bpy.data.images``: ``new`` makes a generated image."""

    def __init__(self) -> None:
        super().__init__()
        self.made: list[FakeImage] = []

    def new(self, name: str, width: int, height: int, alpha: bool = False) -> FakeImage:
        image = FakeImage(name, width, height, alpha)
        self.append(image)
        self.made.append(image)
        return image


class SourceTests(TranslatedCase):
    def test_a_fallback_leaves_the_tree_alone_and_is_in_the_report(self) -> None:
        good = self.record(samples.one_op("add"), samples.OP_VALUES)
        no_value = self.record(samples.one_op("sub"), {"A": 1.0})
        no_graph = types.SimpleNamespace(raw={}, submaterial_name="glass", shader_family="GlassPBR")
        no_file = self.record(samples.one_op("mul"), samples.OP_VALUES)
        (self.root / planning.graph_relative_path("op-mul")).unlink()
        newer = samples.one_op("div")
        newer["contract_version"] = shader_graph.CONTRACT_VERSION + 1
        no_texture = self.record(samples.constants(), {})
        (self.root / "Data/Textures/Map.png").unlink()
        importer = Importer(self.root)
        self.assertTrue(self.build(importer, good, "good")[1])
        for name, record in (("no value", no_value), ("no graph", no_graph), ("no file", no_file),
                             ("newer", self.record(newer, samples.OP_VALUES)), ("no texture", no_texture)):
            material = fake_nodes.Material(name)
            kept = material.node_tree.nodes.new("ShaderNodeValue")
            self.assertFalse(importer._build_translated_material(material, record, None, plan_for()), name)
            self.assertEqual(list(material.node_tree.nodes), [kept])
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            report = importer.publish_translation_report()
        self.assertIn("1 translated, 5 hand port", printed.getvalue())
        self.assertIn(f"hand port, {NO_GRAPH_REASON}: 1", printed.getvalue())
        self.assertNotIn("no graph\n", printed.getvalue())  # counts only; the names are in the stored report
        self.assertEqual(json.loads(importer.package_root[PROP_TRANSLATION_REPORT]), report)
        self.assertEqual(report["translated"], 1)
        self.assertNotIn("mode", report)
        reasons = {entry["material"]: entry["reason"] for entry in report["fallbacks"]}
        self.assertEqual(reasons["no graph"], NO_GRAPH_REASON)
        self.assertIn("input `B` has no float value", reasons["no value"])
        self.assertEqual(reasons["no file"], "graph file `Data/ShaderGraphs/op-mul.json` is not in the export")
        self.assertEqual(reasons["newer"], "graph file `Data/ShaderGraphs/op-div.json` is refused (unknown_version)")
        self.assertEqual(reasons["no texture"], "texture file `Data/Textures/Map.png` is not in the export")

    def test_the_importer_keeps_a_record_that_it_has_a_decision_for(self) -> None:
        # The decision of a material is found by the identity of its record. A record that
        # is gone can give its memory address to a new record (seen in Blender: a material
        # was built from the graph of another one). So the importer must keep the record.
        class Record(types.SimpleNamespace):
            pass

        importer = Importer(self.root)
        record = Record(**vars(self.record(samples.one_op("add"), samples.OP_VALUES)))
        alive = weakref.ref(record)
        self.assertTrue(self.build(importer, record)[1])
        del record
        gc.collect()
        self.assertIsNotNone(alive())

    def test_a_material_of_the_other_source_is_stale(self) -> None:
        record = self.record(samples.one_op("add"), samples.OP_VALUES)
        # An excluded family (importer/missing_data.py): with no graph it is still a hand port.
        no_graph = types.SimpleNamespace(raw={}, submaterial_name="synthetic", shader_family="Sky", activation_state="active")
        hand = fake_nodes.Material("hand")  # built before the setting existed: no property
        translated = fake_nodes.Material("translated")
        translated["starbreaker_material_source"] = "translated"
        translated["starbreaker_translated_variant"] = record.raw[planning.SIDECAR_FIELD]["variant_key"]
        for record_, material, stale in (
            (record, hand, True),
            (record, translated, False),
            (no_graph, hand, False),
            (no_graph, translated, True),
        ):
            with self.subTest(material=material.name, graph=record_ is record):
                self.assertEqual(Importer(self.root)._material_source_is_stale(material, record_, None), stale)


class ParallaxSettingTests(TranslatedCase):
    def parallax_record(self):
        record = self.record(samples.one_op("add"), samples.OP_VALUES)
        outer = record.raw[planning.SIDECAR_FIELD]
        other = self.record(samples.one_op("mul"), samples.OP_VALUES).raw[planning.SIDECAR_FIELD]
        outer["without_parallax"] = other
        return record, outer["variant_key"], other["variant_key"]

    def test_the_setting_selects_the_graph(self) -> None:
        record, with_key, without_key = self.parallax_record()
        for parallax, key in ((True, with_key), (False, without_key)):
            translation = Importer(self.root, parallax=parallax)._translation_for("m", record, None)
            self.assertEqual(translation.binding.variant_key, key)

    def test_the_default_is_parallax(self) -> None:
        record, with_key, _ = self.parallax_record()
        self.assertEqual(Importer(self.root)._translation_for("m", record, None).binding.variant_key, with_key)

    def test_one_importer_does_not_return_the_decision_of_the_other_setting(self) -> None:
        record, with_key, without_key = self.parallax_record()
        importer = Importer(self.root, parallax=True)
        self.assertEqual(importer._translation_for("m", record, None).binding.variant_key, with_key)
        setattr(importer.context.scene, SCENE_TRANSLATED_PARALLAX_PROP, False)
        self.assertEqual(importer._translation_for("m", record, None).binding.variant_key, without_key)

    def test_the_material_records_its_variant(self) -> None:
        record, _, without_key = self.parallax_record()
        material, built = self.build(Importer(self.root, parallax=False), record)
        self.assertTrue(built)
        self.assertEqual(material["starbreaker_translated_variant"], without_key)

    def test_a_material_of_the_other_graph_is_stale(self) -> None:
        record, with_key, without_key = self.parallax_record()
        for parallax, built_key, stale in (
            (True, with_key, False),
            (True, without_key, True),
            (False, with_key, True),
            (False, without_key, False),
        ):
            material = fake_nodes.Material("m")
            material["starbreaker_material_source"] = "translated"
            material["starbreaker_translated_variant"] = built_key
            with self.subTest(parallax=parallax, built=built_key):
                self.assertEqual(Importer(self.root, parallax=parallax)._material_source_is_stale(material, record, None), stale)

    def test_a_material_without_the_field_is_not_stale_when_the_setting_changes(self) -> None:
        record = self.record(samples.one_op("add"), samples.OP_VALUES)
        key = record.raw[planning.SIDECAR_FIELD]["variant_key"]
        material = fake_nodes.Material("m")
        material["starbreaker_material_source"] = "translated"
        material["starbreaker_translated_variant"] = key
        for parallax in (True, False):
            self.assertFalse(Importer(self.root, parallax=parallax)._material_source_is_stale(material, record, None))


class PurgeTests(TranslatedCase):
    def test_only_unused_groups_of_the_emitter_are_purged(self) -> None:
        self.build(Importer(self.root), self.record(samples.parallax(1), {"Tiling": 1.0, "Depth": 0.3}), palette=self.palette)
        bpy.data.node_groups.new("SB of the user", "ShaderNodeTree")
        made = sorted(tree.name for tree in bpy.data.node_groups if tree.name.startswith("SB "))
        validators.bpy = bpy

        def batch_remove(ids: list) -> None:
            for tree in ids:
                bpy.data.node_groups.remove(tree)

        bpy.data.batch_remove = batch_remove
        self.addCleanup(delattr, bpy.data, "batch_remove")
        self.assertEqual(validators._purge_orphaned_runtime_groups(), 0)
        for tree in bpy.data.node_groups:
            tree.users = 0  # the materials are gone
        self.assertEqual(validators._purge_orphaned_runtime_groups(), len(made) - 1)
        self.assertEqual([tree.name for tree in bpy.data.node_groups if tree.name.startswith("SB ")], ["SB of the user"])


if __name__ == "__main__":
    unittest.main()


class WearSliderTests(TranslatedCase):
    def wear_record(self, wear_value: float = 0.0, input_class: str = "parameter"):
        document = samples.one_op("add")
        document["inputs"][0] = {**document["inputs"][0], "name": "Instance Wear", "class": input_class}
        document["ops"][0]["args"][0] = {"input": "Instance Wear"}
        return self.record(document, {"Instance Wear": wear_value, "B": 0.3})

    def group_input(self, material, name: str):
        node = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeGroup" and not n.node_tree.name.startswith("SB To"))
        return node.inputs[name].default_value

    def test_refresh_rebuilds_a_translated_material_when_instance_wear_changes(self) -> None:
        importer, record = Importer(self.root, wear=0.2), self.wear_record()
        material, built = self.build(importer, record)
        self.assertTrue(built)
        material["starbreaker_material_source"] = "translated"
        self.assertFalse(importer._material_source_is_stale(material, record, None))
        setattr(importer.context.scene, SCENE_WEAR_STRENGTH_PROP, 0.6)
        self.assertTrue(importer._material_source_is_stale(material, record, None))
        importer._build_translated_material(material, record, None, plan_for())
        self.assertAlmostEqual(self.group_input(material, "Instance Wear"), 0.6)
        self.assertFalse(importer._material_source_is_stale(material, record, None))

    def test_the_instance_wear_input_is_the_scene_wear_slider(self) -> None:
        for input_class in ("parameter", "packed_field"):
            with self.subTest(input_class=input_class):
                material, built = self.build(Importer(self.root, wear=0.6), self.wear_record(0.0, input_class))
                self.assertTrue(built)
                self.assertEqual(self.group_input(material, "Instance Wear"), 0.6)

    def test_the_slider_wins_over_the_value_of_the_record(self) -> None:
        material, _ = self.build(Importer(self.root, wear=0.25), self.wear_record(0.9))
        self.assertEqual(self.group_input(material, "Instance Wear"), 0.25)

    def test_a_slider_above_one_is_one_and_a_slider_below_zero_is_zero(self) -> None:
        for wear, want in ((7.0, 1.0), (-2.0, 0.0)):
            material, _ = self.build(Importer(self.root, wear=wear), self.wear_record())
            self.assertEqual(self.group_input(material, "Instance Wear"), want)

    def test_another_parameter_keeps_the_value_of_the_record(self) -> None:
        material, _ = self.build(Importer(self.root, wear=0.6), self.wear_record())
        self.assertEqual(self.group_input(material, "B"), 0.3)

    def test_a_slider_change_is_in_the_next_build(self) -> None:
        importer, record = Importer(self.root, wear=0.2), self.wear_record()
        self.assertEqual(self.group_input(self.build(importer, record)[0], "Instance Wear"), 0.2)
        importer.context.scene.__dict__[SCENE_WEAR_STRENGTH_PROP] = 0.8
        self.assertEqual(self.group_input(self.build(importer, record)[0], "Instance Wear"), 0.8)


class InstanceGlowTests(TranslatedCase):
    """``Instance Glow`` is the object's own glow, read at render time (WOR-1382)."""

    def glow_record(self):
        document = samples.one_op("vadd")
        document["inputs"][0] = {**document["inputs"][0], "name": "Instance Glow"}
        document["ops"][0]["args"][0] = {"input": "Instance Glow"}
        return self.record(document, {"Instance Glow": [0.0, 0.0, 0.0], "VB": [0.1, 0.2, 0.3]})

    def test_the_input_is_the_rgb_property_of_the_object(self) -> None:
        material, built = self.build(Importer(self.root), self.glow_record())
        self.assertTrue(built)
        attributes = [n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeAttribute"]
        self.assertEqual([(n.attribute_type, n.attribute_name) for n in attributes], [("OBJECT", "starbreaker_instance_glow_rgb")])
        for glow, want in (((2.0, 1.0, 0.5), (2.1, 1.2, 0.8)), (None, (0.1, 0.2, 0.3))):
            with self.subTest(glow=glow):
                context = fake_nodes.FakeContext()
                if glow is not None:
                    context.object_properties["starbreaker_instance_glow_rgb"] = glow
                for a, b in zip(vec(self.surface_values(material, context)["albedo"]), want):
                    self.assertAlmostEqual(a, b, places=6)


class MaterialSettingsTests(TranslatedCase):
    def built(self, plan):
        record = self.record(samples.one_op("add"), samples.OP_VALUES)
        material, built = self.build(Importer(self.root), record, plan=plan)
        self.assertTrue(built)
        return material

    def surface_link(self, material):
        output = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial")
        return output.inputs[0].links[0].from_socket.node

    def test_a_blend_plan_gives_blend_and_no_shadow_and_no_backface_culling(self) -> None:
        material = self.built(plan_for(blend_method="BLEND", shadow_method="NONE"))
        self.assertEqual((material.blend_method, material.shadow_method), ("BLEND", "NONE"))
        self.assertEqual(material.surface_render_method, "BLENDED")
        self.assertFalse(material.use_backface_culling)

    def test_an_opaque_plan_gives_opaque(self) -> None:
        material = self.built(plan_for(blend_method="OPAQUE", shadow_method="OPAQUE"))
        self.assertEqual((material.blend_method, material.shadow_method), ("OPAQUE", "OPAQUE"))
        self.assertEqual(material.surface_render_method, "DITHERED")
        self.assertFalse(material.use_backface_culling)

    def test_a_decal_plan_puts_the_shadowless_wrapper_before_the_output(self) -> None:
        material = self.built(plan_for("decal_stencil"))
        wrapper = self.surface_link(material)
        self.assertEqual(wrapper.node_tree.name, "StarBreaker Runtime Shadowless Wrapper")
        self.assertEqual(wrapper.inputs["Shader"].links[0].from_socket.node.node_tree.name, "SB To Principled Standard")

    def test_every_plan_keeps_the_shader_on_shadow_rays(self) -> None:
        # Blender 4.2+ runs the shader on shadow rays only while `use_transparent_shadow`
        # is on (a new material has it on). The decal's Shadowless Wrapper, glass and
        # alpha cut-outs all need it; turning it off makes them shadow as opaque (WOR-2442).
        for plan in (plan_for("decal_stencil"), plan_for(), plan_for(blend_method="BLEND", shadow_method="NONE"),
                     plan_for(blend_method="CLIP", shadow_method="CLIP")):
            with self.subTest(template=plan.template_key, blend=plan.blend_method):
                self.assertTrue(self.built(plan).use_transparent_shadow)

    def test_a_material_the_engine_culls_loses_its_back_face_for_the_camera(self) -> None:
        # The engine culls back faces only when the MTL lacks 2SIDED and the variant's technique
        # draws with CullMode = Back; the exporter writes that as ``alpha_config.cull_back``
        # (WOR-1379). ``two_sided`` alone is not the rule: a HairPBR card without HAIR_CAP has
        # two_sided false and CullMode = None, so it keeps both sides.
        for alpha_config, culled in (
            ({"two_sided": False, "cull_back": True}, True),
            ({"two_sided": False, "cull_back": False}, False),  # HairPBR card, no HAIR_CAP
            ({"two_sided": True, "cull_back": False}, False),
            ({"two_sided": False}, False),  # export older than cull_back
            (None, False),
        ):
            with self.subTest(alpha_config=alpha_config):
                record = self.record(samples.one_op("add"), samples.OP_VALUES)
                if alpha_config is not None:
                    record.raw["alpha_config"] = alpha_config
                material, built = self.build(Importer(self.root), record)
                self.assertTrue(built)
                names = []
                node = self.surface_link(material)
                while node.bl_idname == "ShaderNodeGroup" and not node.node_tree.name.startswith("SB To Principled"):
                    names.append(node.node_tree.name)
                    node = node.inputs["Shader"].links[0].from_socket.node
                self.assertEqual(names, ["StarBreaker Runtime Backface Cull"] if culled else [])
                # EEVEE renders shadows from the light; it also culls the light's back faces
                # by itself when transparent shadows are off (WOR-2445).
                self.assertEqual(material.use_backface_culling_shadow, culled)

    def test_the_backface_cull_group_drops_the_faces_that_the_engine_culls(self) -> None:
        # The engine culls back faces in the camera pass and in the shadow pass (CullMode = Back
        # in both techniques). A shadow ray runs from the point to the light, so the face that
        # the light sees from behind is the face that the shadow ray sees from the front.
        from starbreaker_addon.runtime.importer.groups import GroupsMixin

        tree = GroupsMixin()._ensure_runtime_backface_cull_group()
        mix = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeMixShader")
        self.assertEqual(mix.inputs[2].links[0].from_socket.node.bl_idname, "ShaderNodeBsdfTransparent")
        self.assertEqual(mix.inputs[1].links[0].from_socket.node.bl_idname, "NodeGroupInput")
        # EEVEE draws the shadow pass from the light, so there Backfacing means the light sees
        # the back; it tells itself apart by Ray Depth 0 on that pass (Cycles: 1 or more).
        for ray, depth, backfacing, culled in (
            ("camera", 0.0, 1.0, 1.0),
            ("camera", 0.0, 0.0, 0.0),
            ("shadow", 1.0, 0.0, 1.0),  # Cycles
            ("shadow", 1.0, 1.0, 0.0),
            ("shadow", 3.0, 0.0, 1.0),
            ("shadow", 0.0, 1.0, 1.0),  # EEVEE
            ("shadow", 0.0, 0.0, 0.0),
            # Behind a refracting pane the picture is on a transmission ray: the same camera pass
            # (the Mantis's inner canopy pane behind its outer one, WOR-3470).
            ("transmission", 1.0, 1.0, 1.0),
            ("transmission", 1.0, 0.0, 0.0),
            ("transmission", 2.0, 1.0, 1.0),
            ("diffuse", 1.0, 1.0, 0.0),
            ("diffuse", 1.0, 0.0, 0.0),
        ):
            with self.subTest(ray=ray, depth=depth, backfacing=backfacing):
                context = fake_nodes.FakeContext(ray=ray, ray_depth=depth, backfacing=backfacing)
                self.assertEqual(fake_nodes.evaluate(mix.inputs[0].links[0].from_socket, context), culled)

    def test_the_shadowless_wrapper_passes_bounce_rays_that_hit_the_decal_back_face(self) -> None:
        # A decal is paint on its host: the engine draws it into the host's surface, so no
        # reflection or bounce ever sees its underside. The exported decal floats a little
        # above the hull, and at a grazing view the hull's reflection rays hit that underside
        # and draw a dark band beside the letters (WOR-2487). Camera rays keep the material's
        # sidedness (the Backface Cull group handles CullMode = Back).
        from starbreaker_addon.runtime.importer.groups import GroupsMixin

        tree = GroupsMixin()._ensure_runtime_shadowless_wrapper_group()
        mix = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeMixShader")
        self.assertEqual(mix.inputs[2].links[0].from_socket.node.bl_idname, "ShaderNodeBsdfTransparent")
        self.assertEqual(mix.inputs[1].links[0].from_socket.node.bl_idname, "NodeGroupInput")
        for ray, backfacing, passed in (
            ("camera", 0.0, 0.0),
            ("camera", 1.0, 0.0),
            ("shadow", 0.0, 1.0),
            ("shadow", 1.0, 1.0),
            ("glossy", 0.0, 0.0),
            ("glossy", 1.0, 1.0),
            ("diffuse", 0.0, 0.0),
            ("diffuse", 1.0, 1.0),
        ):
            with self.subTest(ray=ray, backfacing=backfacing):
                context = fake_nodes.FakeContext(ray=ray, backfacing=backfacing)
                self.assertEqual(fake_nodes.evaluate(mix.inputs[0].links[0].from_socket, context), passed)

    def test_a_single_sided_decal_has_the_cull_after_the_shadowless_wrapper(self) -> None:
        record = self.record(samples.one_op("add"), samples.OP_VALUES)
        record.raw["alpha_config"] = {"two_sided": False, "cull_back": True}
        material, _ = self.build(Importer(self.root), record, plan=plan_for("decal_stencil"))
        cull = self.surface_link(material)
        self.assertEqual(cull.node_tree.name, "StarBreaker Runtime Backface Cull")
        self.assertEqual(cull.inputs["Shader"].links[0].from_socket.node.node_tree.name, "StarBreaker Runtime Shadowless Wrapper")

    def cycles_surface(self, *, family="Illum", tokens=("DECAL", "DECAL_OPACITY_MAP"), has_decal=True, pom=False):
        """(node on the normal output, node on the Cycles output or None) of a built decal."""
        record = self.record(samples.one_op("add"), samples.OP_VALUES)
        record.shader_family = family
        record.decoded_feature_flags = types.SimpleNamespace(
            has_decal=has_decal, has_parallax_occlusion_mapping=pom, has_stencil_map=False, tokens=list(tokens))
        material, built = self.build(Importer(self.root), record, plan=plan_for("decal_stencil"))
        self.assertTrue(built)
        outputs = [n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
        cycles = [n for n in outputs if getattr(n, "target", "ALL") == "CYCLES"]
        self.assertEqual(len(outputs) - len(cycles), 1)
        return self.surface_link(material), cycles[0].inputs[0].links[0].from_socket.node if cycles else None

    def test_a_painted_decal_card_is_cut_at_the_edge_of_the_hull_in_cycles_only(self) -> None:
        # EEVEE's ray finds nothing behind any decal, so its output keeps the card whole (WOR-3353).
        with mock.patch.object(bpy.types, "ShaderNodeRaycast", object, create=True):
            normal, cycles = self.cycles_surface()
            self.assertEqual(normal.node_tree.name, "StarBreaker Runtime Shadowless Wrapper")
            self.assertEqual(cycles.node_tree.name, "StarBreaker Runtime Decal Card Edge")
            self.assertIs(cycles.inputs["Shader"].links[0].from_socket.node, normal)
            for other in ({"pom": True}, {"tokens": ("DECAL",)}, {"has_decal": False}):
                with self.subTest(other=other):
                    self.assertIsNone(self.cycles_surface(**other)[1])

    def test_a_mesh_decal_is_cut_at_the_edge_of_the_hull_in_cycles_only(self) -> None:
        # WOR-3420: the shader family says it is a decal, so no flag or opacity map is asked for.
        with mock.patch.object(bpy.types, "ShaderNodeRaycast", object, create=True):
            normal, cycles = self.cycles_surface(family="MeshDecal", tokens=(), has_decal=False)
            self.assertEqual(normal.node_tree.name, "StarBreaker Runtime Shadowless Wrapper")
            self.assertEqual(cycles.node_tree.name, "StarBreaker Runtime Decal Card Edge")

    def test_a_blender_with_no_raycast_node_keeps_the_whole_decal_card(self) -> None:
        self.assertFalse(hasattr(bpy.types, "ShaderNodeRaycast"))
        self.assertIsNone(self.cycles_surface()[1])

    def test_the_decal_card_edge_group_shows_the_decal_only_with_a_surface_behind_it(self) -> None:
        from starbreaker_addon.runtime.importer.groups import GroupsMixin

        tree = GroupsMixin()._ensure_runtime_decal_card_edge_group()
        mix = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeMixShader")
        self.assertEqual(mix.inputs[1].links[0].from_socket.node.bl_idname, "ShaderNodeBsdfTransparent")
        self.assertEqual(mix.inputs[2].links[0].from_socket.node.bl_idname, "NodeGroupInput")
        away = (0.0, -0.6, -0.8)  # from the point, away from the viewer
        for behind, distance, shown in ((away, 0.1, 1.0), (away, 150.0, 1.0), ((0.0, 0.6, 0.8), 0.1, 0.0)):
            with self.subTest(behind=behind, distance=distance):
                context = fake_nodes.FakeContext(
                    incoming=(0.0, 0.6, 0.8), raycast=lambda d: distance if vec(d) == vec(behind) else None)
                self.assertEqual(fake_nodes.evaluate(mix.inputs[0].links[0].from_socket, context), shown)

    def test_the_lighting_group_of_a_character_type_is_in_the_material(self) -> None:
        for lighting_type in ("skin", "eye", "hair"):
            with self.subTest(lighting_type=lighting_type):
                document = samples.document(f"char-{lighting_type}", [], [], {})
                document["outputs"]["lighting_type"] = lighting_type
                material, built = self.build(Importer(self.root), self.record(document))
                self.assertTrue(built)
                self.assertEqual(self.surface_link(material).node_tree.name, f"SB To Principled {lighting_type.title()}")

    def test_a_full_reflection_that_no_texture_reaches_is_a_print(self) -> None:
        # WOR-3546: Specular 1,1,1 with no specular texture. A white specular texture is a metal.
        inputs = [samples.UV, samples.parameter("Spec", "vector"), samples.parameter("Wear Spec", "vector"),
                  samples.parameter("Wear"), samples.texture("Specular Map")]
        ops = [
            {"id": "s", "op": "sample", "texture": "Specular Map", "args": [{"input": "UV"}]},
            {"id": "tinted", "op": "vmul", "args": [{"input": "Spec"}, {"op": "s", "output": "color"}]},
            {"id": "worn", "op": "vmix", "args": [{"input": "Spec"}, {"input": "Wear Spec"}, {"input": "Wear"}]},
        ]
        full, metal = [1.0, 1.0, 1.0], [0.97, 0.96, 0.92]
        for case, lighting_type, reflectance, spec, name in (
            ("full", "standard", {"input": "Spec"}, full, "Standard Print"),
            ("metal", "standard", {"input": "Spec"}, metal, "Standard"),
            ("constant", "standard", full, metal, "Standard Print"),
            ("zero", "standard", 0.0, full, "Standard"),
            ("wear-blend", "standard", {"op": "worn"}, full, "Standard Print"),
            ("worn-metal", "standard", {"op": "worn"}, metal, "Standard"),
            ("texture", "standard", {"op": "tinted"}, full, "Standard"),
            ("skin", "skin", {"input": "Spec"}, full, "Skin"),
        ):
            with self.subTest(case=case):
                document = samples.document(f"print-{case}", inputs, ops, {"reflectance": reflectance})
                document["outputs"]["lighting_type"] = lighting_type
                record = self.record(document, {"Spec": spec, "Wear Spec": metal, "Wear": 0.0})
                material, built = self.build(Importer(self.root), record)
                self.assertTrue(built)
                self.assertEqual(self.surface_link(material).node_tree.name, f"SB To Principled {name}")

    def test_only_the_cloth_group_has_sheen_from_the_cloth_amount(self) -> None:
        for lighting_type in ("standard", "hair", "skin", "eye", "cloth"):
            with self.subTest(lighting_type=lighting_type):
                tree = ensure_to_principled_group(lighting_type)
                principled = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
                links = principled.inputs["Sheen Weight"].links
                if lighting_type == "cloth":
                    self.assertEqual(links[0].from_socket.name, TO_PRINCIPLED_INPUTS["cloth"])
                    self.assertEqual(links[0].from_node.bl_idname, "NodeGroupInput")
                else:
                    self.assertEqual(links, [])

    def test_each_principled_group_has_the_coat_of_the_game(self) -> None:
        # Coat weight from the graph's coat (0 if none), with the normal, no roughness and the
        # engine's coat reflectance of 0.02 (``MergedTiledShading``).
        for lighting_type in ("standard", "hair", "skin", "eye", "cloth", "clear_coat"):
            with self.subTest(lighting_type=lighting_type):
                tree = ensure_to_principled_group(lighting_type)
                principled = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
                # The weight goes through the Game match cut (``_added_specular``, WOR-2092; value tested there).
                layered = principled.inputs["Coat Weight"].links[0].from_node
                self.assertEqual((layered.label, layered.operation), ("Layered Coat", "MULTIPLY"))
                for target, output in ((layered.inputs[0], "coat"), (principled.inputs["Coat Normal"], "normal")):
                    links = target.links
                    self.assertEqual(links[0].from_socket.name, TO_PRINCIPLED_INPUTS[output])
                    self.assertEqual(links[0].from_node.bl_idname, "NodeGroupInput")
                self.assertEqual(principled.inputs["Coat Roughness"].default_value, TO_PRINCIPLED_COAT_ROUGHNESS)
                self.assertEqual(principled.inputs["Coat IOR"].default_value, TO_PRINCIPLED_COAT_IOR)
                item = next(i for i in tree.interface.items_tree if i.name == TO_PRINCIPLED_INPUTS["coat"])
                self.assertEqual(item.default_value, 0.0)
        self.assertAlmostEqual(((TO_PRINCIPLED_COAT_IOR - 1) / (TO_PRINCIPLED_COAT_IOR + 1)) ** 2, 0.02)

    def test_the_sheen_tint_is_the_reflectance(self) -> None:
        # Blender's default tint is white: dark cloth got a pale sheen (WOR-3326).
        tree = ensure_to_principled_group("cloth")
        principled = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
        links = principled.inputs["Sheen Tint"].links
        self.assertEqual([link.from_socket.name for link in links], [TO_PRINCIPLED_INPUTS["reflectance"]])
        self.assertEqual(links[0].from_node.bl_idname, "NodeGroupInput")

    def test_a_graph_with_no_cloth_amount_has_no_sheen(self) -> None:
        tree = ensure_to_principled_group("cloth")
        item = next(i for i in tree.interface.items_tree if i.name == TO_PRINCIPLED_INPUTS["cloth"])
        self.assertEqual(item.default_value, 0.0)

    def test_a_skin_or_eye_group_from_before_the_skin_walk_is_rebuilt(self) -> None:
        # A .blend saved with the plain-walk group (version 9) gets the skin walk on the
        # next import, not the green eyelids (WOR-2363).
        for lighting_type in ("skin", "eye"):
            with self.subTest(lighting_type=lighting_type):
                tree = ensure_to_principled_group(lighting_type)
                principled = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
                principled.subsurface_method = "RANDOM_WALK"
                tree[graph_emit.PROP_EMITTER_VERSION] = 9
                rebuilt = ensure_to_principled_group(lighting_type)
                self.assertIs(rebuilt, tree)
                principled = next(n for n in rebuilt.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
                self.assertEqual(principled.subsurface_method, "RANDOM_WALK_SKIN")

    def test_only_skin_and_eye_groups_have_subsurface(self) -> None:
        for lighting_type, has_subsurface in (("standard", False), ("hair", False), ("skin", True), ("eye", True)):
            with self.subTest(lighting_type=lighting_type):
                tree = ensure_to_principled_group(lighting_type)
                principled = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")
                self.assertEqual(principled.inputs["Subsurface Weight"].default_value, SKIN_SUBSURFACE_WEIGHT if has_subsurface else 0.0)
                if has_subsurface:
                    self.assertEqual(tuple(principled.inputs["Subsurface Radius"].default_value), SKIN_SUBSURFACE_RADIUS)
                    # The skin walk keeps the base colour: the plain walk loses red through thin
                    # eyelids and draws them green (WOR-2363).
                    self.assertEqual(principled.subsurface_method, "RANDOM_WALK_SKIN")
                    # scale * (1 + transmittance * gain).
                    scale = principled.inputs["Subsurface Scale"].links[0].from_node
                    self.assertEqual((scale.operation, scale.inputs[1].default_value), ("MULTIPLY", SKIN_SUBSURFACE_SCALE))
                    widen = scale.inputs[0].links[0].from_node
                    self.assertEqual((widen.operation, widen.inputs[0].default_value), ("ADD", 1.0))
                    gain = widen.inputs[1].links[0].from_node
                    self.assertEqual((gain.operation, gain.inputs[1].default_value), ("MULTIPLY", SKIN_TRANSMITTANCE_SCALE_GAIN))
                    self.assertEqual(gain.inputs[0].links[0].from_socket.name, TO_PRINCIPLED_INPUTS["transmittance"])
                    self.assertEqual(principled.subsurface_method, SKIN_SUBSURFACE_METHOD)
                else:
                    self.assertNotEqual(getattr(principled, "subsurface_method", None), SKIN_SUBSURFACE_METHOD)

    def test_a_normal_plan_links_the_lighting_group_to_the_output(self) -> None:
        material = self.built(plan_for())
        self.assertTrue(self.surface_link(material).node_tree.name.startswith("SB To Principled"))
        self.assertFalse(any(n.bl_idname == "ShaderNodeGroup" and "Shadowless" in n.node_tree.name for n in material.node_tree.nodes))


class ToPrincipledGroupTests(unittest.TestCase):
    def setUp(self) -> None:
        fake_nodes.install(self)

    def test_only_the_lighting_types_with_a_group(self) -> None:
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        with self.assertRaises(KeyError):
            ensure_to_principled_group("volume")
        self.assertEqual(ensure_to_principled_group("unlit").name, "SB To Principled Unlit")

    def test_the_unlit_group_adds_the_emission_and_keeps_the_rest_of_the_picture(self) -> None:
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        tree = ensure_to_principled_group("unlit")
        self.assertEqual([i.name for i in tree.interface.items("INPUT")], list(TO_PRINCIPLED_INPUTS.values()))
        defaults = {i.name: i.default_value for i in tree.interface.items("INPUT")}
        self.assertEqual((defaults["Alpha"], defaults["Discard"]), (1.0, 0.0))
        kinds = sorted(n.bl_idname for n in tree.nodes)
        self.assertEqual(kinds.count("ShaderNodeEmission"), 1)
        self.assertEqual(kinds.count("ShaderNodeBsdfTransparent"), 1)
        self.assertEqual(kinds.count("ShaderNodeAddShader"), 1)
        self.assertNotIn("ShaderNodeBsdfPrincipled", kinds)
        output = next(n for n in tree.nodes if n.bl_idname == "NodeGroupOutput")
        add = output.inputs["Shader"].links[0].from_node
        self.assertEqual(add.bl_idname, "ShaderNodeAddShader")
        emission = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeEmission")
        self.assertEqual(emission.inputs["Strength"].default_value, 1.0)
        self.assertEqual({l.from_node.bl_idname for l in add.inputs[0].links + add.inputs[1].links}, {"ShaderNodeEmission", "ShaderNodeBsdfTransparent"})

    def test_the_unlit_values_of_a_pixel(self) -> None:
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        tree = ensure_to_principled_group("unlit")
        names = {n: i for i, n in enumerate(i.name for i in tree.interface.items("INPUT"))}
        group = next(iter(fake_nodes.Nodes(fake_nodes.Tree("outer")) for _ in [0]))
        node = group.new("ShaderNodeGroup")
        node.node_tree = tree
        emission = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeEmission")
        transparent = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfTransparent")
        context = fake_nodes.FakeContext()

        def values(emit, alpha, discard):
            node.inputs["Emission"].default_value = emit
            node.inputs["Alpha"].default_value = alpha
            node.inputs["Discard"].default_value = discard
            def read(socket):
                link = socket.links[0]
                return fake_nodes.evaluate(link.from_socket, context, (node, None))
            return read(emission.inputs["Color"]), read(transparent.inputs["Color"])

        self.assertEqual(values((0.2, 0.4, 0.6), 0.25, 0.0), ((0.2, 0.4, 0.6), 0.75))
        self.assertEqual(values((0.2, 0.4, 0.6), 0.0, 0.0)[1], 1.0)
        self.assertEqual(values((0.2, 0.4, 0.6), 0.25, 1.0), ((0.0, 0.0, 0.0), 1.0))
