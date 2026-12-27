"""The game's poses and animations of a character: catalogue, clip assets, sampling, pose space (WOR-2076).

bpy-free. `starbreaker character clips` writes the catalogue
`<export root>/character_clips_<gender>.json` (the clips of the skeleton's
`.chrparams` animation list, including loose AIM files) and, per clip, the
asset `<export root>/Data/<id without extension>.clip.json` (bone-local
tracks). AIM assets retain the source extension as `.aim.clip.json`.
`gender_of` reads the gender of a build record.
`load_catalogue` reads the catalogue (again only when the file changes);
`Catalogue.playable` leaves out the additive clips (they need a base pose);
`load_asset` reads a clip asset. `sample_rotation` / `sample_translation`
give a track's value at a time (clamped to its ends; normalized slerp with a
sign fix for rotations, linear for translations). `pose_rotation` and
`pose_location` turn a bone-local value into the pose-bone value of a rest
(`rest_local` of the bone's and its parent's `matrix_local`): `pose_rot = R_rot^-1 * L_rot`,
`pose_loc = R_rot^-1 * (L_t - R_t)`, the math of the exporter's
`rig.rs::bone_curves`. `parse_clips_result` reads the `--json` result of the
command. Quaternions are `(w, x, y, z)`; matrices nested lists, row-major.
"""

from __future__ import annotations

import bisect
import json
import math
import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Sequence

from .cli_command import GENDERS
from .cli_result import USAGE_EXIT_CODE, BuildResult, error_sentence

CATALOGUE_VERSION = 2
ASSET_VERSION = 1
ASSET_SUFFIX = ".clip.json"
RESULT_SCHEMA = "starbreaker.character_clips"
RESULT_VERSION = 1

Quat = tuple[float, float, float, float]
Vec3 = tuple[float, float, float]


class ClipError(ValueError):
    """A catalogue or clip asset cannot be used (a plain message)."""


def gender_of(build: dict | None) -> str:
    """'male' / 'female' from a build record (`gender`, `Male` or `Female` from the file); '' with none."""
    gender = str((build or {}).get("gender") or "").lower()
    return gender if gender in GENDERS else ""


def catalogue_name(gender: str) -> str:
    return f"character_clips_{gender}.json"


@dataclass(frozen=True)
class Clip:
    id: str
    name: str
    group: str
    fps: float
    frames: int
    additive: bool = False
    source: str = ""

    @property
    def label(self) -> str:
        """'<group> / <name>', the clip in the search pop-up."""
        return f"{self.group} / {self.name}" if self.group else self.name


class Catalogue:
    def __init__(self, gender: str, clips: list[Clip]) -> None:
        self.gender = gender
        self.clips = clips
        self._by_id = {c.id: c for c in clips}

    @classmethod
    def parse(cls, text: str) -> Catalogue:
        data = json.loads(text)
        if not isinstance(data, dict) or data.get("version") not in (1, CATALOGUE_VERSION):
            version = data.get("version") if isinstance(data, dict) else None
            raise ClipError(f"The clip catalogue has version {version}; this add-on reads versions 1 and {CATALOGUE_VERSION}.")
        clips = [
            Clip(
                id=str(c["id"]),
                name=str(c.get("name") or ""),
                group=str(c.get("group") or ""),
                fps=float(c["fps"]),
                frames=int(c["frames"]),
                additive=bool(c.get("additive", False)),
                source=str(c.get("source") or ""),
            )
            for c in data.get("clips") or []
        ]
        return cls(str(data.get("gender") or ""), clips)

    def clip(self, clip_id: str) -> Clip | None:
        return self._by_id.get(clip_id)

    def playable(self) -> list[Clip]:
        """The clips that play alone (no additive clip: it needs a base pose), in catalogue order."""
        return [c for c in self.clips if not c.additive]


_loaded: dict[str, tuple[float, Catalogue]] = {}


