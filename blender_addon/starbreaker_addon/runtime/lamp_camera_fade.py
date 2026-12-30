"""The engine's camera-distance fade of a lamp (WOR-1966), a Game match term.

The engine scales each light's uploaded colour on the CPU by its ``LightFadeParams`` and the
distance ``d`` from the light to the camera (measured on Clipper captures, WOR-1966; 76 same-lamp
pairs agree to 0.5 % rms):

    K = smoothstep(min, min + minFade, d) * (1 - smoothstep(max - maxFade, max, d))

The fields are the light record's ``fade_min_distance_m``, ``fade_min_fade_m``,
``fade_max_distance_m``, ``fade_max_fade_m`` (``docs/decomposed-export-contract.md``). A side whose
fields are missing or whose fade width is not > 0 applies no fade. Seated in a cockpit every lamp is
near the camera, so K dims them strongly; a physical lamp has no such term, so it runs in Game match
only (``blender_addon/AGENTS.md``, "Lighting mode").

``fade_window`` / ``camera_fade`` are the rule (bpy-free). ``apply_camera_fade`` builds it into a
lamp's node tree: a Value node driven by the world distance from the lamp to ``scene.camera`` (a
simple-expression driver: it follows a moved or switched camera and needs no Python auto-run; the
camera variables have a fallback value, because a variable that fails once, as in a scene with no
camera yet, marks the driver invalid and Blender never evaluates it again, WOR-2040), one
smoothstep Map Range per side, their product (node ``camera fade``) times the emission strength.
``lamp_game_terms`` mutes the link out of ``camera fade`` in Realistic, as it does the other terms.
``importer/area_lights.py`` calls it for each lamp with a record, in Game match. A lamp that already has
the fade of its record keeps it: a rebuild of every lamp took 146 s of a mode switch on the Polaris (WOR-4444).
"""

from __future__ import annotations

import math
from typing import Any

#: The factor node; ``lamp_game_terms.GAME_TERM_NODES`` lists it.
CAMERA_FADE_NODE = "camera fade"
DISTANCE_NODE = "camera distance"
APPLY_NODE = "camera fade apply"
_NEAR_NODE, _FAR_NODE = "camera fade near", "camera fade far"
_OWN_NODES = (CAMERA_FADE_NODE, DISTANCE_NODE, APPLY_NODE, _NEAR_NODE, _FAR_NODE)
_DISTANCE_PATH = f'nodes["{DISTANCE_NODE}"].outputs[0].default_value'
_DISTANCE_EXPRESSION = "sqrt((cx-lx)*(cx-lx)+(cy-ly)*(cy-ly)+(cz-lz)*(cz-lz))"

Side = tuple[float, float] | None


def fade_window(record: dict) -> tuple[Side, Side] | None:
    """``(near, far)`` edges ``(start, end)`` of a light record's fade; None when neither side fades."""

    def side(distance_key: str, width_key: str, sign: float) -> Side:
        distance, width = record.get(distance_key), record.get(width_key)
        if distance is None or width is None or float(width) <= 0.0:
            return None
        edges = (float(distance), float(distance) + sign * float(width))
        return (min(edges), max(edges))

    near = side("fade_min_distance_m", "fade_min_fade_m", 1.0)
    far = side("fade_max_distance_m", "fade_max_fade_m", -1.0)
    return None if near is None and far is None else (near, far)


def _smoothstep(edges: tuple[float, float], d: float) -> float:
    t = min(max((d - edges[0]) / (edges[1] - edges[0]), 0.0), 1.0)
    return t * t * (3.0 - 2.0 * t)


def camera_fade(window: tuple[Side, Side], d: float) -> float:
    """K at lamp-to-camera distance ``d`` for a ``fade_window``."""
    near, far = window
    return (1.0 if near is None else _smoothstep(near, d)) * (1.0 if far is None else 1.0 - _smoothstep(far, d))


def _strength_socket(tree: Any) -> Any:
    """The emission strength input: the gobo group's ``Strength``, else the Emission node's (made if none)."""
    nodes = tree.nodes
    gobo = next((n for n in nodes if n.bl_idname == "ShaderNodeGroup" and n.inputs.get("Strength")), None)
    if gobo is not None:
        return gobo.inputs["Strength"]
    emission = next((n for n in nodes if n.bl_idname == "ShaderNodeEmission"), None)
    if emission is None:
        nodes.clear()
        emission = nodes.new("ShaderNodeEmission")
        output = nodes.new("ShaderNodeOutputLight")
        tree.links.new(emission.outputs["Emission"], output.inputs["Surface"])
    return emission.inputs["Strength"]


def remove_camera_fade(light_data: Any) -> None:
    """Take a previous ``apply_camera_fade`` out of the lamp tree (the strength input as it was)."""
    tree = getattr(light_data, "node_tree", None)
    apply = tree.nodes.get(APPLY_NODE) if tree is not None else None
    if apply is None:
        return
    animation = tree.animation_data
    if animation is not None:
        for curve in [c for c in animation.drivers if c.data_path == _DISTANCE_PATH]:
            animation.drivers.remove(curve)
    source = apply.inputs[0].links[0].from_socket if apply.inputs[0].links else None
    for link in list(apply.outputs[0].links):
        target = link.to_socket
        if source is not None:
            tree.links.new(source, target)
        else:
            target.default_value = apply.inputs[0].default_value
    for name in _OWN_NODES:
        node = tree.nodes.get(name)
        if node is not None:
            tree.nodes.remove(node)


