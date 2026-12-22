"""From a shader graph to the plan of its node groups (bpy-free).

``runtime/shader_graph.py`` reads a graph file. This module decides what the
add-on makes from it; ``importer/graph_emit.py`` makes the nodes.

**Stages.** A Blender node group has no image input, so the Image Texture node
of a material texture is in the tree of the material (see ``sample`` in
``docs/shader-graph-contract.md``). ``plan_graph`` therefore cuts the top-level
operations into stages: stage ``n`` holds the operations that need the result
of ``n`` chained material texture reads. Each stage is one shared node group.
An operation goes into the latest stage that all its users permit, so that few
values cross from one group to the next.

**Binding.** ``material_binding`` reads the values of one material from its
record in ``*.materials.json``; ``check_binding`` refuses a material that has
no value for an input. ``TranslationRefused.reason`` goes into the import
report, and the hand port builds that material.

The record fields are in ``docs/shader-graph-contract.md``, section "The
add-on's emitter", and the exporter's side is in
``docs/decomposed-export-contract.md``, section "Shader Graphs".
``SIDECAR_FIELD``, ``GRAPH_DIR``, ``material_binding``,
``PALETTE_ENTRY_CHANNELS``, ``PALETTE_ENTRY_DECALS`` and ``palette_output``
are the only places that know the shape.
"""

from __future__ import annotations

from dataclasses import dataclass
from collections.abc import Iterable
from typing import Any

from .shader_graph import FLOAT, MATERIAL_DATA_CLASSES, OPERATIONS, SAMPLE_OPS, VECTOR, GraphInput, Op, Ref, ShaderGraph

#: Field of a submaterial record that connects the material to its graph.
SIDECAR_FIELD = "shader_graph"
#: Value of a ``textures`` entry in place of a path: the image that the game draws on
#: the object's screen at run time. The importer uses the object's UI image.
RENDER_TO_TEXTURE = "$RenderToTexture"
#: Field of a ``shader_graph`` record: the same record for the material with no parallax.
WITHOUT_PARALLAX_FIELD = "without_parallax"
#: Directory of the graph files, relative to the export root.
GRAPH_DIR = "Data/ShaderGraphs"
#: Lighting types that have an ``SB To Principled`` group.
SUPPORTED_LIGHTING_TYPES = ("standard", "skin", "eye", "hair", "cloth", "clear_coat", "glass", "unlit", "hair_lobes")
#: Surface values that a lighting type cannot work without. The others have a
#: neutral value: no emission, opaque, not discarded.
REQUIRED_OUTPUTS = {
    **{lighting_type: ("albedo", "normal", "smoothness", "reflectance") for lighting_type in ("standard", "skin", "eye", "hair", "cloth", "clear_coat")},
    "glass": ("albedo", "normal", "smoothness", "reflectance", "specular_weight", "transmission"),
    "unlit": ("emission",),
    "hair_lobes": (
        "albedo", "normal", "transmission",
        "hair_tangent", "hair_exponent", "hair_colour",
        "hair_tangent_secondary", "hair_exponent_secondary", "hair_colour_secondary",
    ),
}
#: Lighting types that are not a compiled translation of the game's shader: the
#: material says so (``PROP_TRANSLATED_CLASS``). ``hair_lobes``: the two-lobe graph
#: of the old ``Hair`` family (Reflection Hair BSDF lobes in place of Kajiya-Kay).
COMPAT_LIGHTING_TYPES = {
    "hair_lobes": "compatibility: old Hair two-lobe, Blender hair lobes for Kajiya-Kay",
}
#: The label of the ``SB To Principled`` node of such a material (Blender keeps 63 characters of a label).
COMPAT_NODE_LABEL = "Compatibility graph, not a translation"
#: Palette buffer entry -> channel of the add-on's palette group.
PALETTE_ENTRY_CHANNELS = {1: "primary", 2: "secondary", 3: "tertiary"}
#: Palette buffer entry -> the stencil channel of its decal colour (part ``decal``).
PALETTE_ENTRY_DECALS = {1: "red", 2: "green", 3: "blue"}
#: Palette part -> output of the palette group, after the channel name. Not ``decal`` or ``glass``.
_PALETTE_OUTPUT_SUFFIX = {"diffuse": "", "specular": " SpecColor", "gloss": " Glossiness"}
#: The output of the palette group for part ``glass``: one glass colour per palette.
PALETTE_GLASS_OUTPUT = "Glass Color"
#: The key of ``palette_parts`` for the parts of the palette as a whole (``glass``).
PALETTE_WHOLE = "palette"
UV_ATTRIBUTES = ("uv", "uv2")
#: The ``view`` inputs with a defined source: the distance from the camera to
#: the shaded point (a float, in metres), the depth of the point along the
#: camera axis (a float, in metres), the vector from the point to the camera in
#: the tangent frame (a vector: dot products with the tangent, the bitangent and
#: the normal), the place in the image before the divide by the depth (a
#: vector: after the divide 0..1 from the left edge, 0..1 from the top edge; 0),
#: a random number from 0 to 1 for each render sample (a float: the value of
#: a dither texture of the game), the camera's right and backward directions
#: in the world (unit vectors in the frame of the mesh attribute ``position``),
#: the game's ``g_Time.x`` (a float, seconds from the scene's first frame), and
#: the season at the camera (a float, 0..1: a setting of the scene), and the
#: exposure state of the frame (floats: the adapted luminance, linear, and the mean
#: log2 luminance; settings of the scene from the exposure metering, WOR-1547).
VIEW_DISTANCE = "view_distance"
VIEW_DEPTH = "view_depth"
VIEW_TANGENT = "view_tangent"
SCREEN_POSITION = "screen_position"
VIEW_DITHER = "view_dither"
CAMERA_RIGHT = "camera_right"
CAMERA_FRONT = "CB_PER_VIEW_COMMON.g_CameraFront"
VIEW_TIME = "time"
VIEW_TIME_BUFFER = "CB_PER_VIEW_COMMON.g_Time"
VIEW_SEASON = "season"
VIEW_ADAPTED_LUMINANCE = "adapted_luminance"
VIEW_MEAN_LOG_LUMINANCE = "mean_log_luminance"
VIEW_INPUTS = {
    VIEW_DISTANCE: FLOAT, VIEW_DEPTH: FLOAT, VIEW_TANGENT: VECTOR, SCREEN_POSITION: VECTOR, VIEW_DITHER: FLOAT,
    CAMERA_RIGHT: VECTOR, CAMERA_FRONT: VECTOR, VIEW_TIME: FLOAT, VIEW_TIME_BUFFER: VECTOR,
    VIEW_SEASON: FLOAT, VIEW_ADAPTED_LUMINANCE: FLOAT, VIEW_MEAN_LOG_LUMINANCE: FLOAT,
}