def catalogue_path(export_root: str | Path, gender: str) -> Path:
    return Path(export_root) / catalogue_name(gender)


def load_catalogue(export_root: str | Path, gender: str) -> Catalogue:
    """The catalogue of a gender in an export root (read again when the file changes)."""
    path = catalogue_path(export_root, gender)
    try:
        stamp = os.stat(path).st_mtime
    except OSError as exc:
        raise ClipError(f"The export folder has no clip catalogue ({path}): {exc.strerror}.") from exc
    cached = _loaded.get(str(path))
    if cached is None or cached[0] != stamp:
        cached = (stamp, Catalogue.parse(path.read_text(encoding="utf-8")))
        _loaded[str(path)] = cached
    return cached[1]


def asset_relative(clip_id: str) -> str:
    """Keep the extension for AIM clips so they can coexist with CAF clips."""
    path = clip_id.replace("\\", "/")
    stem, ext = os.path.splitext(path)
    return f"Data/{path if ext.lower() == '.aim' else stem}{ASSET_SUFFIX}"


def asset_path(export_root: str | Path, clip_id: str) -> Path:
    return Path(export_root) / asset_relative(clip_id)


@dataclass
class Track:
    times: list[float]
    values: list[tuple[float, ...]]


@dataclass
class BoneTracks:
    bone: str
    rotation: Track | None = None
    translation: Track | None = None


@dataclass
class ClipAsset:
    id: str
    name: str
    fps: float
    frames: int
    duration: float
    additive: bool
    bones: list[BoneTracks] = field(default_factory=list)


def _track(value: Any, width: int, what: str) -> Track | None:
    if value is None:
        return None
    times = [float(t) for t in value.get("times") or []]
    values = [tuple(float(x) for x in v) for v in value.get("values") or []]
    if not times or len(times) != len(values) or any(len(v) != width for v in values):
        raise ClipError(f"The clip has a {what} track with {len(times)} times and {len(values)} values.")
    return Track(times, values)


def parse_asset(text: str) -> ClipAsset:
    data = json.loads(text)
    if not isinstance(data, dict) or data.get("version") != ASSET_VERSION:
        version = data.get("version") if isinstance(data, dict) else None
        raise ClipError(f"The clip file has version {version}; this add-on reads version {ASSET_VERSION}.")
    bones = [
        BoneTracks(str(b["bone"]), _track(b.get("rotation"), 4, "rotation"), _track(b.get("translation"), 3, "translation"))
        for b in data.get("bones") or []
    ]
    return ClipAsset(
        id=str(data.get("id") or ""),
        name=str(data.get("name") or ""),
        fps=float(data["fps"]),
        frames=int(data["frames"]),
        duration=float(data["duration"]),
        additive=bool(data.get("additive", False)),
        bones=bones,
    )


def load_asset(path: str | Path) -> ClipAsset:
    return parse_asset(Path(path).read_text(encoding="utf-8"))


# --- quaternion and matrix math -------------------------------------------------------------------


def q_normalize(q: Sequence[float]) -> Quat:
    n = math.sqrt(sum(c * c for c in q))
    if n == 0.0:
        raise ClipError("A rotation of the clip has length zero.")
    return (q[0] / n, q[1] / n, q[2] / n, q[3] / n)


def q_mul(a: Sequence[float], b: Sequence[float]) -> Quat:
    aw, ax, ay, az = a
    bw, bx, by, bz = b
    return (
        aw * bw - ax * bx - ay * by - az * bz,
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
    )


def q_conjugate(q: Sequence[float]) -> Quat:
    return (q[0], -q[1], -q[2], -q[3])


def q_rotate(q: Sequence[float], v: Sequence[float]) -> Vec3:
    w, x, y, z = q_mul(q_mul(q, (0.0, v[0], v[1], v[2])), q_conjugate(q))
    return (x, y, z)


