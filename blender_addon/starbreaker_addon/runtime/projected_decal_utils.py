"""Authored projector (type-16 projected decal) math and decisions, bpy-free (WOR-1065).

The engine rules are in ``docs/retirement/projector-composition.md``. This module
owns the parts the add-on decides before it builds any node:

* the frame: ``projector_container_matrix`` = ``source_to_container_transform @
  T(position) @ R(rotation_xyzw) @ S(half_extent)`` in the SOC's CryEngine basis
  (4x4, column vectors; scene.json stores the columns as rows, see
  ``scene_rows_to_matrix``). The importer places it under the interior anchor like
  a mesh placement (``importer/projected_decals.py``).
* the clip coordinates of a point in the unit cube (``clip_coordinates``,
  ``inside_box``; the attenuation is ``projected_decal_blend.attenuation``);
* receiver candidates: the projector box (an oriented box) against an object's
  world AABB (``obb_intersects_aabb``, separating axes), and the projectors that
  overlap another (``overlapping_projectors``); the assumptions of the owner's
  compatibility rule (``projector_assumptions``) and the run's counts (``projector_report``);
* the decal material (``decal_material``) and the composition refusals
  (``projector_refusals``). Every refusal and assumption is a named string.

The blend formulas and the composition reference are in ``projected_decal_blend.py``
(re-exported here).
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Any, Iterable, Sequence

from .projected_decal_blend import *  # noqa: F401,F403 (the blend reference is part of this API)
from .projected_decal_blend import dot

Vec3 = tuple[float, float, float]
Mat4 = tuple[tuple[float, float, float, float], ...]

#: ``StringGenMask`` permutations whose clip, attenuation or layer differ from the
#: ordinary pass (biplanar, sprite animation, POM, planet shading): not composed.
UNSUPPORTED_PERMUTATIONS = ("BIPLANAR_PROJECTION", "SPRITE_ANIMATION", "PARALLAX_OCCLUSION_MAPPING", "PLANET_DRIVEN_SHADING")
#: Decal parameters (``Decal`` shader public parameters) the composition reads.
DECAL_PARAMETERS = (
    "AlphaFalloff", "AngleFadeThreshold", "ColorBlendFactor", "NormalBlendFactor",
    "GlossySpecularBlendFactor", "AlbedoBlendMode", "NormalBlendMode", "SpecGlossBlendMode",
    "ObjectTypeCullMask", "IndoorCull",
)
#: The valid values of each blend mode enum of the ``Decal`` shader.
BLEND_MODES = {"AlbedoBlendMode": (0, 1, 2, 3), "NormalBlendMode": (0, 1), "SpecGlossBlendMode": (0, 1),
               "ObjectTypeCullMask": (0, 1, 2), "IndoorCull": (0, 1)}
#: Receiver filters of the pass (``decalLib``). ``ObjectTypeCullMask`` bit 2 excludes static
#: objects (every exported receiver); ``IndoorCull`` 1 needs vis-area membership, which is
#: runtime data that the export does not have.
STATIC_RECEIVERS_EXCLUDED = "projector_static_receivers_excluded"
INDOOR_CULL_UNAVAILABLE = "projector_indoor_cull_unavailable"
#: Material attributes the composition reads (``MatDifColor``, ``MatSpecColor``, opacity, permutation).
DECAL_ATTRIBUTES = ("Diffuse", "Specular", "Opacity", "Shininess", "StringGenMask")
#: ``MatSpecColor.w = Shininess / 255``: the shader-graph binding tables
#: (``crates/starbreaker-shadergraph/data/Layer.json``, ``PER_MATERIAL.MatSpecColor.w``, ``divide``).
SHININESS_DIVISOR = 255.0

#: The owner's compatibility rule (WOR-1078 Option A): named assumptions, recorded on the
#: projector Empty of each composed decal (``projector_assumptions``).
INSTANCE_OPACITY_ASSUMED = "projector_instance_opacity_assumed"
DRAW_ORDER_ASSUMED = "projector_draw_order_assumed"
#: No smoothness texture: the pass would sample an engine default texture that is not
#: exported, so the gloss/specular target is refused (weight 0); colour still composes.
GLOSS_SLOT_EMPTY = "projector_gloss_slot_empty"


# -- matrices ----------------------------------------------------------------


def scene_rows_to_matrix(rows: Sequence[Sequence[float]]) -> Mat4:
    """scene.json stores the columns of a matrix as rows."""
    return tuple(tuple(float(rows[c][r]) for c in range(4)) for r in range(4))  # type: ignore[return-value]


def matrix_to_scene_rows(matrix: Mat4) -> list[list[float]]:
    return [[matrix[r][c] for r in range(4)] for c in range(4)]


def mat_mul(a: Mat4, b: Mat4) -> Mat4:
    return tuple(tuple(sum(a[r][k] * b[k][c] for k in range(4)) for c in range(4)) for r in range(4))  # type: ignore[return-value]


def translation(position: Sequence[float]) -> Mat4:
    return ((1.0, 0.0, 0.0, position[0]), (0.0, 1.0, 0.0, position[1]), (0.0, 0.0, 1.0, position[2]), (0.0, 0.0, 0.0, 1.0))


def uniform_scale(scale: float) -> Mat4:
    return ((scale, 0.0, 0.0, 0.0), (0.0, scale, 0.0, 0.0), (0.0, 0.0, scale, 0.0), (0.0, 0.0, 0.0, 1.0))


def rotation_from_xyzw(q: Sequence[float]) -> Mat4:
    """The engine's ``quat_to_mat`` of a stored quaternion (no normalization, as the record)."""
    x, y, z, w = q
    return (
        (1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w), 0.0),
        (2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w), 0.0),
        (2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y), 0.0),
        (0.0, 0.0, 0.0, 1.0),
    )


