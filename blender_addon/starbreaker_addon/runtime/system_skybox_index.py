"""Read the system skybox index ``Data/skyboxes.json`` (bpy-free).

``starbreaker skybox export <export root>`` writes the index (format: the
decomposed export contract, "System skybox index"). Each entry names a star
system; an entry with ``world`` has a baked sky with the same keys as a package
``world``. For an entry with ``error`` in place of ``world``, the reader reports
the bake failure in the console. The system list comes from the file and
contains only baked skies.
Each entry's ``star`` (the system's SunLight entity, contract "System skybox
index") is read into ``SystemStar``: its linear ``color`` and the authored
intensity curve. ``SystemStar.lamp_strength`` is the sun lamp strength of the
engine rule ``S = pi * SunColor`` (docs/engine-light-ambient-exposure-rule.md)
at the curve's first authored point (``dist1``, ``intensity1``): a package has
no position in the system, so no viewer distance picks another point.
"""

from __future__ import annotations

from dataclasses import dataclass
import json
import math
from pathlib import Path

from ..manifest import SkyboxWorldRecord

INDEX_RELATIVE_PATH = Path("Data") / "skyboxes.json"


@dataclass(frozen=True)
class SystemStar:
    entity: str
    color: tuple[float, float, float]  # linear RGB of lightColor
    intensity: float  # intensity1: the authored intensity at dist1

    @property
    def lamp_strength(self) -> float:
        """Blender sun strength (W/m²): the engine shades the star without 1/pi."""
        return math.pi * self.intensity


@dataclass(frozen=True)
class SystemSkybox:
    system: str
    world: SkyboxWorldRecord
    star: SystemStar | None = None


def _number(value: object, what: str) -> float:
    if not isinstance(value, (int, float)) or isinstance(value, bool) or not math.isfinite(value) or value < 0:
        raise ValueError(f"Skybox index star needs a finite nonnegative {what}")
    return float(value)


def parse_star(value: object) -> SystemStar | None:
    """The ``star`` of an index entry; None when the entry has none (an older index)."""
    if value is None:
        return None
    if not isinstance(value, dict):
        raise ValueError("Skybox index 'star' must be an object")
    color = value.get("color")
    params = value.get("params")
    if not isinstance(color, list) or len(color) != 3:
        raise ValueError("Skybox index star needs a 3-value 'color'")
    if not isinstance(params, dict):
        raise ValueError("Skybox index star needs 'params'")
    return SystemStar(
        entity=str(value.get("entity") or ""),
        color=tuple(_number(channel, "color") for channel in color),
        intensity=_number(params.get("intensity1"), "params.intensity1"),
    )


def index_path(export_root: Path) -> Path:
    return Path(export_root) / INDEX_RELATIVE_PATH


def parse_index(value: object) -> list[SystemSkybox]:
    """Report bake failures and return the baked skies, sorted by system."""
    if not isinstance(value, dict) or not isinstance(value.get("skyboxes"), list):
        raise ValueError("Skybox index needs a 'skyboxes' list")
    skies: list[SystemSkybox] = []
    for entry in value["skyboxes"]:
        if not isinstance(entry, dict):
            continue
        system = entry.get("system")
        if "world" not in entry:
            error = entry.get("error")
            if isinstance(system, str) and system and isinstance(error, str):
                print(f"[StarBreaker] WARNING: System sky '{system}' did not bake: {error}")
            continue
        if not isinstance(system, str) or not system:
            raise ValueError("Skybox index entry needs a 'system' name")
        world = SkyboxWorldRecord.from_value(entry["world"])
        if world is not None:
            skies.append(SystemSkybox(system=system, world=world, star=parse_star(entry.get("star"))))
    return sorted(skies, key=lambda sky: sky.system)


def load_index(export_root: Path) -> list[SystemSkybox] | None:
    """The index of an export root, or None when the root has no index."""
    path = index_path(export_root)
    if not path.is_file():
        return None
    return parse_index(json.loads(path.read_text(encoding="utf-8")))
