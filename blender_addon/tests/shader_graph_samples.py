"""Test helper: synthetic shader graphs (contract v3) as plain data. No game data.

The stub tests and the Blender test use the same graphs. Each function gives
the JSON object of a graph file; ``document`` fills the fixed fields.
"""

from __future__ import annotations

from typing import Any

#: The surface values that the ``standard`` lighting type needs, as constants.
NEUTRAL = {"albedo": [0.5, 0.5, 0.5], "normal": [0.0, 0.0, 1.0], "smoothness": 0.5, "reflectance": [0.04, 0.04, 0.04]}
UV = {"name": "UV", "class": "mesh_attribute", "type": "vector", "attribute": "uv"}


def document(key: str, inputs: list, ops: list, outputs: dict, regions: list | None = None) -> dict[str, Any]:
    return {
        "contract_version": 13,
        "source": {"spirv_hash": "synthetic-0000", "translator_version": "synthetic"},
        "family": "Synthetic",
        "variant_key": key,
        "inputs": inputs,
        "regions": regions or [],
        "ops": ops,
        "outputs": {"lighting_type": "standard", **NEUTRAL, **outputs},
    }


def parameter(name: str, value_type: str = "float") -> dict[str, str]:
    return {"name": name, "class": "parameter", "type": value_type}


def texture(name: str, encoding: str = "linear", input_class: str = "texture") -> dict[str, str]:
    return {"name": name, "class": input_class, "encoding": encoding}


#: Operation -> its operand types (``f`` float, ``v`` vector). Not ``sample`` and ``call``.
OPERANDS = {
    **{op: "ff" for op in ("add", "sub", "mul", "div", "min", "max", "pow", "lt", "gt", "frem", "log")},
    **{op: "f" for op in ("sqrt", "abs", "floor", "fract", "sin", "cos", "sign", "exp")},
    **{op: "fff" for op in ("compare", "madd", "clamp", "mix", "smoothstep")},
    **{op: "vv" for op in ("vadd", "vsub", "vmul", "vdiv", "vmin", "vmax", "dot")},
    **{op: "v" for op in ("vabs", "vfloor", "vfract", "normalize", "separate")},
    **{op: "vvv" for op in ("vmadd", "vmix")},
    "scale": "vf",
    "combine": "fff",
}
#: Values for the operands: none is 0, and no two are equal, so a wrong operand order shows.
OP_VALUES = {"A": 0.7, "B": 0.3, "C": 1.6, "VA": [0.9, -0.4, 1.7], "VB": [0.25, 0.6, -1.3], "VC": [0.35, 1.2, 0.8]}


def one_op(op: str) -> dict[str, Any]:
    """A graph whose albedo is the result of one operation on parameters."""
    kinds = OPERANDS[op]
    names = [("V" if kind == "v" else "") + "ABC"[index] for index, kind in enumerate(kinds)]
    inputs = [parameter(name, "vector" if name.startswith("V") else "float") for name in names]
    ops = [{"id": "result", "op": op, "args": [{"input": name} for name in names]}]
    if op == "separate":  # y, z, x: a wrong output order shows
        ops.append({"id": "again", "op": "combine", "args": [{"op": "result", "output": o} for o in "yzx"]})
        return document(f"op-{op}", inputs, ops, {"albedo": {"op": "again"}})
    return document(f"op-{op}", inputs, ops, {"albedo": {"op": "result"}})


def some_axes() -> dict[str, Any]:
    """Separations of which not each component is read: one, two and a constant vector."""
    inputs = [parameter("VA", "vector"), parameter("VB", "vector")]
    ops = [
        {"id": "one", "op": "separate", "args": [{"input": "VA"}], "label": "The one"},
        {"id": "two", "op": "separate", "args": [{"input": "VB"}]},
        {"id": "fixed", "op": "separate", "args": [[0.25, 0.5, 0.75]]},
        {"id": "twice", "op": "mul", "args": [{"op": "one", "output": "y"}, {"op": "one", "output": "y"}]},
        {"id": "sum", "op": "madd", "args": [{"op": "two", "output": "x"}, {"op": "two", "output": "z"}, {"op": "fixed", "output": "z"}]},
        {"id": "all", "op": "combine", "args": [{"op": "one", "output": "y"}, {"op": "twice"}, {"op": "sum"}]},
    ]
    return document("some-axes", inputs, ops, {"albedo": {"op": "all"}})


