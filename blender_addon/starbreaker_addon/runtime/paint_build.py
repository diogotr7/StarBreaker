"""Build the slots of a paint that the exporter could not finish (WOR-3853).

A paint table (``paint_table.py``) has the finished material of each slot. A slot that the exporter
cannot write yet, such as a decal, has the number -2 there. A swap then builds that slot in the new
paint with the code of the load, and keeps every finished slot. After it, the closing passes that
follow the materials run as after a load: they copy or move what the slots show. A package with no
such slot, and with no slot that a pass changed, does not come here and needs no package file.
"""

from __future__ import annotations

from typing import Any, NamedTuple

from ..palette import is_no_palette_id, resolved_palette_id
from .constants import PROP_DECAL_HOST_CHANNEL, PROP_DECAL_HOST_RGB, PROP_MATERIAL_SIDECAR, PROP_PALETTE_ID, PROP_SCENE_CHILD
from .material_handoff import MATERIALS, PACKAGE_PASSES, set_steps_finished, steps_to_run

HULL = -1


class Look(NamedTuple):
    """The material sidecar and the palette of one object in a paint."""

    sidecar: str | None
    palette_id: str | None


def object_look(package: Any, paint: Any, obj: Any) -> Look:
    """What ``obj`` wears in ``paint`` (a row of the table), by the rules of the exporter's
    ``blend_assembly/paint_table.py``: the hull and the parts that ``paints.json`` names change,
    every other object looks as in scene.json. One that names no palette has there the palette of the
    ship in the export, never the one of ``paint`` (WOR-3932)."""
    from .package_ops import _scene_instance_from_object, _sidecar_default_palette_id

    instance = _scene_instance_from_object(obj)
    own = Look(
        instance.material_sidecar if instance is not None else None,
        resolved_palette_id(package, instance.palette_id if instance is not None else None, package.scene.root_entity.palette_id),
    )
    if paint.authored:
        return own
    record = package.paints.get(paint.id)  # none: the paint changes colours only
    child = obj.get(PROP_SCENE_CHILD)
    if child == HULL:
        sidecar = record.exterior_material_sidecar if record is not None else None
        look = Look(sidecar, paint.id if paint.id in package.palettes else None)
    else:
        parts = record.parts if record is not None else ()
        part = next((part for part in parts if child is not None and child in part.children), None)
        if part is None:
            return own
        look = Look(part.material_sidecar, part.palette_id)
    sidecar = look.sidecar or own.sidecar
    return Look(sidecar, look.palette_id or (_sidecar_default_palette_id(package, sidecar) if sidecar else None))


class PaintBuilder:
    """Make it before the first change of a swap: it reads the package files."""

    def __init__(self, context: Any, package_root: Any) -> None:
        from .importer import PackageImporter
        from .package_ops import _load_package_from_root

        self.context, self.root = context, package_root
        try:
            self.package = _load_package_from_root(package_root)
        except OSError as error:
            raise RuntimeError(f"This paint needs the files of the package: {error}. Nothing was changed") from error
        self.importer = PackageImporter(context, self.package, package_root=package_root, create_template_collection=False)
        self.importer.keep_finished_slots = True
        self.host_slots = self.importer.drawn_host_slots(package_root)

    def build(self, changes: Any, paint: Any, objects: list[Any], unfinished: list[Any]) -> int:
        """Name the look of the paint on ``objects`` and build the slots of ``unfinished``; the number of
        slots. ``changes`` records the properties, so that a failure can put them back."""
        from .package_ops import _suspend_heavy_viewports, _temporary_object_mode

        changes.set_property(self.root, PROP_PALETTE_ID, self._ship_palette(paint) or "")
        looks = [(obj, object_look(self.package, paint, obj)) for obj in objects]
        applied = 0
        with _suspend_heavy_viewports(self.context), _temporary_object_mode(self.context):
            for obj, look in looks:
                changes.set_property(obj, PROP_MATERIAL_SIDECAR, look.sidecar)
                changes.set_property(obj, PROP_PALETTE_ID, self.importer._effective_palette_id(look.palette_id))
            self._renew_host_routes(changes)
            for obj, look in looks:
                if obj in unfinished:
                    applied += self.importer.rebuild_object_materials(obj, look.palette_id)
            self.importer.repaint_decal_copies(self.root, self.host_slots)
        return applied

    def _renew_host_routes(self, changes: Any) -> None:
        """The host colour that the load stored on each object is of the old paint, and a build reads it
        before it looks at the materials. An object with none of its own has the one of its parent, so
        all go before the first is found again."""
        meshes = [obj for obj in self.root.children_recursive if obj.type == "MESH" and obj.get(PROP_MATERIAL_SIDECAR)]
        for obj in meshes:
            for name in (PROP_DECAL_HOST_CHANNEL, PROP_DECAL_HOST_RGB):
                changes.remember_property(obj, name)
                obj.pop(name, None)
        for obj in meshes:
            self.importer.derive_decal_host_route(obj)

    def finish(self) -> None:
        """After the last change: nothing can be put back from here. A pass that fails stays open,
        so the next load runs it."""
        from .package_ops import (
            _PACKAGE_PASS_CALLS, _purge_orphaned_file_backed_images, _purge_orphaned_managed_materials,
            _purge_orphaned_runtime_groups,
        )

        self.context.view_layer.update()
        steps = steps_to_run({step.name: step.version for step in PACKAGE_PASSES}, materials=True) - {MATERIALS}
        set_steps_finished(self.root, steps, False)
        for step in PACKAGE_PASSES:
            if step.name in steps:
                _PACKAGE_PASS_CALLS[step.name](self.context, self.package, self.importer, self.root)
        self.importer._apply_deferred_pom_background_bias()
        self.importer._flush_pending_orphan_materials()
        # Not the translation report of this run, which built only a few materials (``paint_table._count_paint``).
        set_steps_finished(self.root, steps, True)
        _purge_orphaned_managed_materials()
        _purge_orphaned_runtime_groups()
        _purge_orphaned_file_backed_images()

    def _ship_palette(self, paint: Any) -> str | None:
        """The palette of an object that names none. ``None``: the one of scene.json, as in a new file."""
        if paint.authored:
            return None
        if paint.id in self.package.palettes:
            return paint.id
        if not self.package.scene.root_entity.palette_id:
            return None
        # Not the palette of the authored paint, and not one with a similar name.
        return next((name for name in self.package.palettes if is_no_palette_id(self.package, name)), None)