def transform_point(m: Mat4, p: Sequence[float]) -> Vec3:
    return tuple(m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3] for r in range(3))  # type: ignore[return-value]


def transform_vector(m: Mat4, v: Sequence[float]) -> Vec3:
    return tuple(m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] for r in range(3))  # type: ignore[return-value]


def invert_affine(m: Mat4) -> Mat4:
    a = [[m[r][c] for c in range(3)] for r in range(3)]
    det = (a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
           + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]))
    inv = [[(a[(c + 1) % 3][(r + 1) % 3] * a[(c + 2) % 3][(r + 2) % 3] - a[(c + 1) % 3][(r + 2) % 3] * a[(c + 2) % 3][(r + 1) % 3]) / det
            for c in range(3)] for r in range(3)]
    t = [-sum(inv[r][k] * m[k][3] for k in range(3)) for r in range(3)]
    return tuple((*inv[r], t[r]) for r in range(3)) + ((0.0, 0.0, 0.0, 1.0),)  # type: ignore[return-value]


def projector_container_matrix(projector: Any) -> Mat4 | None:
    """Unit cube of the projector -> its container's CryEngine frame, or ``None`` without a
    proved box or a ``source_to_container_transform``."""
    box, transform = projector.projection_box, projector.source_to_container_transform
    if box is None or transform is None:
        return None
    local = mat_mul(mat_mul(translation(projector.position), rotation_from_xyzw(projector.rotation_xyzw)), uniform_scale(box.half_extent))
    return mat_mul(scene_rows_to_matrix(transform), local)


# -- clip and attenuation ------------------------------------------------------


def clip_coordinates(local: Sequence[float]) -> Vec3:
    """``u = (x + 1) / 2``, ``v = (1 - y) / 2`` (V runs down local +Y), ``w = (1 - z) / 2``."""
    return ((local[0] + 1.0) / 2.0, (1.0 - local[1]) / 2.0, (1.0 - local[2]) / 2.0)


def inside_box(local: Sequence[float]) -> bool:
    return all(0.0 <= c <= 1.0 for c in clip_coordinates(local))


# -- receiver candidates ------------------------------------------------------


def world_aabb(matrix: Mat4, corners: Iterable[Sequence[float]]) -> tuple[Vec3, Vec3]:
    points = [transform_point(matrix, corner) for corner in corners]
    return (tuple(min(p[i] for p in points) for i in range(3)),  # type: ignore[return-value]
            tuple(max(p[i] for p in points) for i in range(3)))


