"""The status-bar progress line of a StarBreaker call (WOR-1912), with `bpy` stubbed.

`character.progress` is loaded with the two timers that use it
(`operators._tick`, `choices_export._tick`) under a private package name, so
the stub never reaches the other tests. The tests check the status text, the
begin / update / end calls of each timer, the result line at the end and its
expiry, and the draw functions and their registration.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import sys
import unittest
from pathlib import Path
from types import ModuleType, SimpleNamespace
from unittest.mock import patch

CHARACTER = Path(__file__).resolve().parents[1] / "starbreaker_addon/character"
PACKAGE = "sb_progress_test_character"


class _Area:
    def __init__(self):
        self.redraws = 0

    def tag_redraw(self):
        self.redraws += 1


class _Header:
    draw_functions: list = []

    @classmethod
    def append(cls, fn):
        cls.draw_functions.append(fn)

    @classmethod
    def remove(cls, fn):
        cls.draw_functions.remove(fn)


class _SpaceView3D:
    handlers: list = []

    @classmethod
    def draw_handler_add(cls, fn, args, region, kind):
        cls.handlers.append((fn, region, kind))
        return fn

    @classmethod
    def draw_handler_remove(cls, handle, region):
        cls.handlers[:] = [h for h in cls.handlers if h[0] is not handle]


class _Layout:
    def __init__(self, calls):
        self.calls = calls

    def row(self, align=False):
        return self

    def column(self, align=False):
        return self

    def label(self, text="", icon="NONE"):
        self.calls.append(("label", text, icon))

    def operator(self, idname, text="", icon="NONE"):
        self.calls.append(("operator", idname, text))
        op = SimpleNamespace()
        self.calls.append(("properties", op))
        return op


class _Timers:
    def __init__(self):
        self.registered = []

    def register(self, fn, first_interval=0.0):
        self.registered.append(fn)

    def is_registered(self, fn):
        return fn in self.registered

    def unregister(self, fn):
        self.registered.remove(fn)


def _stub_bpy():
    area = _Area()  # the status bar: a window's global area, not in `screen.areas`
    wm = SimpleNamespace(windows=[SimpleNamespace(screen=SimpleNamespace(areas=[_Area()]), global_areas=[area])])

    bpy = ModuleType("bpy")
    props = ModuleType("bpy.props")
    for name in ("StringProperty", "EnumProperty", "IntProperty", "BoolProperty"):
        setattr(props, name, lambda **kw: kw)
    bpy.props = props
    bpy.types = SimpleNamespace(Operator=object, Context=object, UILayout=object,
                                WindowManager=SimpleNamespace(), STATUSBAR_HT_header=_Header,
                                SpaceView3D=_SpaceView3D)
    bpy.context = SimpleNamespace(window_manager=wm, temp_override=lambda **kw: contextlib.nullcontext())
    bpy.app = SimpleNamespace(timers=_Timers())
    bpy.utils = SimpleNamespace(register_class=lambda cls: None, unregister_class=lambda cls: None)
    return bpy, area, wm


def _load():
    bpy, area, wm = _stub_bpy()
    package = ModuleType(PACKAGE)
    package.__path__ = [str(CHARACTER)]
    state = ModuleType(PACKAGE + ".state")  # bpy-heavy; `choices_export` only needs the name
    modules = {"bpy": bpy, "bpy.props": bpy.props, PACKAGE: package, state.__name__: state}
    loaded = {}
    with patch.dict(sys.modules, modules):
        for name in ("progress", "operators", "choices_export"):
            spec = importlib.util.spec_from_file_location(f"{PACKAGE}.{name}", CHARACTER / f"{name}.py")
            module = importlib.util.module_from_spec(spec)
            sys.modules[spec.name] = module
            spec.loader.exec_module(module)
            setattr(package, name, module)
            loaded[name] = module
    loaded["cli_result"] = package.cli_result
    return loaded, bpy, area, wm


class _Job:
    """A `cli_job.CliJob` stand-in: running until `result` is set."""

    def __init__(self, elapsed=12.4, line="loading textures"):
        self.elapsed = elapsed
        self.last_log_line = line
        self.cancelling = False
        self.result = None
        self.log = ""

    def poll(self):
        return self.result

    def cancel(self):
        self.cancelling = True


class ProgressTests(unittest.TestCase):
    def setUp(self):
        modules, self.bpy, self.area, self.wm = _load()
        self.progress = modules["progress"]
        self.operators = modules["operators"]
        self.choices = modules["choices_export"]
        cli_result = modules["cli_result"]
        self.BuildResult, self.cancelled_result = cli_result.BuildResult, cli_result.cancelled_result

    def results(self):
        return [(line.level, line.text) for line in self.progress.lines() if line.level]

    def test_status_text(self):
        text = self.progress.status_text
        self.assertEqual(text("Changing the outfit", 12.4, "loading textures"),
                         "Changing the outfit ... 12 s  (loading textures)")
        self.assertEqual(text("Changing the outfit", 3.0), "Changing the outfit ... 3 s")
        self.assertEqual(text("Changing the outfit", 3.0, cancelling=True), "Cancelling ... 3 s")
        # The program's log prefix is left out.
        self.assertEqual(text("x", 1, "[2026-12-15T01:05:44Z WARN  starbreaker_datacore::query] depth limit"),
                         "x ... 1 s  (depth limit)")

    def test_begin_update_end(self):
        p = self.progress
        p.begin("build", "Exporting the character", "starbreaker.character_build_cancel")
        self.assertTrue(p.running("build"))
        p.update("build", 5, "reading Data.p4k")
        self.assertEqual(p.lines()[0].text, "Exporting the character ... 5 s  (reading Data.p4k)")
        self.assertGreaterEqual(self.area.redraws, 2)  # the status bar draws the new text
        p.end("build", "Added Bob to the scene.")
        self.assertFalse(p.running("build"))
        self.assertEqual(self.results(), [("INFO", "Added Bob to the scene.")])
        self.assertIn(p._expire, self.bpy.app.timers.registered)

    def test_begin_on_blender_without_global_areas(self):
        # Blender 5.1's `Window` has no `global_areas` (5.3 has it); the build must still start
        # (WOR-2677: AttributeError on every Character Builder build in 5.1).
        screen_area = self.wm.windows[0].screen.areas[0]
        self.wm.windows[0] = SimpleNamespace(screen=self.wm.windows[0].screen)
        self.progress.begin("build", "Exporting the character")
        self.assertTrue(self.progress.running("build"))
        self.assertEqual(screen_area.redraws, 1)

    def test_result_line_goes_after_its_time(self):
        p = self.progress
        p.begin("build", "x")
        p.begin("choices", "y")
        p.end("build", "Done.")
        with patch.object(p.time, "monotonic", lambda: p.lines()[0].until - 1):
            self.assertAlmostEqual(p._expire(), 1.0)  # not yet: wait the rest
        with patch.object(p.time, "monotonic", lambda: p.lines()[0].until):
            self.assertIsNone(p._expire())
        self.assertEqual([line.label for line in p.lines()], ["y"])  # the running call stays

    def test_end_of_unknown_call_or_empty_message_reports_nothing(self):
        p = self.progress
        p.end("build", "never started")
        p.begin("build", "x")
        p.end("build", "")
        self.assertEqual(self.results(), [])

    def test_status_bar_draws_each_call_with_cancel(self):
        p = self.progress
        p.begin("build", "Exporting the character", "starbreaker.character_build_cancel", {"key": "build"})
        p.begin("choices", "Counting the extra options")
        calls = []
        p.draw_statusbar(SimpleNamespace(layout=_Layout(calls)), None)
        properties = [c[1] for c in calls if c[0] == "properties"]
        self.assertEqual([c for c in calls if c[0] != "properties"], [
            ("label", "2 StarBreaker calls running", "SORTTIME"),
            ("label", "Exporting the character: starting StarBreaker ...", "SORTTIME"),
            ("operator", "starbreaker.character_build_cancel", "Cancel"),
            ("label", "Counting the extra options: starting StarBreaker ...", "SORTTIME"),
        ])
        self.assertEqual(properties, [SimpleNamespace(key="build")], "each Cancel stops its own call")

    def test_many_calls_show_a_count_and_the_first_lines(self):
        p = self.progress
        for n in range(p.MAX_LINES + 2):
            p.begin(f"outfit:{n}", f"Changing slot {n}", "starbreaker.character_build_cancel", {"key": f"outfit:{n}"})
        p.end("outfit:0", "Done.")
        texts = p.overlay_texts()
        self.assertEqual(texts[0], f"{p.MAX_LINES + 1} StarBreaker calls running")
        self.assertEqual(texts[1], "StarBreaker: Changing slot 1: starting StarBreaker ...", "running calls first")
        self.assertEqual(len(texts), 1 + p.MAX_LINES + 1)
        self.assertEqual(texts[-1], "StarBreaker: + 2 more")

    def test_overlay_texts(self):
        self.progress.begin("build", "Changing the outfit")
        self.progress.update("build", 6, "loading textures")
        self.assertEqual(self.progress.overlay_texts(),
                         ["StarBreaker: Changing the outfit ... 6 s  (loading textures)"])
        self.progress.end("build", "")
        self.assertEqual(self.progress.overlay_texts(), [])
        self.progress.draw_overlay()  # draws nothing, needs no gpu module

    def test_register_adds_and_removes_the_status_bar_and_3d_view_draws(self):
        _Header.draw_functions, _SpaceView3D.handlers = [], []
        self.progress.register()
        self.assertEqual(_Header.draw_functions, [self.progress.draw_statusbar])
        self.assertEqual(_SpaceView3D.handlers, [(self.progress.draw_overlay, "WINDOW", "POST_PIXEL")])
        self.progress.begin("build", "x")
        self.progress.unregister()
        self.assertEqual(_Header.draw_functions, [])
        self.assertEqual(_SpaceView3D.handlers, [])
        self.assertEqual(self.progress.lines(), [])

    # The build timer (`operators._tick`): build, armour and clothes swaps, gear.

    def _run_build(self, result, label="Changing the outfit", on_success=None):
        ops = self.operators
        job = _Job()
        ops._calls[ops.PROGRESS_KEY] = ops._Call(job, label, on_success)
        self.progress.begin(ops.PROGRESS_KEY, label, ops.STARBREAKER_OT_character_build_cancel.bl_idname)
        self.assertEqual(ops._tick(), ops.POLL_SECONDS)
        running = self.progress.lines()[0].text
        job.result = result
        self.assertIsNone(ops._tick())
        return running

    def test_build_tick_updates_and_reports_success(self):
        running = self._run_build(self.BuildResult(ok=True, message="Exported.", data={"package": "Bob"}))
        self.assertEqual(running, "Changing the outfit ... 12 s  (loading textures)")
        self.assertEqual(getattr(self.wm, self.operators.PROP_STATUS), "Exported.")
        self.assertEqual(self.results(), [("INFO", "Exported.")])

    def test_build_tick_reports_failure_and_cancel(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self._run_build(self.BuildResult(ok=False, message="The record was not found."))
        self.assertEqual(self.results(), [("ERROR", "The record was not found.")])
        self._run_build(self.cancelled_result())  # a new call replaces the old result
        self.assertEqual(self.results(), [("WARNING", "Cancelled.")])

    def test_build_tick_reports_an_import_fault(self):
        def broken(result):
            raise ValueError("no armature")
        with contextlib.redirect_stderr(io.StringIO()):
            self._run_build(self.BuildResult(ok=True, message="Exported."), on_success=broken)
        self.assertEqual(self.results(), [
            ("ERROR", "The character was exported but could not be added to the scene: no armature")])

    def test_two_calls_run_at_once_and_each_ends_on_its_own(self):
        ops = self.operators
        first, second = _Job(), _Job(elapsed=3, line="")
        ended = []
        ops._calls["outfit:1"] = ops._Call(first, "Changing Helmet", on_failure=lambda r: ended.append("1"))
        ops._calls["outfit:2"] = ops._Call(second, "Changing Arms", on_success=lambda r: ended.append("2") or "")
        for key, label in (("outfit:1", "Changing Helmet"), ("outfit:2", "Changing Arms")):
            self.progress.begin(key, label, ops.STARBREAKER_OT_character_build_cancel.bl_idname, {"key": key})
        self.assertEqual(ops._tick(), ops.POLL_SECONDS)
        self.assertEqual([l.text for l in self.progress.lines()],
                         ["Changing Helmet ... 12 s  (loading textures)", "Changing Arms ... 3 s"])
        calls = []
        self.progress.draw_statusbar(SimpleNamespace(layout=_Layout(calls)), None)
        self.assertEqual([c[1] for c in calls if c[0] == "label"],
                         ["2 StarBreaker calls running", "Changing Helmet ... 12 s", "Changing Arms ... 3 s"],
                         "with several calls the status bar leaves out the log lines")
        op = ops.STARBREAKER_OT_character_build_cancel()
        op.key = "outfit:1"
        op.execute(None)
        self.assertEqual((first.cancelling, second.cancelling), (True, False), "Cancel stops its own call only")
        first.result = self.cancelled_result()
        self.assertEqual(ops._tick(), ops.POLL_SECONDS, "the other call still runs")
        self.assertTrue(ops.job_running("outfit:2"))
        self.assertFalse(ops.job_running(ops.PROGRESS_KEY))
        second.result = self.BuildResult(ok=True, message="Worn.", data={})
        self.assertIsNone(ops._tick())
        self.assertEqual(ended, ["1", "2"])
        self.assertEqual(self.results(), [("WARNING", "Cancelled."), ("INFO", "Worn.")])

    # The choices count timer (`choices_export._tick`).

    def test_choices_tick_shows_each_count_and_reports_the_lines(self):
        c = self.choices
        first, second = _Job(elapsed=2), _Job(elapsed=1, line="")
        c._lines.clear()
        c._job = ("Male: ", first)
        c._queue[:] = [("Female: ", ["starbreaker"])]
        self.progress.begin(c.PROGRESS_KEY, c.LABEL, c.STARBREAKER_OT_character_choices_cancel.bl_idname)
        self.assertEqual(c._tick(), self.operators.POLL_SECONDS)
        self.assertEqual(self.progress.lines()[0].text, "Counting the extra options ... 2 s  (loading textures)")
        first.result = self.BuildResult(ok=True, message="3 extra options, about 40 MB")
        with patch.object(c.CliJob, "start", lambda args, parse: second):
            self.assertEqual(c._tick(), self.operators.POLL_SECONDS)
        self.assertTrue(self.progress.running(c.PROGRESS_KEY))  # the second count runs
        second.result = self.BuildResult(ok=True, message="2 extra options, about 30 MB")
        self.assertIsNone(c._tick())
        self.assertEqual(self.results(), [
            ("INFO", "Male: 3 extra options, about 40 MB Female: 2 extra options, about 30 MB")])

    def test_choices_cancel_ends_the_line(self):
        c = self.choices
        job = _Job()
        c._job = ("", job)
        self.progress.begin(c.PROGRESS_KEY, c.LABEL)
        op = c.STARBREAKER_OT_character_choices_cancel()
        reports = []
        op.report = lambda level, message: reports.append((next(iter(level)), message))
        self.assertEqual(op.execute(None), {"FINISHED"})
        self.assertTrue(job.cancelling)
        self.assertEqual(self.progress.lines(), [])
        self.assertEqual(reports, [("WARNING", "The count of the extra options was cancelled.")])


if __name__ == "__main__":
    unittest.main()