def q_slerp(a: Sequence[float], b: Sequence[float], f: float) -> Quat:
    """Normalized slerp on the short way (`b` flipped when the two are on opposite sides)."""
    dot = sum(x * y for x, y in zip(a, b))
    if dot < 0.0:
        b, dot = tuple(-c for c in b), -dot
    if dot > 0.9995:  # nearly equal: nlerp is exact enough and stable
        return q_normalize([x + (y - x) * f for x, y in zip(a, b)])
    theta = math.acos(min(1.0, dot))
    s = math.sin(theta)
    wa, wb = math.sin((1.0 - f) * theta) / s, math.sin(f * theta) / s
    return q_normalize([wa * x + wb * y for x, y in zip(a, b)])


def mat3_to_quat(m: Sequence[Sequence[float]]) -> Quat:
    """The rotation of a 3x3 matrix (its columns normalized first)."""
    cols = [[m[r][c] for r in range(3)] for c in range(3)]
    cols = [[v / math.sqrt(sum(x * x for x in col)) for v in col] for col in cols]
    r = [[cols[c][row] for c in range(3)] for row in range(3)]
    trace = r[0][0] + r[1][1] + r[2][2]
    if trace > 0.0:
        s = math.sqrt(trace + 1.0) * 2.0
        q = (0.25 * s, (r[2][1] - r[1][2]) / s, (r[0][2] - r[2][0]) / s, (r[1][0] - r[0][1]) / s)
    elif r[0][0] > r[1][1] and r[0][0] > r[2][2]:
        s = math.sqrt(1.0 + r[0][0] - r[1][1] - r[2][2]) * 2.0
        q = ((r[2][1] - r[1][2]) / s, 0.25 * s, (r[0][1] + r[1][0]) / s, (r[0][2] + r[2][0]) / s)
    elif r[1][1] > r[2][2]:
        s = math.sqrt(1.0 + r[1][1] - r[0][0] - r[2][2]) * 2.0
        q = ((r[0][2] - r[2][0]) / s, (r[0][1] + r[1][0]) / s, 0.25 * s, (r[1][2] + r[2][1]) / s)
    else:
        s = math.sqrt(1.0 + r[2][2] - r[0][0] - r[1][1]) * 2.0
        q = ((r[1][0] - r[0][1]) / s, (r[0][2] + r[2][0]) / s, (r[1][2] + r[2][1]) / s, 0.25 * s)
    return q_normalize(q)


def _mat_mul(a: Sequence[Sequence[float]], b: Sequence[Sequence[float]]) -> list[list[float]]:
    return [[sum(a[i][k] * b[k][j] for k in range(4)) for j in range(4)] for i in range(4)]


def _affine_inverse(m: Sequence[Sequence[float]]) -> list[list[float]]:
    a = [row[:3] for row in m[:3]]
    det = (a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
           - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
           + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]))
    if abs(det) < 1e-12:
        raise ClipError("A bone of the armature has a rest matrix with no inverse.")
    inv = [
        [(a[1][1] * a[2][2] - a[1][2] * a[2][1]) / det, (a[0][2] * a[2][1] - a[0][1] * a[2][2]) / det,
         (a[0][1] * a[1][2] - a[0][2] * a[1][1]) / det],
        [(a[1][2] * a[2][0] - a[1][0] * a[2][2]) / det, (a[0][0] * a[2][2] - a[0][2] * a[2][0]) / det,
         (a[0][2] * a[1][0] - a[0][0] * a[1][2]) / det],
        [(a[1][0] * a[2][1] - a[1][1] * a[2][0]) / det, (a[0][1] * a[2][0] - a[0][0] * a[2][1]) / det,
         (a[0][0] * a[1][1] - a[0][1] * a[1][0]) / det],
    ]
    t = [m[0][3], m[1][3], m[2][3]]
    out = [[inv[i][0], inv[i][1], inv[i][2], -sum(inv[i][k] * t[k] for k in range(3))] for i in range(3)]
    return out + [[0.0, 0.0, 0.0, 1.0]]


