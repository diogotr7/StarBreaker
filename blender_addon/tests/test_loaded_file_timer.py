"""What the add-on does after a file opens or a package is appended (``ui.py``), without Blender."""

from __future__ import annotations

import ast
import types
import unittest
from pathlib import Path


ADDON_ROOT = Path(__file__).resolve().parents[1]


def _load_ui_function(name: str, *others: str):
    """The function ``name`` of ``ui.py`` and its namespace, with the functions ``others`` that it calls."""
    ui_path = ADDON_ROOT / "starbreaker_addon" / "ui.py"
    source = ui_path.read_text(encoding="utf-8")
    tree = ast.parse(source)

    namespace: dict = {
        "_LOAD_TOKEN": 1,
        "_CONTROL_PROP_SYNCING": False,
        "PROP_PACKAGE_NAME": "starbreaker_package_name",
        "PROP_PACKAGE_ROOT": "starbreaker_package_root",
        "PROP_PALETTE_ID": "starbreaker_palette_id",
        "PROP_SHARED_GLOW_CONTROL_JSON": "starbreaker_shared_glow_control",
        "refresh_shared_glow_targets": lambda _root: None,
        "SCENE_ENGINE_GLOW_PROP": "starbreaker_engine_glow_strength",
        "SCENE_ENGINE_GLOW_ON_PROP": "starbreaker_engine_glow_on",
        "SCENE_SHARED_GLOW_PROP": "starbreaker_shared_glow_strength",
        "SCENE_WEAR_STRENGTH_PROP": "starbreaker_wear_strength",
        "bpy": types.SimpleNamespace(
            context=types.SimpleNamespace(scene=types.SimpleNamespace(cycles=None)),
            data=types.SimpleNamespace(objects=[]),
            app=types.SimpleNamespace(timers=types.SimpleNamespace(register=lambda *args, **kwargs: None)),
        ),
    }
    for node in ast.walk(tree):
        if isinstance(node, ast.FunctionDef) and node.name in (name, *others):
            func_source = ast.get_source_segment(source, node)
            if func_source:
                exec(compile(ast.parse(func_source), str(ui_path), "exec"), namespace)  # noqa: S102
    return namespace[name], namespace


def _load_loaded_package_roots():
    roots_func, namespace = _load_ui_function("_loaded_package_roots")
    depth_func, _ = _load_ui_function("_object_parent_depth")
    namespace["_object_parent_depth"] = depth_func
    return roots_func, namespace


def _load_open_view3d_sidebar():
    return _load_ui_function("_open_view3d_sidebar")


def _load_sync_scene_package_controls():
    return _load_ui_function("_sync_scene_package_controls")


class _MockObject(dict):
    def __init__(self, name: str, **props):
        super().__init__(props)
        self.name = name
        self.parent = None
        self.selected = False

    def select_set(self, value: bool) -> None:
        self.selected = value


