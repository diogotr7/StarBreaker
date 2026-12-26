"""Tests for the load-post automatic material refresh timer behavior."""

from __future__ import annotations

import ast
import types
import unittest
from pathlib import Path


ADDON_ROOT = Path(__file__).resolve().parents[1]


def _load_ui_function(name: str):
    ui_path = ADDON_ROOT / "starbreaker_addon" / "ui.py"
    source = ui_path.read_text(encoding="utf-8")
    tree = ast.parse(source)

    namespace: dict = {
        "_AUTO_MATERIAL_REFRESH_SESSION": None,
        "_AUTO_MATERIAL_REFRESH_TOKEN": 1,
        "_CONTROL_PROP_SYNCING": False,
        "PROP_PACKAGE_NAME": "starbreaker_package_name",
        "PROP_PACKAGE_ROOT": "starbreaker_package_root",
        "PROP_PALETTE_ID": "starbreaker_palette_id",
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
        if isinstance(node, ast.FunctionDef) and node.name == name:
            func_source = ast.get_source_segment(source, node)
            if func_source:
                exec(compile(ast.parse(func_source), str(ui_path), "exec"), namespace)  # noqa: S102
                break
    return namespace[name], namespace


def _load_material_refresh_prompt_timer():
    return _load_ui_function("_material_refresh_prompt_timer")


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


class TestAutoRefreshPromptTimer(unittest.TestCase):
    def test_starts_the_batched_load_and_does_not_block(self) -> None:
        # WOR-2436: the load-post refresh runs in main-thread batches (a modal
        # operator), so Blender redraws and reads Esc between them.
        prompt_timer, namespace = _load_material_refresh_prompt_timer()
        root = _MockObject(
            "StarBreaker Test",
            starbreaker_package_root=True,
            starbreaker_package_name="Test Package",
            starbreaker_palette_id="palette/test",
        )
        refresh_calls: list[object] = []
        start_calls: list[tuple] = []
        focus_calls: list[object] = []
        deferred_focus_calls: list[tuple[object, float, bool]] = []

        namespace["bpy"].data.objects = [root]
        namespace["_get_prefs"] = lambda: object()
        namespace["_should_auto_refresh_unloaded_materials_on_load"] = lambda _prefs: True
        namespace["_loaded_package_roots"] = lambda _objects, max_depth=2: [root]
        namespace["_focus_loaded_package_root"] = lambda _context, package_root: focus_calls.append(package_root)
        namespace["_deferred_focus_loaded_package_root"] = lambda _root_name: None
        namespace["dirty_package_material_objects"] = lambda obj: [obj]
        namespace["match_viewport_denoise"] = lambda _cycles: None
        namespace["refresh_materials_for_package_root"] = lambda *args, **kwargs: refresh_calls.append(args)
        namespace["is_old_export"] = lambda _root: False
        namespace["start_material_load"] = lambda *args: start_calls.append(args)
        namespace["bpy"].app.timers.register = (
            lambda callback, *, first_interval=0.0, persistent=False: deferred_focus_calls.append(
                (callback, first_interval, persistent)
            )
        )

        result = prompt_timer(token=1)

        self.assertIsNone(result)
        self.assertEqual(refresh_calls, [])
        self.assertEqual(start_calls, [(namespace["bpy"].context, root, "palette/test", [root], "Test Package")])
        self.assertEqual(focus_calls, [root])
        self.assertEqual(len(deferred_focus_calls), 1)
        self.assertEqual(deferred_focus_calls[0][1:], (0.25, False))

    def test_a_file_with_no_empty_slot_starts_only_for_an_open_pass(self) -> None:
        # WOR-3217: the exporter finished every slot; a closing pass can still be open.
        for unfinished in (True, False):
            with self.subTest(unfinished=unfinished):
                prompt_timer, namespace = _load_material_refresh_prompt_timer()
                root = _MockObject("Root", starbreaker_package_root=True, starbreaker_package_name="Test Package")
                start_calls: list[tuple] = []
                stamped: list[object] = []
                namespace["stamp_finished_package_images"] = stamped.append
                namespace["_get_prefs"] = lambda: object()
                namespace["_should_auto_refresh_unloaded_materials_on_load"] = lambda _prefs: True
                namespace["_loaded_package_roots"] = lambda _objects, max_depth=2: [root]
                namespace["_focus_loaded_package_root"] = lambda *_args: None
                namespace["match_viewport_denoise"] = lambda _cycles: None
                namespace["dirty_package_material_objects"] = lambda obj: []
                namespace["lighting_mode"] = lambda _context: "REALISTIC"
                namespace["has_unfinished_steps"] = lambda obj, mode, unfinished=unfinished: unfinished
                namespace["is_old_export"] = lambda _root: False
                namespace["start_material_load"] = lambda *args: start_calls.append(args)
                prompt_timer(token=1)
                expected = [(namespace["bpy"].context, root, None, [], "Test Package")]
                self.assertEqual(start_calls, expected if unfinished else [])
                # The refresh stamps the images. With no refresh the load does it (WOR-4023).
                self.assertEqual(stamped, [] if unfinished else [root])

    def test_an_old_export_gets_no_refresh_and_the_new_package_beside_it_does(self) -> None:
        # WOR-3922: both have an empty slot.
        prompt_timer, namespace = _load_material_refresh_prompt_timer()
        old, new = (_MockObject(name, starbreaker_package_root=True, starbreaker_package_name=name) for name in ("Old", "New"))
        start_calls: list[tuple] = []
        namespace["_get_prefs"] = lambda: object()
        namespace["_should_auto_refresh_unloaded_materials_on_load"] = lambda _prefs: True
        namespace["_loaded_package_roots"] = lambda _objects, max_depth=2: [old, new]
        namespace["_focus_loaded_package_root"] = lambda *_args: None
        namespace["match_viewport_denoise"] = lambda _cycles: None
        namespace["dirty_package_material_objects"] = lambda obj: [obj]
        namespace["is_old_export"] = lambda root: root is old
        namespace["start_material_load"] = lambda *args: start_calls.append(args)
        prompt_timer(token=1)
        self.assertEqual([call[1] for call in start_calls], [new])

    def test_skips_refresh_when_pref_disabled(self) -> None:
        prompt_timer, namespace = _load_material_refresh_prompt_timer()
        root = _MockObject(
            "StarBreaker Test",
            starbreaker_package_root=True,
            starbreaker_package_name="Test Package",
        )
        refresh_calls: list[tuple[object, object, str | None, bool, object, object, float]] = []
        namespace["bpy"].data.objects = [root]
        namespace["_get_prefs"] = lambda: object()
        namespace["_should_auto_refresh_unloaded_materials_on_load"] = lambda _prefs: False
        namespace["_loaded_package_roots"] = lambda _objects, max_depth=2: [root]
        namespace["_focus_loaded_package_root"] = lambda *_args: None
        namespace["_deferred_focus_loaded_package_root"] = lambda _root_name: None
        namespace["dirty_package_material_objects"] = lambda obj: [obj]
        namespace["match_viewport_denoise"] = lambda _cycles: None
        namespace["_begin_import_progress"] = lambda *_args, **_kwargs: None
        namespace["_end_import_progress"] = lambda *_args: None
        namespace["refresh_materials_for_package_root"] = (
            lambda context, package_root, palette_id, *, only_unloaded=False, target_objects=None, progress_callback=None, progress_interval_seconds=0.0: refresh_calls.append(
                (context, package_root, palette_id, only_unloaded, target_objects, progress_callback, progress_interval_seconds)
            )
            or 1
        )

        result = prompt_timer(token=1)

        self.assertIsNone(result)
        self.assertEqual(refresh_calls, [])

    def test_a_package_scene_gets_the_f12_denoise_in_the_viewport(self) -> None:
        # WOR-2640: also with the material refresh turned off; a scene with no package is left alone.
        for roots, expected in (([_MockObject("Root", starbreaker_package_root=True)], 1), ([], 0)):
            prompt_timer, namespace = _load_material_refresh_prompt_timer()
            cycles = object()
            namespace["bpy"].context = types.SimpleNamespace(scene=types.SimpleNamespace(cycles=cycles))
            matched: list[object] = []
            namespace["match_viewport_denoise"] = matched.append
            namespace["_get_prefs"] = lambda: object()
            namespace["_should_auto_refresh_unloaded_materials_on_load"] = lambda _prefs: False
            namespace["_loaded_package_roots"] = lambda _objects, max_depth=2, roots=roots: roots
            prompt_timer(token=1)
            self.assertEqual(matched, [cycles] * expected)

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
        namespace["package_wear"] = lambda _root, _scene: 0.5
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