def constants() -> dict[str, Any]:
    """Constants where an operand, a region output and a texture coordinate are wanted."""
    region = {
        "name": "Fixed",
        "inputs": [{"name": "X", "type": "vector"}],
        "ops": [{"id": "s", "op": "sample", "args": [[0.25, 0.75, 0.0]], "texture": "Table"}],
        "outputs": [
            {"name": "Seven", "type": "float", "value": 0.7},
            {"name": "Vector", "type": "vector", "value": [0.1, 0.2, 0.3]},
            {"name": "Same", "type": "vector", "value": {"socket": "X"}},
            {"name": "Table", "type": "vector", "value": {"op": "s", "output": "color"}},
        ],
    }
    ops = [
        {"id": "widened", "op": "vadd", "args": [0.25, [0.1, 0.2, 0.3]]},
        {"id": "fixed", "op": "call", "args": [{"op": "widened"}], "region": "Fixed"},
        {"id": "read", "op": "sample", "args": [[0.75, 0.25, 0.0]], "texture": "Map"},
        {"id": "sum", "op": "vadd", "args": [{"op": "fixed", "output": "Same"}, {"op": "fixed", "output": "Vector"}]},
    ]
    outputs = {
        "albedo": {"op": "sum"},
        "smoothness": {"op": "fixed", "output": "Seven"},
        "reflectance": {"op": "fixed", "output": "Table"},
        "emission": {"op": "read", "output": "color"},
        "alpha": {"op": "read", "output": "alpha"},
    }
    return document("constants", [texture("Map"), texture("Table", input_class="engine_texture")], ops, outputs, [region])


def attributes() -> dict[str, Any]:
    """Each mesh attribute goes to a surface value."""
    names = ("uv", "uv2", "tangent", "bitangent", "normal", "position", "color")
    inputs = [{"name": name, "class": "mesh_attribute", "type": "vector", "attribute": name} for name in names]
    inputs += [{"name": name, "class": "mesh_attribute", "type": "float", "attribute": name} for name in ("color_alpha", "front_facing")]
    ops = [
        {"id": "uvs", "op": "vmadd", "args": [{"input": "uv2"}, 0.5, {"input": "uv"}]},
        {"id": "frame", "op": "vmadd", "args": [{"input": "bitangent"}, 0.5, {"input": "tangent"}]},
        {"id": "place", "op": "vadd", "args": [{"input": "position"}, {"input": "color"}]},
        {"id": "mask", "op": "madd", "args": [{"input": "front_facing"}, 0.5, {"input": "color_alpha"}]},
    ]
    outputs = {"albedo": {"op": "uvs"}, "reflectance": {"op": "frame"}, "emission": {"op": "place"}, "normal": {"input": "normal"}, "smoothness": {"op": "mask"}}
    return document("attributes", inputs, ops, outputs)


def view_distance() -> dict[str, Any]:
    """The distance from the camera (the ``view`` input ``view_distance``), in a region and at the top level."""
    region = {
        "name": "Fade",
        "inputs": [{"name": "Scale", "type": "float"}],
        "ops": [{"id": "far", "op": "mul", "args": [{"input": "view_distance"}, {"socket": "Scale"}]}],
        "outputs": [{"name": "Far", "type": "float", "value": {"op": "far"}}],
    }
    ops = [
        {"id": "fade", "op": "call", "args": [{"input": "Fade"}], "region": "Fade"},
        {"id": "near", "op": "sub", "args": [{"input": "view_distance"}, 1.0]},
    ]
    inputs = [parameter("Fade"), {"name": "view_distance", "class": "view", "type": "float"}]
    return document("view-distance", inputs, ops, {"smoothness": {"op": "fade", "output": "Far"}, "alpha": {"op": "near"}}, [region])