class LoadedFileTimerTests(unittest.TestCase):
    def timer(self, *roots: object):
        """``_loaded_file_timer`` in a scene with ``roots``, and what it called."""
        timer, namespace = _load_ui_function("_loaded_file_timer")
        calls: list[tuple] = []
        cycles = object()
        namespace["bpy"].context = types.SimpleNamespace(scene=types.SimpleNamespace(cycles=cycles))
        namespace["match_viewport_denoise"] = lambda given: calls.append(("denoise", given is cycles))
        namespace["_loaded_package_roots"] = lambda _objects, max_depth=2: list(roots)
        namespace["_focus_loaded_package_root"] = lambda _context, root: calls.append(("focus", root.name))
        namespace["_deferred_focus_loaded_package_root"] = lambda name: calls.append(("focus again", name))
        namespace["_complete_packages"] = lambda _context, given: calls.extend(("complete", root.name) for root in given)
        namespace["bpy"].app.timers.register = lambda callback, **_when: callback()
        return timer, calls

    def test_each_package_is_completed_and_the_first_one_gets_the_focus(self) -> None:
        # WOR-2640: the viewport gets the denoise of F12.
        timer, calls = self.timer(_MockObject("A"), _MockObject("B"))
        self.assertIsNone(timer(1))
        self.assertEqual(calls, [("denoise", True), ("focus", "A"), ("focus again", "A"), ("complete", "A"), ("complete", "B")])

    def test_a_scene_with_no_package_is_left_alone(self) -> None:
        timer, calls = self.timer()
        timer(1)
        self.assertEqual(calls, [])

    def test_the_timer_of_a_file_that_is_closed_does_nothing(self) -> None:
        timer, calls = self.timer(_MockObject("A"))
        timer(0)
        self.assertEqual(calls, [])

    def test_an_appended_package_is_completed_as_one(self) -> None:
        timer, namespace = _load_ui_function("_appended_timer")
        root, calls = _MockObject("Ship.001"), []
        namespace["bpy"].context = types.SimpleNamespace(scene=types.SimpleNamespace(objects={"Ship.001": root}))
        namespace["_complete_packages"] = lambda _context, given, appended=False: calls.append((list(given), appended))
        timer(["Ship.001", "not linked to the scene"])
        self.assertEqual(calls, [([root], True)])

    def test_a_package_that_fails_does_not_stop_the_others_and_the_user_sees_its_name(self) -> None:
        complete_packages, namespace = _load_ui_function("_complete_packages", "_show_failed")
        calls, shown, traces = [], [], []

        def complete(_context, root, **options) -> None:
            calls.append((root.name, options))
            if root.name == "Bad":
                raise RuntimeError("no such mesh")

        namespace["complete_package"] = complete
        namespace["traceback"] = types.SimpleNamespace(print_exc=lambda: traces.append(True))
        namespace["old_export_ui"] = types.SimpleNamespace(show_lines=shown.append)
        complete_packages(None, [_MockObject("Bad"), _MockObject("Good")], appended=True)
        self.assertEqual(calls, [("Bad", {"appended": True}), ("Good", {"appended": True})])
        self.assertEqual(len(traces), 1)
        self.assertEqual(len(shown), 1)
        self.assertEqual(len(shown[0]), 1)
        self.assertIn("Bad", shown[0][0])
        self.assertIn("no such mesh", shown[0][0])

    def test_a_package_with_no_list_of_the_shared_glow_gets_one(self) -> None:
        # WOR-4563: the exporter writes none for a ship with a paint table, and the draw of the panel cannot.
        complete_packages, namespace = _load_ui_function("_complete_packages", "_show_failed")
        calls: list[str] = []
        namespace["complete_package"] = lambda _context, _root: None
        namespace["refresh_shared_glow_targets"] = lambda root: calls.append(root.name)
        complete_packages(None, [_MockObject("Ship"), _MockObject("Room", starbreaker_shared_glow_control="{}")])
        self.assertEqual(calls, ["Ship"])

    def test_no_message_when_each_package_is_complete(self) -> None:
        complete_packages, namespace = _load_ui_function("_complete_packages", "_show_failed")
        shown: list = []
        namespace["complete_package"] = lambda _context, _root: None
        namespace["old_export_ui"] = types.SimpleNamespace(show_lines=shown.append)
        complete_packages(None, [_MockObject("Good")])
        self.assertEqual(shown, [])


