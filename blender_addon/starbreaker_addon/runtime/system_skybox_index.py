"""Read the system skybox index ``Data/skyboxes.json`` (bpy-free).

``starbreaker skybox export <export root>`` writes the index (format: the
decomposed export contract, "System skybox index"). Each entry names a star
system; an entry with ``world`` has a baked sky with the same keys as a package
``world``. An entry with only ``container`` and ``error`` did not bake and is
not offered. The system list comes from the file, never from a name list.
"""

from __future__ import annotations

from dataclasses import dataclass
import json
from pathlib import Path

from ..manifest import SkyboxWorldRecord

INDEX_RELATIVE_PATH = Path("Data") / "skyboxes.json"


@dataclass(frozen=True)
class SystemSkybox:
    system: str
    world: SkyboxWorldRecord


def index_path(export_root: Path) -> Path:
    return Path(export_root) / INDEX_RELATIVE_PATH


def parse_index(value: object) -> list[SystemSkybox]:
    """The baked system skies of an index document, sorted by system."""
    if not isinstance(value, dict) or not isinstance(value.get("skyboxes"), list):
        raise ValueError("Skybox index needs a 'skyboxes' list")
    skies: list[SystemSkybox] = []
    for entry in value["skyboxes"]:
        if not isinstance(entry, dict) or "world" not in entry:
            continue
        system = entry.get("system")
        if not isinstance(system, str) or not system:
            raise ValueError("Skybox index entry needs a 'system' name")
        world = SkyboxWorldRecord.from_value(entry["world"])
        if world is not None:
            skies.append(SystemSkybox(system=system, world=world))
    return sorted(skies, key=lambda sky: sky.system)


def load_index(export_root: Path) -> list[SystemSkybox] | None:
    """The index of an export root, or None when the root has no index."""
    path = index_path(export_root)
    if not path.is_file():
        return None
    return parse_index(json.loads(path.read_text(encoding="utf-8")))
