"""Engine light rule for Blender light power (bpy-free, WOR-1331).

Star Engine uploads each light's colour as ``C = I * colour / rb_gpu^2``
(``I`` = authored intensity, ``rb_gpu`` = the bulb radius its shader uses,
``engine_bulb_radius``; read from the GPU constants, WOR-1733) and lights a
surface at distance ``d`` with ``C * phys(d)``, far field ``I / (t d)^2``
(``t`` = ``attenuationTweak``): the bulb size does not change the light at a
distance. A Planar light gives ``C * solid angle`` of its rectangle. Blender's
point light of power ``P`` gives ``P / (4 pi^2 d^2)`` (measured in Blender
5.3.1). So the power per unit intensity below keeps the render in engine scene
units. Not reproduced: the engine dims lamps within ~3-4 m of the camera
(``K`` < 1, rule "The lamp upload, read from the capture"). The Cycles window (``cycles_window``,
``window_factor``, ``build_window``; ``planar_window`` for an area lamp) and the light clip box
(``lamp_clip_box``, ``build_clip_box``, WOR-1517 / WOR-1533) put the engine's
distance and box terms into the light's node tree (``wire_light_strength``).
``build_gobo_uv`` looks a projector gobo up from the light's centre, as the
engine does (``gobo_uv``, WOR-1570). It only uses the node tree it is given,
so the module stays bpy-free.
Rule: ``docs/engine-light-ambient-exposure-rule.md``.
"""
import math


def power_per_intensity(blender_type: str, raw: dict) -> float | None:
    """Blender power for intensity 1, or None when the engine rule does not apply.

    None for a Sun, for an Ambient light (no lamp: ``makes_lamp``), and for an
    old package without the authored fields.
    """
    if blender_type == "SUN" or is_ambient(raw):
        return None
    if blender_type == "AREA":
        width, height = raw.get("plane_width_m"), raw.get("plane_height_m")
        if width is None or height is None:
            return None
        rb_gpu = engine_bulb_radius(blender_type, raw)
        if not rb_gpu:
            return 0.0
        return math.pi ** 2 * float(width) * float(height) / rb_gpu ** 2
    bulb, tweak = raw.get("bulb_radius_m"), raw.get("attenuation_tweak")
    if bulb is None or tweak is None:
        return None
    return 4.0 * math.pi ** 2 / float(tweak) ** 2


#: Smallest bulb radius the engine uploads: ``rb_gpu = max(rb, 0.002)`` for every
#: Omni, SoftOmni and Projector of the WOR-1733 GPU capture (2 mm LEDs authored
#: 0.35 mm). Engine constant, not in the data. The exporter has the same constant.
ENGINE_MIN_BULB_RADIUS_M = 0.002


def engine_bulb_radius(blender_type: str, raw: dict) -> float | None:
    """The bulb radius the engine's shader uses (``1 / attenuationParams.y``, WOR-1733).

    Omni / SoftOmni: ``max(rb, 0.002)``; Projector: that over ``tan(outer half-angle)``;
    Planar: ``(width + height) / 4``. None when a field it needs is missing.
    """
    if blender_type == "AREA":
        width, height = raw.get("plane_width_m"), raw.get("plane_height_m")
        if width is None or height is None:
            return None
        return (float(width) + float(height)) / 4.0
    bulb = raw.get("bulb_radius_m")
    if bulb is None:
        return None
    rb = max(float(bulb), ENGINE_MIN_BULB_RADIUS_M)
    if blender_type == "SPOT":
        outer = raw.get("outer_angle")
        if outer is None or not 0.0 < float(outer) < 90.0:
            return None
        return rb / math.tan(math.radians(float(outer)))
    return rb


def affects_surfaces(raw: dict) -> bool:
    """False only for ``affects_objects = false`` (flare / fog light); null keeps the light."""
    return raw.get("affects_objects") is not False


def is_ambient(raw: dict) -> bool:
    """An engine Ambient light (``light_type`` Ambient, or the export's ``ambient_proxy`` kind)."""
    semantic = str(raw.get("semantic_light_kind") or "").strip().lower()
    light_type = str(raw.get("light_type") or "").strip().lower()
    return semantic == "ambient_proxy" or light_type == "ambient"


def makes_lamp(raw: dict) -> bool:
    """Whether the light becomes a Blender lamp (WOR-1448).

    Not for a flare / fog light (``affects_surfaces``), and not for an Ambient light:
    the engine adds no light for it, it scales the ambient (probe) term inside its
    radius (``ambientAcc *= lerp(1, colour, attenuation)``). A lamp would add light
    where the game adds none. Inside a baked probe box the fill applies its gain
    (``environment_probes``, WOR-1859); elsewhere it has no stand-in.
    Rule: ``docs/engine-light-ambient-exposure-rule.md`` section 1, "Ambient lights".
    """
    return affects_surfaces(raw) and not is_ambient(raw)


