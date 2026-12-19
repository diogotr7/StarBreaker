"""System sky choice and star lamp (WOR-2463), with a stub bpy.

The choice comes from ``Data/skyboxes.json`` (only entries with ``world``); a
choice sets the world background as a package ``world`` does. Each entry's
``star`` gives the lamp's game-data colour and strength (WOR-2494).
"""

from contextlib import redirect_stdout
import importlib
from io import StringIO
import json
import math
from pathlib import Path
import sys
import tempfile
import types
import unittest

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
PKG = "sb_system_sky_addon"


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
    index = importlib.import_module(PKG + ".runtime.system_skybox_index")
    world = importlib.import_module(PKG + ".runtime.skybox_world")
    sky = importlib.import_module(PKG + ".runtime.system_sky")
    return index, world, sky


INDEX, WORLD, SKY = _load()


def _world(name):
    return {"kind": "skybox", "projection": "equirectangular",
            "environment": f"Data/Skies/{name}.world.exr", "strength": 1.0}


PYRO_STAR = {
    "entity": "pyroStar", "class": "EntityClassDefinition.SunLight", "position": [0.0, 0.0, 0.0],
    "color": [1.0, 0.708, 0.546], "params": {"dist1": 0.0, "intensity1": 2.0, "intensity2": 1.0},
}

DOC = {"skyboxes": [
    {"system": "pyro", "world": _world("pyro"), "star": PYRO_STAR},
    {"system": "nyx", "world": _world("nyx")},
    {"system": "stanton", "container": "Data/stanton_skybox.socpak", "error": "layered cards"},
]}


class _Named(dict):
    """A bpy collection: by-name lookup and ``new``."""

    def __init__(self, factory):
        super().__init__()
        self.factory = factory

    def new(self, name, *args, **kwargs):
        item = self.factory(name, *args, **kwargs)
        self[name] = item
        return item

    def remove(self, item):
        self.pop(item.name, None)


class _Socket:
    default_value = None


class _Node:
    def __init__(self, kind):
        self.kind, self.name, self.image = kind, kind, None
        self.inputs = {"Strength": _Socket(), "Color": _Socket(), "Vector": _Socket()}
        self.outputs = {"Generated": _Socket(), "Vector": _Socket(), "Color": _Socket()}


class _Nodes(dict):
    def new(self, kind):
        node = _Node(kind)
        self[f"{kind}.{len(self)}"] = node
        return _Renaming(self, node)


class _Renaming:
    """Re-keys the node in its tree when the code sets ``name``."""

    def __init__(self, nodes, node):
        object.__setattr__(self, "_nodes", nodes)
        object.__setattr__(self, "_node", node)

    def __getattr__(self, key):
        return getattr(self._node, key)

    def __setattr__(self, key, value):
        if key == "name":
            for old, node in list(self._nodes.items()):
                if node is self._node:
                    del self._nodes[old]
            self._nodes[value] = self._node
        setattr(self._node, key, value)


class _World(dict):
    def __init__(self, name):
        super().__init__()
        self.name, self.users, self.use_fake_user = name, 1, False
        nodes = _Nodes(Background=_Node("Background"))
        self.node_tree = types.SimpleNamespace(nodes=nodes, links=types.SimpleNamespace(new=lambda *a: None))


class _Image:
    def __init__(self, path):
        self.filepath = path
        self.colorspace_settings = types.SimpleNamespace(name="sRGB")

    def reload(self):
        pass


class _Light:
    def __init__(self, name, type):
        self.name, self.type, self.energy, self.users = name, type, 1.0, 0


class _Object:
    def __init__(self, name, data):
        self.name, self.data, self.rotation_euler = name, data, (0.0, 0.0, 0.0)
        data.users += 1


class _Scene(dict):
    """A scene: custom properties by key, ``world`` as an attribute."""

    world = None


class _SceneObjects(dict):
    def link(self, obj):
        self[obj.name] = obj


def _fake_bpy():
    data = types.SimpleNamespace(
        images=types.SimpleNamespace(load=lambda path, check_existing=True: _Image(path)),
        worlds=_Named(_World),
        lights=_Named(_Light),
        objects=_Named(_Object),
    )
    return types.SimpleNamespace(data=data)


