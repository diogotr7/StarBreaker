"""Node graph of a fog volume's ambient term (WOR-2467): the engine's probe light in the fog.

``fog_ambient`` builds, in a fog volume's material, the colour ``A`` of
``fog_volume_utils`` (module doc, ``InjectInscatteringCS``) at the volume's shading point
``x`` (``Position``) for the view direction ``v = −Incoming``:

- for each probe in engine order (``env_probe_utils.probe_order_key``): box coordinates of
  ``x`` (``to_box``: world to the probe box, faces at ±1), weight ``fog_probe_weight``
  (``environment_probe_nodes._attenuation`` with ``FOG_PROBE_FALLOFF_MAX``),
  ``w_k = (1 − Σ w_j) · a_k``, and ``A += w_k · DiffuseCube_k(v) · colour_k · intensity_k``.
  ``v`` is turned into the cube's frame by ``to_cube`` (world to the probe's container axes);
- then ``A *= fog_ambient_light_gain`` of each Ambient light that reaches the volume.

The term has no noise: no ray leaves the volume for it. ``fog_volumes._fog_material`` puts
``colour · A`` on the Principled Volume's emission with the density as its strength, the
engine's ``Inscatter · ScatterCoefficient`` (1) per unit length.
"""

from __future__ import annotations

from typing import Any

from .. import fog_volume_utils as fvu
from .environment_probe_nodes import _attenuation, _Tree


def _affine(tree: _Tree, vector: Any, matrix: Any, row: int, translate: bool) -> Any:
    """``matrix · vector`` (4x4 rows; with its translation when ``translate``) as nodes."""
    combine = tree.node("ShaderNodeCombineXYZ", row)
    for axis in range(3):
        value = tree.vector("DOT_PRODUCT", vector, tuple(matrix[axis][:3]), row=row)
        if translate:
            value = tree.math("ADD", value, matrix[axis][3], row=row)
        tree.feed(combine.inputs[axis], value)
    return combine.outputs[0]


def _light_gain(tree: _Tree, light: dict[str, Any], position: Any, row: int) -> Any:
    """``fog_volume_utils.fog_ambient_light_gain`` of one light at ``position`` as nodes."""
    distance = tree.vector("LENGTH", tree.vector("SUBTRACT", tuple(light["position"]), position, row=row), row=row)
    ratio = tree.math("DIVIDE", distance, light["radius"], row=row)
    inner = tree.math("MULTIPLY_ADD", tree.math("MULTIPLY", ratio, ratio, row=row), -1.0, 1.0, clamp=True, row=row)
    scale = fvu.FOG_AMBIENT_EDGE_SCALE
    edge = tree.math("MULTIPLY_ADD", ratio, -scale, scale, clamp=True, row=row)
    root = tree.math("MULTIPLY", inner, tree.math("MULTIPLY", edge, edge, row=row), row=row)
    amount = tree.math("MULTIPLY", root, root, row=row)
    change = tree.scale(tuple(c - 1.0 for c in light["colour"]), amount, row=row)
    return tree.vector("ADD", change, (1.0, 1.0, 1.0), row=row)


def fog_ambient(material: Any, probes: list[dict[str, Any]], ambient: list[dict[str, Any]] = ()) -> Any:
    """The ambient colour socket in ``material``'s tree, or None without ``probes``.

    Each probe: ``to_box`` and ``to_cube`` (4x4 rows: world to the box's ±1 coordinates, world
    to the cube's frame), ``image`` (equirect bake of the diffuse cube), ``color``, ``intensity``.
    Each Ambient light: ``position`` (world), ``radius``, ``colour``."""
    if not probes:
        return None
    tree = _Tree(material)
    tree.column = 2
    geometry = tree.node("ShaderNodeNewGeometry")
    view = tree.vector("NORMALIZE", tree.scale(geometry.outputs["Incoming"], -1.0, row=1), row=1)
    position = geometry.outputs["Position"]
    start = tree.column
    total_weight = total_light = None
    for row, probe in enumerate(probes, start=2):
        tree.column = start
        cube = _affine(tree, position, probe["to_box"], row, translate=True)
        attenuation = _attenuation(tree, cube, fvu.FOG_PROBE_FALLOFF_MAX, row)
        if total_weight is None:
            weight = total_weight = attenuation
        else:
            weight = tree.math("MULTIPLY", tree.math("SUBTRACT", 1.0, total_weight, row=row), attenuation, row=row)
            total_weight = tree.math("ADD", total_weight, weight, row=row)
        texture = tree.node("ShaderNodeTexEnvironment", row, interpolation="Linear")
        texture.image = probe["image"]
        tree.feed(texture.inputs["Vector"], _affine(tree, view, probe["to_cube"], row, translate=False))
        tinted = tree.vector("MULTIPLY", texture.outputs["Color"], tuple(probe["color"]), row=row)
        light = tree.scale(tinted, tree.math("MULTIPLY", weight, probe["intensity"], row=row), row=row)
        total_light = light if total_light is None else tree.vector("ADD", total_light, light, row=row)
    for row, light in enumerate(ambient, start=2 + len(probes)):
        tree.column = start
        total_light = tree.vector("MULTIPLY", total_light, _light_gain(tree, light, position, row), row=row)
    return total_light
