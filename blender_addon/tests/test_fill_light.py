"""Fill Light (WOR-2622): a world-node disc, with a stub bpy node tree.

The tests evaluate the built nodes for one ray: the disc must sit where the
Star Lamp ball convention puts the light (WOR-2601), be absent from camera rays,
give ``strength`` W/m² of irradiance, and keep the world's own background.
"""

import importlib
import math
from pathlib import Path
import sys
import types
import unittest

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
PKG = "sb_fill_light_addon"


def _load():
    addon = types.ModuleType(PKG)
    addon.__path__ = [str(ADDON)]
    runtime = types.ModuleType(PKG + ".runtime")  # skip runtime/__init__ (bpy-heavy)
    runtime.__path__ = [str(ADDON / "runtime")]
    sys.modules[PKG] = addon
    sys.modules[runtime.__name__] = runtime
    sys.modules.setdefault("bpy", types.ModuleType("bpy"))
    if "mathutils" not in sys.modules:  # runtime/constants builds two axis constants
        mathutils = types.ModuleType("mathutils")
        mathutils.Matrix = type("Matrix", (tuple,), {"inverted": lambda self: self})
        mathutils.Quaternion = tuple
        sys.modules["mathutils"] = mathutils
    return importlib.import_module(PKG + ".runtime.fill_light")


FILL = _load()

_SOCKETS = {  # bl_idname -> (inputs, outputs); a name list, also indexable by position
    "ShaderNodeTexCoord": ([], ["Generated"]),
    "ShaderNodeVectorMath": (["A", "B"], ["Vector", "Value"]),
    "ShaderNodeMath": (["A", "B"], ["Value"]),
    "ShaderNodeLightPath": ([], ["Is Camera Ray"]),
    "ShaderNodeBackground": (["Color", "Strength"], ["Background"]),
    "ShaderNodeAddShader": (["A", "B"], ["Shader"]),
    "ShaderNodeOutputWorld": (["Surface"], []),
}


class _Link:
    def __init__(self, from_socket, to_socket):
        self.from_socket, self.from_node, self.to_socket = from_socket, from_socket.node, to_socket


class _Socket:
    def __init__(self, node, name):
        self.node, self.name, self.links, self.default_value = node, name, [], None

    @property
    def is_linked(self):
        return bool(self.links)


class _Sockets(list):
    def __getitem__(self, key):
        if isinstance(key, str):
            return next(socket for socket in self if socket.name == key)
        return super().__getitem__(key)


class _Node:
    def __init__(self, bl_idname):
        self.bl_idname, self.name, self.label = bl_idname, bl_idname, ""
        self.operation, self.use_clamp, self.is_active_output = None, False, False
        ins, outs = _SOCKETS[bl_idname]
        self.inputs = _Sockets(_Socket(self, n) for n in ins)
        self.outputs = _Sockets(_Socket(self, n) for n in outs)


class _Nodes(list):
    def new(self, bl_idname):
        node = _Node(bl_idname)
        self.append(node)
        return node

    def get(self, name):
        return next((node for node in self if node.name == name), None)

    def remove(self, node):
        for socket in node.inputs:
            socket.links.clear()
        for other in self:
            for socket in other.inputs:
                socket.links[:] = [link for link in socket.links if link.from_node is not node]
        list.remove(self, node)


class _Links:
    def new(self, from_socket, to_socket):
        to_socket.links[:] = [_Link(from_socket, to_socket)]  # an input takes one link


class _Tree:
    def __init__(self):
        self.nodes, self.links = _Nodes(), _Links()


def _package_world():
    """A world as a package or sky builds it: Background -> active World Output."""
    tree = _Tree()
    background = tree.nodes.new("ShaderNodeBackground")
    output = tree.nodes.new("ShaderNodeOutputWorld")
    output.is_active_output = True
    tree.links.new(background.outputs["Background"], output.inputs["Surface"])
    return types.SimpleNamespace(name="World", use_nodes=True, node_tree=tree), background, output


def _value(socket, ray, camera):
    """Evaluate a socket of the stub tree for a ray direction and the Is Camera Ray flag."""
    if not socket.is_linked:
        return socket.default_value
    out = socket.links[0].from_socket
    node, args = out.node, [_value(s, ray, camera) for s in out.node.inputs]
    kind = node.bl_idname
    if kind == "ShaderNodeTexCoord":
        return tuple(2.0 * c for c in ray)  # not unit length: the tree must normalise
    if kind == "ShaderNodeLightPath":
        return 1.0 if camera else 0.0
    if kind == "ShaderNodeVectorMath" and node.operation == "NORMALIZE":
        length = math.sqrt(sum(c * c for c in args[0]))
        return tuple(c / length for c in args[0])
    if kind == "ShaderNodeVectorMath" and node.operation == "DOT_PRODUCT":
        return sum(a * b for a, b in zip(args[0], args[1]))
    if kind == "ShaderNodeMath":
        a, b = args
        result = {"GREATER_THAN": float(a > b), "SUBTRACT": a - b, "MULTIPLY": a * b}[node.operation]
        return min(1.0, max(0.0, result)) if node.use_clamp else result
    if kind == "ShaderNodeBackground":
        return [(node, args[1], args[0])]  # emitting closures: (node, strength, colour)
    if kind == "ShaderNodeAddShader":
        return (args[0] or []) + (args[1] or [])
    raise AssertionError(f"unexpected node {kind}")


