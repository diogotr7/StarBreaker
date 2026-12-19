"""Shader graph contract v11: the add-on's reader and validator (bpy-free).

A graph file carries one translated shader variant from the exporter to the
add-on. The format is specified in ``docs/shader-graph-contract.md``; the Rust
side is ``crates/starbreaker-shadergraph``. Both sides run the fixtures in
``crates/starbreaker-shadergraph/tests/fixtures/contract_v13`` and must give the
same refusal code for the same defect.

``load_graph`` / ``parse_graph_text`` / ``parse_graph`` return a
``ShaderGraph`` or raise ``GraphError``. ``GraphError.code`` is one of
``ERROR_CODES``. ``unknown_version`` means: use the hand port for this
material.
"""

from __future__ import annotations

import json
import math
from dataclasses import dataclass
from pathlib import Path
from typing import Any

CONTRACT_VERSION = 13

ERROR_CODES = (
    "unknown_version",
    "malformed",
    "duplicate_name",
    "unknown_reference",
    "type_mismatch",
    "bad_arity",
    "material_data_in_region",
)

FLOAT, VECTOR = "float", "vector"
TEXTURE_CLASSES = ("texture", "engine_texture")
#: Classes whose value differs between materials of one variant. A region
#: (a shared node group) cannot read them directly.
MATERIAL_DATA_CLASSES = ("parameter", "packed_field", "palette_entry", "texture")
INPUT_CLASSES = MATERIAL_DATA_CLASSES + ("engine_texture", "mesh_attribute", "view")
ENCODINGS = ("srgb", "linear", "signed")
LIGHTING_TYPES = ("standard", "skin", "eye", "hair", "cloth", "clear_coat", "glass", "unlit", "hair_lobes")
MESH_ATTRIBUTES = {
    "uv": VECTOR, "uv2": VECTOR, "tangent": VECTOR, "bitangent": VECTOR, "normal": VECTOR,
    "position": VECTOR, "color": VECTOR, "color_alpha": FLOAT, "front_facing": FLOAT,
    "position_step_x": VECTOR, "position_step_y": VECTOR, "uv_step_x": VECTOR, "uv_step_y": VECTOR,
    "uv2_step_x": VECTOR, "uv2_step_y": VECTOR, "uv_pixel_x": VECTOR, "uv_pixel_y": VECTOR,
}
PALETTE_PARTS = {"diffuse": VECTOR, "specular": VECTOR, "gloss": FLOAT, "decal": VECTOR, "glass": VECTOR}
SURFACE_OUTPUTS = {
    "albedo": VECTOR, "normal": VECTOR, "smoothness": FLOAT, "reflectance": VECTOR,
    "emission": VECTOR, "alpha": FLOAT, "discard": FLOAT, "cloth": FLOAT,
    "specular_weight": VECTOR, "transmission": VECTOR, "refraction": VECTOR, "transmittance": FLOAT, "coat": FLOAT,
    "hair_tangent": VECTOR, "hair_exponent": FLOAT, "hair_colour": VECTOR,
    "hair_tangent_secondary": VECTOR, "hair_exponent_secondary": FLOAT, "hair_colour_secondary": VECTOR,
}
#: Optional fields of an input that each class must have (all others must be absent).
_CLASS_FIELDS = {
    "parameter": {"type"}, "packed_field": {"type"}, "view": {"type"},
    "palette_entry": {"type", "entry", "part"},
    "texture": {"encoding"}, "engine_texture": {"encoding"},
    "mesh_attribute": {"type", "attribute"},
}


def _fixed(args: str, result: str | dict[str, str]) -> tuple[tuple[str, ...], str | dict[str, str]]:
    return tuple(VECTOR if c == "v" else FLOAT for c in args), result


