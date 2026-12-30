"""How evenly a textured glow is lit over the faces that carry it (WOR-3542).

Cycles picks the point of a mesh light by area, not by texel. ``E[glow]^2 / E[glow^2]`` over the
faces of a material is the share of such light samples that do useful work: 1 for a lamp whose
faces lie on the lit part of its texture, near 0 for a panel with a few lit letters.

``glow_evenness(textures, objects)`` gives that share per material. ``textures`` maps a material to
the ``(image, output socket name)`` pairs that feed its glow. The glow of a point is the product of
those texels, read at the render UV map: a scroll or tiling in the node tree is not followed, and
an input that is added, not multiplied, counts as a mask. Both only move the share, not the picture.

A material keeps its share while the same slots of the same meshes show it. So a paint change takes
``shown_slots(objects)`` before and after, and only the materials that differ are calculated again (WOR-4074).
"""

from __future__ import annotations

from collections import defaultdict
from typing import Any, Iterable

import numpy as np

#: Sample points per triangle: a stratified square folded into barycentric weights.
_GRID = 4


def _barycentric() -> np.ndarray:
    a, b = (np.stack(np.meshgrid(*[np.arange(_GRID)] * 2), -1).reshape(-1, 2).T + 0.5) / _GRID
    root = np.sqrt(a)
    return np.stack([1 - root, root * (1 - b), root * b], 1)


def _read(items: Any, name: str, count: int, dtype: Any) -> np.ndarray:
    values = np.empty(count, dtype)
    items.foreach_get(name, values)
    return values


def _texels(image: Any) -> np.ndarray | None:
    """``(height, width, channels)`` stored values, or None for an image without pixels."""
    width, height = image.size
    if not width or not height:
        return None
    texels = np.empty(width * height * image.channels, np.float32)
    image.pixels.foreach_get(texels)
    return texels.reshape(height, width, image.channels)


def shown_slots(objects: Iterable[Any]) -> dict[int, set[tuple[int, int]]]:
    """Per material the ``(mesh, slot index)`` pairs that show it, for all ``objects`` of the file. By session
    id: an address can be used again when a paint change removes a copy."""
    shown = defaultdict(set)
    for obj in objects:
        if obj.type == "MESH":
            mesh = obj.data.session_uid
            for index, slot in enumerate(obj.material_slots):
                if (material := slot.material) is not None:
                    shown[material.session_uid].add((mesh, index))
    return shown


def _face_points(objects: Iterable[Any], materials: Any) -> dict[Any, tuple[np.ndarray, np.ndarray]]:
    """Per material: the UV of the sample points ``(n, 2)`` and the area that each stands for."""
    corners = _barycentric()
    found, done = defaultdict(list), set()
    for obj in objects:
        if obj.type != "MESH":
            continue
        mesh = obj.data
        slots = [(index, slot.material) for index, slot in enumerate(obj.material_slots)
                 if slot.material in materials and (mesh, index, slot.material) not in done]
        if not slots or not mesh.uv_layers:
            continue
        done.update((mesh, index, material) for index, material in slots)
        mesh.calc_loop_triangles()
        triangles = mesh.loop_triangles
        count = len(triangles)
        loops = _read(triangles, "loops", count * 3, np.int32).reshape(-1, 3)
        index_of = _read(triangles, "material_index", count, np.int32)
        area = _read(triangles, "area", count, np.float32)
        layer = next((layer for layer in mesh.uv_layers if layer.active_render), mesh.uv_layers[0])
        uv = _read(layer.uv, "vector", len(mesh.loops) * 2, np.float32).reshape(-1, 2)
        for index, material in slots:
            faces = index_of == index
            if faces.any():
                found[material].append((np.einsum("pc,tcx->tpx", corners, uv[loops[faces]]).reshape(-1, 2),
                                        np.repeat(area[faces], len(corners))))
    return {material: tuple(np.concatenate(part) for part in zip(*parts)) for material, parts in found.items()}


def glow_evenness(textures: dict[Any, set], objects: Iterable[Any]) -> dict[Any, float]:
    """The share per material of ``textures``; 0 for a glow that is dark on every face or has no faces."""
    points = _face_points(objects, textures)
    glow = {material: np.ones(len(area)) for material, (_, area) in points.items()}
    users = defaultdict(list)
    for material in points:
        for image, socket in textures[material]:
            users[image].append((material, socket))
    for image, uses in users.items():  # one image in memory at a time
        texels = _texels(image) if image is not None else None
        for material, socket in uses:
            if texels is None:
                glow[material][:] = 0.0
                continue
            size = np.array(image.size)
            column, row = (np.floor(points[material][0] % 1.0 * size).astype(int) % size).T
            texel = texels[row, column]
            if socket == "Alpha":
                glow[material] *= texel[:, 3] if image.channels == 4 else 1.0
            else:
                peak = texel[:, :3].max(-1)
                glow[material] *= peak ** 2.2 if image.colorspace_settings.name == "sRGB" else peak
    share = dict.fromkeys(textures, 0.0)
    for material, value in glow.items():
        area = points[material][1]
        square = float((value * value * area).sum() * area.sum())
        if square > 0.0:
            share[material] = float((value * area).sum()) ** 2 / square
    return share
