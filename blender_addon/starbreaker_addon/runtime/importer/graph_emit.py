"""Shared node groups from a shader graph plan (``runtime/shader_graph_plan.py``).

``ensure_graph_groups`` gives the stage groups of one variant, in stage order.
It makes a group only when ``bpy.data.node_groups`` does not have it, and it
arranges only the groups that it made. Names: ``SB <Family> <short key>`` for
the stages, ``SB <Family> <short key> <region>`` for the regions.

Each operation of the contract is one node (``docs/shader-graph-contract.md``).
The nodes that this module adds are the conversions between the game's
conventions and Blender's: the mesh attributes, the distance from the camera
(the ``view`` input ``view_distance``), the depth along the camera axis
(``view_depth``), the vector to the camera in the tangent frame (``view_tangent``),
the place in the image (``screen_position``: the Window coordinate with the V
flip, times the depth), the random number of a pixel (``view_dither``), the
camera's right direction (``camera_right``: camera X to world), the V
flip of a texture coordinate, and the decode of a ``signed`` texture.
"""

from __future__ import annotations

from typing import Any, Callable

import bpy

from ..shader_graph import FLOAT, VECTOR, GraphInput, Op, Ref, Region, ShaderGraph
from ..shader_graph_plan import CAMERA_RIGHT, SCREEN_POSITION, UV_ATTRIBUTES, VIEW_DEPTH, VIEW_DISTANCE, VIEW_DITHER, VIEW_TANGENT, GraphPlan, Stage
from .graph_layout import arrange

#: A change to the nodes that this module makes for the same graph gets a new
#: number. A group of another number is built again.
EMITTER_VERSION = 2
GROUP_PREFIX = "SB "
PROP_VARIANT_KEY = "starbreaker_variant_key"
PROP_EMITTER_VERSION = "starbreaker_graph_emitter_version"
SOCKET_TYPES = {FLOAT: "NodeSocketFloat", VECTOR: "NodeSocketVector"}
#: The exporter writes the mesh colour and the UV layers with these names.
COLOR_ATTRIBUTE = "Color"
UV_LAYERS = {"uv": "UVMap", "uv2": "UVMap.001"}
#: Game coordinate (V down) <-> Blender coordinate (V up): ``v * scale + offset``.
V_FLIP_SCALE, V_FLIP_OFFSET = (1.0, -1.0, 1.0), (0.0, 1.0, 0.0)
#: Window (0..1 from the bottom) -> the game's screen position (from the top, z = 0).
SCREEN_FLIP_SCALE, SCREEN_FLIP_OFFSET = (1.0, -1.0, 0.0), (0.0, 1.0, 0.0)

_MATH = {
    "add": "ADD", "sub": "SUBTRACT", "mul": "MULTIPLY", "div": "DIVIDE", "min": "MINIMUM", "max": "MAXIMUM",
    "pow": "POWER", "lt": "LESS_THAN", "gt": "GREATER_THAN", "sqrt": "SQRT", "abs": "ABSOLUTE", "floor": "FLOOR",
    "fract": "FRACT", "sin": "SINE", "cos": "COSINE", "sign": "SIGN", "compare": "COMPARE", "madd": "MULTIPLY_ADD",
    "frem": "MODULO", "exp": "EXPONENT", "log": "LOGARITHM",
}
_VECTOR_MATH = {
    "vadd": "ADD", "vsub": "SUBTRACT", "vmul": "MULTIPLY", "vdiv": "DIVIDE", "vmin": "MINIMUM", "vmax": "MAXIMUM",
    "vabs": "ABSOLUTE", "vfloor": "FLOOR", "vfract": "FRACTION", "normalize": "NORMALIZE", "vmadd": "MULTIPLY_ADD",
    "scale": "SCALE", "dot": "DOT_PRODUCT",
}
#: Operation -> (node type, properties, input index of each operand, output index of each result).
_NODES: dict[str, tuple[str, dict[str, Any], tuple[int, ...], dict[str | None, int]]] = {
    **{op: ("ShaderNodeMath", {"operation": name, "use_clamp": False}, (0, 1, 2), {None: 0}) for op, name in _MATH.items()},
    **{op: ("ShaderNodeVectorMath", {"operation": name}, (0, 1, 2), {None: 0}) for op, name in _VECTOR_MATH.items()},
    "scale": ("ShaderNodeVectorMath", {"operation": "SCALE"}, (0, 3), {None: 0}),
    "dot": ("ShaderNodeVectorMath", {"operation": "DOT_PRODUCT"}, (0, 1), {None: 1}),
    "clamp": ("ShaderNodeClamp", {"clamp_type": "MINMAX"}, (0, 1, 2), {None: 0}),
    "mix": ("ShaderNodeMix", {"data_type": "FLOAT", "clamp_factor": False}, (2, 3, 0), {None: 0}),
    "vmix": ("ShaderNodeMix", {"data_type": "VECTOR", "factor_mode": "NON_UNIFORM", "clamp_factor": False}, (4, 5, 1), {None: 1}),
    "smoothstep": ("ShaderNodeMapRange", {"data_type": "FLOAT", "interpolation_type": "SMOOTHSTEP"}, (1, 2, 0), {None: 0}),
    "combine": ("ShaderNodeCombineXYZ", {}, (0, 1, 2), {None: 0}),
    "separate": ("ShaderNodeSeparateXYZ", {}, (0,), {"x": 0, "y": 1, "z": 2}),
    "sample": ("ShaderNodeTexImage", {"extension": "REPEAT"}, (), {"color": 0, "alpha": 1}),
}