#: Operation -> (operand types, result type or named results). ``call`` takes
#: both from its region.
OPERATIONS: dict[str, tuple[tuple[str, ...], str | dict[str, str]] | None] = {
    **{name: _fixed("ff", FLOAT) for name in ("add", "sub", "mul", "div", "min", "max", "pow", "lt", "gt", "frem", "log")},
    **{name: _fixed("f", FLOAT) for name in ("sqrt", "abs", "floor", "fract", "sin", "cos", "sign", "exp")},
    **{name: _fixed("fff", FLOAT) for name in ("compare", "madd", "clamp", "mix", "smoothstep")},
    **{name: _fixed("vv", VECTOR) for name in ("vadd", "vsub", "vmul", "vdiv", "vmin", "vmax")},
    **{name: _fixed("v", VECTOR) for name in ("vabs", "vfloor", "vfract", "normalize")},
    **{name: _fixed("vvv", VECTOR) for name in ("vmadd", "vmix")},
    "scale": _fixed("vf", VECTOR),
    "dot": _fixed("vv", FLOAT),
    "combine": _fixed("fff", VECTOR),
    "separate": _fixed("v", {"x": FLOAT, "y": FLOAT, "z": FLOAT}),
    "sample": _fixed("v", {"color": VECTOR, "alpha": FLOAT}),
    "sample_level": _fixed("vf", {"color": VECTOR, "alpha": FLOAT}),
    "call": None,
}
#: The operations that read a texture: ``sample_level`` also gives the detail level (v13).
SAMPLE_OPS = ("sample", "sample_level")


class GraphError(ValueError):
    """A graph file that this add-on refuses. ``code`` is one of ``ERROR_CODES``."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"shader graph refused ({code}): {message}")
        self.code = code


@dataclass(frozen=True)
class Ref:
    """An operand. ``kind``: ``float`` / ``vector`` (``value`` is the constant),
    ``op`` (``value`` is the id, ``output`` selects a named result), ``input``
    or ``socket`` (``value`` is the name)."""

    kind: str
    value: Any
    output: str | None = None


@dataclass(frozen=True)
class GraphInput:
    name: str
    input_class: str
    value_type: str | None = None
    encoding: str | None = None
    attribute: str | None = None
    entry: int | None = None
    part: str | None = None


@dataclass(frozen=True)
class Op:
    id: str
    op: str
    args: tuple[Ref, ...]
    texture: str | None = None
    region: str | None = None
    label: str | None = None


@dataclass(frozen=True)
class Socket:
    name: str
    value_type: str


@dataclass(frozen=True)
class RegionOutput:
    name: str
    value_type: str
    value: Ref


@dataclass(frozen=True)
class Region:
    name: str
    inputs: tuple[Socket, ...]
    ops: tuple[Op, ...]
    outputs: tuple[RegionOutput, ...]


@dataclass(frozen=True)
class ShaderGraph:
    contract_version: int
    spirv_hash: str
    translator_version: str
    family: str
    variant_key: str
    inputs: tuple[GraphInput, ...]
    regions: tuple[Region, ...]
    ops: tuple[Op, ...]
    lighting_type: str
    outputs: dict[str, Ref]


def load_graph(path: Path | str) -> ShaderGraph:
    return parse_graph_text(Path(path).read_text(encoding="utf-8"))


def _no_constant(name: str) -> Any:
    raise ValueError(f"{name} is not JSON")


def parse_graph_text(text: str) -> ShaderGraph:
    try:
        data = json.loads(text, parse_constant=_no_constant)
    except ValueError as error:
        raise GraphError("malformed", str(error)) from error
    return parse_graph(data)


def parse_graph(data: Any) -> ShaderGraph:
    """Validate parsed JSON and build the graph.

    Three steps, in the Rust reader's order, so both give the same code: the
    version (a file of another version has another shape), the shape of the
    whole file, then the rules between the parts in the document's order."""
    version = data.get("contract_version") if isinstance(data, dict) else None
    if not _is_int(version) or not 0 <= version < 2**64:
        raise GraphError("malformed", "contract_version is not a non-negative integer")
    if version != CONTRACT_VERSION:
        raise GraphError("unknown_version", f"contract version {version}, this add-on reads {CONTRACT_VERSION}")
    graph = _shape(data)
    _validate(graph)
    return graph