@dataclass(frozen=True)
class Rest:
    """A bone's rest local (parent-relative) rotation and translation."""

    rotation: Quat
    translation: Vec3


def rest_local(bone_matrix: Sequence[Sequence[float]], parent_matrix: Sequence[Sequence[float]] | None) -> Rest:
    """`R = parent.matrix_local^-1 @ bone.matrix_local` (identity parent for a root bone)."""
    local = _mat_mul(_affine_inverse(parent_matrix), bone_matrix) if parent_matrix is not None else bone_matrix
    return Rest(mat3_to_quat(local), (local[0][3], local[1][3], local[2][3]))


def pose_rotation(rest: Rest, local_rotation: Sequence[float]) -> Quat:
    return q_normalize(q_mul(q_conjugate(rest.rotation), local_rotation))


def pose_location(rest: Rest, local_translation: Sequence[float]) -> Vec3:
    return q_rotate(q_conjugate(rest.rotation), [a - b for a, b in zip(local_translation, rest.translation)])


# --- sampling --------------------------------------------------------------------------------------


def _bracket(times: list[float], t: float) -> tuple[int, int, float]:
    if t <= times[0]:
        return 0, 0, 0.0
    if t >= times[-1]:
        last = len(times) - 1
        return last, last, 0.0
    hi = bisect.bisect_right(times, t)
    lo = hi - 1
    span = times[hi] - times[lo]
    return lo, hi, (t - times[lo]) / span if span > 0.0 else 0.0


def sample_rotation(track: Track, t: float) -> Quat:
    lo, hi, f = _bracket(track.times, t)
    if lo == hi:
        return q_normalize(track.values[lo])
    return q_slerp(q_normalize(track.values[lo]), q_normalize(track.values[hi]), f)


def sample_translation(track: Track, t: float) -> Vec3:
    lo, hi, f = _bracket(track.times, t)
    a, b = track.values[lo], track.values[hi]
    return (a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f)


def continuous(quats: list[Quat]) -> list[Quat]:
    """Each quaternion on the side of the one before (keys of an F-curve interpolate the short way)."""
    out: list[Quat] = []
    for q in quats:
        if out and sum(a * b for a, b in zip(out[-1], q)) < 0.0:
            q = (-q[0], -q[1], -q[2], -q[3])
        out.append(q)
    return out


def frame_time(clip_fps: float, frame: int) -> float:
    """Seconds of a clip frame."""
    return frame / clip_fps


# --- the command's result --------------------------------------------------------------------------


def parse_clips_result(stdout: str, returncode: int, stderr: str = "") -> BuildResult:
    """The result of a finished `character clips --json` call (`data`: the JSON object)."""
    try:
        data = json.loads(stdout) if stdout.strip() else None
    except ValueError:
        data = None
    if not isinstance(data, dict) or data.get("schema") != RESULT_SCHEMA:
        if returncode == USAGE_EXIT_CODE:
            return BuildResult(ok=False, message="StarBreaker did not accept the clips request. "
                               "The program may be older than the add-on.")
        return BuildResult(ok=False, message=f"StarBreaker stopped (exit code {returncode}) and gave no clips.")
    if data.get("version") != RESULT_VERSION:
        return BuildResult(ok=False, message=f"StarBreaker gave clips of version {data.get('version')}; "
                           f"this add-on reads version {RESULT_VERSION}.")
    if data.get("ok") is True and returncode == 0:
        written = len((data.get("files") or {}).get("written") or [])
        return BuildResult(ok=True, message=f"Poses and animations ready ({written} files written).", data=data)
    errors = [error_sentence(e) for e in data.get("errors") or [] if isinstance(e, dict)]
    message = " ".join(e for e in errors if e) or f"StarBreaker failed (exit code {returncode})."
    return BuildResult(ok=False, message=message, data=data)
