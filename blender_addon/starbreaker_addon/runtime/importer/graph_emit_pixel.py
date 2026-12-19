"""The mesh attributes ``uv_pixel_x`` and ``uv_pixel_y`` (shader-graph contract v12).

Each is the change of the first UV set from one pixel of the render to the next along
the screen x or y axis: the exact screen derivative ``ddx(uv)`` / ``ddy(uv)`` that the
game's pixel shader takes (``HairPBR``'s ``CalcMipLevel``, WOR-2102). Blender has no
screen derivative, so the nodes make it:

1. The pixel's step on the image plane at the point's depth: the camera axis times
   ``depth * k_persp + k_ortho``. Two Value nodes read the active rendered viewport
   projection or the scene camera and render size: the size of one pixel at unit
   depth in perspective, and of one pixel in orthographic projection.
2. The ray differential: that step moved along the view ray onto the surface's plane
   (the true normal), ``w = e - D (N . e) / (N . D)``, ``D`` the camera-to-point ray.
3. The UV change of ``w``: from the deformed UV tangent frame (``T`` along ``Pu``,
   ``B`` the bitangent toward rising Blender V) and the mesh's UV metric
   ``starbreaker_uv_metric`` = ``(Pu.Pu, Pu.Pv, Pv.Pv)`` (game V down, exporter
   ``mesh_steps.rs``). With ``a = |Pu|``, ``c = Pu.Pv / a`` and ``q`` the part of
   ``Pv`` along ``B``: ``dv = (w.B) / q``, ``du = (w.T - c' dv) / a``. The metric does
   not change when an armature turns the mesh, and the frame turns with it. The
   metric is in the mesh's own units: the world step is scaled by the object's scale
   (the object-axes length of the world tangent; a uniform scale is exact).

The drivers read the current projection, so a change of view, camera, lens or image
size needs no new build.
"""

from __future__ import annotations

from typing import Any

from ..constants import SCENE_VIEWPORT_PIXEL_PROP

#: The point attribute that the exporter writes (``docs/decomposed-export-contract.md``).
UV_METRIC_ATTRIBUTE = "starbreaker_uv_metric"

#: Driver variables: name, data path on the active scene, value with no scene camera.
#: With no camera the type is panoramic (2), both sizes are 0 and the UV step is 0.
PIXEL_VARIABLES = (
    ("kind", "camera.data.type", 2.0),
    ("lens", "camera.data.lens", 1.0),
    ("sw", "camera.data.sensor_width", 1.0),
    ("sh", "camera.data.sensor_height", 1.0),
    ("fit", "camera.data.sensor_fit", 0.0),
    ("ortho", "camera.data.ortho_scale", 1.0),
    ("rx", "render.resolution_x", 1.0),
    ("ry", "render.resolution_y", 1.0),
    ("pct", "render.resolution_percentage", 100.0),
)
#: Pixels across the sensor's fitted side (sensor fit AUTO 0, HORIZONTAL 1, VERTICAL 2).
_PIXELS = "((rx if fit == 1 else (ry if fit == 2 else max(rx, ry))) * pct / 100)"
_SENSOR = "(sh if fit == 2 else sw)"
#: Camera type PERSP 0, ORTHO 1. Simple expressions (no Python), so no script trust.
PIXEL_EXPRESSIONS = {
    "persp": f"({_SENSOR} / lens / {_PIXELS}) if kind == 0 else 0",
    "ortho": f"(ortho / {_PIXELS}) if kind == 1 else 0",
}


def _drive_pixel(socket: Any, expression: str, axis: int, mode: str) -> None:
    driver = socket.driver_add("default_value").driver
    driver.type = "SCRIPTED"
    viewport = (
        ("vp", f"{SCENE_VIEWPORT_PIXEL_PROP}[{2 * axis}]", 0.0),
        ("vo", f"{SCENE_VIEWPORT_PIXEL_PROP}[{2 * axis + 1}]", 0.0),
    )
    for name, path, fallback in (*PIXEL_VARIABLES, *viewport):
        variable = driver.variables.new()
        variable.name, variable.type = name, "CONTEXT_PROP"
        target = variable.targets[0]
        target.context_property, target.data_path = "ACTIVE_SCENE", path
        target.use_fallback_value, target.fallback_value = True, fallback
    size = "vp" if mode == "persp" else "vo"
    driver.expression = f"{size} if vp or vo else ({expression})"


def _dot(emit: Any, a: Any, b: Any, label: str | None = None) -> Any:
    node = emit.node("ShaderNodeVectorMath", label, operation="DOT_PRODUCT")
    emit.link(a, node.inputs[0])
    emit.link(b, node.inputs[1])
    return node.outputs["Value"]


def _scale(emit: Any, vector: Any, factor: Any, label: str | None = None) -> Any:
    node = emit.node("ShaderNodeVectorMath", label, operation="SCALE")
    emit.link(vector, node.inputs[0])
    emit.link(factor, node.inputs[3])
    return node.outputs[0]


def _camera_axis(emit: Any, axis: int) -> Any:
    node = emit.node("ShaderNodeVectorTransform", f"Camera {'XY'[axis]}", vector_type="VECTOR", convert_from="CAMERA", convert_to="WORLD")
    node.inputs["Vector"].default_value = (1.0, 0.0, 0.0) if axis == 0 else (0.0, 1.0, 0.0)
    return node.outputs["Vector"]