def _source(socket: Any) -> str | None:
    """Name of the node that feeds ``socket`` through a link that is not muted."""
    return next((link.from_node.name for link in socket.links if not link.is_muted), None)


def _has_side(tree: Any, name: str, edges: Side) -> bool:
    node = tree.nodes.get(name)
    if node is None or edges is None:
        return node is None and edges is None
    return _source(node.inputs["Value"]) == DISTANCE_NODE and all(
        math.isclose(node.inputs[key].default_value, value, rel_tol=1e-6)  # the sockets are 32-bit
        for key, value in zip(("From Min", "From Max"), edges))


def _has_distance_driver(tree: Any, lamp: Any) -> bool:
    animation = tree.animation_data
    curve = next((c for c in animation.drivers if c.data_path == _DISTANCE_PATH), None) if animation else None
    if curve is None or not curve.driver.is_valid or curve.driver.expression != _DISTANCE_EXPRESSION:
        return False
    # A copied lamp can still read the first lamp; a driver from before WOR-2040 has no fallback.
    return all(v.targets[0].use_fallback_value if v.type == "CONTEXT_PROP" else v.targets[0].id == lamp
               for v in curve.driver.variables)


def _has_camera_fade(lamp: Any, window: tuple[Side, Side]) -> bool:
    """True when ``lamp``'s tree already holds the working fade of ``window``."""
    tree = getattr(lamp.data, "node_tree", None)
    apply = tree.nodes.get(APPLY_NODE) if tree is not None else None
    fade = tree.nodes.get(CAMERA_FADE_NODE) if apply is not None else None
    if fade is None or lamp.data.users > 1 or not apply.outputs[0].links:
        return False
    sides = [name for name, edges in zip((_NEAR_NODE, _FAR_NODE), window) if edges]
    return (_source(apply.inputs[1]) == CAMERA_FADE_NODE
            and [_source(socket) for socket in fade.inputs[:len(sides)]] == sides
            and _has_side(tree, _NEAR_NODE, window[0]) and _has_side(tree, _FAR_NODE, window[1])
            and _has_distance_driver(tree, lamp))


def _drive_distance(tree: Any, node: Any, lamp: Any) -> None:
    driver = node.outputs[0].driver_add("default_value").driver
    driver.type = "SCRIPTED"
    for index, axis in enumerate("xyz"):
        camera = driver.variables.new()
        camera.name, camera.type = f"c{axis}", "CONTEXT_PROP"
        camera.targets[0].context_property = "ACTIVE_SCENE"
        camera.targets[0].data_path = f"camera.matrix_world[3][{index}]"
        camera.targets[0].use_fallback_value = True  # no scene camera: stay valid (WOR-2040)
        camera.targets[0].fallback_value = 0.0
        own = driver.variables.new()
        own.name, own.type = f"l{axis}", "TRANSFORMS"
        own.targets[0].id = lamp
        own.targets[0].transform_type = f"LOC_{axis.upper()}"
        own.targets[0].transform_space = "WORLD_SPACE"
    driver.expression = _DISTANCE_EXPRESSION


def _side_node(tree: Any, name: str, distance: Any, edges: tuple[float, float], to: tuple[float, float]) -> Any:
    node = tree.nodes.new("ShaderNodeMapRange")
    node.name = node.label = name
    node.interpolation_type = "SMOOTHSTEP"
    tree.links.new(distance, node.inputs["Value"])
    for key, value in zip(("From Min", "From Max", "To Min", "To Max"), (*edges, *to)):
        node.inputs[key].default_value = value
    return node.outputs["Result"]


def apply_camera_fade(lamp: Any, record: dict) -> bool:
    """Give ``lamp``'s tree the camera fade of ``record``; False for a lamp with no fade."""
    window = fade_window(record)
    if window is not None and _has_camera_fade(lamp, window):
        return True
    remove_camera_fade(lamp.data)
    if window is None:
        return False
    if lamp.data.users > 1:
        lamp.data = lamp.data.copy()  # the distance driver reads this lamp's own position
    light_data = lamp.data
    light_data.use_nodes = True
    tree = light_data.node_tree
    target = _strength_socket(tree)
    distance_node = tree.nodes.new("ShaderNodeValue")
    distance_node.name = distance_node.label = DISTANCE_NODE
    distance = distance_node.outputs[0]
    near, far = window
    sides = [_side_node(tree, _NEAR_NODE, distance, near, (0.0, 1.0))] if near else []
    sides += [_side_node(tree, _FAR_NODE, distance, far, (1.0, 0.0))] if far else []
    fade = tree.nodes.new("ShaderNodeMath")
    fade.operation = "MULTIPLY"
    fade.inputs[1].default_value = 1.0
    for index, side in enumerate(sides):
        tree.links.new(side, fade.inputs[index])
    fade.name = fade.label = CAMERA_FADE_NODE
    apply = tree.nodes.new("ShaderNodeMath")
    apply.operation = "MULTIPLY"
    apply.name = apply.label = APPLY_NODE
    if target.links:
        tree.links.new(target.links[0].from_socket, apply.inputs[0])
    else:
        apply.inputs[0].default_value = target.default_value
    tree.links.new(fade.outputs[0], apply.inputs[1])
    # Last: an edit that reaches the output of a tree, or any edit of a tree with a driver, costs a walk
    # through every node tree of the file (WOR-4444).
    tree.links.new(apply.outputs[0], target)
    _drive_distance(tree, distance_node, lamp)
    return True
