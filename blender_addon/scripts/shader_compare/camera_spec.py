"""bpy-free reader of a shot camera: the camera JSON the camera solve writes (WOR-1321).

One file per shot; the file name (without ``.json``) names the shot. The format is the
solve's ``Camera.to_json`` (``scripts/shader_compare/camera.py``, README "Camera JSON"):

    {"location": [x, y, z], "rotation_euler": [x, y, z], "fov_deg": 62.0,
     "width": 1920, "height": 1080, ...}

Blender conventions: ``rotation_euler`` is XYZ in radians, ``fov_deg`` is the HORIZONTAL
field of view (``sensor_fit = 'HORIZONTAL'``), square pixels, no lens shift.

Space: the world space of the compare scene that ``build_ship_scene.py`` saved. Run the
solve on that .blend, so the ship is already placed (and turned by ``--yaw-deg``) when
the camera is fitted.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

CONVENTION = "blender camera, XYZ euler radians, horizontal fov, sensor_fit HORIZONTAL"


@dataclass(frozen=True)
class ShotCamera:
    name: str
    location: tuple[float, float, float]
    rotation_euler: tuple[float, float, float]
    fov_deg: float
    width: int
    height: int


def _vector(raw: object, what: str) -> tuple[float, float, float]:
    if not isinstance(raw, list) or len(raw) != 3:
        raise ValueError(f"{what}: expected a list of 3 numbers, got {raw!r}")
    return tuple(float(v) for v in raw)


def parse_camera(name: str, raw: dict) -> ShotCamera:
    missing = [k for k in ("location", "rotation_euler", "fov_deg", "width", "height") if k not in raw]
    if missing:
        raise ValueError(f"camera {name}: missing {missing}")
    if raw.get("convention", CONVENTION) != CONVENTION:
        raise ValueError(f"camera {name}: convention {raw['convention']!r} is not {CONVENTION!r}")
    fov = float(raw["fov_deg"])
    if not 0.0 < fov < 180.0:
        raise ValueError(f"camera {name}: fov_deg {fov} is outside (0, 180)")
    width, height = int(raw["width"]), int(raw["height"])
    if width <= 0 or height <= 0:
        raise ValueError(f"camera {name}: size {width}x{height} is not positive")
    return ShotCamera(
        name=name,
        location=_vector(raw["location"], f"camera {name} location"),
        rotation_euler=_vector(raw["rotation_euler"], f"camera {name} rotation_euler"),
        fov_deg=fov,
        width=width,
        height=height,
    )


def load_camera(path: Path) -> ShotCamera:
    path = Path(path)
    return parse_camera(path.stem, json.loads(path.read_text(encoding="utf-8")))
