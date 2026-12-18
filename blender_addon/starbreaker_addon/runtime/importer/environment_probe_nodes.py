"""Node tree of one environment probe box (WOR-1828): the engine's probe loop at the ray origin.

``build_fill_material`` gives the box of probe *i* a material that, for a diffuse or glossy
ray hit on the box, rebuilds the ray origin (``Position + Incoming · Ray Length``, the shading
point of the surface that cast the ray) and runs
``TiledLight_ProcessEnvProbe`` there for every probe whose box overlaps box *i*, in engine
order (``env_probe_utils.probe_order_key``):

- box coordinates ``c`` of the origin (the box faces at ±1), attenuation
  ``env_probe_utils.probe_attenuation`` (``MapCubeToSphere``, ``GetAttenuation`` with the
  probe's ``attenuation_falloff_max``, zero outside the box);
- weight ``w_k = (1 − Σ w_j) · a_k`` (``probeWeightSum``);
- emission ``Σ w_k · Cube_k(ray direction) · colour_k · intensity_k``, × ``specular_multiplier_k``
  on glossy rays (``light.color.a`` in ``TiledLight_SampleSpecularProbe_Default``). Diffuse rays
  read the small bake (they only need its Lambert integral), glossy rays the full-size one: the
  BSDF lobe over it stands for the engine's mip ``MAXMIP · (1 − gloss)``.

Then the engine Ambient lights that reach the box (WOR-1859): the engine scales the probe term
by ``lerp(1, C, w · dirFactor)`` for each (``env_probe_utils.ambient_light_gain``), so the
emission is multiplied by their gains at the origin. The box hit has no surface normal, so
``NdotL`` is ``AMBIENT_RAY_DIRECTION_SCALE · saturate(ray · L)``: right on average over diffuse
rays, not measured for glossy rays (the lobe is around the reflection, not the normal).

Box *i* answers only a ray whose origin lies in box *i* itself (its own attenuation above 0) and
is transparent to any other ray (WOR-2121). Every box that holds the origin runs the same loop
(they all overlap each other), so the value does not change; what changes is which box answers:
one that holds the origin, so its room's light link (the area pass, WOR-1956) is the origin's
room. Before, a box of the next room that the ray crossed from outside answered with the loop
of the boxes behind it, and its light link gave the surface nothing (the 400i bridge console
read 0.3x the game). An origin in no box passes every box, as before. The entries' frames are
relative to box *i* (world space, so a box blends the overlapping probes of every container).

No guard on the path: in Cycles (5.3) a transparent pass keeps the ray's origin, so ``Ray
Length`` at the next hit is still measured from the surface that cast the ray, and the rebuilt
origin is right after crossing other boxes. ``Transparent Depth`` is no guard: it counts every
transparent pass of the whole path and is not reset at a diffuse or glossy bounce, so a wall
seen through a decal or an alpha surface would lose its fill (WOR-1828 review; the probe's
``behind a … plane`` rows; the ``another container's box in front`` row crosses a box first).
"""

from __future__ import annotations

from typing import Any

from .. import env_probe_utils as epu

_COLUMN = 180.0


class _Tree:
    """Small helper to place nodes left to right and wire a value or a socket into an input."""

    def __init__(self, material: Any) -> None:
        self.nodes = material.node_tree.nodes
        self.links = material.node_tree.links
        self.column = 0

    def node(self, kind: str, row: int = 0, **settings: Any) -> Any:
        node = self.nodes.new(kind)
        for key, value in settings.items():
            setattr(node, key, value)
        node.location = (self.column * _COLUMN, -row * 160.0)
        self.column += 1
        return node

    def feed(self, socket: Any, value: Any) -> None:
        if hasattr(value, "is_output"):
            self.links.new(value, socket)
        else:
            socket.default_value = value

    def math(self, operation: str, a: Any, b: Any = 0.0, c: Any = 0.0, clamp: bool = False, row: int = 0) -> Any:
        node = self.node("ShaderNodeMath", row, operation=operation, use_clamp=clamp)
        for index, value in enumerate((a, b, c)):
            self.feed(node.inputs[index], value)
        return node.outputs[0]

    def vector(self, operation: str, a: Any, b: Any = None, c: Any = None, row: int = 0) -> Any:
        node = self.node("ShaderNodeVectorMath", row, operation=operation)
        for index, value in enumerate((a, b, c)):
            if value is not None:
                self.feed(node.inputs[index], value)
        return node.outputs["Value" if operation in ("DOT_PRODUCT", "LENGTH") else "Vector"]

    def scale(self, vector: Any, factor: Any, row: int = 0) -> Any:
        node = self.node("ShaderNodeVectorMath", row, operation="SCALE")
        self.feed(node.inputs[0], vector)
        self.feed(node.inputs["Scale"], factor)
        return node.outputs["Vector"]

    def mapping(self, kind: str, vector: Any, matrix: Any, row: int = 0) -> Any:
        node = self.node("ShaderNodeMapping", row, vector_type=kind)
        self.feed(node.inputs["Vector"], vector)
        node.inputs["Rotation"].default_value = matrix.to_euler("XYZ")
        if kind == "POINT":
            node.inputs["Location"].default_value = matrix.translation
        return node.outputs["Vector"]