#: The ``mesh_attribute`` inputs that ``graph_emit`` makes (``_attribute_<name>``).
MESH_ATTRIBUTE_SOURCES = frozenset((
    "uv", "uv2", "tangent", "bitangent", "normal", "position", "color", "color_alpha", "front_facing",
    "position_step_x", "position_step_y", "uv_step_x", "uv_step_y", "uv2_step_x", "uv2_step_y",
    "uv_pixel_x", "uv_pixel_y",
))


class TranslationRefused(Exception):
    """This material cannot use its translated graph. ``reason`` is for the import report."""

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


# -- binding -------------------------------------------------------------------


@dataclass(frozen=True)
class MaterialBinding:
    """The values of one material for the inputs of its graph."""

    variant_key: str
    values: dict[str, Any]
    textures: dict[str, str]


def graph_relative_path(variant_key: str) -> str:
    return f"{GRAPH_DIR}/{variant_key}.json"


def material_binding(raw: Any, parallax: bool = True) -> MaterialBinding | None:
    """The binding in a submaterial record, or ``None`` when the record has no graph.

    With ``parallax`` false, a record that has a ``without_parallax`` record gives
    the binding of that one: the graph with a parallax depth of 0."""
    data = raw.get(SIDECAR_FIELD) if isinstance(raw, dict) else None
    if data is None:
        return None
    if not parallax and isinstance(data, dict) and WITHOUT_PARALLAX_FIELD in data:
        data = data[WITHOUT_PARALLAX_FIELD]
    key = data.get("variant_key") if isinstance(data, dict) else None
    values, textures = (data.get("values", {}), data.get("textures", {})) if isinstance(data, dict) else (None, None)
    if not isinstance(key, str) or not key or not isinstance(values, dict) or not isinstance(textures, dict):
        raise TranslationRefused(f"the `{SIDECAR_FIELD}` field of the material record is malformed")
    if "/" in key or "\\" in key or key.startswith("."):
        raise TranslationRefused("the variant key is not a file name")
    return MaterialBinding(key, values, textures)