# -- shape -------------------------------------------------------------------


def _is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _fields(value: Any, what: str, required: tuple[str, ...], optional: tuple[str, ...] = ()) -> dict[str, Any]:
    """The object's fields. A field that is ``null`` is absent, as it is for the Rust reader."""
    if not isinstance(value, dict):
        raise GraphError("malformed", f"{what} is not an object")
    unknown = set(value) - set(required) - set(optional)
    if unknown:
        raise GraphError("malformed", f"{what} has unknown field {sorted(unknown)[0]!r}")
    present = {key: item for key, item in value.items() if item is not None or key in required}
    for key in required:
        if key not in present:
            raise GraphError("malformed", f"{what} has no {key!r}")
    return present


def _list(value: Any, what: str) -> list[Any]:
    if not isinstance(value, list):
        raise GraphError("malformed", f"{what} is not a list")
    return value


def _text(value: Any, what: str) -> str:
    if not isinstance(value, str):
        raise GraphError("malformed", f"{what} is not text")
    return value


def _name(value: Any, what: str) -> str:
    if not _text(value, what):
        raise GraphError("malformed", f"{what} is empty")
    return value


def _enum(value: Any, allowed: Any, what: str) -> str:
    if not isinstance(value, str) or value not in allowed:
        raise GraphError("malformed", f"{what}: unknown value {value!r}")
    return value


def _number(value: Any) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise GraphError("malformed", f"{value!r} is not a number")
    try:
        number = float(value)
    except OverflowError as error:
        raise GraphError("malformed", "number out of range") from error
    if not math.isfinite(number):
        raise GraphError("malformed", "number out of range")
    return number


def _unique(what: str, names: list[str]) -> None:
    seen = set()
    for name in names:
        if name in seen:
            raise GraphError("duplicate_name", f"{what} {name!r} is defined two times")
        seen.add(name)


def _input(value: Any) -> GraphInput:
    raw = _fields(value, "input", ("name", "class"), ("type", "encoding", "attribute", "entry", "part"))
    name = _name(raw["name"], "input name")
    input_class = _enum(raw["class"], INPUT_CLASSES, "class")
    value_type = _enum(raw["type"], (FLOAT, VECTOR), "type") if "type" in raw else None
    encoding = _enum(raw["encoding"], ENCODINGS, "encoding") if "encoding" in raw else None
    attribute = _enum(raw["attribute"], MESH_ATTRIBUTES, "attribute") if "attribute" in raw else None
    part = _enum(raw["part"], PALETTE_PARTS, "part") if "part" in raw else None
    entry = raw.get("entry")
    if entry is not None and not (_is_int(entry) and 0 <= entry < 2**32):
        raise GraphError("malformed", f"input {name!r}: entry is not a non-negative integer")
    if set(raw) - {"name", "class"} != _CLASS_FIELDS[input_class]:
        raise GraphError("malformed", f"input {name!r}: wrong fields for its class")
    return GraphInput(name, input_class, value_type, encoding, attribute, entry, part)


def _socket(value: Any) -> Socket:
    raw = _fields(value, "region input", ("name", "type"))
    return Socket(_name(raw["name"], "region input name"), _enum(raw["type"], (FLOAT, VECTOR), "type"))


def _ref(value: Any) -> Ref:
    if isinstance(value, list):
        if len(value) != 3:
            raise GraphError("malformed", "a vector constant has three numbers")
        return Ref(VECTOR, tuple(_number(item) for item in value))
    if not isinstance(value, dict):
        return Ref(FLOAT, _number(value))
    for kind in ("op", "input", "socket"):
        if kind in value:
            raw = _fields(value, "reference", (kind,), ("output",) if kind == "op" else ())
            output = _text(raw["output"], "output") if "output" in raw else None
            return Ref(kind, _text(raw[kind], "reference"), output)
    raise GraphError("malformed", "a reference has `op`, `input` or `socket`")


