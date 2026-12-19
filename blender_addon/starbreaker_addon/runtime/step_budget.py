"""Run a step generator in time-boxed batches (WOR-2436). bpy-free.

The load-post material refresh is a generator that yields
``(fraction, description, is_milestone)`` after each step. A modal operator
calls :func:`run_steps` on each timer event, so Blender redraws and reads
input (Esc) between batches. :func:`next_budget` sizes the next batch from the
time spent outside the last one, so redraws and events cost at most about a
tenth of the load.
"""

from __future__ import annotations

from dataclasses import dataclass
import time
from typing import Any, Callable, Generator

MIN_BUDGET_SECONDS = 0.1
MAX_BUDGET_SECONDS = 3.0
# Work time per unit of time outside a batch: 9 gives at most 10 % overhead.
WORK_TO_IDLE_RATIO = 9.0


@dataclass
class Batch:
    done: bool
    result: Any = None
    progress: tuple[float, str] | None = None


def run_steps(
    steps: Generator[tuple[float, str, bool], None, Any],
    budget_seconds: float,
    clock: Callable[[], float] = time.monotonic,
) -> Batch:
    """Advance ``steps`` until ``budget_seconds`` have passed (at least one step)."""
    start = clock()
    progress = None
    while True:
        try:
            fraction, description, _milestone = next(steps)
        except StopIteration as finished:
            return Batch(True, finished.value, progress)
        progress = (fraction, description)
        if clock() - start >= budget_seconds:
            return Batch(False, None, progress)


def next_budget(idle_seconds: float) -> float:
    """The next batch length for ``idle_seconds`` spent outside the last batch."""
    budget = WORK_TO_IDLE_RATIO * idle_seconds
    return min(MAX_BUDGET_SECONDS, max(MIN_BUDGET_SECONDS, budget))