ImageLoader = Callable[[GraphInput], Any]


def short_key_name(family: str, variant_key: str) -> str:
    """``SB <Family> <short key>``. The key is longer when another variant has the short name."""
    for length in (8, 16, len(variant_key)):
        name = f"{GROUP_PREFIX}{family} {variant_key[:length]}"
        if all(
            group.get(PROP_VARIANT_KEY) == variant_key
            for group in bpy.data.node_groups
            if group.name == name or group.name.startswith(name + " ")
        ):
            break
    return name


def ensure_graph_groups(plan: GraphPlan, load_image: ImageLoader) -> list[Any]:
    """The stage groups of the plan. ``load_image`` gives the image of an engine texture input."""
    graph = plan.graph
    base = short_key_name(graph.family, graph.variant_key)
    inputs = {item.name: item for item in graph.inputs}
    region_trees: dict[str, Any] = {}

    def group(name: str, sockets_in: list[tuple[str, str]], sockets_out: list[tuple[str, str]], fill: Callable[[_Body], None]) -> Any:
        tree = bpy.data.node_groups.get(name)
        if tree is not None and tree.get(PROP_VARIANT_KEY) == graph.variant_key and tree.get(PROP_EMITTER_VERSION) == EMITTER_VERSION:
            return tree
        interface = _interface_key(sockets_in, sockets_out)
        source = bpy.data.node_groups.get(_INTERFACE_SOURCES.get(interface, ""))
        if tree is None and source is not None and _interface_key_of(source) == interface:
            tree = source.copy()
            for key in (PROP_VARIANT_KEY, PROP_EMITTER_VERSION):  # set only after a full fill
                if key in tree:
                    del tree[key]
            tree.nodes.clear()
            tree.name = name
        else:
            if tree is None:
                tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
            else:  # an older emitter made it: same name and users, new content
                tree.nodes.clear()
                tree.interface.clear()
            for in_out, socket_name, socket_type in interface:
                tree.interface.new_socket(name=socket_name, in_out=in_out, socket_type=socket_type)
            _INTERFACE_SOURCES[interface] = tree.name
        body = _Body(tree, inputs, region_trees, load_image)
        fill(body)
        for socket in body.group_input.outputs:  # show only the sockets in use
            socket.hide = not socket.is_linked
        arrange(tree)
        tree[PROP_VARIANT_KEY] = graph.variant_key
        tree[PROP_EMITTER_VERSION] = EMITTER_VERSION
        return tree

    def fill_region(region: Region) -> Callable[[_Body], None]:
        def fill(body: _Body) -> None:
            body.sockets = {socket.name: body.group_input.outputs[index] for index, socket in enumerate(region.inputs)}
            body.emit_ops(region.ops)
            for index, output in enumerate(region.outputs):
                body.link(body.socket(output.value), body.group_output.inputs[index])
        return fill

    def fill_stage(stage: Stage) -> Callable[[_Body], None]:
        def fill(body: _Body) -> None:
            for index, socket in enumerate(stage.inputs):
                value = body.group_input.outputs[index]
                if socket.key[0] == "data":
                    body.data[socket.key[1]] = value
                    continue
                if socket.key[0] == "sample" and socket.key[2] == "color" and inputs[ops[socket.key[1]].texture].encoding == "signed":
                    value = body.signed(value)
                body.results[socket.key[1:]] = value
            body.emit_ops(stage.ops)
            for index, socket in enumerate(stage.outputs):
                if socket.key[0] == "uv":
                    value = body.blender_uv(ops[socket.key[1]].args[0])
                elif socket.key[0] == "input":
                    value = body.socket(Ref("input", socket.key[1]))
                else:
                    value = body.results[socket.key[1:]]
                body.link(value, body.group_output.inputs[index])
        return fill

    ops = {op.id: op for op in graph.ops}
    for region in graph.regions:
        region_trees[region.name] = group(
            f"{base} {region.name}",
            [(s.name, s.value_type) for s in region.inputs],
            [(o.name, o.value_type) for o in region.outputs],
            fill_region(region),
        )
    count = len(plan.stages)
    return [
        group(
            base if count == 1 else f"{base} [{index + 1}/{count}]",
            [(s.name, s.value_type) for s in stage.inputs],
            [(s.name, s.value_type) for s in stage.outputs],
            fill_stage(stage),
        )
        for index, stage in enumerate(plan.stages)
    ]


