"""What the exporter already finished in a ``scene.blend``, and what is left for the add-on (WOR-3217, WOR-3924).

The exporter marks two things:

- **A material:** ``starbreaker_material_writer`` = ``exporter:<n>``. The add-on makes no material, so each slot of a
  new export has such a one, or a copy of one for a raised sheet (``starbreaker_raised_sheet_source``, no number).
  A copy that the add-on changes (a glow of a slider) has neither (``copy_for_addon``).
- **The package root:** ``starbreaker_ready``, a JSON text::

      {"schema": 1, "material_version": 1, "materials": 1, "passes": {"holo_volumes": 1, "world": 1}}

  ``material_version`` is the ``<n>`` of the writer, also in a file with an open step: it says if the
  file is of an old export (``old_export.py``). Each other number is the version of the finished step. ``materials`` is
  the per-object step. ``passes`` has the closing passes by the names in ``PACKAGE_PASSES``.
  ``lighting_mode`` is the mode in which the ``MODE_STEPS`` left the package, and
  absent for Realistic, the mode of the exporter. In a scene of the other mode those steps are not finished:
  the package was appended into it, with no switch of the mode since then (WOR-3858).
  ``unfinished`` is a list of names of ``passes``, absent when it is empty: the file does not have all of the data
  that such a step needs in the Game match mode (one probe or one fog volume). The add-on can run the step, and it
  marks it then, so the mark does not say what is lost. The list stays, and the user sees the message (WOR-4285).

The add-on runs a step when it is one of its own (``package_passes.py``) and it is absent, when its number is lower than
the one here, or when a step that it needs runs (``steps_to_run``). Its mark is removed first and written back at the
end. Any other open step is a fault of the exporter: the user sees a message (``old_export.fault_message``).

When a change of the exporter makes the materials of older files wrong, raise ``WRITER_VERSION`` there and
``MATERIAL_WRITER_VERSION`` here: the add-on then asks for a new export. No bpy at import.
"""

from __future__ import annotations

import json
from typing import Any, Collection, NamedTuple

from .constants import (
    PROP_MATERIAL_WRITER, PROP_PACKAGE_READY, PROP_RAISED_SHEET_SOURCE, SCENE_LIGHTING_MODE_DEFAULT,
)

READY_SCHEMA = 1
#: The oldest exporter material that this add-on can use is of this version.
MATERIAL_WRITER_VERSION = 1
WRITER_PREFIX = "exporter:"
MATERIAL_VERSION = "material_version"
MATERIALS = "materials"
POM_FOREIGN_HOSTS = "pom_foreign_hosts"
PROJECTED_DECALS = "projected_decals"
RAISED_SHEETS = "raised_sheets"
AREA_LIGHTS = "area_lights"
HOLO_VOLUMES = "holo_volumes"
LIGHTING_MODE = "lighting_mode"
UNFINISHED = "unfinished"


class PackageStep(NamedTuple):
    name: str
    version: int
    needs: tuple[str, ...] = ()


#: The per-object step. It runs before the closing passes.
MATERIALS_STEP = PackageStep(MATERIALS, 1)
#: The closing passes, in the order in which they run. ``package_passes`` has the call of each one that the add-on can run.
PACKAGE_PASSES = (
    PackageStep("engine_glow", 1, (MATERIALS,)),
    PackageStep("shared_glow", 1, (MATERIALS,)),
    PackageStep(POM_FOREIGN_HOSTS, 1, (MATERIALS,)),
    PackageStep(PROJECTED_DECALS, 1, (MATERIALS, POM_FOREIGN_HOSTS)),
    # Copies the materials that the steps above left in the slots.
    PackageStep(RAISED_SHEETS, 1, (MATERIALS, POM_FOREIGN_HOSTS, PROJECTED_DECALS)),
    PackageStep(HOLO_VOLUMES, 1),
    # The emission sampling of each material that a step above made. In a package with a paint table the two
    # glow steps only take the glow copies off, and this one makes them (``package_settings.py``).
    PackageStep("game_match", 1, (
        MATERIALS, "engine_glow", "shared_glow", "pom_foreign_hosts", "projected_decals", "raised_sheets", "holo_volumes")),
    # A new version of one of these two: also ``game_match_table.TABLE_SCHEMA``.
    PackageStep("environment_probes", 1),
    PackageStep("fog_volumes", 2),
    # Ray casts against the meshes, so also the decal meshes and the cut faces.
    PackageStep(AREA_LIGHTS, 1, (MATERIALS, POM_FOREIGN_HOSTS, PROJECTED_DECALS)),
    PackageStep("skin_media", 1, (MATERIALS,)),
    PackageStep("world", 1),
    PackageStep("transparent_depth", 1),
)
STEPS = (MATERIALS_STEP, *PACKAGE_PASSES)
#: The steps whose result is another one in each lighting mode (``lighting_mode.apply_lighting_mode``).
MODE_STEPS = frozenset({"game_match", "environment_probes", "fog_volumes", "area_lights"})


# -- the material mark -----------------------------------------------------------


def writer_version(material: Any) -> int | None:
    """The version of the exporter's writer, or ``None`` when the exporter did not write it."""
    get = getattr(material, "get", None)
    mark = get(PROP_MATERIAL_WRITER) if callable(get) else None
    if not isinstance(mark, str) or not mark.startswith(WRITER_PREFIX):
        return None
    number = mark[len(WRITER_PREFIX):]
    return int(number) if number.isascii() and number.isdigit() else None