#: Forced distance-fade fraction ``f`` of ``lightRadius``: full light out to
#: ``(1 - f) R``, 0 at ``R``. The engine uploads it per light from the CPU and the
#: data does not hold it; this is the stand-in the engine itself uses where it
#: computes the fade without the upload (rule section 1, "The fade fraction f",
#: WOR-1360). The exporter has the same constant (``light_power.rs``).
FORCED_FADE_FRACTION = 0.2

#: Node names of the game-only factors (radius fade, clip box); the same as the exporter's
#: ``light_tree.rs`` / ``light_tree_clip.rs``. ``runtime/lamp_game_terms.py`` mutes them in
#: Realistic (WOR-1994) and keeps a copy of the names (this module is loaded on its own in tests).
FADE_NODE = "fade window"
CLIP_BOX_NODE = "box squared"


def cycles_window(blender_type: str, raw: dict) -> tuple[float, float, float] | None:
    """``(rb_gpu, attenuation_tweak, radius_m)`` of a lamp that gets the Cycles window.

    Rule section 2, "Cycles window": Omni / SoftOmni / Projector lights only, on the
    engine's bulb radius (``engine_bulb_radius``). None for a Sun, an Area or an
    Ambient light, for an old package without the fields, and for a light whose
    window is undefined (tweak or light radius not > 0, a projector without angle).
    """
    if blender_type not in ("POINT", "SPOT") or power_per_intensity(blender_type, raw) is None:
        return None
    rb_gpu = engine_bulb_radius(blender_type, raw)
    values = tuple(raw.get(key) for key in ("attenuation_tweak", "radius_m"))
    if rb_gpu is None or any(value is None or float(value) <= 0.0 for value in values):
        return None
    return (rb_gpu, *(float(value) for value in values))


def window_strength(window: tuple[float, float, float], d: float, fade_fraction: float = FORCED_FADE_FRACTION) -> float:
    """Emission strength at distance ``d``: ``phys(d) * fade(d) * (t d / rb)^2``.

    ``phys(d) = 1 / (1 + t max(d/rb - 1, 0))^2``, ``fade(d) = saturate((1 - d/R) / f)^2``.
    ``rb`` is the engine's ``rb_gpu``. The last factor turns the far-field lamp power
    ``I / t^2`` into the engine's ``I / rb_gpu^2 * phys(d)``.
    """
    rb, t, radius = window
    phys = 1.0 / (1.0 + t * max(d / rb - 1.0, 0.0)) ** 2
    fade = min(max((1.0 - d / radius) / fade_fraction, 0.0), 1.0) ** 2
    return phys * fade * (t * d / rb) ** 2


def _math(node_tree, operation, a, b=0.0, c=0.0, clamp=False):
    """A Math node ``operation(a, b, c)``; each argument a number or an output socket."""
    node = node_tree.nodes.new("ShaderNodeMath")
    node.operation, node.use_clamp = operation, clamp
    for index, value in enumerate((a, b, c)):
        if isinstance(value, (int, float)):
            node.inputs[index].default_value = float(value)
        else:
            node_tree.links.new(value, node.inputs[index])
    return node.outputs[0]


def _vector_math(node_tree, operation, a, b):
    """A Vector Math node ``operation(a, b)``; ``b`` a socket or a constant vector."""
    node = node_tree.nodes.new("ShaderNodeVectorMath")
    node.operation = operation
    node_tree.links.new(a, node.inputs[0])
    if isinstance(b, (tuple, list)):
        node.inputs[1].default_value = tuple(float(v) for v in b)
    else:
        node_tree.links.new(b, node.inputs[1])
    return node