def _pixel_size(emit: Any, axis: int) -> Any:
    camera = emit.once("camera", "ShaderNodeCameraData")
    sizes = {}
    for mode, expression in PIXEL_EXPRESSIONS.items():
        value = emit.node("ShaderNodeValue", f"Pixel Size ({mode}, {'XY'[axis]})")
        _drive_pixel(value.outputs[0], expression, axis, mode)
        sizes[mode] = value.outputs[0]
    return emit.math("MULTIPLY_ADD", camera.outputs["View Z Depth"], sizes["persp"], sizes["ortho"], label="Pixel Size")


def _frame(emit: Any) -> dict[str, Any]:
    """The values that both axes share, made one time in the group."""
    if "pixel frame" in emit.shared:
        return emit.shared["pixel frame"]
    geometry = emit.once("geometry", "ShaderNodeNewGeometry")
    camera = emit.once("camera", "ShaderNodeCameraData")
    # The ray from the camera to the point (any length), in world axes.
    ray = emit.node("ShaderNodeVectorTransform", "View Ray", vector_type="VECTOR", convert_from="CAMERA", convert_to="WORLD")
    emit.link(camera.outputs["View Vector"], ray.inputs["Vector"])
    tangent = emit.node("ShaderNodeTangent", direction_type="UV_MAP", uv_map="UVMap").outputs[0]
    # A Normal Map node with the colour (0.5, 1, 0.5) gives the bitangent with its sign.
    # It is built on the normal that Blender turns to the viewer, so it turns on a back
    # face: turned back here, as the UV map does not turn.
    normal_map = emit.node("ShaderNodeNormalMap", space="TANGENT", uv_map="UVMap")
    normal_map.inputs["Strength"].default_value = 1.0
    normal_map.inputs["Color"].default_value = (0.5, 1.0, 0.5, 1.0)
    facing = emit.math("MULTIPLY_ADD", geometry.outputs["Backfacing"], -2.0, 1.0, label="Front Sign")
    bitangent = _scale(emit, normal_map.outputs[0], facing, "Bitangent")
    metric = emit.node("ShaderNodeAttribute", "UV Metric", attribute_type="GEOMETRY", attribute_name=UV_METRIC_ATTRIBUTE)
    parts = emit.node("ShaderNodeSeparateXYZ", "UV Metric Parts")
    emit.link(metric.outputs["Vector"], parts.inputs[0])
    a = emit.math("SQRT", parts.outputs["X"], label="|Pu|")
    # Blender's V rises where the game's falls: Pu.Pv changes sign.
    c = emit.math("DIVIDE", emit.math("MULTIPLY", parts.outputs["Y"], -1.0), a, label="Pv along T")
    q = emit.math("SQRT", emit.math("SUBTRACT", parts.outputs["Z"], emit.math("MULTIPLY", c, c)), label="Pv along B")
    # World length -> the mesh's own length.
    own = emit.node("ShaderNodeVectorTransform", "Tangent, object", vector_type="VECTOR", convert_from="WORLD", convert_to="OBJECT")
    emit.link(tangent, own.inputs["Vector"])
    length = emit.node("ShaderNodeVectorMath", "Object Units", operation="LENGTH")
    emit.link(own.outputs["Vector"], length.inputs[0])
    frame = {
        "units": length.outputs["Value"], "normal": geometry.outputs["True Normal"], "ray": ray.outputs["Vector"],
        "tangent": tangent, "bitangent": bitangent, "a": a, "c": c, "q": q,
    }
    frame["normal_ray"] = _dot(emit, frame["normal"], frame["ray"], "N . Ray")
    emit.shared["pixel frame"] = frame
    return frame


def uv_pixel(emit: Any, axis: int) -> Any:
    """``uv_pixel_x`` (axis 0) or ``uv_pixel_y`` (axis 1): ``(du, dv, 0)``, game V down."""
    frame = _frame(emit)
    step = _scale(emit, _camera_axis(emit, axis), _pixel_size(emit, axis), "Pixel Step")
    # w = e - D (N . e) / (N . D): the step moved along the ray onto the surface plane.
    along = emit.math("DIVIDE", _dot(emit, frame["normal"], step), frame["normal_ray"])
    back = _scale(emit, frame["ray"], along)
    surface = emit.node("ShaderNodeVectorMath", "Surface Step", operation="SUBTRACT")
    emit.link(step, surface.inputs[0])
    emit.link(back, surface.inputs[1])
    w = _scale(emit, surface.outputs[0], frame["units"], "Surface Step, object units")
    dv = emit.math("DIVIDE", _dot(emit, w, frame["bitangent"]), frame["q"], label="dV (Blender)")
    du = emit.math("DIVIDE", emit.math("SUBTRACT", _dot(emit, w, frame["tangent"]), emit.math("MULTIPLY", frame["c"], dv)), frame["a"], label="dU")
    out = emit.node("ShaderNodeCombineXYZ", f"UV Pixel {'XY'[axis]}")
    emit.link(du, out.inputs[0])
    emit.link(emit.math("MULTIPLY", dv, -1.0, label="dV (game)"), out.inputs[1])
    return out.outputs[0]
