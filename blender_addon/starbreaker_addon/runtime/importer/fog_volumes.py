"""The authored fog volumes of a package in the two lighting modes (WOR-1957; contract WOR-1965).

The exporter writes each fog volume as an object ``fog_<name>`` with the material of the Realistic mode
(``crates/starbreaker-nodes/src/fog.rs``). In both modes camera, transmission and volume-scatter rays see it:
like the engine, the fog dims and lights the view only, it does not shade surfaces or block lamps.

Ambient term (WOR-2467, ``InjectInscatteringCS``): in Game match only, a volume also emits
``fogColor · A`` per unit density, A being the env probe ambient of the inject pass. ``apply_fog_volumes`` gives
each volume that a probe reaches the finished material with that light (``game_match_table.py``, WOR-3858), and in the
Realistic mode the other one again. The add-on makes no material and no object. A volume whose lit material
is not in the file, or of a ship with an interior out of its place, keeps the Realistic one (``ambient_missing`` in the report).

The term is an engine shortcut for the sky and bounce light the fog scatters, so while any fog volume
has it, ``sync_world_scatter`` hides the world from volume-scatter rays (noise-free instead of
Cycles' sky in-scatter, WOR-2458) and restores it when no volume has it. Realistic keeps the
Cycles in-scatter of the world.

The package root holds the report (``starbreaker_fog_volume_report``): built and skipped volumes and, per volume, the
values of the fields the medium does not model (``fog_volume_utils.NOT_MODELLED``), the lighting mode,
the probes skipped for the ambient term and whether the world is hidden from volume scatter.
"""

from __future__ import annotations

import json
from typing import Any

import numpy as np

from .. import env_probe_utils as epu
from .. import fog_volume_utils as fvu
from ..container_scope import interior_anchor
from ..constants import (
    PROP_FOG_HID_WORLD_SCATTER,
    PROP_FOG_VOLUME_AMBIENT,
    PROP_FOG_VOLUME_ID,
    PROP_FOG_VOLUME_REPORT,
)
from ..game_match_table import FOG, keep_realistic_fog, stored_materials, way_home
from ..lighting_mode import is_game_match
from .environment_probes import probe_frame


def sync_world_scatter(scene: Any) -> bool:
    """Hide the world from volume-scatter rays while a fog volume of the scene has the probe
    ambient term (it stands for the engine fog's whole sky and room light), and give the
    visibility back when none has. Only a visibility this pass changed is given back."""
    world = getattr(scene, "world", None)
    if world is None:
        return False
    needed = any(obj.get(PROP_FOG_VOLUME_AMBIENT) for obj in scene.objects)
    if needed and world.cycles_visibility.scatter:
        world.cycles_visibility.scatter = False
        world[PROP_FOG_HID_WORLD_SCATTER] = True
    elif not needed and world.get(PROP_FOG_HID_WORLD_SCATTER):
        world.cycles_visibility.scatter = True
        del world[PROP_FOG_HID_WORLD_SCATTER]
    return needed


def _aabb(home: np.ndarray, matrix: Any, size: Any) -> Any:
    """With the ship where the exporter put it: there the exporter chose the probes of each volume."""
    return epu.box_world_aabb(home @ np.array(matrix), size)