class PackageControlTests(unittest.TestCase):
    def test_loaded_package_roots_filters_by_parent_depth(self) -> None:
        loaded_package_roots, _namespace = _load_loaded_package_roots()

        shallow = _MockObject("Shallow", starbreaker_package_root=True)
        child = _MockObject("Child")
        child.parent = shallow
        deep_parent = _MockObject("DeepParent")
        deep_root_parent = _MockObject("DeepRootParent")
        deepest_parent = _MockObject("DeepestParent")
        too_deep = _MockObject("TooDeep", starbreaker_package_root=True)
        too_deep.parent = deep_parent
        deep_parent.parent = deep_root_parent
        deep_root_parent.parent = deepest_parent
        ignored = _MockObject("Ignored", starbreaker_package_root=False)

        roots = loaded_package_roots([too_deep, ignored, shallow], max_depth=2)

        self.assertEqual([obj.name for obj in roots], ["Shallow"])

    def test_open_view3d_sidebar_selects_starbreaker_category(self) -> None:
        open_view3d_sidebar, _namespace = _load_open_view3d_sidebar()

        class _MockRegion:
            def __init__(self, type: str):
                self.type = type
                self.active_panel_category = "View"

        class _MockSpace:
            def __init__(self):
                self.show_region_ui = False

        class _MockArea:
            def __init__(self, type: str):
                self.type = type
                self.regions = [_MockRegion("UI")]
                self.spaces = types.SimpleNamespace(active=_MockSpace())
                self.redraws = 0

            def tag_redraw(self) -> None:
                self.redraws += 1

        view3d = _MockArea("VIEW_3D")
        other = _MockArea("OUTLINER")
        context = types.SimpleNamespace(
            window=types.SimpleNamespace(screen=types.SimpleNamespace(areas=[view3d, other]))
        )

        open_view3d_sidebar(context)

        self.assertTrue(view3d.spaces.active.show_region_ui)
        self.assertEqual(view3d.regions[0].active_panel_category, "StarBreaker")
        self.assertEqual(view3d.redraws, 1)

    def test_open_view3d_sidebar_leaves_an_undrawn_sidebar_for_the_retry(self) -> None:
        # Blender 5.3.1: a sidebar that has not drawn yet reports "UNSUPPORTED" and its
        # active_panel_category is read-only until the first draw (WOR-1480). The caller's
        # deferred retry selects the tab after the redraw; no write is attempted now.
        open_view3d_sidebar, _namespace = _load_open_view3d_sidebar()
        writes: list[str] = []

        class _UndrawnRegion:
            type = "UI"

            @property
            def active_panel_category(self) -> str:
                return "UNSUPPORTED"

            @active_panel_category.setter
            def active_panel_category(self, value: str) -> None:
                writes.append(value)
                raise AttributeError('bpy_struct: attribute "active_panel_category" from "Region" is read-only')

        area = types.SimpleNamespace(
            type="VIEW_3D",
            regions=[_UndrawnRegion()],
            spaces=types.SimpleNamespace(active=types.SimpleNamespace(show_region_ui=False)),
            tag_redraw=lambda: None,
        )
        context = types.SimpleNamespace(window=types.SimpleNamespace(screen=types.SimpleNamespace(areas=[area])))

        open_view3d_sidebar(context)

        self.assertTrue(area.spaces.active.show_region_ui)
        self.assertEqual(writes, [])

    def test_sync_scene_package_controls_defers_root_values(self) -> None:
        sync_controls, namespace = _load_sync_scene_package_controls()
        scene = types.SimpleNamespace(
            starbreaker_engine_glow_strength=3.0,
            starbreaker_engine_glow_on=False,
            starbreaker_shared_glow_strength=1.0,
            starbreaker_wear_strength=0.0,
        )
        context = types.SimpleNamespace(scene=scene)
        package_root = _MockObject("Root", starbreaker_package_root=True)
        scheduled: list[tuple[object, float, bool]] = []
        namespace["engine_glow_control_enabled"] = lambda _root: True
        namespace["engine_glow_strength"] = lambda _root: 0.0
        namespace["engine_glow_on"] = lambda _root: True
        namespace["shared_glow_control_enabled"] = lambda _root: True
        namespace["shared_glow_strength"] = lambda _root: 2.5
        namespace["PROP_PACKAGE_WEAR"] = "starbreaker_wear_strength"
        namespace["_loaded_package_roots"] = lambda _objects: []
        namespace["package_wear"] = lambda _root: 0.5
        namespace["bpy"].app.timers.register = (
            lambda callback, *, first_interval=0.0, persistent=False: scheduled.append(
                (callback, first_interval, persistent)
            )
        )

        sync_controls(context, package_root)

        self.assertEqual(scene.starbreaker_engine_glow_strength, 3.0)
        self.assertEqual(scene.starbreaker_shared_glow_strength, 1.0)
        self.assertEqual(len(scheduled), 1)
        self.assertEqual(scheduled[0][1:], (0.0, False))

        callback = scheduled[0][0]
        self.assertIsNone(callback())
        self.assertEqual(scene.starbreaker_engine_glow_strength, 0.0)
        self.assertIs(scene.starbreaker_engine_glow_on, True)
        self.assertEqual(scene.starbreaker_shared_glow_strength, 2.5)
        self.assertEqual(scene.starbreaker_wear_strength, 0.5)
        self.assertFalse(namespace["_CONTROL_PROP_SYNCING"])


if __name__ == "__main__":
    unittest.main()