def _box_axes(matrix: Mat4) -> tuple[Vec3, list[Vec3]]:
    centre = (matrix[0][3], matrix[1][3], matrix[2][3])
    return centre, [(matrix[0][c], matrix[1][c], matrix[2][c]) for c in range(3)]


def _cross(a: Sequence[float], b: Sequence[float]) -> Vec3:
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def obb_intersects_obb(a: Mat4, b: Mat4) -> bool:
    """Separating-axis test of two unit cubes under their matrices (touching boxes intersect)."""
    centre_a, half_a = _box_axes(a)
    centre_b, half_b = _box_axes(b)
    offset = [cb - ca for ca, cb in zip(centre_a, centre_b)]
    axes = half_a + half_b + [_cross(p, q) for p in half_a for q in half_b]
    for axis in axes:
        length = math.sqrt(dot(axis, axis))
        if length < 1e-12:
            continue  # parallel edges: covered by the face axes
        radius = sum(abs(dot(h, axis)) for h in half_a) + sum(abs(dot(h, axis)) for h in half_b)
        if abs(dot(offset, axis)) > radius + 1e-9 * length:
            return False
    return True


def aabb_matrix(lo: Sequence[float], hi: Sequence[float]) -> Mat4:
    half = [(h - l) / 2.0 for l, h in zip(lo, hi)]
    centre = [(h + l) / 2.0 for l, h in zip(lo, hi)]
    return ((half[0], 0.0, 0.0, centre[0]), (0.0, half[1], 0.0, centre[1]), (0.0, 0.0, half[2], centre[2]), (0.0, 0.0, 0.0, 1.0))


def obb_intersects_aabb(box: Mat4, lo: Sequence[float], hi: Sequence[float]) -> bool:
    return obb_intersects_obb(box, aabb_matrix(lo, hi))


def box_bounds(matrix: Mat4) -> tuple[Vec3, Vec3]:
    """World AABB of the unit cube under ``matrix``."""
    centre, axes = _box_axes(matrix)
    reach = [sum(abs(axis[i]) for axis in axes) for i in range(3)]
    return (tuple(c - r for c, r in zip(centre, reach)), tuple(c + r for c, r in zip(centre, reach)))  # type: ignore[return-value]


def lower_overlaps(frames: Sequence[Mat4 | None]) -> list[list[int]]:
    """For each projector, the earlier ones (scene.json order) whose box overlaps its box."""
    bounds = [None if frame is None else box_bounds(frame) for frame in frames]
    found: list[list[int]] = []
    for i, first in enumerate(frames):
        found.append([])
        if first is None:
            continue
        lo, hi = bounds[i]  # type: ignore[misc]
        for j in range(i):
            second, other = frames[j], bounds[j]
            if second is None or any(other[1][k] < lo[k] or other[0][k] > hi[k] for k in range(3)):  # type: ignore[index]
                continue
            if obb_intersects_obb(first, second):
                found[i].append(j)
    return found


def overlapping_projectors(frames: Sequence[Mat4 | None]) -> set[int]:
    """Indices of the projectors whose box overlaps another's: their blend order is the
    scene.json order, which is not a proved render order."""
    found: set[int] = set()
    for index, lower in enumerate(lower_overlaps(frames)):
        if lower:
            found.update((index, *lower))
    return found


def projector_assumptions(frames: Sequence[Mat4 | None]) -> list[list[str]]:
    """The owner's compatibility rule (WOR-1078 Option A) for each projector. ``frames``:
    the world box of each composed projector, ``None`` for one that is not composed.
    A composed decal assumes instance opacity 1; one whose box overlaps another composed
    box also assumes the scene.json order is the draw order."""
    overlapping = overlapping_projectors(frames)
    return [[] if frame is None else [INSTANCE_OPACITY_ASSUMED] + ([DRAW_ORDER_ASSUMED] if index in overlapping else [])
            for index, frame in enumerate(frames)]