class FogVolumesMixin:
    """The materials of the fog volumes of a package."""

    def apply_fog_volumes(self) -> list[dict[str, Any]]:
        """Give each fog volume its material for the lighting mode. Returns a report row for each record."""
        package_root = self.package_root
        scene = getattr(self.context, "scene", None)
        interiors = self.package.scene.interiors
        if not any(interior.fog_volumes for interior in interiors):
            package_root.pop(PROP_FOG_VOLUME_REPORT, None)
            sync_world_scatter(scene)
            return []
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # fresh matrix_world
        objects = [package_root, *package_root.children_recursive]
        game_match = is_game_match(self.context)
        home, problem = way_home(package_root, lambda index: self._anchor_at(objects, interiors, index))
        probes, probe_skips = self._fog_probes(objects, interiors, home) if game_match else ([], {})
        ambient = self._ambient_lights(objects, interiors, home) if probes else []
        realistic = keep_realistic_fog(package_root)
        lit = stored_materials(package_root, FOG) if probes and problem is None else {}
        volumes: dict[str, list[Any]] = {}
        for obj in objects:
            if obj.get(PROP_FOG_VOLUME_ID):
                volumes.setdefault(obj[PROP_FOG_VOLUME_ID], []).append(obj)
        rows: list[dict[str, Any]] = []
        number = 0  # of the volumes that the exporter built
        for index, interior in enumerate(interiors):
            for record in interior.fog_volumes:
                row = fvu.fog_report_row(record, interior.name)
                rows.append(row)
                key = f"{index}:{record.raw.get('entity_id') or record.name}"
                if row["skip"] is not None:
                    continue
                half = tuple(edge / 2.0 for edge in row["size"])
                box, number = fvu.fog_authored_box(half, record.scale, number), number + 1
                if key not in volumes:
                    row["skip"] = "object_missing"
                    continue
                row["object"] = volumes[key][0].name
                for obj in volumes[key]:  # the user can duplicate one
                    self._show_material(obj, _aabb(home, obj.matrix_world, box), row, probes, ambient, lit.get(key), realistic.get(key), problem)
        built = [row for row in rows if row["skip"] is None]
        report = {
            "built": len(built),
            "lighting_mode": "game_match" if game_match else "realistic",
            "ambient_probes_skipped": probe_skips,
            "world_hidden_from_volume_scatter": sync_world_scatter(scene),
            "skipped": {row["name"]: row["skip"] for row in rows if row["skip"] is not None},
            "volumes": rows,
        }
        package_root[PROP_FOG_VOLUME_REPORT] = json.dumps(report, sort_keys=True)
        return rows

    def _fog_probes(self, objects: list[Any], interiors: list[Any], home: np.ndarray) -> tuple[list[dict[str, Any]], dict[str, str]]:
        """The probes with a baked diffuse cube and their boxes with the ship at ``home``, in engine order, and the skipped
        probes with the reason."""
        probes, skipped = [], {}
        for index, interior in enumerate(interiors):
            if not interior.environment_probes:
                continue
            anchor = interior_anchor(objects, index, interior)
            for probe in interior.environment_probes:
                reason = epu.probe_skip_reason(probe)
                if reason is None and anchor is None:
                    reason = "container_anchor_missing"
                if reason is None and not probe.diffuse_cube:
                    reason = "diffuse_cube_file_missing"
                if reason is not None:
                    skipped[probe.name] = reason
                    continue
                probes.append({"probe": probe, "aabb": _aabb(home, anchor.matrix_world @ probe_frame(probe), probe.box_size_m)})
        probes.sort(key=lambda item: epu.probe_order_key(item["probe"]))
        return probes, skipped

    @staticmethod
    def _show_material(obj: Any, box: tuple[Any, Any], row: dict[str, Any], probes: list[dict[str, Any]],
                       ambient: list[dict[str, Any]], lit: Any, realistic: Any, problem: str | None) -> None:
        """``box``: the corners of the authored size, by which the exporter chose the lit volumes.
        ``lit``, ``realistic``: the finished material of the file with and without the probes' light."""
        low, high = box
        reaching = [item["probe"].name for item in probes if epu.aabbs_overlap(low, high, *item["aabb"])]
        # Two objects with one id: the table does not say which material is whose, so there is no way back.
        can_show = lit is not None and realistic is not None
        if reaching and not can_show:
            row["ambient_missing"] = problem or "material_not_in_file"
        if reaching and can_show:
            lights = [light["name"] for light in ambient
                      if epu.ambient_light_reaches_box(light["position"], light["radius"], low, high)]
            row["ambient_probes"], row["ambient_lights"] = reaching, lights
            obj[PROP_FOG_VOLUME_AMBIENT] = json.dumps({"probes": reaching, "ambient_lights": lights}, sort_keys=True)
            obj.material_slots[0].material = lit
        elif obj.get(PROP_FOG_VOLUME_AMBIENT):
            if realistic is None:
                raise RuntimeError(f"The file has no Realistic material for {obj.name}: export the package again")
            del obj[PROP_FOG_VOLUME_AMBIENT]
            obj.material_slots[0].material = realistic