def is_finished_material(material: Any) -> bool:
    """True for a material of the exporter that this add-on can use as it is. The copy for a raised sheet has no version
    of its own: ``material_version`` of the package counts."""
    is_sheet = material is not None and material.get(PROP_RAISED_SHEET_SOURCE) is not None
    version = MATERIAL_WRITER_VERSION if is_sheet else writer_version(material)
    if version is None or version < MATERIAL_WRITER_VERSION or getattr(material, "library", None) is not None:
        return False
    nodes = getattr(getattr(material, "node_tree", None), "nodes", None)
    return nodes is not None and len(nodes) > 0


def copy_for_addon(material: Any) -> Any:
    """A copy whose values the add-on changes (a glow copy). It has no mark: it is not a material of the exporter."""
    copy = material.copy()
    for mark in (PROP_MATERIAL_WRITER, PROP_RAISED_SHEET_SOURCE):
        copy.pop(mark, None)
    return copy


# -- the package mark --------------------------------------------------------------


def finished_steps(package_root: Any, mode: str) -> dict[str, int]:
    """The finished steps by name in a scene of the lighting mode ``mode``. None for a root with no mark that this
    add-on can read."""
    ready = _ready(package_root) or {}
    passes = ready.get("passes")
    steps = {**(passes if isinstance(passes, dict) else {}), MATERIALS: ready.get(MATERIALS)}
    if ready.get(LIGHTING_MODE, SCENE_LIGHTING_MODE_DEFAULT) != mode:
        steps = {name: version for name, version in steps.items() if name not in MODE_STEPS}
    return {name: version for name, version in steps.items() if type(version) is int}


def steps_to_run(finished: dict[str, int], names: Collection[str]) -> set[str]:
    """Of the steps ``names``: those that are not finished, and each one that needs a step that runs."""
    run: set[str] = set()
    for step in STEPS:
        if step.name in names and (finished.get(step.name, 0) < step.version or run.intersection(step.needs)):
            run.add(step.name)
    return run


def material_version(package_root: Any) -> int | None:
    """The version of the exporter's materials in this package, or ``None`` with no readable mark."""
    version = (_ready(package_root) or {}).get(MATERIAL_VERSION)
    return version if type(version) is int else None


def open_exporter_steps(package_root: Any) -> list[str]:
    """The steps with no current mark and those of ``unfinished``, in their order. The lighting mode of the scene does
    not count."""
    ready = _ready(package_root) or {}
    finished = finished_steps(package_root, ready.get(LIGHTING_MODE, SCENE_LIGHTING_MODE_DEFAULT))
    unfinished = ready.get(UNFINISHED) or ()
    return [step.name for step in STEPS if finished.get(step.name, 0) < step.version or step.name in unfinished]


def set_steps_finished(package_root: Any, names: set[str], finished: bool) -> None:
    """Write or remove the marks of ``names``. A root with no mark stays without one."""
    ready = _ready(package_root)
    if ready is None:
        return
    passes = ready.get("passes")
    passes = dict(passes) if isinstance(passes, dict) else {}
    for step in STEPS:
        if step.name in names:
            target = ready if step is MATERIALS_STEP else passes
            if finished:
                target[step.name] = step.version
            else:
                target.pop(step.name, None)
    package_root[PROP_PACKAGE_READY] = json.dumps({**ready, "schema": READY_SCHEMA, "passes": passes}, sort_keys=True)


def set_package_mode(package_root: Any, mode: str) -> None:
    """Keep the lighting mode in which the ``MODE_STEPS`` left the package. A root with no mark stays without one."""
    ready = _ready(package_root)
    if ready is None or ready.get(LIGHTING_MODE, SCENE_LIGHTING_MODE_DEFAULT) == mode:
        return
    ready[LIGHTING_MODE] = mode
    if mode == SCENE_LIGHTING_MODE_DEFAULT:
        del ready[LIGHTING_MODE]
    package_root[PROP_PACKAGE_READY] = json.dumps(ready, sort_keys=True)


def _ready(package_root: Any) -> dict[str, Any] | None:
    raw = package_root.get(PROP_PACKAGE_READY)
    if raw is None:
        return None
    try:
        ready = json.loads(raw)
    except (TypeError, ValueError):
        return {}
    return ready if isinstance(ready, dict) and ready.get("schema") == READY_SCHEMA else {}


# -- the report ----------------------------------------------------------------------


def with_paint_counts(report: dict[str, Any], old: dict[str, Any], new: dict[str, Any]) -> dict[str, Any]:
    """``report`` after a swap from a paint with the ``old`` counts of the exporter to one with the ``new``.
    The counts of an older file have no ``fallbacks``: its list stays as it is."""
    causes = {*report["missing_data"], *old["missing_data"], *new["missing_data"]}
    missing = {cause: report["missing_data"].get(cause, 0) - old["missing_data"].get(cause, 0) + new["missing_data"].get(cause, 0)
               for cause in sorted(causes)}
    missing = {cause: count for cause, count in missing.items() if count}
    examples = {cause: text for cause, text in report["missing_data_examples"].items() if cause in missing}
    gone = old.get("fallbacks", [])
    fallbacks = [*new.get("fallbacks", []), *(entry for entry in report["fallbacks"] if entry not in gone)]
    return {**report, "translated": report["translated"] - old["translated"] + new["translated"], "fallbacks": fallbacks,
            "missing_data": missing, "missing_data_examples": examples}