def build_window(node_tree, window: tuple[float, float, float]):
    """Add the window nodes to a light's ``node_tree``; return the strength output socket.

    The same graph as the exporter's ``scene.blend`` lamps (``starbreaker-blend``
    ``light_tree.rs``): ``g = (t d/rb) / (1 + t max(d/rb - 1, 0))``,
    ``h = saturate((1 - d/R) / f)``, strength ``(g h)^2``, ``d`` = ``length(shaded_point)``,
    the distance from the lamp's centre as the engine's ``length(surfaceToLightCenterCR)``.
    Not Ray Length: it runs to the sampled point on the bulb, much nearer for a large
    bulb (WOR-1611). Use it through ``window_factor``, which also turns soft falloff off.
    """
    rb, t, radius = window
    f = FORCED_FADE_FRACTION
    ray_length = _vector_math(node_tree, "LENGTH", shaded_point(node_tree), (0.0, 0.0, 0.0)).outputs["Value"]

    def math(operation, a, b=0.0, c=0.0, clamp=False):
        return _math(node_tree, operation, a, b, c, clamp)

    gain = math("DIVIDE", math("MULTIPLY", ray_length, t / rb),
                math("MULTIPLY_ADD", math("MAXIMUM", math("MULTIPLY_ADD", ray_length, 1.0 / rb, -1.0), 0.0), t, 1.0))
    fade = math("MULTIPLY_ADD", ray_length, -1.0 / (radius * f), 1.0 / f, clamp=True)
    fade.node.name = FADE_NODE
    product = math("MULTIPLY", gain, fade)
    return math("MULTIPLY", product, product)


def window_factor(light_data, window: tuple[float, float, float]):
    """The ``build_window`` factor for ``wire_light_strength``; turns the lamp's soft falloff off.

    Blender's soft falloff dims a point / spot light near its radius; the engine has
    no such term (rule section 2, "Large bulbs", WOR-1611; exporter ``set_lamp_hard_falloff``).
    """
    light_data.use_soft_falloff = False
    return lambda tree: build_window(tree, window)


def planar_window(blender_type: str, raw: dict) -> float | None:
    """``radius_m`` of an area (Planar) lamp, which gets the forced fade alone.

    The engine fades every non-ambient light at ``lightRadius``, Planar included
    (rule section 1, "Planar lights", WOR-1517); there is no bulb term. None for
    any other lamp, and for a light radius that is missing or not > 0.
    """
    radius = raw.get("radius_m")
    if blender_type != "AREA" or radius is None or float(radius) <= 0.0:
        return None
    return float(radius)


def build_planar_window(node_tree, radius: float):
    """Strength ``saturate((1 - d/R) / f)^2`` of a Planar lamp, ``d`` = Ray Length (exporter ``planar_window``)."""
    f = FORCED_FADE_FRACTION
    ray_length = node_tree.nodes.new("ShaderNodeLightPath").outputs["Ray Length"]
    fade = _math(node_tree, "MULTIPLY_ADD", ray_length, -1.0 / (radius * f), 1.0 / f, clamp=True)
    fade.node.name = FADE_NODE
    return _math(node_tree, "MULTIPLY", fade, fade)


def planar_cone(blender_type: str, raw: dict) -> dict | None:
    """The spot cone of an area (Planar) lamp, or None (WOR-2108).

    ``TiledLight_ProcessLight`` multiplies a Planar light by ``GetSpotAttenuation``
    with ``c = cos(FOV / 2)`` (``projectorParams.FOV``; ``outer_angle`` is half of
    it). Returns ``cos_outer`` and the rectangle's ``half_size`` (``planeWidth``
    along the lamp's +X, ``planeHeight`` along +Y). None for any other lamp and
    for a light without the angle or the plane size.
    """
    outer = raw.get("outer_angle")
    width, height = raw.get("plane_width_m"), raw.get("plane_height_m")
    if blender_type != "AREA" or outer is None or width is None or height is None:
        return None
    if not 0.0 < float(outer) < 90.0:
        return None
    return {"cos_outer": math.cos(math.radians(float(outer))), "half_size": (float(width) / 2.0, float(height) / 2.0)}


def _cone_terms(cone: dict) -> tuple[float, float]:
    """``(spotInner, falloffWidth)`` the engine uploads: ``c + c(1 - c)`` and ``c(1 - c)`` (GPU capture, WOR-2108)."""
    c = cone["cos_outer"]
    return c + c * (1.0 - c), c * (1.0 - c)


def planar_cone_factor(cone: dict, p) -> float:
    """``1 - saturate((spotInner - cos t) / falloffWidth)^2`` at point ``p`` of the lamp's frame (reference for tests).

    ``t`` is the angle off the lamp's axis (-Z) of the direction from the closest
    point of the rectangle (``PlanarLightClosestPointToPos``).
    """
    hx, hy = cone["half_size"]
    q = (p[0] - min(max(p[0], -hx), hx), p[1] - min(max(p[1], -hy), hy), p[2])
    length = math.sqrt(_dot(q, q))
    cos_t = -q[2] / length if length > 0.0 else 1.0
    inner, width = _cone_terms(cone)
    t = min(max((inner - cos_t) / width, 0.0), 1.0)
    return 1.0 - t * t