def _closures(output, ray, camera=False):
    """The closures that emit for the ray (a zero-strength disc emits nothing)."""
    return [c for c in _value(output.inputs["Surface"], ray, camera) if c[1] != 0.0]


def _disc_strength(output, background, ray, camera=False):
    return sum(s for node, s, _ in _closures(output, ray, camera) if node is not background)


class FillLightTests(unittest.TestCase):
    def setUp(self):
        self._saved = FILL.bpy
        self.bpy = types.SimpleNamespace(data=types.SimpleNamespace(worlds=None))
        FILL.bpy = self.bpy
        self.world, self.background, self.output = _package_world()
        self.scene = types.SimpleNamespace(world=self.world)

    def tearDown(self):
        FILL.bpy = self._saved

    def test_disc_sits_where_the_star_lamp_ball_convention_puts_the_light(self):
        cases = {  # ball value -> the ship side that is lit (WOR-2601)
            (0, 1, 0): (0, 0, 1),  # ball lit from the top: +Z
            (0, 0, 1): (1, 0, 0),  # front: +X
            (1, 0, 0): (0, 1, 0),  # right: +Y
        }
        for ball, side in cases.items():
            FILL.sync_fill_light(self.scene, True, 2.0, ball, (1.0, 1.0, 1.0))
            self.assertGreater(_disc_strength(self.output, self.background, side), 0.0, msg=f"ball {ball}")
            away = tuple(-c for c in side)
            self.assertEqual(_disc_strength(self.output, self.background, away), 0.0, msg=f"ball {ball}")

    def test_camera_rays_do_not_see_the_disc(self):
        FILL.sync_fill_light(self.scene, True, 2.0, (0, 1, 0), (1.0, 1.0, 1.0))
        self.assertGreater(_disc_strength(self.output, self.background, (0, 0, 1)), 0.0)
        self.assertEqual(_disc_strength(self.output, self.background, (0, 0, 1), camera=True), 0.0)

    def test_strength_is_irradiance_and_the_colour_is_the_setting(self):
        FILL.sync_fill_light(self.scene, True, 3.0, (0, 1, 0), (1.0, 0.5, 0.25))
        radiance = _disc_strength(self.output, self.background, (0, 0, 1))
        half = math.radians(FILL.FILL_LIGHT_DISC_DEGREES) / 2.0
        solid_angle = 2.0 * math.pi * (1.0 - math.cos(half))
        self.assertAlmostEqual(radiance * solid_angle, 3.0)  # a small disc facing the surface
        colours = [c for node, _, c in _closures(self.output, (0, 0, 1)) if node is not self.background]
        self.assertEqual(colours, [(1.0, 0.5, 0.25, 1.0)])
        # Just inside and just outside the disc edge.
        inside = (math.sin(half * 0.99), 0.0, math.cos(half * 0.99))
        outside = (math.sin(half * 1.01), 0.0, math.cos(half * 1.01))
        self.assertGreater(_disc_strength(self.output, self.background, inside), 0.0)
        self.assertEqual(_disc_strength(self.output, self.background, outside), 0.0)

    def test_the_world_background_stays_and_comes_back_when_off(self):
        FILL.sync_fill_light(self.scene, True, 2.0, (0, 1, 0), (1.0, 1.0, 1.0))
        FILL.sync_fill_light(self.scene, True, 4.0, (1, 0, 0), (1.0, 1.0, 1.0))  # update, not a second disc
        kinds = [node.name for node in self.world.node_tree.nodes if node.name.startswith(FILL.FILL_NODE_PREFIX)]
        self.assertEqual(len(kinds), len(set(kinds)))
        backgrounds = [node for node, _, _ in _closures(self.output, (0, 0, 1), camera=True)]
        self.assertEqual(backgrounds, [self.background])  # the camera sees the world as before
        FILL.sync_fill_light(self.scene, False, 4.0, (1, 0, 0), (1.0, 1.0, 1.0))
        self.assertEqual([node.name for node in self.world.node_tree.nodes], ["ShaderNodeBackground", "ShaderNodeOutputWorld"])
        self.assertIs(self.output.inputs["Surface"].links[0].from_node, self.background)

    def test_a_rebuilt_world_surface_goes_under_the_disc(self):
        # A System Sky change relinks a new Background to the output; the panel syncs again.
        FILL.sync_fill_light(self.scene, True, 2.0, (0, 1, 0), (1.0, 1.0, 1.0))
        tree = self.world.node_tree
        sky = tree.nodes.new("ShaderNodeBackground")
        tree.links.new(sky.outputs["Background"], self.output.inputs["Surface"])
        FILL.sync_fill_light(self.scene, True, 2.0, (0, 1, 0), (1.0, 1.0, 1.0))
        under = [node for node, _, _ in _closures(self.output, (0, 0, 1), camera=True)]
        self.assertEqual(under, [sky])
        self.assertGreater(_disc_strength(self.output, sky, (0, 0, 1)), 0.0)

    def test_off_with_no_world_makes_none(self):
        self.scene.world = None
        FILL.sync_fill_light(self.scene, False, 2.0, (0, 1, 0), (1.0, 1.0, 1.0))
        self.assertIsNone(self.scene.world)

    def test_zero_direction_is_an_error(self):
        with self.assertRaises(ValueError):
            FILL.sync_fill_light(self.scene, True, 2.0, (0, 0, 0), (1.0, 1.0, 1.0))


if __name__ == "__main__":
    unittest.main()