def view_depth() -> dict[str, Any]:
    """The depth of the point along the camera axis (the ``view`` input ``view_depth``)."""
    inputs = [{"name": "view_depth", "class": "view", "type": "float"}]
    ops = [{"id": "far", "op": "mul", "args": [{"input": "view_depth"}, 0.25]}]
    return document("view-depth", inputs, ops, {"smoothness": {"op": "far"}, "alpha": {"input": "view_depth"}})


def view_tangent() -> dict[str, Any]:
    """The vector to the camera in the tangent frame (the ``view`` input ``view_tangent``) as the albedo."""
    inputs = [{"name": "view_tangent", "class": "view", "type": "vector"}]
    ops = [{"id": "axes", "op": "separate", "args": [{"input": "view_tangent"}]}]
    return document("view-tangent", inputs, ops, {"albedo": {"input": "view_tangent"}, "alpha": {"op": "axes", "output": "z"}})


def screen_position() -> dict[str, Any]:
    """The place in the image (the ``view`` input ``screen_position``) as the albedo and the emission."""
    inputs = [{"name": "screen_position", "class": "view", "type": "vector"}]
    ops = [{"id": "x", "op": "separate", "args": [{"input": "screen_position"}]}]
    return document("screen-position", inputs, ops, {"albedo": {"input": "screen_position"}, "alpha": {"op": "x", "output": "y"}})


def camera_right() -> dict[str, Any]:
    """The camera's right direction in the world (the ``view`` input ``camera_right``) as the albedo."""
    inputs = [{"name": "camera_right", "class": "view", "type": "vector"}]
    ops = [{"id": "axes", "op": "separate", "args": [{"input": "camera_right"}]}]
    return document("camera-right", inputs, ops, {"albedo": {"input": "camera_right"}, "alpha": {"op": "axes", "output": "z"}})


def unlit(outputs: dict[str, Any] | None = None) -> dict[str, Any]:
    """A graph of the ``unlit`` lighting type: only the outputs that it has."""
    doc = document("unlit", [], [], {})
    doc["outputs"] = {"lighting_type": "unlit", **(outputs if outputs is not None else {"emission": [0.2, 0.4, 0.6], "alpha": 0.5})}
    return doc


def season() -> dict[str, Any]:
    """The season at the camera (the ``view`` input ``season``) picks an albedo column."""
    inputs = [{"name": "season", "class": "view", "type": "float"}]
    ops = [
        {"id": "shifted", "op": "add", "args": [{"input": "season"}, 0.25]},
        {"id": "column", "op": "fract", "args": [{"op": "shifted"}]},
        {"id": "colour", "op": "combine", "args": [{"op": "column"}, 0.5, 0.0]},
    ]
    return document("season", inputs, ops, {"albedo": {"op": "colour"}})


def exposure_state() -> dict[str, Any]:
    """The engine's DBA multipliers (OpticsExposure, WOR-1547): an emission scaled by
    ``clamp(adapted_luminance, 0.00025, 2.048) / 0.18`` and by ``saturate(EV / 8)``."""
    inputs = [{"name": "adapted_luminance", "class": "view", "type": "float"},
              {"name": "mean_log_luminance", "class": "view", "type": "float"}]
    ops = [
        {"id": "low", "op": "max", "args": [{"input": "adapted_luminance"}, 0.00025]},
        {"id": "clamped", "op": "min", "args": [{"op": "low"}, 2.048]},
        {"id": "hdr", "op": "mul", "args": [{"op": "clamped"}, 5.5556]},
        {"id": "ev", "op": "add", "args": [{"input": "mean_log_luminance"}, 12.966]},
        {"id": "ldr", "op": "mul", "args": [{"op": "ev"}, 0.125]},
        {"id": "colour", "op": "combine", "args": [{"op": "hdr"}, {"op": "ldr"}, 0.0]},
    ]
    return document("exposure_state", inputs, ops, {"albedo": {"op": "colour"}})