def build_planar_cone(node_tree, cone: dict):
    """Add the ``planar_cone_factor`` nodes of the shaded point; return the factor socket.

    The same graph as the exporter's ``scene.blend`` lamps (``light_tree_cone.rs``).
    It is the light's own beam, not a game-only term: it runs in both lighting modes.
    """
    hx, hy = cone["half_size"]
    point = shaded_point(node_tree)
    clamped = _vector_math(node_tree, "MINIMUM", point, (hx, hy, 0.0)).outputs[0]
    clamped = _vector_math(node_tree, "MAXIMUM", clamped, (-hx, -hy, 0.0)).outputs[0]
    from_panel = _vector_math(node_tree, "SUBTRACT", point, clamped).outputs[0]
    direction = _vector_math(node_tree, "NORMALIZE", from_panel, (0.0, 0.0, 0.0)).outputs[0]
    cos_t = _vector_math(node_tree, "DOT_PRODUCT", direction, (0.0, 0.0, -1.0)).outputs["Value"]
    inner, width = _cone_terms(cone)
    t = _math(node_tree, "MULTIPLY_ADD", cos_t, -1.0 / width, inner / width, clamp=True)
    return _math(node_tree, "MULTIPLY_ADD", _math(node_tree, "MULTIPLY", t, t), -1.0, 1.0)


def _cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def _dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def lamp_clip_box(clip_box: dict | None, lamp_from_light) -> dict | None:
    """The light's ``clip_box`` record in the frame of its Blender lamp object.

    ``clip_box`` is in the light's own frame (CryEngine axes, contract Light
    Records). ``lamp_from_light`` is the 3x3 rotation (rows) from the light's frame
    in Blender axes to the lamp object's frame: ``Q_lamp^-1 Q_light`` with
    ``Q_light`` the light's scene rotation in Blender axes. For a lamp turned by
    ``Q_light C`` that is ``C^-1``, the exporter's ``lamp_clip_box``. Returns
    ``origin``, ``to_box`` (rows: ``u_k = to_box[k] . (p - origin)``),
    ``fade_min``, ``fade_max``; None for no box and for a box with no volume.
    """
    if not clip_box:
        return None

    def to_lamp(v):
        a = (float(v[0]), -float(v[2]), float(v[1]))  # CryEngine -> Blender axes
        return tuple(_dot(row, a) for row in lamp_from_light)

    e0, e1, e2 = (to_lamp(axis) for axis in clip_box["axes"])
    volume = _dot(e0, _cross(e1, e2))
    if abs(volume) <= 1e-12:
        return None
    # Rows of the inverse of the matrix with columns e0, e1, e2.
    to_box = tuple(tuple(c / volume for c in row) for row in (_cross(e1, e2), _cross(e2, e0), _cross(e0, e1)))
    return {
        "origin": to_lamp(clip_box["origin"]),
        "to_box": to_box,
        "fade_min": tuple(float(v) for v in clip_box["fade_min"]),
        "fade_max": tuple(float(v) for v in clip_box["fade_max"]),
    }


def _low_face(u: float, fade_min: float) -> float:
    """``saturate(u / fade_min)``; a zero fade is the hard face ``u > 0``."""
    return min(max(u / fade_min, 0.0), 1.0) if fade_min > 0.0 else float(u > 0.0)


def _high_face(u: float, fade_max: float) -> float:
    """``saturate((1 - u) / (1 - fade_max))``; a fade of 1 is the hard face ``u < 1``."""
    return min(max((1.0 - u) / (1.0 - fade_max), 0.0), 1.0) if fade_max < 1.0 else float(u < 1.0)


def clip_box_factor(box: dict, p) -> float:
    """The engine's ``LightBoxFade`` at point ``p`` of the lamp's frame (reference for tests)."""
    d = tuple(p[i] - box["origin"][i] for i in range(3))
    product = 1.0
    for k in range(3):
        u = _dot(box["to_box"][k], d)
        product *= _low_face(u, box["fade_min"][k]) * _high_face(u, box["fade_max"][k])
    return product * product


def shaded_point(node_tree):
    """Add the nodes of the lit point in the lamp's frame; return its output socket.

    ``Texture Coordinate > Object + (World -> Object)(Geometry > Incoming) * Ray Length``
    (measured in Cycles 5.3.1, parented and turned lamp; exporter ``light_tree_point.rs``).
    """
    nodes, links = node_tree.nodes, node_tree.links
    transform = nodes.new("ShaderNodeVectorTransform")
    transform.vector_type, transform.convert_from, transform.convert_to = "VECTOR", "WORLD", "OBJECT"
    links.new(nodes.new("ShaderNodeNewGeometry").outputs["Incoming"], transform.inputs[0])
    to_point = _vector_math(node_tree, "SCALE", transform.outputs[0], (0.0, 0.0, 0.0))
    links.new(nodes.new("ShaderNodeLightPath").outputs["Ray Length"], to_point.inputs["Scale"])
    return _vector_math(node_tree, "ADD", nodes.new("ShaderNodeTexCoord").outputs["Object"], to_point.outputs[0]).outputs[0]


