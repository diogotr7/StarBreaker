"""The add-on's import decision for each submaterial of the game, with no Blender.

``python3 translation_inventory.py <inventory dir> <result.json> [<refusals.tsv>]``

The inventory dir is the output of
``cargo run -p starbreaker-3d --example shader_variants -- <Data.p4k> --inventory <dir>``:
``rows-*.jsonl`` (one export record of each submaterial, with its ``shader_graph``
record or the exporter's reason) and ``export/`` (the graph files).

For each row this runs the add-on's own code: ``template_plan_for_submaterial``
(a ``nodraw`` plan builds no material) and ``TranslatedMixin._translation_for``
(the graph file, the binding check, the palette parts, the texture files). It
runs ``_translation_for`` two times: with no palette, and with a palette that
has every part. The texture files of the binding count as exported: the
exporter refuses a graph whose texture file is not in the p4k.

Each material gets one result:

- ``nodraw``: the plan is ``nodraw``; no builder runs. This includes a material
  that the exporter refuses as stencil only (``stencil_only`` in the sidecar).
- ``graph``: built from the graph with a palette that has every part.
- ``hand port``: no graph; the builder column names what is built in its place. The cause is the exporter's reason,
  or the add-on's reason with the prefix ``add-on: ``.

A material is a planet case when the planet input is in its own flags or its
shader is a planet shader (``PLANET_FLAGS``, ``PLANET_SHADERS``). The result
file has the counts; the refusal list has one line for each material that a
hand-made builder builds (fixture list for later fixes).
"""

from __future__ import annotations

import collections
import glob
import json
import sys
import types
from pathlib import Path
from unittest import mock

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

import fake_nodes  # noqa: E402

fake_nodes.install()

from starbreaker_addon.manifest import SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime import shader_graph_plan as planning  # noqa: E402
from starbreaker_addon.runtime.importer import translated  # noqa: E402
from starbreaker_addon.runtime.importer.missing_data import is_excluded_family  # noqa: E402
from starbreaker_addon.templates import STENCIL_ONLY_FIELD, template_plan_for_submaterial  # noqa: E402

#: The start of the exporter's reason for a stencil-only material
#: (``crates/starbreaker-3d/src/shader_graph/stencil.rs``).
STENCIL_ONLY_REASON = "stencil only: "

#: Flags whose shader reads planet data that an export does not have
#: (docs/shader-graph-contract.md, "Causes left after the final audit").
#: Not `CONFORM_TO_TERRAIN`: Illum materials with only that flag have a graph.
PLANET_FLAGS = {"PLANET_DRIVEN_SHADING", "TERRAIN_BLENDING", "PLANET_CLIMATE_MAP"}
#: Shaders of the planet surface, its water and its terrain layers.
PLANET_SHADERS = {"planet", "planetterrain", "planetterrainv5", "planetocean", "terrain.layer", "frozenocean"}

FULL_PARTS = {channel: {"diffuse", "specular", "gloss", "decal"} for channel in planning.PALETTE_ENTRY_CHANNELS.values()}
FULL_PARTS[planning.PALETTE_WHOLE] = {"glass"}


class _Package:
    def __init__(self, export_root: Path, any_file: Path) -> None:
        self.export_root, self._file = export_root, any_file

    def resolve_path(self, relative: str) -> Path:
        return self._file  # the exporter wrote it (see the module doc)


class _Importer(translated.TranslatedMixin):
    def __init__(self, package: _Package) -> None:
        self.package = package
        self.context = types.SimpleNamespace(scene=None)


def builder(sub: SubmaterialRecord, template_key: str) -> str:
    """What ``_build_managed_material`` (importer/material_build.py) builds in place of the graph:
    the principled builder for an excluded family, else the shared missing-data group."""
    if is_excluded_family(sub.shader_family):
        return f"principled ({template_key})"
    return "missing data (refused)"