def _is_number(value: Any) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def palette_output(entry: int, part: str) -> str:
    """The output of the add-on's palette group that gives ``part`` of palette entry ``entry``."""
    if part == "decal":
        return f"Decal {PALETTE_ENTRY_DECALS[entry].title()}"
    if part == "glass":
        return PALETTE_GLASS_OUTPUT
    return PALETTE_ENTRY_CHANNELS[entry].title() + _PALETTE_OUTPUT_SUFFIX[part]


def _check_time_components(ops: tuple[Op, ...], outputs: Iterable[Ref]) -> None:
    """The raw buffer can supply seconds through Separate X only."""
    splits = {
        op.id for op in ops
        if op.op == "separate" and op.args[0].kind == "input" and op.args[0].value == VIEW_TIME_BUFFER
    }
    refs = [arg for op in ops if op.id not in splits for arg in op.args]
    refs.extend(outputs)
    for ref in refs:
        if (ref.kind == "input" and ref.value == VIEW_TIME_BUFFER
                or ref.kind == "op" and ref.value in splits and ref.output != "x"):
            raise TranslationRefused(f"view input `{VIEW_TIME_BUFFER}` supports only g_Time.x")


def check_binding(graph: ShaderGraph, binding: MaterialBinding, palette_parts: dict[str, set[str]] | None) -> None:
    """Refuse the material when an input of the graph has no value.

    ``palette_parts``: for each channel of the material's palette, the parts
    (``diffuse``, ``specular``, ``gloss``, ``decal``) that the package has a
    value for. ``PALETTE_WHOLE`` holds the parts of the palette as a whole:
    ``glass`` when the palette record has a glass colour. ``decal`` of a channel is the decal colour of the entry's
    stencil channel (``PALETTE_ENTRY_DECALS``). ``None``: the material has no
    palette."""
    if graph.variant_key != binding.variant_key:
        raise TranslationRefused(f"the graph file is for variant {graph.variant_key!r}, not {binding.variant_key!r}")
    if graph.lighting_type not in SUPPORTED_LIGHTING_TYPES:
        raise TranslationRefused(f"lighting type `{graph.lighting_type}` has no SB To Principled group")
    for name in REQUIRED_OUTPUTS[graph.lighting_type]:
        if name not in graph.outputs:
            raise TranslationRefused(f"lighting type `{graph.lighting_type}` needs the output `{name}`")
    for item in graph.inputs:
        if item.input_class == "view" and VIEW_INPUTS.get(item.name) != item.value_type:
            raise TranslationRefused(f"view input `{item.name}` has no source in the add-on")
        if item.input_class == "view" and item.name == VIEW_TIME_BUFFER:
            _check_time_components(graph.ops, graph.outputs.values())
            for region in graph.regions:
                _check_time_components(region.ops, (output.value for output in region.outputs))
        if item.input_class == "mesh_attribute" and item.attribute not in MESH_ATTRIBUTE_SOURCES:
            raise TranslationRefused(f"mesh attribute `{item.attribute}` has no source in the add-on")
        if item.input_class in ("parameter", "packed_field"):
            value = binding.values.get(item.name)
            if item.value_type == FLOAT and _is_number(value):
                continue
            if item.value_type == VECTOR and isinstance(value, list) and len(value) == 3 and all(map(_is_number, value)):
                continue
            raise TranslationRefused(f"input `{item.name}` has no {item.value_type} value in the material record")
        if item.input_class in ("texture", "engine_texture"):
            if not isinstance(binding.textures.get(item.name), str) or not binding.textures[item.name]:
                raise TranslationRefused(f"texture `{item.name}` has no file in the material record")
        if item.input_class == "palette_entry" and item.part == "glass":
            if palette_parts is None:
                raise TranslationRefused("the shader reads the palette and the material has no palette")
            if "glass" not in palette_parts.get(PALETTE_WHOLE, ()):
                raise TranslationRefused("the palette has no glass colour: the package needs a new export")
        elif item.input_class == "palette_entry":
            channel = PALETTE_ENTRY_CHANNELS.get(item.entry)
            if channel is None:
                raise TranslationRefused(f"palette entry {item.entry} has no channel in the add-on's palette group")
            if palette_parts is None:
                raise TranslationRefused("the shader reads the palette and the material has no palette")
            if item.part not in palette_parts.get(channel, ()):
                part = f"decal {PALETTE_ENTRY_DECALS[item.entry]} colour" if item.part == "decal" else f"{channel} {item.part}"
                raise TranslationRefused(f"the palette has no {part}: the package needs a new export")


# -- plan ----------------------------------------------------------------------


