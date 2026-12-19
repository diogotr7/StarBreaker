"""Pinhole camera with Blender's conventions, in pure numpy.

Used by the camera solve (``solve.py``) inside and outside Blender, so it
must not import ``bpy`` or anything beyond numpy.

Conventions (the same as a Blender camera object):
- ``rotation_euler`` is Blender's XYZ Euler in radians: R = Rz @ Ry @ Rx.
- The camera looks down its local -Z axis, local +Y is up.
- ``fov_deg`` is the HORIZONTAL field of view (Blender ``sensor_fit =
  'HORIZONTAL'``), square pixels, no lens shift.
- Pixel coordinates: x to the right, y down, origin at the top-left corner of
  the image; the centre of pixel (col, row) is at (col + 0.5, row + 0.5).

Public: ``Camera`` (JSON load/save, ``project``), ``perturbed``, ``euler_to_matrix``,
``matrix_to_euler``, ``look_at``.
"""
from __future__ import annotations

import json
import math
from dataclasses import asdict, dataclass, field
from pathlib import Path

import numpy as np


def euler_to_matrix(euler) -> np.ndarray:
    x, y, z = (float(a) for a in euler)
    cx, sx, cy, sy, cz, sz = math.cos(x), math.sin(x), math.cos(y), math.sin(y), math.cos(z), math.sin(z)
    rx = np.array([[1, 0, 0], [0, cx, -sx], [0, sx, cx]])
    ry = np.array([[cy, 0, sy], [0, 1, 0], [-sy, 0, cy]])
    rz = np.array([[cz, -sz, 0], [sz, cz, 0], [0, 0, 1]])
    return rz @ ry @ rx


def matrix_to_euler(m: np.ndarray) -> list[float]:
    """Inverse of ``euler_to_matrix`` (XYZ order), away from gimbal lock."""
    y = math.asin(max(-1.0, min(1.0, -m[2, 0])))
    x = math.atan2(m[2, 1], m[2, 2])
    z = math.atan2(m[1, 0], m[0, 0])
    return [x, y, z]


def look_at(location, target, roll: float = 0.0) -> list[float]:
    """Euler for a camera at ``location`` looking at ``target`` with world +Z up."""
    loc = np.asarray(location, float)
    back = loc - np.asarray(target, float)
    back /= np.linalg.norm(back)  # camera +Z points away from the target
    right = np.cross([0.0, 0.0, 1.0], back)
    right /= np.linalg.norm(right)
    up = np.cross(back, right)
    m = np.stack([right, up, back], axis=1)
    if roll:
        c, s = math.cos(roll), math.sin(roll)
        m = m @ np.array([[c, -s, 0], [s, c, 0], [0, 0, 1]])
    return matrix_to_euler(m)


@dataclass
class Camera:
    location: list[float]
    rotation_euler: list[float]
    fov_deg: float
    width: int
    height: int
    extra: dict = field(default_factory=dict)

    @property
    def matrix(self) -> np.ndarray:
        return euler_to_matrix(self.rotation_euler)

    @property
    def focal_px(self) -> float:
        return (self.width / 2.0) / math.tan(math.radians(self.fov_deg) / 2.0)

    @property
    def vertical_fov_deg(self) -> float:
        return math.degrees(2.0 * math.atan((self.height / 2.0) / self.focal_px))

    def project(self, points: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        """World points (N,3) to pixel coordinates (N,2) and depth (N,).

        Depth is the distance along the view axis; points behind the camera
        get depth <= 0 and meaningless pixel coordinates.
        """
        q = (np.asarray(points, float) - np.asarray(self.location, float)) @ self.matrix
        depth = -q[:, 2]
        safe = np.where(np.abs(depth) < 1e-9, 1e-9, depth)
        f = self.focal_px
        u = self.width / 2.0 + f * q[:, 0] / safe
        v = self.height / 2.0 - f * q[:, 1] / safe
        return np.stack([u, v], axis=1), depth

    def scaled(self, width: int, height: int) -> "Camera":
        """The same view at another resolution with the same aspect ratio."""
        return Camera(list(self.location), list(self.rotation_euler), self.fov_deg, width, height, dict(self.extra))

    def to_json(self) -> dict:
        d = asdict(self)
        d["vertical_fov_deg"] = self.vertical_fov_deg
        d["convention"] = "blender camera, XYZ euler radians, horizontal fov, sensor_fit HORIZONTAL"
        return d

    @classmethod
    def from_json(cls, d: dict) -> "Camera":
        return cls([float(v) for v in d["location"]], [float(v) for v in d["rotation_euler"]],
                   float(d["fov_deg"]), int(d["width"]), int(d["height"]), dict(d.get("extra", {})))

    def save(self, path) -> None:
        Path(path).write_text(json.dumps(self.to_json(), indent=2) + "\n")

    @classmethod
    def load(cls, path) -> "Camera":
        return cls.from_json(json.loads(Path(path).read_text()))


def perturbed(cam: Camera, fov_deg: float, move_frac: float, rot_deg: float, seed: int,
              about=(0.0, 0.0, 0.0)) -> Camera:
    """``cam`` moved by ``move_frac`` of its distance to ``about`` in a random
    direction, turned ``rot_deg`` about a random axis, with ``fov_deg``.
    For proof runs: a known wrong start for the solve."""
    rng = np.random.default_rng(seed)
    loc = np.asarray(cam.location, float)
    d = rng.normal(size=3)
    loc = loc + d / np.linalg.norm(d) * move_frac * np.linalg.norm(loc - np.asarray(about, float))
    axis = rng.normal(size=3)
    axis /= np.linalg.norm(axis)
    a = math.radians(rot_deg)
    k = np.array([[0, -axis[2], axis[1]], [axis[2], 0, -axis[0]], [-axis[1], axis[0], 0]])
    r = np.eye(3) + math.sin(a) * k + (1 - math.cos(a)) * k @ k
    return Camera(list(loc), matrix_to_euler(r @ cam.matrix), fov_deg, cam.width, cam.height, dict(cam.extra))
