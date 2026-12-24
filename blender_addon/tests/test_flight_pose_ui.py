"""The panel's flight pose button: it reports a failed pose and leads back to bind."""
from __future__ import annotations

import ast
import types
import unittest
from pathlib import Path

UI = Path(__file__).resolve().parents[1] / "starbreaker_addon" / "ui.py"
OPERATOR = "STARBREAKER_OT_apply_flight_pose"


def _load_operator(**names):
    node = next(n for n in ast.parse(UI.read_text(encoding="utf-8")).body
                if isinstance(n, ast.ClassDef) and n.name == OPERATOR)
    namespace = {
        "Operator": object, "EnumProperty": lambda **_: None,
        "bpy": types.SimpleNamespace(types=types.SimpleNamespace(Context=object)), **names,
    }
    exec(compile(ast.Module([node], []), str(UI), "exec"), namespace)  # noqa: S102
    return namespace[OPERATOR]


class FlightPoseOperatorTests(unittest.TestCase):
    def _run(self, state, flight=None, root="ship"):
        calls, reports = [], []

        def fly(_context, target):
            calls.append(("flight", target))
            if isinstance(flight, Exception):
                raise flight
            return flight

        operator = _load_operator(
            _package_root_from_context=lambda _context: root,
            apply_flight_pose=fly,
            apply_landing_gear_pose=lambda _context, target, pose: calls.append((pose, target)),
        )()
        operator.state = state
        operator.report = lambda level, text: reports.append((next(iter(level)), text))
        return operator.execute(None), calls, reports

    def test_bind_returns_to_the_bind_pose(self):
        result, calls, _ = self._run("bind")
        self.assertEqual((result, calls), ({"FINISHED"}, [("bind", "ship")]))

    def test_failed_pose_is_an_error(self):
        result, _, reports = self._run("flight", RuntimeError("Could not stow the landing gear: front"))
        self.assertEqual(result, {"CANCELLED"})
        self.assertEqual(reports, [("ERROR", "Could not stow the landing gear: front")])

    def test_unbound_vtol_or_nozzle_clip_is_a_warning(self):
        gear = types.SimpleNamespace(updated_count=5)
        cruise = types.SimpleNamespace(gear=gear, vtol_updated_count=2, unbound_vtol_clips=["left"])
        pose = types.SimpleNamespace(
            cruise=cruise, arm_updated_count=0, wing_updated_count=4, unbound_nozzle_clips=["flare"],
        )
        result, calls, reports = self._run("flight", pose)
        self.assertEqual((result, calls), ({"FINISHED"}, [("flight", "ship")]))
        self.assertEqual([level for level, _ in reports], ["WARNING"])
        self.assertIn("left, flare", reports[0][1])

    def test_without_a_package_nothing_runs(self):
        result, calls, reports = self._run("flight", root=None)
        self.assertEqual((result, calls, reports[0][0]), ({"CANCELLED"}, [], "ERROR"))

    def test_operator_is_registered_and_on_the_panel(self):
        source = UI.read_text(encoding="utf-8")
        self.assertIn(f"    {OPERATOR},\n", source)
        self.assertIn(f"{OPERATOR}.bl_idname", source)


if __name__ == "__main__":
    unittest.main()