def _attenuation(tree: _Tree, cube: Any, falloff_max: float, row: int) -> Any:
    """``env_probe_utils.probe_attenuation`` as nodes."""
    squared = tree.vector("MULTIPLY", cube, cube, row=row)
    split = tree.node("ShaderNodeSeparateXYZ", row)
    tree.feed(split.inputs[0], squared)
    x, y, z = split.outputs
    yzx, zxy = tree.node("ShaderNodeCombineXYZ", row), tree.node("ShaderNodeCombineXYZ", row)
    for target, sources in ((yzx, (y, z, x)), (zxy, (z, x, y))):
        for socket, source in zip(target.inputs, sources):
            tree.feed(socket, source)
    pair_sum = tree.vector("ADD", yzx.outputs[0], zxy.outputs[0], row=row)
    base = tree.vector("MULTIPLY_ADD", pair_sum, (-0.5, -0.5, -0.5), (1.0, 1.0, 1.0), row=row)
    pair_product = tree.vector("MULTIPLY", yzx.outputs[0], zxy.outputs[0], row=row)
    k = epu.CUBE_TO_SPHERE_CROSS
    factor = tree.vector("MULTIPLY_ADD", pair_product, (k, k, k), base, row=row)
    sphere_sq = tree.vector("DOT_PRODUCT", squared, factor, row=row)
    falloff = tree.math("SUBTRACT", 1.0, sphere_sq, clamp=True, row=row)
    if falloff_max > 0.0:
        t = tree.math("DIVIDE", falloff, falloff_max, clamp=True, row=row)
        falloff = tree.math("MULTIPLY", tree.math("MULTIPLY", t, t, row=row),
                            tree.math("MULTIPLY_ADD", t, -2.0, 3.0, row=row), row=row)
    else:
        falloff = tree.math("GREATER_THAN", falloff, 0.0, row=row)
    extent = tree.node("ShaderNodeSeparateXYZ", row)
    tree.feed(extent.inputs[0], tree.vector("ABSOLUTE", cube, row=row))
    largest = tree.math("MAXIMUM", tree.math("MAXIMUM", extent.outputs[0], extent.outputs[1], row=row),
                        extent.outputs[2], row=row)
    inside = tree.math("LESS_THAN", largest, 1.0 + 1e-6, row=row)
    return tree.math("MULTIPLY", falloff, inside, row=row)


def _ambient_gain(tree: _Tree, light: dict[str, Any], origin: Any, ray: Any, row: int) -> Any:
    """``env_probe_utils.ambient_light_gain`` of one light at the world ``origin`` as nodes, with
    ``NdotL`` taken as ``AMBIENT_RAY_DIRECTION_SCALE · saturate(ray · L)``."""
    to_light = tree.vector("SUBTRACT", tuple(light["position"]), origin, row=row)
    distance = tree.vector("LENGTH", to_light, row=row)
    ratio = tree.math("DIVIDE", distance, light["radius"], row=row)
    falloff = tree.math("MULTIPLY_ADD", tree.math("MULTIPLY", ratio, ratio, row=row), -1.0, 1.0, clamp=True, row=row)
    weight = tree.math("MULTIPLY", falloff, falloff, row=row)
    facing = tree.vector("DOT_PRODUCT", ray, tree.vector("NORMALIZE", to_light, row=row), row=row)
    dir_factor = tree.math("MULTIPLY", tree.math("MAXIMUM", facing, 0.0, row=row), epu.AMBIENT_RAY_DIRECTION_SCALE, row=row)
    mask = tuple(1.0 if c > 1.0 else 0.0 for c in light["colour"])
    per_channel = tree.vector("MULTIPLY_ADD", mask, dir_factor, tuple(1.0 - m for m in mask), row=row)
    amount = tree.scale(per_channel, weight, row=row)
    return tree.vector("MULTIPLY_ADD", tuple(c - 1.0 for c in light["colour"]), amount, (1.0, 1.0, 1.0), row=row)