def _op(value: Any) -> Op:
    raw = _fields(value, "op", ("id", "op", "args"), ("texture", "region", "label"))
    op = Op(
        _name(raw["id"], "op id"),
        _enum(raw["op"], OPERATIONS, "op"),
        tuple(_ref(arg) for arg in _list(raw["args"], "args")),
        _text(raw["texture"], "texture") if "texture" in raw else None,
        _text(raw["region"], "region") if "region" in raw else None,
        _text(raw["label"], "label") if "label" in raw else None,
    )
    if (op.texture is not None, op.region is not None) != (op.op in SAMPLE_OPS, op.op == "call"):
        raise GraphError("malformed", f"op {op.id!r}: `texture` is for sample and sample_level only and `region` is for call only")
    return op


def _region(value: Any) -> Region:
    raw = _fields(value, "region", ("name", "inputs", "ops", "outputs"))
    name = _name(raw["name"], "region name")
    outputs = []
    for item in _list(raw["outputs"], "region outputs"):
        out = _fields(item, "region output", ("name", "type", "value"))
        outputs.append(RegionOutput(_name(out["name"], "region output name"), _enum(out["type"], (FLOAT, VECTOR), "type"), _ref(out["value"])))
    if not outputs:
        raise GraphError("malformed", f"region {name!r} has no output")
    return Region(
        name,
        tuple(_socket(item) for item in _list(raw["inputs"], "region inputs")),
        tuple(_op(item) for item in _list(raw["ops"], "ops")),
        tuple(outputs),
    )


def _shape(data: Any) -> ShaderGraph:
    top = _fields(data, "graph", ("contract_version", "source", "family", "variant_key", "inputs", "regions", "ops", "outputs"))
    source = _fields(top["source"], "source", ("spirv_hash", "translator_version"))
    raw_outputs = _fields(top["outputs"], "outputs", ("lighting_type",), tuple(SURFACE_OUTPUTS))
    outputs = {name: _ref(raw_outputs[name]) for name in SURFACE_OUTPUTS if name in raw_outputs}
    if not outputs:
        raise GraphError("malformed", "outputs has no surface value")
    return ShaderGraph(
        top["contract_version"],
        _name(source["spirv_hash"], "source.spirv_hash"),
        _name(source["translator_version"], "source.translator_version"),
        _name(top["family"], "family"),
        _name(top["variant_key"], "variant_key"),
        tuple(_input(item) for item in _list(top["inputs"], "inputs")),
        tuple(_region(item) for item in _list(top["regions"], "regions")),
        tuple(_op(item) for item in _list(top["ops"], "ops")),
        _enum(raw_outputs["lighting_type"], LIGHTING_TYPES, "lighting_type"),
        outputs,
    )


# -- rules between the parts ---------------------------------------------------


def _validate(graph: ShaderGraph) -> None:
    _unique("input", [i.name for i in graph.inputs])
    for item in graph.inputs:
        fixed = MESH_ATTRIBUTES.get(item.attribute) or PALETTE_PARTS.get(item.part)
        if fixed and fixed != item.value_type:
            raise GraphError("type_mismatch", f"input {item.name!r}: its type is fixed by the contract")
    inputs = {i.name: i for i in graph.inputs}
    _unique("region", [r.name for r in graph.regions])
    regions: dict[str, Region] = {}
    for region in graph.regions:
        _unique("region input", [s.name for s in region.inputs])
        _unique("region output", [o.name for o in region.outputs])
        body = _Body(f"region '{region.name}'", inputs, regions, {s.name: s.value_type for s in region.inputs})
        body.check_ops(region.ops)
        for output in region.outputs:
            body.expect(output.value_type, output.value, output.name)
        regions[region.name] = region
    body = _Body("graph", inputs, regions, None)
    body.check_ops(graph.ops)
    for name, ref in graph.outputs.items():
        body.expect(SURFACE_OUTPUTS[name], ref, name)
    # The reads of the picture behind are a part of the lit forward pass only.
    if "refraction" in graph.outputs and graph.lighting_type != "glass":
        raise GraphError("malformed", "outputs: `refraction` is for lighting type `glass` only")