@dataclass(frozen=True)
class Source:
    """Where the tree of the material gets a value.

    ``kind``: ``const`` (``value``), ``data`` (``value``: the name of a
    parameter, packed field or palette entry input), ``sample`` (``value``:
    the id of a material texture read, ``index``: 0 colour, 1 alpha),
    ``stage`` (``value``: the stage, ``index``: its output) or ``attribute``
    (``value``: ``uv`` or ``uv2``, in Blender's convention)."""

    kind: str
    value: Any = None
    index: int = 0


@dataclass(frozen=True)
class StageSocket:
    """One input or output of a stage group.

    ``key``: ``("data", input)``, ``("sample", op id, output)``,
    ``("op", op id, output)``, ``("input", mesh attribute input)``,
    ``("uv", op id)`` (the coordinate of a material texture read, in Blender's
    convention) or ``("level", op id)`` (the footprint level of a
    ``sample_level`` read)."""

    name: str
    value_type: str
    key: tuple
    source: Source | None = None


@dataclass(frozen=True)
class Stage:
    ops: tuple[Op, ...]
    inputs: tuple[StageSocket, ...]
    outputs: tuple[StageSocket, ...]


@dataclass(frozen=True)
class MaterialSample:
    """An Image Texture node in the tree of the material, or for a ``sample_level``
    the mip group of its image (``importer/graph_emit_mip.py``) with its ``level``."""

    op: Op
    encoding: str
    uv: Source
    level: Source | None = None


@dataclass(frozen=True)
class GraphPlan:
    graph: ShaderGraph
    stages: tuple[Stage, ...]
    samples: tuple[MaterialSample, ...]
    outputs: dict[str, Source]