def projector_report(rows: Sequence[dict[str, Any]]) -> dict[str, Any]:
    """Counts of one run (``apply_projected_decals`` rows). Every composed decal rests on the
    compatibility rule, so it counts under ``compatibility_rule``, never under ``proved``."""
    assumed: dict[str, int] = {}
    refusals: dict[str, int] = {}
    channel_refusals: dict[str, int] = {}
    receiver_notes: dict[str, int] = {}
    for row in rows:
        # Receivers left alone and cut chains; a projector counts once per reason.
        for reason in sorted({note["reason"] for note in row.get("notes", ())}):
            receiver_notes[reason] = receiver_notes.get(reason, 0) + 1
        for tag in row["assumptions"] if row["composed"] else ():
            assumed[tag] = assumed.get(tag, 0) + 1
        for reason in row["refusals"]:
            refusals[reason] = refusals.get(reason, 0) + 1
        # A composed decal with a target refused (weight 0) while the rest composes.
        for reason in row["channel_refusals"] if row["composed"] else ():
            channel_refusals[reason] = channel_refusals.get(reason, 0) + 1
    return {
        "enabled": True,  # of the file format: the control hides the decals, it does not stop the run
        "projectors": len(rows),
        "proved": 0,
        "compatibility_rule": sum(1 for row in rows if row["composed"]),
        # Decal mesh objects drawn (WOR-1630): one per projector and receiver it reaches.
        "decal_meshes": sum(row.get("meshes", 0) for row in rows),
        "assumed": assumed,
        "refused": sum(1 for row in rows if row["refusals"]),
        "refusals": refusals,
        "channel_refused": sum(1 for row in rows if row["composed"] and row["channel_refusals"]),
        "channel_refusals": channel_refusals,
        "receiver_notes": receiver_notes,
    }


# -- decal material and refusals ---------------------------------------------


@dataclass(frozen=True)
class DecalMaterial:
    """What the composition reads from one ``Decal`` submaterial."""

    alpha_falloff: float
    angle_fade_threshold: float
    color_blend_factor: float
    normal_blend_factor: float  # 0 without ``%NORMAL_MAP`` (``GetNormalOpacity``)
    glossy_specular_blend_factor: float
    albedo_blend_mode: int
    normal_blend_mode: int
    spec_gloss_blend_mode: int
    diffuse: Vec3
    specular: Vec3
    opacity: float
    gloss: float  # MatSpecColor.w
    gen_mask: frozenset[str]
    base_color: str
    normal_gloss: str | None
    specular_map: str | None
    opacity_map: str | None
    assumptions: tuple[str, ...]
    #: Targets refused (weight 0) while the rest composes.
    channel_refusals: tuple[str, ...] = ()


def _named_values(items: Any) -> dict[str, str]:
    return {str(item.get("name")): str(item.get("value")) for item in items or [] if isinstance(item, dict)}


def _floats(text: str) -> list[float] | None:
    try:
        return [float(part) for part in text.split(",")]
    except ValueError:
        return None


def gen_mask_tokens(text: str) -> frozenset[str]:
    return frozenset(token.strip() for token in text.split("%") if token.strip())


def _texture(raw: dict[str, Any], role: str) -> dict[str, Any] | None:
    return next((slot for slot in raw.get("texture_slots", []) or [] if isinstance(slot, dict) and slot.get("role") == role
                 and slot.get("export_path")), None)