def planet_case(row: dict) -> str | None:
    tokens = {t.upper() for t in row["flags"].split("%") if t}
    hit = sorted(tokens & PLANET_FLAGS)
    if hit:
        return "flag " + ",".join(hit)
    if row["shader"].lower() in PLANET_SHADERS:
        return "shader " + row["shader"]
    return None


def decide(importer: _Importer, row: dict, palette: object | None) -> str | None:
    """None: the graph builds the material. Else the add-on's reason."""
    record = dict(row["record"])
    if "shader_graph" in row:
        record[planning.SIDECAR_FIELD] = row["shader_graph"]
    sub = SubmaterialRecord.from_value(record)
    state = importer._translated_state()
    state["decisions"].clear()  # cached by id(): a later record can reuse an id
    state["report"].clear()
    result = importer._translation_for(f"{row['path']}:{row['index']}", sub, palette)
    return None if result is not None else importer._translated_state()["report"][f"{row['path']}:{row['index']}"]["reason"]


def main() -> None:
    inventory, result_path = Path(sys.argv[1]), Path(sys.argv[2])
    refusals_path = Path(sys.argv[3]) if len(sys.argv) > 3 else None
    importer = _Importer(_Package(inventory / "export", Path(__file__)))
    full = types.SimpleNamespace(id="full")
    counts: collections.Counter = collections.Counter()
    causes: dict = collections.defaultdict(collections.Counter)
    no_palette: collections.Counter = collections.Counter()
    lines = []
    with (
        mock.patch.object(translated, "_palette_parts", lambda p: FULL_PARTS if p is not None else None),
        mock.patch.object(translated, "palette_decal_texture", lambda p: "palette/decal.dds" if p is not None else None),
    ):
        for name in sorted(glob.glob(str(inventory / "rows-*.jsonl"))):
            for line in open(name, encoding="utf-8"):
                row = json.loads(line)
                if row.get("unreadable"):
                    counts["unreadable material file"] += 1
                    continue
                record = row["record"]
                if row.get("refused", "").startswith(STENCIL_ONLY_REASON):
                    # The sidecar has `stencil_only` in place of a graph (WOR-1272).
                    record = {**record, STENCIL_ONLY_FIELD: {"reason": row["refused"]}}
                sub = SubmaterialRecord.from_value(record)
                planet = planet_case(row)
                scope = "planet" if planet else "non-planet"
                template_key = template_plan_for_submaterial(sub).template_key
                if template_key == "nodraw":
                    counts[(scope, "nodraw")] += 1
                    continue
                if "shader_graph" in row:
                    reason = decide(importer, row, full)
                    cause = None if reason is None else "add-on: " + reason
                    if reason is None and decide(importer, row, None) is not None:
                        no_palette[row["shader"]] += 1
                else:
                    cause = row["refused"]
                if cause is None:
                    counts[(scope, "graph")] += 1
                    continue
                counts[(scope, "hand port")] += 1
                causes[(scope, row["shader"])][cause] += 1
                lines.append("\t".join([scope, planet or "", row["shader"], builder(sub, template_key), row["path"], str(row["index"]),
                                        row["submaterial"], row["flags"], cause.replace("\t", " ").replace("\n", " ")]))
    out = {
        "counts": {" / ".join(k) if isinstance(k, tuple) else k: v for k, v in sorted(counts.items(), key=str)},
        "graph_only_with_palette": dict(no_palette),
        "causes": {
            f"{scope} {shader}": dict(c.most_common()) for (scope, shader), c in sorted(causes.items())
        },
    }
    result_path.write_text(json.dumps(out, indent=1), encoding="utf-8")
    if refusals_path:
        header = "scope\tplanet input\tshader\tbuilder\tmaterial file\tindex\tsubmaterial\tflags\tcause\n"
        refusals_path.write_text(header + "\n".join(sorted(lines)) + "\n", encoding="utf-8")
    print(json.dumps(out["counts"], indent=1))


if __name__ == "__main__":
    main()