def set_socket_value(socket: Any, value: Any, value_type: str) -> None:
    """A constant on an unlinked input. A float on a vector input is used for all three components."""
    if value_type == VECTOR:
        socket.default_value = tuple(value) if isinstance(value, (tuple, list)) else (value, value, value)
    else:
        socket.default_value = float(value)


class _Body:
    """The nodes of one group (a region or a stage) while it is made."""

    def __init__(self, tree: Any, inputs: dict[str, GraphInput], region_trees: dict[str, Any], load_image: ImageLoader) -> None:
        self.tree, self.nodes, self.links = tree, tree.nodes, tree.links
        self.inputs, self.region_trees, self.load_image = inputs, region_trees, load_image
        # One Group Input node: each one stores a socket for every input of the group.
        self.group_input = self.nodes.new("NodeGroupInput")
        self.group_output = self.nodes.new("NodeGroupOutput")
        #: Region input name -> socket (a region only).
        self.sockets: dict[str, Any] = {}
        #: Material data input name -> socket (a stage only).
        self.data: dict[str, Any] = {}
        #: (op id, output name or None) -> socket.
        self.results: dict[tuple, Any] = {}
        self.attributes: dict[str, Any] = {}
        self.shared: dict[str, Any] = {}

    # -- small helpers ---------------------------------------------------------

    def node(self, node_type: str, label: str | None = None, **properties: Any) -> Any:
        node = self.nodes.new(node_type)
        for name, value in properties.items():
            setattr(node, name, value)
        if label:
            node.label = label
        return node

    def link(self, value: Any, socket: Any) -> None:
        self.links.new(value, socket)

    def once(self, key: str, node_type: str, **properties: Any) -> Any:
        if key not in self.shared:
            self.shared[key] = self.node(node_type, **properties)
        return self.shared[key]

    def math(self, operation: str, *operands: Any, label: str | None = None) -> Any:
        node = self.node("ShaderNodeMath", label, operation=operation, use_clamp=False)
        for index, operand in enumerate(operands):
            if isinstance(operand, (int, float)):
                node.inputs[index].default_value = float(operand)
            else:
                self.link(operand, node.inputs[index])
        return node.outputs[0]

    def vector_math(self, operation: str, first: Any, *constants: tuple, label: str | None = None) -> Any:
        node = self.node("ShaderNodeVectorMath", label, operation=operation)
        self.link(first, node.inputs[0])
        for index, constant in enumerate(constants, start=1):
            node.inputs[index].default_value = constant
        return node.outputs[0]

    def signed(self, color: Any) -> Any:
        return self.vector_math("MULTIPLY_ADD", color, (2.0, 2.0, 2.0), (-1.0, -1.0, -1.0), label="Signed")

    # -- references ------------------------------------------------------------

    def value(self, ref: Ref) -> Any:
        """A socket, or the constant of the reference (a float or three floats)."""
        if ref.kind in (FLOAT, VECTOR):
            return ref.value
        if ref.kind == "socket":
            return self.sockets[ref.value]
        if ref.kind == "op":
            return self.results[(ref.value, ref.output)]
        if ref.value in self.data:
            return self.data[ref.value]
        return self.attribute(self.inputs[ref.value])

    def socket(self, ref: Ref) -> Any:
        """As ``value``, but a constant becomes a node (for a place that needs a link)."""
        value = self.value(ref)
        if isinstance(value, tuple):
            node = self.node("ShaderNodeCombineXYZ")
            for index in range(3):
                node.inputs[index].default_value = value[index]
            return node.outputs[0]
        if isinstance(value, (int, float)):
            node = self.node("ShaderNodeValue")
            node.outputs[0].default_value = float(value)
            return node.outputs[0]
        return value

    def connect(self, ref: Ref, socket: Any, value_type: str) -> None:
        value = self.value(ref)
        if isinstance(value, (int, float, tuple)):
            set_socket_value(socket, value, value_type)
        else:
            self.link(value, socket)

    # -- operations ------------------------------------------------------------

    def emit_ops(self, ops: tuple[Op, ...]) -> None:
        for op in ops:
            if op.op == "call":
                tree = self.region_trees[op.region]
                node = self.node("ShaderNodeGroup", op.label)
                node.node_tree = tree
                wanted = [item.socket_type for item in _interface(tree, "INPUT")]
                for index, arg in enumerate(op.args):
                    self.connect(arg, node.inputs[index], VECTOR if wanted[index] == SOCKET_TYPES[VECTOR] else FLOAT)
                for index, item in enumerate(_interface(tree, "OUTPUT")):
                    self.results[(op.id, item.name)] = node.outputs[index]
                continue
            node_type, properties, operand_inputs, outputs = _NODES[op.op]
            node = self.node(node_type, op.label, **properties)
            if op.op == "sample":
                source = self.inputs[op.texture]
                node.image = self.load_image(source)
                self.link(self.blender_uv(op.args[0]), node.inputs[0])
                self.results[(op.id, "color")] = self.signed(node.outputs[0]) if source.encoding == "signed" else node.outputs[0]
                self.results[(op.id, "alpha")] = node.outputs[1]
                continue
            if op.op == "smoothstep":
                node.inputs[3].default_value, node.inputs[4].default_value = 0.0, 1.0
            vector = node_type == "ShaderNodeVectorMath" or op.op in ("vmix", "separate")
            for index, arg in enumerate(op.args):
                wants_float = not vector or (op.op == "scale" and index == 1)
                self.connect(arg, node.inputs[operand_inputs[index]], FLOAT if wants_float else VECTOR)
            for name, index in outputs.items():
                self.results[(op.id, name)] = node.outputs[index]

    # -- conversions between the game's conventions and Blender's ---------------

    def blender_uv(self, ref: Ref) -> Any:
        """The coordinate of a texture read, for the Vector input of an Image Texture node."""
        source = self.inputs.get(ref.value) if ref.kind == "input" else None
        if source is not None and source.attribute in UV_ATTRIBUTES:
            return self.uv_map(source.attribute).outputs[0]
        return self.vector_math("MULTIPLY_ADD", self.socket(ref), V_FLIP_SCALE, V_FLIP_OFFSET, label="V up")

    def uv_map(self, attribute: str) -> Any:
        return self.once(attribute, "ShaderNodeUVMap", uv_map=UV_LAYERS[attribute])

    def attribute(self, source: GraphInput) -> Any:
        if source.input_class == "view" and source.name in (VIEW_DISTANCE, VIEW_DEPTH, VIEW_TANGENT, SCREEN_POSITION, CAMERA_RIGHT):
            key = f"view {source.name}"
            if key not in self.attributes:
                self.attributes[key] = self._view(source.name)
            return self.attributes[key]
        if source.input_class == "view" and source.name == VIEW_DITHER:
            # The position of the shaded point changes with each render sample in a pixel, and
            # White Noise hashes it: each sample gets a new random number from 0 to 1, so the
            # average coverage is the game's.
            if "dither" not in self.shared:
                noise = self.once("dither", "ShaderNodeTexWhiteNoise", noise_dimensions="3D")
                self.link(self.once("geometry", "ShaderNodeNewGeometry").outputs["Position"], noise.inputs["Vector"])
            return self.shared["dither"].outputs["Value"]
        if source.attribute is None:
            raise KeyError(f"input {source.name!r} has no source in a node group")
        return self.mesh_attribute(source.attribute)

    def _view(self, name: str) -> Any:
        camera = self.once("camera", "ShaderNodeCameraData")
        if name == VIEW_DISTANCE:
            return camera.outputs["View Distance"]
        if name == VIEW_DEPTH:
            return camera.outputs["View Z Depth"]
        if name == VIEW_TANGENT:
            return self._view_tangent()
        if name == CAMERA_RIGHT:
            # The camera's X axis in the world, the frame of the mesh attribute position.
            node = self.node("ShaderNodeVectorTransform", "Camera Right", vector_type="VECTOR", convert_from="CAMERA", convert_to="WORLD")
            node.inputs["Vector"].default_value = (1.0, 0.0, 0.0)
            return node.outputs["Vector"]
        # The game's screen position before its divide by the clip-space w (the depth).
        window = self.once("window", "ShaderNodeTexCoord").outputs["Window"]
        flipped = self.vector_math("MULTIPLY_ADD", window, SCREEN_FLIP_SCALE, SCREEN_FLIP_OFFSET, label="Screen position")
        node = self.node("ShaderNodeVectorMath", "Screen Position Times Depth", operation="SCALE")
        self.link(flipped, node.inputs[0])
        self.link(camera.outputs["View Z Depth"], node.inputs[3])
        return node.outputs[0]

    def mesh_attribute(self, attribute: str) -> Any:
        """A mesh attribute in the game's convention, made one time in the group."""
        if attribute not in self.attributes:
            self.attributes[attribute] = getattr(self, f"_attribute_{attribute}")()
        return self.attributes[attribute]

    def _view_tangent(self) -> Any:
        # Camera - point: Incoming points to the camera and has length 1.
        geometry = self.once("geometry", "ShaderNodeNewGeometry")
        camera = self.once("camera", "ShaderNodeCameraData")
        to_camera = self.node("ShaderNodeVectorMath", "To Camera", operation="SCALE")
        self.link(geometry.outputs["Incoming"], to_camera.inputs[0])
        self.link(camera.outputs["View Distance"], to_camera.inputs[3])
        combine = self.node("ShaderNodeCombineXYZ", "View Vector, tangent frame")
        for index, axis in enumerate(("tangent", "bitangent", "normal")):
            dot = self.node("ShaderNodeVectorMath", operation="DOT_PRODUCT")
            self.link(self.mesh_attribute(axis), dot.inputs[0])
            self.link(to_camera.outputs[0], dot.inputs[1])
            self.link(dot.outputs[1], combine.inputs[index])
        return combine.outputs[0]

    def _attribute_uv(self, attribute: str = "uv") -> Any:
        return self.vector_math("MULTIPLY_ADD", self.uv_map(attribute).outputs[0], V_FLIP_SCALE, V_FLIP_OFFSET, label="V down")

    def _attribute_uv2(self) -> Any:
        return self._attribute_uv("uv2")

    def _attribute_tangent(self) -> Any:
        return self.node("ShaderNodeTangent", direction_type="UV_MAP", uv_map=UV_LAYERS["uv"]).outputs[0]

    def _scaled_by_facing(self, vector: Any, scale: float, offset: float, label: str) -> Any:
        geometry = self.once("geometry", "ShaderNodeNewGeometry")
        node = self.node("ShaderNodeVectorMath", label, operation="SCALE")
        self.link(vector, node.inputs[0])
        self.link(self.math("MULTIPLY_ADD", geometry.outputs["Backfacing"], scale, offset), node.inputs[3])
        return node.outputs[0]

    def _attribute_normal(self) -> Any:
        # Blender turns the normal to the viewer on a back face. The shader does that itself.
        geometry = self.once("geometry", "ShaderNodeNewGeometry")
        return self._scaled_by_facing(geometry.outputs["Normal"], -2.0, 1.0, "Mesh Normal")

    def _attribute_bitangent(self) -> Any:
        # The stored bitangent points along rising V of the game's UV: minus Blender's.
        # A Normal Map node with the colour (0.5, 1, 0.5) gives Blender's, with its sign.
        normal_map = self.node("ShaderNodeNormalMap", space="TANGENT", uv_map=UV_LAYERS["uv"])
        normal_map.inputs["Strength"].default_value = 1.0
        normal_map.inputs["Color"].default_value = (0.5, 1.0, 0.5, 1.0)
        return self._scaled_by_facing(normal_map.outputs[0], 2.0, -1.0, "Bitangent")

    def _attribute_position(self) -> Any:
        geometry = self.once("geometry", "ShaderNodeNewGeometry")
        camera = self.once("camera", "ShaderNodeCameraData")
        node = self.node("ShaderNodeVectorMath", "Position From Camera", operation="SCALE")
        self.link(geometry.outputs["Incoming"], node.inputs[0])
        self.link(self.math("MULTIPLY", camera.outputs["View Distance"], -1.0), node.inputs[3])
        return node.outputs[0]

    def _vertex_color(self) -> Any:
        return self.once("vertex_color", "ShaderNodeVertexColor", layer_name=COLOR_ATTRIBUTE)

    def _attribute_color(self) -> Any:
        # Blender gives the RGB of a byte colour as linear. The shader wants the stored value.
        separate = self.node("ShaderNodeSeparateColor")
        self.link(self._vertex_color().outputs["Color"], separate.inputs[0])
        combine = self.node("ShaderNodeCombineXYZ", "Vertex Colour, stored value")
        for index in range(3):
            linear = separate.outputs[index]
            high = self.math("MULTIPLY_ADD", self.math("POWER", linear, 1.0 / 2.4), 1.055, -0.055)
            mix = self.node("ShaderNodeMix", data_type="FLOAT", clamp_factor=False)
            self.link(self.math("GREATER_THAN", linear, 0.0031308), mix.inputs[0])
            self.link(self.math("MULTIPLY", linear, 12.92), mix.inputs[2])
            self.link(high, mix.inputs[3])
            self.link(mix.outputs[0], combine.inputs[index])
        return combine.outputs[0]

    def _attribute_color_alpha(self) -> Any:
        return self._vertex_color().outputs["Alpha"]

    def _attribute_front_facing(self) -> Any:
        geometry = self.once("geometry", "ShaderNodeNewGeometry")
        return self.math("SUBTRACT", 1.0, geometry.outputs["Backfacing"], label="Front Facing")


#: Interface key -> name of a group with that interface. A new group with the same
#: sockets is a copy of that group with no nodes. In Blender each ``new_socket`` call
#: updates the users of the group in the whole file (about 1 ms in a ship), and a ship
#: has about 4 times more new groups than interfaces. Only names are kept: an undo or
#: a new file frees the groups, and ``_interface_key_of`` checks the group again.
_INTERFACE_SOURCES: dict[tuple, str] = {}


def _interface_key(sockets_in: list[tuple[str, str]], sockets_out: list[tuple[str, str]]) -> tuple:
    return tuple(
        (in_out, socket_name, SOCKET_TYPES[value_type])
        for in_out, sockets in (("INPUT", sockets_in), ("OUTPUT", sockets_out))
        for socket_name, value_type in sockets
    )


def _interface_key_of(tree: Any) -> tuple:
    return tuple(
        (item.in_out, item.name, item.socket_type)
        for in_out in ("INPUT", "OUTPUT")
        for item in _interface(tree, in_out)
    )


def _interface(tree: Any, in_out: str) -> list[Any]:
    return [
        item
        for item in tree.interface.items_tree
        if getattr(item, "item_type", "SOCKET") == "SOCKET" and item.in_out == in_out
    ]
