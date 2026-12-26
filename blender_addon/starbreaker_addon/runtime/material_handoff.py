"""What the exporter already finished in a ``scene.blend``, and what is left to do on open (WOR-3217).

The exporter marks two things, and the load refresh (``package_ops``) does only the rest:

- **A material:** ``starbreaker_material_writer`` = ``exporter:<n>``. A slot with such a material
  is kept, unless the material is stale (``exporter_material_is_stale``). When the add-on builds a
  material again it removes the mark (``importer/material_build.py``), and a copy that it makes for
  itself has none (``copy_for_addon``). Materials share node groups,
  and the first build makes a group current for all its users. So before the first build every stale
  material gets the mark ``exporter:0`` (``mark_stale_materials``): it stays stale until it is built,
  also in a later load after Esc.
- **The package root:** ``starbreaker_ready``, a JSON text::

      {"schema": 1, "material_version": 1, "materials": 1, "passes": {"holo_volumes": 1, "world": 1}}

  ``material_version`` is the ``<n>`` of the writer, also in a file with an open step: it says if the
  file is of an old export (``old_export.py``). Each other number is the version of the finished step. ``materials`` is the per-object step: the slots,
  the decal host binding, the instance glow colour and the screen marks. Without it, each object is visited once; its finished
  slots are still kept. ``passes`` has the closing passes by the names in ``PACKAGE_PASSES``. A step
  runs when it is absent, when its number is lower than the add-on's, or when a step that it needs
  runs (``steps_to_run``). One exception: the exporter binds the decals that lie over another object
  (``pom_foreign_hosts``, WOR-3848) from the records of all materials, also of those that it leaves to the
  add-on, and it draws the projected decals (``projected_decals``, WOR-3849) only when it has the material
  of each object under them. It raises the sheets (``raised_sheets``, WOR-3850) on the result of those two.
  It finds the blockers of the lamps (``area_lights``, WOR-3851) only when it has all meshes near them.
  So the first load does the per-object step and keeps the four results (``kept_passes``). A change of the outfit
  keeps the first one, when it took those meshes from the item files.
  A raised sheet of the exporter has no mark on its material, like each copy of the add-on: its slot is
  finished while the load keeps that pass, and else it is built again.
  ``lighting_mode`` is the mode in which the ``MODE_STEPS`` left the package, and
  absent for Realistic, the mode of the exporter. In a scene of the other mode those steps are not finished:
  the package was appended into it, with no switch of the mode since then (WOR-3858).

A root with no ``starbreaker_ready`` works as before the handoff: one empty slot runs every pass, and
a package with no empty slot runs none. The marks of the steps that run are removed first and written
back at the end, so a load that Esc or an error stops does them again on the next open.

A paint change or a manual refresh keeps no slot, but a package with a paint table keeps them all. Its
manual refresh also does the ``SCENE_STEPS`` again: the root can be appended into another scene.
The lamps (``area_lights``) are not in them: that pass is slow and only needed when all packages of the scene together
are over the limit of Cycles (``paint_lamps.lamps_are_open``, WOR-4057). No bpy at import.
"""

from __future__ import annotations

import json
from typing import Any, NamedTuple

from .constants import (
    PROP_HOLO_VOLUME_ID, PROP_IMAGE_SOURCE_MTIME, PROP_IMAGE_STORED_VALUES, PROP_MATERIAL_WRITER, PROP_PACKAGE_READY,
    PROP_RAISED_SHEET_SOURCE, SCENE_LIGHTING_MODE_DEFAULT,
)

READY_SCHEMA = 1
#: The oldest exporter material that this add-on keeps is of this version.
MATERIAL_WRITER_VERSION = 1
WRITER_PREFIX = "exporter:"
#: The mark of a stale material: older than every version of the writer.
STALE_WRITER = f"{WRITER_PREFIX}0"
MATERIAL_VERSION = "material_version"
MATERIALS = "materials"
POM_FOREIGN_HOSTS = "pom_foreign_hosts"
PROJECTED_DECALS = "projected_decals"
RAISED_SHEETS = "raised_sheets"
AREA_LIGHTS = "area_lights"
HOLO_VOLUMES = "holo_volumes"
LIGHTING_MODE = "lighting_mode"


class PackageStep(NamedTuple):
    name: str
    version: int
    needs: tuple[str, ...] = ()


