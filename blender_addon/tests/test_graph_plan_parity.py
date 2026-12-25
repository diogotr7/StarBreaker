"""The exporter cuts a shader graph and names its groups as the add-on does (WOR-3709).

``crates/starbreaker-nodes`` is the Rust port of ``shader_graph_plan.plan_graph`` and of the names of
``importer/graph_emit.py``. Both sides read ``crates/starbreaker-nodes/tests/fixtures/``: a hand-made
graph, and the plan of it that both must give (``two_stages.plan.json``). After a change to the plan,
write the file again with ``python3 tests/test_graph_plan_parity.py --write`` and port the change.
"""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path
from typing import Any

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))
sys.path.insert(0, str(ADDON_ROOT / "tests"))

import test_translated  # noqa: E402,F401  (makes the bpy stubs)

from starbreaker_addon.runtime.importer import graph_emit  # noqa: E402
from starbreaker_addon.runtime.shader_graph import load_graph  # noqa: E402
from starbreaker_addon.runtime.shader_graph_plan import plan_graph  # noqa: E402

FIXTURES = ADDON_ROOT.parent / "crates" / "starbreaker-nodes" / "tests" / "fixtures"
GOLDEN = FIXTURES / "two_stages.plan.json"


def summary() -> dict[str, Any]:
    graph = load_graph(FIXTURES / "two_stages.json")
    plan = plan_graph(graph)
    inputs = {item.name: item for item in graph.inputs}

    def source(value: Any) -> list[Any]:
        return [value.kind, value.value, value.index]

    return {
        "regions": {region.name: graph_emit.region_key(graph.family, region, inputs) for region in graph.regions},
        "region_names": [
            graph_emit.region_group_name(graph.family, graph_emit.region_key(graph.family, region, inputs), region.name)
            for region in graph.regions
        ],
        "stages": [
            {
                "ops": [op.id for op in stage.ops],
                "inputs": [[socket.name, socket.value_type, *source(socket.source)] for socket in stage.inputs],
                "outputs": [[socket.name, socket.value_type] for socket in stage.outputs],
            }
            for stage in plan.stages
        ],
        "samples": [[sample.op.id, *source(sample.uv)] for sample in plan.samples],
        "outputs": {name: source(value) for name, value in plan.outputs.items()},
    }


class GraphPlanParityTests(unittest.TestCase):
    maxDiff = None

    def test_the_plan_is_the_one_that_the_exporter_test_reads(self) -> None:
        self.assertEqual(json.loads(json.dumps(summary())), json.loads(GOLDEN.read_text(encoding="utf-8")))


if __name__ == "__main__":
    if "--write" in sys.argv:
        GOLDEN.write_text(json.dumps(summary(), indent=1, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
    else:
        unittest.main()