def build_fill_material(material: Any, entries: list[dict[str, Any]], ambient: list[dict[str, Any]] = ()) -> Any:
    """Fill ``material`` (empty node tree) with the probe loop over ``entries`` (engine order).

    Each entry: ``local`` (``mathutils.Matrix`` from box *i*'s object space to the probe's
    frame, ``None`` for box *i* itself), ``half`` (half edges), ``falloff_max``, ``color``,
    ``intensity``, ``specular_multiplier``, ``diffuse_image``, ``specular_image``.

    The cubes are sampled in the probe's own (rotated) frame, as the engine's surface path does
    (``TiledLight_SampleDiffuseProbe_Default``: ``projectorMatrix · normal``). The fog's probe
    term differs on purpose: the engine samples it with the unrotated view ray (WOR-2480).

    ``ambient``: the engine Ambient lights that reach the box (``position`` in world space,
    ``radius``, ``colour`` = state colour × ``intensity_raw``). The engine runs them after the
    probe loop and multiplies the probe term by each one's gain (WOR-1859), so the emission is
    multiplied by the product of their gains at the ray origin."""
    material.use_nodes = True
    material.cycles.emission_sampling = "NONE"
    material.node_tree.nodes.clear()
    tree = _Tree(material)
    geometry = tree.node("ShaderNodeNewGeometry")
    light_path = tree.node("ShaderNodeLightPath", 1)
    origin_world = tree.vector("MULTIPLY_ADD", geometry.outputs["Incoming"], light_path.outputs["Ray Length"],
                               geometry.outputs["Position"])
    origin = tree.node("ShaderNodeVectorTransform", vector_type="POINT", convert_from="WORLD", convert_to="OBJECT")
    tree.feed(origin.inputs["Vector"], origin_world)
    toward = tree.scale(geometry.outputs["Incoming"], -1.0, row=1)
    direction = tree.node("ShaderNodeVectorTransform", 1, vector_type="VECTOR", convert_from="WORLD", convert_to="OBJECT")
    tree.feed(direction.inputs["Vector"], toward)
    glossy = light_path.outputs["Is Glossy Ray"]
    start = tree.column
    total_weight, total_light = None, None
    for row, entry in enumerate(entries, start=2):
        tree.column = start
        point, ray = origin.outputs["Vector"], direction.outputs["Vector"]
        if entry["local"] is not None:
            point = tree.mapping("POINT", point, entry["local"], row=row)
            ray = tree.mapping("VECTOR", ray, entry["local"], row=row)
        cube = tree.vector("MULTIPLY", point, tuple(1.0 / h for h in entry["half"]), row=row)
        attenuation = _attenuation(tree, cube, entry["falloff_max"], row)
        if entry["local"] is None:
            own_attenuation = attenuation
        if total_weight is None:
            weight, total_weight = attenuation, attenuation
        else:
            weight = tree.math("MULTIPLY", tree.math("SUBTRACT", 1.0, total_weight, row=row), attenuation, row=row)
            total_weight = tree.math("ADD", total_weight, weight, row=row)
        samples = []
        for key in ("diffuse_image", "specular_image"):
            texture = tree.node("ShaderNodeTexEnvironment", row, interpolation="Linear")
            texture.image = entry[key]
            tree.feed(texture.inputs["Vector"], ray)
            samples.append(texture.outputs["Color"])
        change = tree.vector("SUBTRACT", samples[1], samples[0], row=row)
        pick = tree.vector("MULTIPLY_ADD", change, glossy, samples[0], row=row)
        tinted = tree.vector("MULTIPLY", pick, tuple(entry["color"]), row=row)
        ray_scale = tree.math("MULTIPLY_ADD", glossy, entry["specular_multiplier"] - 1.0, 1.0, row=row)
        strength = tree.math("MULTIPLY", tree.math("MULTIPLY", weight, entry["intensity"], row=row), ray_scale, row=row)
        light = tree.scale(tinted, strength, row=row)
        total_light = light if total_light is None else tree.vector("ADD", total_light, light, row=row)
    for row, light in enumerate(ambient, start=2 + len(entries)):
        tree.column = start
        total_light = tree.vector("MULTIPLY", total_light, _ambient_gain(tree, light, origin_world, toward, row), row=row)
    tree.column = start + 40
    emission = tree.node("ShaderNodeEmission")
    tree.feed(emission.inputs["Color"], total_light)
    emission.inputs["Strength"].default_value = 1.0
    filled = tree.math("GREATER_THAN", own_attenuation, 0.0, row=1)
    passing = tree.node("ShaderNodeBsdfTransparent", 1)
    mix = tree.node("ShaderNodeMixShader")
    tree.feed(mix.inputs["Fac"], filled)
    tree.feed(mix.inputs[1], passing.outputs["BSDF"])
    tree.feed(mix.inputs[2], emission.outputs["Emission"])
    output = tree.node("ShaderNodeOutputMaterial")
    tree.feed(output.inputs["Surface"], mix.outputs["Shader"])
    return material