def gobo_uv(p, spot_size: float) -> tuple[float, float]:
    """The gobo texture coordinate of point ``p`` of the lamp's frame.

    The engine samples the projector texture at ``projectorMatrix * surfacePos``
    (``MergedTiledShading``): from the light's centre over the projector FOV.
    Cycles' own spot UV comes from the sampled point on the bulb, which blurs the
    gobo by the bulb size. Cycles' orientation is kept: ``u`` along the lamp's +X,
    ``v`` along +Y, ``0.5 + 0.5 (x, y) / (-z tan(spot_size / 2))``.
    """
    scale = -2.0 * math.tan(spot_size * 0.5) * p[2]
    return (p[0] / scale + 0.5, p[1] / scale + 0.5)


def build_gobo_uv(node_tree, spot_size: float):
    """Add the ``gobo_uv`` nodes of the shaded point; return the vector socket for the gobo image.

    The same graph as the exporter's ``scene.blend`` lamps (``light_tree_point.rs``).
    """
    nodes, links = node_tree.nodes, node_tree.links
    separate = nodes.new("ShaderNodeSeparateXYZ")
    links.new(shaded_point(node_tree), separate.inputs[0])
    depth = _math(node_tree, "MULTIPLY", separate.outputs["Z"], -2.0 * math.tan(spot_size * 0.5))
    combine = nodes.new("ShaderNodeCombineXYZ")
    for axis in ("X", "Y"):
        ratio = _math(node_tree, "DIVIDE", separate.outputs[axis], depth)
        links.new(_math(node_tree, "ADD", ratio, 0.5), combine.inputs[axis])
    return combine.outputs["Vector"]


def build_clip_box(node_tree, box: dict):
    """Add the clip-box nodes to a light's ``node_tree``; return the factor output socket.

    The box is tested at ``shaded_point`` (exporter ``light_tree_clip.rs``).
    """
    from_corner = _vector_math(node_tree, "SUBTRACT", shaded_point(node_tree), box["origin"]).outputs[0]
    product = None
    for k in range(3):
        u = _vector_math(node_tree, "DOT_PRODUCT", from_corner, box["to_box"][k]).outputs["Value"]
        fmin, fmax = box["fade_min"][k], box["fade_max"][k]
        low = _math(node_tree, "MULTIPLY", u, 1.0 / fmin, clamp=True) if fmin > 0.0 else _math(node_tree, "GREATER_THAN", u, 0.0)
        if fmax < 1.0:
            high = _math(node_tree, "MULTIPLY_ADD", u, -1.0 / (1.0 - fmax), 1.0 / (1.0 - fmax), clamp=True)
        else:
            high = _math(node_tree, "LESS_THAN", u, 1.0)
        for face in (low, high):
            product = face if product is None else _math(node_tree, "MULTIPLY", product, face)
    squared = _math(node_tree, "MULTIPLY", product, product)
    squared.node.name = CLIP_BOX_NODE
    return squared


def wire_light_strength(light_data, factors) -> None:
    """Drive the emission strength of ``light_data`` with the product of ``factors``.

    Each factor is a function ``node_tree -> output socket`` (``build_window``,
    ``build_planar_window``, ``build_clip_box``). No factor leaves the light alone.
    A gobo light (``StarBreaker Runtime Gobo`` group in its tree) keeps its gobo
    strength as a factor; any other light gets Emission -> Light Output.
    """
    if not factors:
        return
    light_data.use_nodes = True
    tree = light_data.node_tree
    gobo = next((n for n in tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.inputs.get("Strength")), None)
    if gobo is None:
        tree.nodes.clear()
    strength = None
    for factor in factors:
        socket = factor(tree)
        strength = socket if strength is None else _math(tree, "MULTIPLY", strength, socket)
    if gobo is None:
        emission = tree.nodes.new("ShaderNodeEmission")
        output = tree.nodes.new("ShaderNodeOutputLight")
        tree.links.new(emission.outputs["Emission"], output.inputs["Surface"])
        tree.links.new(strength, emission.inputs["Strength"])
        return
    scaled = _math(tree, "MULTIPLY", strength, gobo.inputs["Strength"].default_value)
    tree.links.new(scaled, gobo.inputs["Strength"])