class _Body:
    """One list of operations (a region, or the top level) while it is checked."""

    def __init__(self, place: str, inputs: dict[str, GraphInput], regions: dict[str, Region], sockets: dict[str, str] | None) -> None:
        self.place, self.inputs, self.sockets = place, inputs, sockets
        #: The regions before this body. A region can call only these, so there is no recursion.
        self.regions = dict(regions)
        #: Results of the operations before the one that is checked. A reference can name only these.
        self.results: dict[str, str | dict[str, str]] = {}

    def fail(self, code: str, user: str, message: str) -> GraphError:
        return GraphError(code, f"{self.place} {user!r}: {message}")

    def check_ops(self, ops: tuple[Op, ...]) -> None:
        for op in ops:
            results = self.check(op)
            if op.id in self.results:
                raise self.fail("duplicate_name", op.id, "this id is used two times")
            self.results[op.id] = results

    def check(self, op: Op) -> str | dict[str, str]:
        if op.texture is not None:
            found = self.inputs.get(op.texture)
            if found is None:
                raise self.fail("unknown_reference", op.id, f"no input {op.texture!r}")
            if self.sockets is not None and found.input_class in MATERIAL_DATA_CLASSES:
                raise self.fail("material_data_in_region", op.id, f"a region cannot read {op.texture!r}")
            if found.input_class not in TEXTURE_CLASSES:
                raise self.fail("type_mismatch", op.id, f"input {op.texture!r} is not a texture")
        if op.region is not None:
            region = self.regions.get(op.region)
            if region is None:
                raise self.fail("unknown_reference", op.id, f"no earlier region {op.region!r}")
            wanted = tuple(s.value_type for s in region.inputs)
            results: str | dict[str, str] = {o.name: o.value_type for o in region.outputs}
        else:
            wanted, results = OPERATIONS[op.op]
        if len(wanted) != len(op.args):
            raise self.fail("bad_arity", op.id, f"{len(wanted)} operands, not {len(op.args)}")
        for want, arg in zip(wanted, op.args):
            self.expect(want, arg, op.id)
        return results

    def expect(self, want: str, ref: Ref, user: str) -> None:
        """A float can go where a vector is wanted (all three components). Not the reverse."""
        got = self.type_of(ref, user)  # always: a reference must resolve, also where a vector is wanted
        if want == FLOAT and got == VECTOR:
            raise self.fail("type_mismatch", user, "a vector where a float is wanted")

    def type_of(self, ref: Ref, user: str) -> str:
        if ref.kind in (FLOAT, VECTOR):
            return ref.kind
        if ref.kind == "input":
            found = self.inputs.get(ref.value)
            if found is None:
                raise self.fail("unknown_reference", user, f"no input {ref.value!r}")
            if self.sockets is not None and found.input_class in MATERIAL_DATA_CLASSES:
                raise self.fail("material_data_in_region", user, f"a region cannot read {ref.value!r}")
            if found.value_type is None:
                raise self.fail("type_mismatch", user, f"texture {ref.value!r} is not a value")
            return found.value_type
        if ref.kind == "socket":
            if self.sockets is None or ref.value not in self.sockets:
                raise self.fail("unknown_reference", user, f"no region input {ref.value!r}")
            return self.sockets[ref.value]
        results = self.results.get(ref.value)
        if results is None:
            raise self.fail("unknown_reference", user, f"no earlier op {ref.value!r}")
        found = results.get(ref.output) if isinstance(results, dict) else (results if ref.output is None else None)
        if found is None:
            raise self.fail("unknown_reference", user, f"op {ref.value!r} has no output {ref.output!r}")
        return found
