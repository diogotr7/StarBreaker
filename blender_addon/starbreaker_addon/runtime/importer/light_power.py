"""Engine light rule for Blender light power (bpy-free, WOR-1331).

Star Engine lights a surface at distance ``d`` with ``I * rb^2 / d^2``
(``I`` = authored intensity, ``rb`` = bulb radius, far field of
``attenuationTweak`` ``t``), and a Planar light with ``I * solid angle`` of
its rectangle. Blender's point light of power ``P`` gives ``P / (4 pi^2 d^2)``
(measured in Blender 5.3.1). So the power per unit intensity below keeps the
render in engine scene units. The Cycles window (``cycles_window``,
``build_window``) puts the engine's distance terms into the light's node tree;
it only uses the node tree it is given, so the module stays bpy-free.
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
        return math.pi ** 2 * float(width) * float(height)
    bulb, tweak = raw.get("bulb_radius_m"), raw.get("attenuation_tweak")
    if bulb is None or tweak is None:
        return None
    return 4.0 * math.pi ** 2 * float(bulb) ** 2 / float(tweak) ** 2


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
    where the game adds none; Cycles has no per-volume indirect gain to stand in.
    Rule: ``docs/engine-light-ambient-exposure-rule.md`` section 1, "Ambient lights".
    """
    return affects_surfaces(raw) and not is_ambient(raw)


#: Forced distance-fade fraction ``f`` of ``lightRadius``: full light out to
#: ``(1 - f) R``, 0 at ``R``. The engine uploads it per light from the CPU and the
#: data does not hold it; this is the stand-in the engine itself uses where it
#: computes the fade without the upload (rule section 1, "The fade fraction f",
#: WOR-1360). The exporter has the same constant (``light_power.rs``).
FORCED_FADE_FRACTION = 0.2


def cycles_window(blender_type: str, raw: dict) -> tuple[float, float, float] | None:
    """``(bulb_radius_m, attenuation_tweak, radius_m)`` of a lamp that gets the Cycles window.

    Rule section 2, "Cycles window": Omni / SoftOmni / Projector lights only.
    None for a Sun, an Area or an Ambient light, for an old package without the
    fields, and for a light whose power is zero or undefined (a field not > 0).
    """
    if blender_type not in ("POINT", "SPOT") or power_per_intensity(blender_type, raw) is None:
        return None
    values = tuple(raw.get(key) for key in ("bulb_radius_m", "attenuation_tweak", "radius_m"))
    if any(value is None or float(value) <= 0.0 for value in values):
        return None
    return tuple(float(value) for value in values)


def window_strength(window: tuple[float, float, float], d: float, fade_fraction: float = FORCED_FADE_FRACTION) -> float:
    """Emission strength at distance ``d``: ``phys(d) * fade(d) * (t d / rb)^2``.

    ``phys(d) = 1 / (1 + t max(d/rb - 1, 0))^2``, ``fade(d) = saturate((1 - d/R) / f)^2``.
    The last factor cancels the far-field ``rb^2 / t^2`` in the lamp power.
    """
    rb, t, radius = window
    phys = 1.0 / (1.0 + t * max(d / rb - 1.0, 0.0)) ** 2
    fade = min(max((1.0 - d / radius) / fade_fraction, 0.0), 1.0) ** 2
    return phys * fade * (t * d / rb) ** 2


def build_window(node_tree, window: tuple[float, float, float]):
    """Add the window nodes to a light's ``node_tree``; return the strength output socket.

    The same graph as the exporter's ``scene.blend`` lamps (``starbreaker-blend``
    ``light_tree.rs``): ``g = (t d/rb) / (1 + t max(d/rb - 1, 0))``,
    ``h = saturate((1 - d/R) / f)``, strength ``(g h)^2``, ``d`` = Light Path > Ray Length.
    """
    rb, t, radius = window
    f = FORCED_FADE_FRACTION
    nodes, links = node_tree.nodes, node_tree.links
    ray_length = nodes.new("ShaderNodeLightPath").outputs["Ray Length"]

    def math(operation, a, b=0.0, c=0.0, clamp=False):
        node = nodes.new("ShaderNodeMath")
        node.operation, node.use_clamp = operation, clamp
        for index, value in enumerate((a, b, c)):
            if isinstance(value, (int, float)):
                node.inputs[index].default_value = float(value)
            else:
                links.new(value, node.inputs[index])
        return node.outputs[0]

    gain = math("DIVIDE", math("MULTIPLY", ray_length, t / rb),
                math("MULTIPLY_ADD", math("MAXIMUM", math("MULTIPLY_ADD", ray_length, 1.0 / rb, -1.0), 0.0), t, 1.0))
    fade = math("MULTIPLY_ADD", ray_length, -1.0 / (radius * f), 1.0 / f, clamp=True)
    product = math("MULTIPLY", gain, fade)
    return math("MULTIPLY", product, product)


def wire_light_window(light_data, window: tuple[float, float, float]) -> None:
    """Drive the emission strength of ``light_data`` with the Cycles window.

    A gobo light (``StarBreaker Runtime Gobo`` group in its tree) keeps its gobo
    strength as a factor; any other light gets Emission -> Light Output.
    """
    light_data.use_nodes = True
    tree = light_data.node_tree
    gobo = next((n for n in tree.nodes if n.bl_idname == "ShaderNodeGroup" and n.inputs.get("Strength")), None)
    if gobo is None:
        tree.nodes.clear()
        emission = tree.nodes.new("ShaderNodeEmission")
        output = tree.nodes.new("ShaderNodeOutputLight")
        tree.links.new(emission.outputs["Emission"], output.inputs["Surface"])
        tree.links.new(build_window(tree, window), emission.inputs["Strength"])
        return
    scaled = tree.nodes.new("ShaderNodeMath")
    scaled.operation, scaled.use_clamp = "MULTIPLY", False
    scaled.inputs[1].default_value = gobo.inputs["Strength"].default_value
    tree.links.new(build_window(tree, window), scaled.inputs[0])
    tree.links.new(scaled.outputs[0], gobo.inputs["Strength"])