def decal_material(raw: dict[str, Any]) -> tuple[DecalMaterial | None, list[str]]:
    """The decal material of a sidecar submaterial (its JSON), or the named refusals.

    A parameter comes from the authored public parameters, then from the sidecar's
    resolved ``public_params``, then from ``declared_param_defaults`` (the default the
    game's Decal shader declares, written by the exporter); none is invented here.
    """
    refusals: list[str] = []
    shader = str(raw.get("shader", ""))
    if shader != "Decal":
        return None, [f"projector_shader_unsupported:{shader}"]
    attributes = _named_values(raw.get("authored_attributes"))
    mask = gen_mask_tokens(attributes["StringGenMask"]) if "StringGenMask" in attributes else frozenset()
    refusals += [f"projector_permutation_unsupported:{flag}" for flag in UNSUPPORTED_PERMUTATIONS if flag in mask]
    values: dict[str, Any] = {}
    for name in DECAL_ATTRIBUTES:
        numbers = _floats(attributes[name]) if name in attributes and name != "StringGenMask" else None
        if name not in attributes or (name != "StringGenMask" and (numbers is None or len(numbers) not in (1, 3))):
            refusals.append(f"projector_param_missing:{name}")
        else:
            values[name] = numbers
    authored = _named_values(raw.get("authored_public_params"))
    resolved = raw.get("public_params") if isinstance(raw.get("public_params"), dict) else {}
    params: dict[str, float] = {}
    for name in DECAL_PARAMETERS:
        text = authored.get(name, resolved.get(name))
        if text is None:
            declared = (raw.get("declared_param_defaults") or {}).get(name)
            text = declared[0] if isinstance(declared, list) and len(declared) == 1 else None
        number = _floats(str(text)) if text is not None else None
        if number is None or len(number) != 1:
            refusals.append(f"projector_param_missing:{name}")
            continue
        params[name] = number[0]
        if name in BLEND_MODES and number[0] not in BLEND_MODES[name]:
            shown = int(number[0]) if number[0].is_integer() else number[0]
            refusals.append(f"projector_blend_mode_unknown:{name}={shown}")
    if int(params.get("ObjectTypeCullMask", 0)) & 2:
        refusals.append(STATIC_RECEIVERS_EXCLUDED)
    if params.get("IndoorCull", 0) == 1:
        refusals.append(INDOOR_CULL_UNAVAILABLE)
    textures: dict[str, str | None] = {}
    for role, flag in (("base_color", None), ("normal_gloss", "NORMAL_MAP"), ("specular_support", "SPECULAR_MAP"), ("opacity", "OPACITY_MAP")):
        slot = _texture(raw, role)
        if slot is not None and slot.get("texture_transform"):
            refusals.append(f"projector_texture_transform_unsupported:{role}")
        textures[role] = str(slot["export_path"]) if slot is not None else None
        if slot is None and (flag is None or flag in mask):
            refusals.append(f"projector_texture_missing:{role}")
    if refusals:
        return None, refusals
    channel_refusals = () if textures["normal_gloss"] is not None else (GLOSS_SLOT_EMPTY,)
    triplet = lambda name: tuple(values[name] * 3 if len(values[name]) == 1 else values[name])  # noqa: E731
    return DecalMaterial(
        alpha_falloff=params["AlphaFalloff"],
        angle_fade_threshold=params["AngleFadeThreshold"],
        color_blend_factor=params["ColorBlendFactor"],
        normal_blend_factor=params["NormalBlendFactor"] if "NORMAL_MAP" in mask else 0.0,
        glossy_specular_blend_factor=params["GlossySpecularBlendFactor"] if not channel_refusals else 0.0,
        albedo_blend_mode=int(params["AlbedoBlendMode"]),
        normal_blend_mode=int(params["NormalBlendMode"]),
        spec_gloss_blend_mode=int(params["SpecGlossBlendMode"]),
        diffuse=triplet("Diffuse"),  # type: ignore[arg-type]
        specular=triplet("Specular"),  # type: ignore[arg-type]
        opacity=values["Opacity"][0],
        gloss=values["Shininess"][0] / SHININESS_DIVISOR,
        gen_mask=mask,
        base_color=str(textures["base_color"]),
        normal_gloss=textures["normal_gloss"],
        specular_map=textures["specular_support"] if "SPECULAR_MAP" in mask else None,
        opacity_map=textures["opacity"] if "OPACITY_MAP" in mask else None,
        assumptions=(),
        channel_refusals=channel_refusals,
    ), []


def projector_refusals(projector: Any, submaterials: Sequence[dict[str, Any]] | None) -> list[str]:
    """Why a projector is not composed (empty: it is). ``submaterials``: the JSON of its
    sidecar's submaterials, ``None`` when the sidecar could not be read."""
    if projector.material_sidecar is None:
        return ["projector_material_sidecar_missing"]
    if projector.projection_box is None:
        return ["projector_box_unproved"]
    if projector.source_to_container_transform is None:
        return ["projector_transform_missing"]
    if submaterials is None:
        return ["projector_material_sidecar_unreadable"]
    if len(submaterials) != 1:
        return ["projector_submaterial_ambiguous"]
    return decal_material(submaterials[0])[1]