def plan_graph(graph: ShaderGraph) -> GraphPlan:
    inputs = {item.name: item for item in graph.inputs}
    ops = {op.id: op for op in graph.ops}
    regions = {region.name: region for region in graph.regions}

    def is_material_sample(op: Op) -> bool:
        return op.op in SAMPLE_OPS and inputs[op.texture].input_class == "texture"

    def is_signed(op: Op) -> bool:
        return inputs[op.texture].encoding == "signed"

    def key_type(key: tuple) -> str:
        if key[0] in ("data", "input"):
            return inputs[key[1]].value_type
        if key[0] == "uv":
            return VECTOR
        if key[0] == "level":
            return FLOAT
        if key[0] == "sample":
            return VECTOR if key[2] == "color" else FLOAT
        op = ops[key[1]]
        if op.op == "call":
            return next(o.value_type for o in regions[op.region].outputs if o.name == key[2])
        result = OPERATIONS[op.op][1]
        return result[key[2]] if isinstance(result, dict) else result

    def key_name(key: tuple) -> str:
        if key[0] in ("data", "input"):
            return key[1]
        op = ops[key[1]]
        base = op.label or (op.texture if op.op in SAMPLE_OPS else op.id)
        if key[0] in ("uv", "level"):
            return f"{base} {'UV' if key[0] == 'uv' else 'Level'}"
        return f"{base} {key[2].title()}" if key[2] else base

    # Operations that a surface output needs.
    live: set[str] = set()
    todo = [ref.value for ref in graph.outputs.values() if ref.kind == "op"]
    while todo:
        op_id = todo.pop()
        if op_id not in live:
            live.add(op_id)
            todo.extend(arg.value for arg in ops[op_id].args if arg.kind == "op")
    live_ops = [op for op in graph.ops if op.id in live]

    # The first stage that each operation can be in. For a material texture
    # read: the stage that makes its coordinate; its result is one stage later.
    early: dict[str, int] = {}
    users: dict[str, list[Op]] = {op.id: [] for op in live_ops}
    for op in live_ops:
        level = 0
        for arg in op.args:
            if arg.kind == "op":
                level = max(level, early[arg.value] + (1 if is_material_sample(ops[arg.value]) else 0))
                users[arg.value].append(op)
        early[op.id] = level
    # The latest stage that all users permit.
    stage_of: dict[str, int] = {}
    for op in reversed(live_ops):
        wanted = [stage_of[user.id] for user in users[op.id]]
        stage_of[op.id] = early[op.id] if is_material_sample(op) or not wanted else min(wanted)

    stage_ops: dict[int, list[Op]] = {}
    stage_inputs: dict[int, dict[tuple, Any]] = {}  # key -> pending source
    stage_outputs: dict[int, list[tuple]] = {}

    def export(stage: int, key: tuple) -> tuple:
        keys = stage_outputs.setdefault(stage, [])
        if key not in keys:
            keys.append(key)
        return ("stage", stage, key)

    def need(stage: int, key: tuple, pending: Any) -> None:
        stage_inputs.setdefault(stage, {}).setdefault(key, pending)

    def passed_through(stage: int, key: tuple, pending: Any) -> tuple:
        """A value that a stage only hands on (after the decode or the V flip)."""
        need(stage, key, pending)
        return export(stage, key)

    def tree_source(ref: Ref) -> Any:
        """The pending source of a reference for a user in the tree of the material."""
        if ref.kind in (FLOAT, VECTOR):
            return ("const", ref.value)
        if ref.kind == "input":
            if inputs[ref.value].input_class in MATERIAL_DATA_CLASSES:
                return ("data", ref.value)
            return export(0, ("input", ref.value))
        op = ops[ref.value]
        if not is_material_sample(op):
            return export(stage_of[op.id], ("op", op.id, ref.output))
        key = ("sample", op.id, ref.output)
        if is_signed(op) and ref.output == "color":  # the decode is a node: it is in a group
            return passed_through(early[op.id] + 1, key, key)
        return key

    def uv_source(op: Op, index: int = 0) -> Any:
        """The pending source of operand ``index`` of a material texture read: 0 the
        coordinate (``uv``), 1 the level of a ``sample_level`` (``level``)."""
        ref = op.args[index]
        if index == 0 and ref.kind == "input" and inputs[ref.value].attribute in UV_ATTRIBUTES:
            return ("attribute", inputs[ref.value].attribute)
        if index == 1 and ref.kind in (FLOAT, VECTOR):
            return ("const", ref.value)
        stage = early[op.id]
        if ref.kind == "op":
            source = ops[ref.value]
            if is_material_sample(source):
                need(stage, ("sample", source.id, ref.output), ("sample", source.id, ref.output))
            elif stage_of[source.id] != stage:
                need(stage, ("op", source.id, ref.output), export(stage_of[source.id], ("op", source.id, ref.output)))
        elif ref.kind == "input" and inputs[ref.value].input_class in MATERIAL_DATA_CLASSES:
            need(stage, ("data", ref.value), ("data", ref.value))
        return export(stage, ("uv" if index == 0 else "level", op.id))

    samples: list[tuple[Op, Any, Any]] = []
    for op in live_ops:
        if is_material_sample(op):
            samples.append((op, uv_source(op), uv_source(op, 1) if op.op == "sample_level" else None))
            continue
        stage = stage_of[op.id]
        stage_ops.setdefault(stage, []).append(op)
        for arg in op.args:
            if arg.kind == "input" and inputs[arg.value].input_class in MATERIAL_DATA_CLASSES:
                need(stage, ("data", arg.value), ("data", arg.value))
            elif arg.kind == "op":
                source = ops[arg.value]
                if is_material_sample(source):
                    need(stage, ("sample", source.id, arg.output), ("sample", source.id, arg.output))
                elif stage_of[source.id] != stage:
                    key = ("op", source.id, arg.output)
                    need(stage, key, export(stage_of[source.id], key))
    outputs = {name: tree_source(ref) for name, ref in graph.outputs.items()}

    # Stages with no content are not made.
    used = sorted(set(stage_ops) | set(stage_outputs))
    number = {stage: index for index, stage in enumerate(used)}

    def resolve(pending: Any) -> Source:
        if pending[0] == "stage":
            return Source("stage", number[pending[1]], stage_outputs[pending[1]].index(pending[2]))
        if pending[0] == "sample":
            return Source("sample", pending[1], 0 if pending[2] == "color" else 1)
        return Source(pending[0], pending[1])

    input_order = {item.name: index for index, item in enumerate(graph.inputs)}
    stages = []
    for stage in used:
        wanted = stage_inputs.get(stage, {})
        # Material data first, in the order of the graph: these are the sockets a user sees.
        keys = sorted((k for k in wanted if k[0] == "data"), key=lambda k: input_order[k[1]])
        keys += [k for k in wanted if k[0] != "data"]
        stages.append(
            Stage(
                tuple(stage_ops.get(stage, ())),
                tuple(StageSocket(key_name(k), key_type(k), k, resolve(wanted[k])) for k in keys),
                tuple(StageSocket(key_name(k), key_type(k), k) for k in stage_outputs.get(stage, ())),
            )
        )
    return GraphPlan(
        graph,
        tuple(stages),
        tuple(
            MaterialSample(op, inputs[op.texture].encoding, resolve(uv), None if level is None else resolve(level))
            for op, uv, level in samples
        ),
        {name: resolve(pending) for name, pending in outputs.items()},
    )


def data_input(graph: ShaderGraph, name: str) -> GraphInput:
    return next(item for item in graph.inputs if item.name == name)
