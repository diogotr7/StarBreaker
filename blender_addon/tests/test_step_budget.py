"""The step runner of the batched load-post material refresh (WOR-2436)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "starbreaker_addon" / "runtime"))  # bpy-free

import step_budget  # noqa: E402


def _steps(count: int, result: int):
    for index in range(1, count + 1):
        yield index / count, f"{index}/{count}", index == count
    return result


class _Clock:
    def __init__(self, step: float) -> None:
        self.now = 0.0
        self.step = step

    def __call__(self) -> float:
        self.now += self.step
        return self.now


class TestRunSteps(unittest.TestCase):
    def test_stops_at_the_budget_and_keeps_the_last_progress(self) -> None:
        steps = _steps(10, 42)
        batch = step_budget.run_steps(steps, budget_seconds=0.35, clock=_Clock(0.1))
        self.assertFalse(batch.done)
        self.assertEqual(batch.progress, (0.4, "4/10"))  # 0.1 s per step: the 4th passes 0.35 s
        batch = step_budget.run_steps(steps, budget_seconds=100.0, clock=_Clock(0.1))
        self.assertTrue(batch.done)
        self.assertEqual(batch.result, 42)
        self.assertEqual(batch.progress, (1.0, "10/10"))

    def test_runs_at_least_one_step(self) -> None:
        batch = step_budget.run_steps(_steps(3, 0), budget_seconds=0.0, clock=_Clock(1.0))
        self.assertFalse(batch.done)
        self.assertEqual(batch.progress[1], "1/3")

    def test_budget_keeps_the_time_between_batches_under_a_tenth(self) -> None:
        # Time outside a batch (redraw, events) costs at most ~10 % of the load.
        self.assertAlmostEqual(step_budget.next_budget(0.05), 0.45)
        self.assertEqual(step_budget.next_budget(0.0), step_budget.MIN_BUDGET_SECONDS)
        self.assertEqual(step_budget.next_budget(10.0), step_budget.MAX_BUDGET_SECONDS)


if __name__ == "__main__":
    unittest.main()