#: The per-object step. It runs before the closing passes.
MATERIALS_STEP = PackageStep(MATERIALS, 1)
#: The closing passes, in the order in which they run. ``package_ops`` has the call of each one.
PACKAGE_PASSES = (
    PackageStep("engine_glow", 1, (MATERIALS,)),
    PackageStep("shared_glow", 1, (MATERIALS,)),
    PackageStep(POM_FOREIGN_HOSTS, 1, (MATERIALS,)),
    PackageStep(PROJECTED_DECALS, 1, (MATERIALS, POM_FOREIGN_HOSTS)),
    # Copies the materials that the steps above left in the slots.
    PackageStep(RAISED_SHEETS, 1, (MATERIALS, POM_FOREIGN_HOSTS, PROJECTED_DECALS)),
    # Makes each card from its own sidecar and canvas: it reads no slot. ``finished_steps`` opens it
    # when the material of a card is stale, as no slot of the per-object step has that material.
    PackageStep(HOLO_VOLUMES, 1),
    # The emission sampling of each material that a step above made. In a package with a paint table the two
    # glow steps only take the glow copies off, and this one makes them (``package_settings.py``).
    PackageStep("game_match", 1, (
        MATERIALS, "engine_glow", "shared_glow", "pom_foreign_hosts", "projected_decals", "raised_sheets", "holo_volumes")),
    # A new version of one of these two: also ``game_match_table.TABLE_SCHEMA``.
    PackageStep("environment_probes", 1),
    PackageStep("fog_volumes", 1),
    # Ray casts against the meshes, so also the decal meshes and the cut faces.
    PackageStep(AREA_LIGHTS, 1, (MATERIALS, POM_FOREIGN_HOSTS, PROJECTED_DECALS)),
    PackageStep("skin_media", 1, (MATERIALS,)),
    PackageStep("world", 1),
    PackageStep("transparent_depth", 1),
)
STEPS = (MATERIALS_STEP, *PACKAGE_PASSES)
#: The steps whose result is in the scene. An append brings the mark of the root and not that result,
#: so a manual refresh of a package with a paint table does not trust the mark of these (WOR-3898).
SCENE_STEPS = frozenset({"game_match", "world", "transparent_depth"})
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


def exporter_material_is_stale(material: Any) -> bool:
    """True for a material of the exporter that this add-on would now build in another way."""
    version = writer_version(material)
    if version is None:
        return False
    return version < MATERIAL_WRITER_VERSION or _has_old_group(getattr(material, "node_tree", None))


def mark_stale_materials(materials: Any) -> None:
    """Keep the answer of ``exporter_material_is_stale`` for each stale material of ``materials``.
    To call before a build changes a shared group: after it, their groups look current."""
    for material in materials:
        if getattr(material, "library", None) is None and exporter_material_is_stale(material):
            material[PROP_MATERIAL_WRITER] = STALE_WRITER


def is_finished_material(material: Any) -> bool:
    """True when the load refresh keeps the slot of this material."""
    if writer_version(material) is None or getattr(material, "library", None) is not None:
        return False
    nodes = getattr(getattr(material, "node_tree", None), "nodes", None)
    return nodes is not None and len(nodes) > 0 and not exporter_material_is_stale(material)


def is_raised_sheet(material: Any) -> bool:
    """True for the copy that a raised sheet draws (``importer/raised_sheets.py``)."""
    get = getattr(material, "get", None)
    return callable(get) and get(PROP_RAISED_SHEET_SOURCE) is not None


def copy_for_addon(material: Any) -> Any:
    """A copy that the add-on changes into a material of its own (a decal clone, a glow copy, a raised
    sheet). It has no mark: the exporter did not write it, so a later load must not keep it as finished."""
    copy = material.copy()
    copy.pop(PROP_MATERIAL_WRITER, None)
    return copy


def stamp_exporter_images(images: Any, importer: Any) -> None:
    """Stamp each image of the exporter's materials as an image that the add-on loads. The exporter
    writes the ``.blend`` before the time of the file is final, so it cannot do this. An image of a
    palette has an empty stamp from the exporter: it has no other mark."""
    for image in images:
        stamp = image.get(PROP_IMAGE_SOURCE_MTIME)
        if image.library is None and (stamp == "" or stamp is None and image.get(PROP_IMAGE_STORED_VALUES)):
            importer._refresh_image_source(image, importer._image_file_path(image))


def _has_old_group(tree: Any) -> bool:
    """A versioned group of another version. A build of the material makes each one again, in place."""
    from .importer.graph_emit import EMITTER_VERSION, PROP_EMITTER_VERSION, PROP_VARIANT_KEY
    from .importer.missing_data import MISSING_DATA_GROUP, MISSING_DATA_SIGNATURE
    from .importer.to_principled import to_principled_version
    from .palette_utils import PALETTE_GROUP_VERSION

    for node in getattr(tree, "nodes", ()):
        group = getattr(node, "node_tree", None)
        if group is None:
            continue
        if group.name == MISSING_DATA_GROUP:
            if group.get("starbreaker_runtime_built_signature") != MISSING_DATA_SIGNATURE:
                return True
            continue
        palette = group.get("starbreaker_palette_signature")
        if isinstance(palette, str) and not palette.startswith(f"{PALETTE_GROUP_VERSION}:"):
            return True
        wanted = EMITTER_VERSION if group.get(PROP_VARIANT_KEY) else to_principled_version(group.name)
        if wanted is not None and group.get(PROP_EMITTER_VERSION) != wanted:
            return True
    return False