def view_dither() -> dict[str, Any]:
    """The random number of each pixel (the ``view`` input ``view_dither``), in a region and at the top level."""
    region = {
        "name": "Cut",
        "inputs": [{"name": "Scale", "type": "float"}],
        "ops": [{"id": "keep", "op": "sub", "args": [{"socket": "Scale"}, {"input": "view_dither"}]}],
        "outputs": [{"name": "Keep", "type": "float", "value": {"op": "keep"}}],
    }
    ops = [
        {"id": "cut", "op": "call", "args": [{"input": "Cut"}], "region": "Cut"},
        {"id": "noise", "op": "mul", "args": [{"input": "view_dither"}, 2.0]},
    ]
    inputs = [parameter("Cut"), {"name": "view_dither", "class": "view", "type": "float"}]
    return document("view-dither", inputs, ops, {"smoothness": {"op": "cut", "output": "Keep"}, "alpha": {"op": "noise"}}, [region])


def view_time() -> dict[str, Any]:
    """The game time (the ``view`` input ``time``), in a region and at the top level: a TexMod scroll."""
    region = {
        "name": "Scroll",
        "inputs": [{"name": "Speed", "type": "float"}],
        "ops": [{"id": "offset", "op": "mul", "args": [{"socket": "Speed"}, {"input": "time"}]}],
        "outputs": [{"name": "Offset", "type": "float", "value": {"op": "offset"}}],
    }
    ops = [
        {"id": "scroll", "op": "call", "args": [{"input": "Speed"}], "region": "Scroll"},
        {"id": "wave", "op": "fract", "args": [{"input": "time"}]},
    ]
    inputs = [parameter("Speed"), {"name": "time", "class": "view", "type": "float"}]
    return document("view-time", inputs, ops, {"smoothness": {"op": "scroll", "output": "Offset"}, "alpha": {"op": "wave"}}, [region])


def parallax(steps: int = 3) -> dict[str, Any]:
    """A chain of texture reads where each coordinate needs the read before it.

    One region (``Step``) is used ``steps`` times. The final read is of a
    ``signed`` texture. ``Depth`` is used in the first and the last stage."""
    region = {
        "name": "Step",
        "inputs": [{"name": "UV", "type": "vector"}, {"name": "Height", "type": "float"}, {"name": "Depth", "type": "float"}],
        "ops": [
            {"id": "move", "op": "mul", "args": [{"socket": "Height"}, {"socket": "Depth"}]},
            {"id": "next", "op": "vmadd", "args": [[0.5, 0.25, 0.0], {"op": "move"}, {"socket": "UV"}]},
        ],
        "outputs": [{"name": "UV", "type": "vector", "value": {"op": "next"}}],
    }
    ops: list[dict[str, Any]] = [{"id": "start", "op": "vmul", "args": [{"input": "UV"}, {"input": "Tiling"}]}]
    uv: dict[str, Any] = {"op": "start"}
    for index in range(steps):
        ops.append({"id": f"height{index}", "op": "sample", "args": [uv], "texture": "Height Map", "label": f"Height {index}"})
        ops.append({"id": f"step{index}", "op": "call", "args": [uv, {"op": f"height{index}", "output": "alpha"}, {"input": "Depth"}], "region": "Step"})
        uv = {"op": f"step{index}", "output": "UV"}
    ops += [
        {"id": "base", "op": "sample", "args": [uv], "texture": "Base Map"},
        {"id": "bump", "op": "sample", "args": [uv], "texture": "Normal Map"},
        {"id": "tinted", "op": "vmul", "args": [{"op": "base", "output": "color"}, {"input": "Tint"}]},
        {"id": "deep", "op": "mul", "args": [{"op": "base", "output": "alpha"}, {"input": "Depth"}]},
        {"id": "unused", "op": "sample", "args": [{"input": "UV"}], "texture": "Base Map"},
    ]
    inputs = [
        parameter("Tiling"), parameter("Depth"), UV,
        {"name": "Tint", "class": "palette_entry", "type": "vector", "entry": 1, "part": "diffuse"},
        texture("Height Map"), texture("Base Map", "srgb"), texture("Normal Map", "signed"),
    ]
    outputs = {"albedo": {"op": "tinted"}, "normal": {"op": "bump", "output": "color"}, "smoothness": {"op": "deep"}}
    return document(f"parallax-{steps}", inputs, ops, outputs, [region])