class IndexTests(unittest.TestCase):
    def test_only_baked_systems_are_offered_sorted(self):
        skies = INDEX.parse_index(DOC)
        self.assertEqual([sky.system for sky in skies], ["nyx", "pyro"])
        self.assertEqual(skies[0].world.environment, "Data/Skies/nyx.world.exr")

    def test_star_gives_colour_and_strength(self):
        star = INDEX.parse_index(DOC)[1].star
        self.assertEqual((star.entity, star.color, star.intensity), ("pyroStar", (1.0, 0.708, 0.546), 2.0))
        # Engine sun rule: Blender sun strength = pi x the star's intensity.
        self.assertAlmostEqual(star.lamp_strength, math.pi * 2.0)
        self.assertIsNone(INDEX.parse_index(DOC)[0].star)  # an index from before the star record

    def test_bad_star_is_an_error(self):
        for star in ("x", {"color": [1, 1], "params": {"intensity1": 1}}, {"color": [1, 1, 1], "params": {}},
                     {"color": [1, 1, 1]}, {"color": [1, "a", 1], "params": {"intensity1": 1}}):
            with self.assertRaises(ValueError, msg=star):
                INDEX.parse_star(star)

    def test_system_star_of_the_chosen_system(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            (root / "Data").mkdir()
            (root / "Data/skyboxes.json").write_text(json.dumps(DOC))
            self.assertEqual(SKY.system_star(root, "pyro").color, (1.0, 0.708, 0.546))
            self.assertIsNone(SKY.system_star(root, "nyx"))
            self.assertIsNone(SKY.system_star(root, SKY.PACKAGE_WORLD))
            self.assertIsNone(SKY.system_star(None, "pyro"))

    def test_index_without_skyboxes_list_is_an_error(self):
        with self.assertRaisesRegex(ValueError, "skyboxes"):
            INDEX.parse_index({})

    def test_enum_offers_baked_skies_and_reports_bake_errors(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            self.assertEqual([item[0] for item in SKY.system_sky_items(root)], [SKY.PACKAGE_WORLD])
            (root / "Data").mkdir()
            (root / "Data/skyboxes.json").write_text(json.dumps(DOC))
            console = StringIO()
            with redirect_stdout(console):
                self.assertEqual([item[0] for item in SKY.system_sky_items(root)], [SKY.PACKAGE_WORLD, "nyx", "pyro"])
                SKY.system_sky_items(root)  # a panel redraw uses the cached index
            self.assertEqual(console.getvalue().splitlines(), [
                "[StarBreaker] WARNING: System sky 'stanton' did not bake: layered cards",
            ])
            self.assertEqual(SKY.system_sky_items(None), [SKY._PACKAGE_ITEM])

    def test_enum_numbers_do_not_move_when_a_system_is_added(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            (root / "Data").mkdir()
            (root / "Data/skyboxes.json").write_text(json.dumps(DOC))
            before = {item[0]: item[4] for item in SKY.system_sky_items(root)}
            more = {"skyboxes": DOC["skyboxes"] + [{"system": "castra", "world": _world("castra")}]}
            (root / "Data/skyboxes.json").write_text(json.dumps(more))
            SKY._INDEX_CACHE.clear()
            after = {item[0]: item[4] for item in SKY.system_sky_items(root)}
            self.assertEqual(after["PACKAGE"], 0)
            for system, number in before.items():
                self.assertEqual(after[system], number)
            self.assertEqual(len(set(after.values())), len(after))
            self.assertTrue(all(0 <= n < 2**31 for n in after.values()))


class WorldSwitchTests(unittest.TestCase):
    def setUp(self):
        self.bpy = _fake_bpy()
        self._saved = WORLD.bpy, SKY.bpy
        WORLD.bpy = SKY.bpy = self.bpy
        self.dir = tempfile.TemporaryDirectory()
        self.root = Path(self.dir.name)
        (self.root / "Data/Skies").mkdir(parents=True)
        (self.root / "Data/skyboxes.json").write_text(json.dumps(DOC))
        for name in ("nyx", "pyro", "package"):
            (self.root / f"Data/Skies/{name}.world.exr").write_bytes(b"")
        record = importlib.import_module(PKG + ".manifest").SkyboxWorldRecord.from_value(dict(_world("package"), strength=0.5))
        self.package = types.SimpleNamespace(
            export_root=self.root,
            package_name="Ship",
            scene=types.SimpleNamespace(world=record),
            resolve_path=lambda rel: self.root / rel,
        )
        self.context = types.SimpleNamespace(scene=_Scene())

    def tearDown(self):
        WORLD.bpy, SKY.bpy = self._saved
        self.dir.cleanup()

    def _environment(self):
        world = self.context.scene.world
        return world.node_tree.nodes["StarBreaker Skybox Environment"].image.filepath, world

    def test_choice_sets_the_world_background_and_back(self):
        SKY.apply_system_sky(self.context, self.package, "nyx")
        path, world = self._environment()
        self.assertEqual(Path(path), self.root / "Data/Skies/nyx.world.exr")
        self.assertEqual(world.name, "nyx System Sky")
        self.assertEqual(world.node_tree.nodes["Background"].inputs["Strength"].default_value, 1.0)

        SKY.apply_system_sky(self.context, self.package, "pyro")
        self.assertEqual(Path(self._environment()[0]), self.root / "Data/Skies/pyro.world.exr")

        SKY.apply_system_sky(self.context, self.package, SKY.PACKAGE_WORLD)
        path, world = self._environment()
        self.assertEqual(Path(path), self.root / "Data/Skies/package.world.exr")
        self.assertEqual(world.node_tree.nodes["Background"].inputs["Strength"].default_value, 0.5)

    def test_package_without_world_restores_the_world_that_was_active(self):
        self.package.scene.world = None
        own = self.bpy.data.worlds.new("World")
        self.context.scene.world = own
        SKY.apply_system_sky(self.context, self.package, "nyx")
        self.assertTrue(own.use_fake_user)  # survives a save while no scene uses it
        SKY.apply_system_sky(self.context, self.package, "pyro")
        SKY.apply_system_sky(self.context, self.package, SKY.PACKAGE_WORLD)
        self.assertIs(self.context.scene.world, own)
        self.assertFalse(own.use_fake_user)

    def test_package_without_world_restores_no_world(self):
        self.package.scene.world = None
        SKY.apply_system_sky(self.context, self.package, "nyx")
        SKY.apply_system_sky(self.context, self.package, SKY.PACKAGE_WORLD)
        self.assertIsNone(self.context.scene.world)

    def test_switching_back_reuses_the_system_world(self):
        SKY.apply_system_sky(self.context, self.package, "nyx")
        nyx = self.context.scene.world
        SKY.apply_system_sky(self.context, self.package, "pyro")
        SKY.apply_system_sky(self.context, self.package, "nyx")
        self.assertIs(self.context.scene.world, nyx)
        self.assertEqual(sorted(self.bpy.data.worlds), ["nyx System Sky", "pyro System Sky"])

    def test_unbaked_system_is_an_error(self):
        with self.assertRaises(KeyError):
            SKY.apply_system_sky(self.context, self.package, "stanton")


class StarLampTests(unittest.TestCase):
    def setUp(self):
        self.bpy = _fake_bpy()
        self._saved = SKY.bpy
        SKY.bpy = self.bpy
        self.scene = types.SimpleNamespace(collection=types.SimpleNamespace(objects=_SceneObjects()))

    def tearDown(self):
        SKY.bpy = self._saved

    def _minus_z(self, euler):
        theta, _, phi = euler
        return (-math.sin(phi) * math.sin(theta), math.cos(phi) * math.sin(theta), -math.cos(theta))

    def test_ball_lit_side_is_the_lit_side_of_the_ship(self):
        # Blender's direction ball: x is screen right, y screen up, z toward the viewer;
        # the ball is lit from where the vector points. The sun lamp shines along -Z,
        # so the light travels opposite to the ship side that should be lit (WOR-2601).
        cases = {
            (0, 1, 0): (0, 0, -1),  # ball lit from the top: the ship's +Z side is lit
            (0, 0, 1): (-1, 0, 0),  # ball lit from the front: the +X side is lit
            (1, 0, 0): (0, -1, 0),  # ball lit from the right: the +Y side is lit
            (0, 2, 0): (0, 0, -1),
        }
        for ball, travel in cases.items():
            for got, want in zip(self._minus_z(SKY.star_rotation(ball)), travel):
                self.assertAlmostEqual(got, want, msg=f"ball {ball}")
        with self.assertRaises(ValueError):
            SKY.star_rotation((0, 0, 0))

    def test_lamp_follows_the_settings_and_is_removed_when_off(self):
        lamp = SKY.sync_star_lamp(self.scene, True, 3.0, (1.0, 0.0, 0.0), (1.0, 1.0, 1.0))
        self.assertEqual((lamp.data.type, lamp.data.energy), ("SUN", 3.0))
        self.assertIn(SKY.STAR_LAMP_NAME, self.scene.collection.objects)
        self.assertIs(SKY.sync_star_lamp(self.scene, True, 5.0, (0.0, 0.0, -1.0), (1.0, 0.7, 0.5)), lamp)
        self.assertEqual((lamp.data.energy, lamp.data.color), (5.0, (1.0, 0.7, 0.5)))
        SKY.sync_star_lamp(self.scene, False, 5.0, (0.0, 0.0, -1.0), (1.0, 0.7, 0.5))
        self.assertNotIn(SKY.STAR_LAMP_NAME, self.bpy.data.objects)

    def test_scene_sun_is_a_visible_sun_lamp_other_than_the_star_lamp(self):
        # WOR-2621: a System Sky choice turns the Star Lamp on only when this is False.
        def light(name, kind, hide_render=False):
            return types.SimpleNamespace(name=name, type="LIGHT", hide_render=hide_render,
                                         data=types.SimpleNamespace(type=kind))

        mesh = types.SimpleNamespace(name="Hull", type="MESH", hide_render=False, data=None)
        cases = {
            "no lights": ([mesh], False),
            "point and spot": ([mesh, light("p", "POINT"), light("s", "SPOT")], False),
            "only the star lamp": ([light(SKY.STAR_LAMP_NAME, "SUN")], False),
            "sun hidden from the render": ([light("sun", "SUN", hide_render=True)], False),
            "a scene sun": ([mesh, light("sun", "SUN")], True),
        }
        for label, (objects, want) in cases.items():
            self.assertIs(SKY.scene_has_sun(types.SimpleNamespace(objects=objects)), want, label)


class _Timers:
    def __init__(self):
        self.registered = []

    def register(self, fn, first_interval=0.0):
        self.registered.append(fn)

    def is_registered(self, fn):
        return fn in self.registered

    def fire(self):
        """Run each timer once, as Blender does; drop the ones that return None."""
        for fn in list(self.registered):
            if fn() is None:
                self.registered.remove(fn)


class _CountingObject(_Object):
    writes = 0

    def __setattr__(self, key, value):
        if key == "rotation_euler" and key in self.__dict__:  # not the new object's default
            type(self).writes += 1
        object.__setattr__(self, key, value)


class StarDirectionDragTests(unittest.TestCase):
    """WOR-2600: dragging the direction relights the scene once, when the drag stops."""

    def setUp(self):
        self.bpy = _fake_bpy()
        self.bpy.data.objects = _Named(_CountingObject)
        _CountingObject.writes = 0
        self.timers = _Timers()
        self.bpy.app = types.SimpleNamespace(timers=self.timers, background=False)
        self.scene = types.SimpleNamespace(
            name="Scene", collection=types.SimpleNamespace(objects=_SceneObjects()), direction=(0.0, 0.0, -1.0))
        self.bpy.data.scenes = {"Scene": self.scene}
        self.now = 0.0
        self._saved = SKY.bpy, SKY.monotonic
        SKY.bpy, SKY.monotonic = self.bpy, lambda: self.now

    def tearDown(self):
        SKY.bpy, SKY.monotonic = self._saved

    def _apply(self, scene):
        SKY.sync_star_lamp(scene, True, 3.0, scene.direction, (1.0, 1.0, 1.0))

    def test_a_drag_writes_the_lamp_rotation_once(self):
        for step in range(10):  # one update per drag step; the UI runs timers between them
            self.scene.direction = (math.sin(step), 0.0, -math.cos(step))
            SKY.settle_direction(self.scene, "star", self._apply)
            self.now += 0.05
            self.timers.fire()
        self.assertEqual(_CountingObject.writes, 0)
        self.assertEqual(len(self.timers.registered), 1)
        self.now += SKY.DIRECTION_SETTLE_SECONDS
        self.timers.fire()
        self.assertEqual(_CountingObject.writes, 1)
        self.assertEqual(self.timers.registered, [])
        lamp = self.bpy.data.objects[SKY.STAR_LAMP_NAME]
        self.assertEqual(lamp.rotation_euler, SKY.star_rotation(self.scene.direction))  # the last direction

    def test_two_balls_dragged_together_both_apply(self):
        applied = []
        SKY.settle_direction(self.scene, "star", lambda scene: applied.append("star"))
        self.now += 0.1
        SKY.settle_direction(self.scene, "fill", lambda scene: applied.append("fill"))
        self.now += SKY.DIRECTION_SETTLE_SECONDS - 0.05
        self.timers.fire()
        self.assertEqual(applied, ["star"])  # the fill ball changed later: it still waits
        self.now += 0.1
        self.timers.fire()
        self.assertEqual((applied, self.timers.registered), (["star", "fill"], []))

    def test_background_blender_applies_at_once(self):
        self.bpy.app.background = True
        SKY.settle_direction(self.scene, "star", self._apply)
        self.assertEqual((_CountingObject.writes, self.timers.registered), (1, []))


if __name__ == "__main__":
    unittest.main()