# -- the package mark --------------------------------------------------------------


def finished_steps(package_root: Any, mode: str) -> dict[str, int] | None:
    """The finished steps by name in a scene of the lighting mode ``mode``, or ``None`` when the root has
    no mark. A mark that this add-on cannot read is a package with no finished step."""
    ready = _ready(package_root)
    if ready is None:
        return None
    passes = ready.get("passes")
    steps = {**(passes if isinstance(passes, dict) else {}), MATERIALS: ready.get(MATERIALS)}
    if HOLO_VOLUMES in steps and _has_stale_card(package_root):
        del steps[HOLO_VOLUMES]
    if ready.get(LIGHTING_MODE, SCENE_LIGHTING_MODE_DEFAULT) != mode:
        steps = {name: version for name, version in steps.items() if name not in MODE_STEPS}
    return {name: version for name, version in steps.items() if type(version) is int}


def _has_stale_card(package_root: Any) -> bool:
    """True when a hologram of the exporter has a material that this add-on builds in another way."""
    return any(
        exporter_material_is_stale(slot.material)
        for obj in package_root.children_recursive if obj.get(PROP_HOLO_VOLUME_ID)
        for slot in obj.material_slots
    )


def kept_passes(package_root: Any, finished: dict[str, int], *, hosts_are_done: bool = False) -> frozenset[str]:
    """The finished passes that stay as they are although slots are built now: the exporter's hosts of the
    decals over other objects, its projected decals, its raised sheets and its lamps, in the first load of its file. Not
    when a slot has a stale material: the per-object step then takes the faces out of the clones, and builds the hosts again.
    ``hosts_are_done``: only the hosts stay, also after the first load. A change of the outfit took the meshes from
    the item files (``character/relief_meshes.py``, WOR-4064), and the other passes follow it."""
    if POM_FOREIGN_HOSTS not in finished or (MATERIALS in finished and not hosts_are_done):
        return frozenset()
    slots = (slot for obj in package_root.children_recursive if obj.type == "MESH" for slot in obj.material_slots)
    materials = {slot.material.name: slot.material for slot in slots if slot.material is not None}
    # The copy in a raised sheet has no mark, and its material can be in no slot.
    if any(exporter_material_is_stale(m) or is_raised_sheet(m) and _has_old_group(m.node_tree) for m in materials.values()):
        return frozenset()
    if hosts_are_done:
        return frozenset({POM_FOREIGN_HOSTS})
    kept = {POM_FOREIGN_HOSTS, PROJECTED_DECALS, AREA_LIGHTS}.intersection(finished)
    if PROJECTED_DECALS in kept and RAISED_SHEETS in finished:  # they are on the decal meshes too
        kept.add(RAISED_SHEETS)
    return frozenset(kept)


def steps_to_run(finished: dict[str, int], *, materials: bool = False, keep: frozenset[str] = frozenset()) -> set[str]:
    """The steps that are not finished, and each finished one that needs a step that runs. For those of
    ``keep`` the per-object step does not count. ``materials``: slots are built now, so that step runs."""
    run: set[str] = {MATERIALS} if materials else set()
    for step in STEPS:
        needs = set(step.needs) - ({MATERIALS} if step.name in keep else set())
        if finished.get(step.name, 0) < step.version or run.intersection(needs):
            run.add(step.name)
    return run


def material_version(package_root: Any) -> int | None:
    """The version of the exporter's materials in this package, or ``None`` with no readable mark."""
    version = (_ready(package_root) or {}).get(MATERIAL_VERSION)
    return version if type(version) is int else None


def open_exporter_steps(package_root: Any) -> list[str]:
    """The steps with no current mark, in their order. The lighting mode of the scene does not count."""
    ready = _ready(package_root) or {}
    finished = finished_steps(package_root, ready.get(LIGHTING_MODE, SCENE_LIGHTING_MODE_DEFAULT)) or {}
    return [step.name for step in STEPS if finished.get(step.name, 0) < step.version]


def has_unfinished_steps(package_root: Any, mode: str) -> bool:
    """True when the exporter marked the package and a step is left. False without a mark."""
    finished = finished_steps(package_root, mode)
    return finished is not None and bool(steps_to_run(finished))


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


def with_exporter_report(exporter: dict[str, Any] | None, built: dict[str, Any]) -> dict[str, Any]:
    """The translation report of the kept materials (the exporter's) and of the ones built now."""
    if not exporter:
        return built
    missing = dict(exporter.get("missing_data", {}))
    for cause, count in built["missing_data"].items():
        missing[cause] = missing.get(cause, 0) + count
    return {
        "translated": exporter.get("translated", 0) + built["translated"],
        "fallbacks": [*exporter.get("fallbacks", []), *built["fallbacks"]],
        "missing_data": dict(sorted(missing.items())),
        "missing_data_examples": {**built["missing_data_examples"], **exporter.get("missing_data_examples", {})},
    }
