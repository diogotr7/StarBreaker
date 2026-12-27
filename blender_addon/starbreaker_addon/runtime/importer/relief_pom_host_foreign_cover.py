"""Which relief decals would hide a light, a painted marking or a hole with a host clone (WOR-3529).

A host clone is an opaque copy of the surface under a relief decal, drawn where the decal is. It
hides what lies between the two: the light bars beside the seat of the Nox, on another object
than the decal and its host. The exporter leaves such a decal without a host
(``docs/decomposed-export-contract.md``, "Decal host split"; ``faces_over_paint`` of
``decal_paint.rs``, WOR-3323, WOR-3597), but it sees one mesh asset at a time. The foreign host
pass (``relief_pom_host_foreign.py``) binds over all objects, so it asks the same question over
all objects. A decal without a clone keeps the multiply overlay, which hides nothing.

- A cover is a light (an Illum that glows, opaque or a glow card that blends (WOR-3725), or a colour decal that glows) or a
  painted marking (a colour decal whose map is mostly opaque where it shows, or a palette
  stencil). Dirt is none: its map is mostly half clear.
- A cover is hidden where it lies between the drawn decal and the host. The decal offset lifts
  the relief but not a light that is no decal, so a light up to that lift above the stored decal counts.
  A glow card with relief under it is lifted too, and counts where it is drawn (``light_lifts``, WOR-3725).
- A light that is the host itself, on the decal's own object, is not hidden: the exporter cut the
  decal at its border and the clone glows too. It counts under a face that takes the host of
  another object (the tail lamp of the C2 lost its tip). A light on another object always counts:
  the one ray per face puts its glow on the whole face (the nose lamps of the C2). Paint in the plane of the relief
  (``SAME_PLANE``) shows with the clone.
- The clone draws the host wherever the relief's alpha is above 0 (``relief_pom_host_material``),
  so over a light any alpha counts: the bars beside the seat of the Nox stick out where the
  alpha of the button decal is about 0.05. Over paint the relief counts where its alpha is at
  least 0.5, as in the exporter, or half the strongest alpha of a fainter stamp. The soft rim of
  a strong relief does not: it touches paint on 3.4 % of the nose decals of the Valkyrie, which
  must keep their lines. A wide faint part can thin out both shares, so a light or paint under
  the strong part of the relief (alpha at least 0.5) has a share of its own (WOR-3629).
- The answer is one for a whole stamp (faces that share corners), so one vent does not get two
  looks: hidden when ``MIN_HIDDEN_SHARE`` of what the stamp covers is a cover.
- A stamp that spans a hole in the surface it lies on must not close the hole (WOR-3766). This is
  decided per face: ``relief_pom_host_foreign_hole.py``.

- ``cover_kind(payload)`` -> ``"light"``, ``"marking"``, ``"decal"`` (its map decides) or None.
- ``stamps(corner_keys)`` -> the faces of each stamp.
- ``grid_weights()`` -> the sample points of a triangle, as corner weights.
- ``Covers(importer, meshes, make_tree)``: the covers of all objects;
  ``.hidden_faces(number, decal_of, over, host_at)`` -> the relief faces that must take no clone.
"""

from __future__ import annotations

import json
from typing import Any, Callable, Hashable, Iterable, NamedTuple

from ..constants import DECAL_OFFSET_MODIFIER_NAME, PROP_ATTACHMENT_INSTANCE, PROP_SUBMATERIAL_JSON
from .relief_pom_host_foreign_hole import Sample, hole_faces, mounted_on
from .relief_pom_host_material import HOST_LAYER_NAMES
from .relief_pom_kind import _tokens, illum_pom_payload_is_relief_only

#: The exporter's numbers (``decal_paint.rs``), so both sides give one answer.
#: The share of what the relief covers that must be hidden (measured in WOR-3323).
MIN_HIDDEN_SHARE = 0.03
#: Grid steps along each edge of a relief triangle: 136 points.
SAMPLES_PER_EDGE = 16
#: A host may lie this far (metres) over a decal cover below the relief: the smallest decal lift.
MIN_DECAL_LIFT = 0.001
#: The largest lift (metres) the exporter gives a decal (its ``LARGE_HULL_DECAL_LIFT``): a surface
#: farther below a decal than this is not one the decal lies on (WOR-3553, WOR-3766).
LARGEST_DECAL_LIFT = 0.005
#: Paint nearer than this (metres) under the relief is in its plane (measured in WOR-3597).
SAME_PLANE = 5e-6
#: Two surfaces nearer than this (metres) are one: the ray tree holds float32 world positions,
#: up to 8 um apart at the size of a ship (``_PAST_BACK_FACE`` of the pass).
_SAME_SURFACE = 1e-5
#: A map is reduced to at most this many pixels on a side.
MAX_MAP_SIDE = 1024
#: A map paints a marking when most of what shows (first) is nearly opaque (second).
_VISIBLE_ALPHA, _OPAQUE_ALPHA = 64 / 255, 224 / 255
#: A decal shows where it gives most of the colour.
_COVERING_ALPHA = 0.5
#: Decimals of the position and UV in a corner key: a cut gives both sides nearly equal floats.
_KEY_DECIMALS = 6

#: The first UV layer of a mesh: ``TexSlot1`` of a decal reads it.
_UV_LAYER = next(iter(HOST_LAYER_NAMES))


def _glows(payload: dict[str, Any]) -> bool:
    """The exporter's ``emissive_factor`` above 0: colour times strength."""
    emissive = payload.get("emissive") or {}
    return float(emissive.get("strength") or 0.0) > 0.0 and any(float(c) > 0.0 for c in emissive.get("color") or ())


def cover_kind(payload: dict[str, Any]) -> str | None:
    """What a material can be for a relief decal over it (see the module doc). A ``"decal"``
    is a cover only if it glows or its map is a marking."""
    family = str(payload.get("shader_family", "")).strip()
    tokens = _tokens(payload)
    if "DECAL" in tokens or family == "MeshDecal":
        if "PARALLAX_OCCLUSION_MAPPING" in tokens or illum_pom_payload_is_relief_only(payload):
            return None
        virtual = {str(v).strip().lower() for v in payload.get("virtual_inputs", []) or []}
        return "marking" if "STENCIL_MAP" in tokens and "$tintpalettedecal" in virtual else "decal"
    return "light" if family == "Illum" and _glows(payload) else None


def alpha_map_path(payload: dict[str, Any]) -> str | None:
    """The exported ``TexSlot1`` file of a decal; None for a virtual or a moving (``TexMod``) map."""
    for slot in payload.get("texture_slots", []) or []:
        if slot.get("slot") == "TexSlot1" and not slot.get("is_virtual"):
            moves = any(block.get("tag") == "TexMod" for block in slot.get("authored_child_blocks") or [])
            return None if moves else slot.get("export_path")
    return None


def grid_weights() -> list[tuple[float, float, float]]:
    """The corner weights of the centres of the upright cells of a grid over a triangle."""
    def centre(cell: int) -> float:
        return (cell + 1.0 / 3.0) / SAMPLES_PER_EDGE

    return [
        (1.0 - centre(i) - centre(j), centre(i), centre(j))
        for i in range(SAMPLES_PER_EDGE)
        for j in range(SAMPLES_PER_EDGE - i)
    ]


def stamps(corner_keys: dict[int, Iterable[Hashable]]) -> list[list[int]]:
    """The faces (keys of ``corner_keys``) of each stamp: faces that share a corner key."""
    parent = {face: face for face in corner_keys}

    def root(face: int) -> int:
        while parent[face] != face:
            parent[face] = parent[parent[face]]
            face = parent[face]
        return face

    first: dict[Hashable, int] = {}
    for face, keys in corner_keys.items():
        for key in keys:
            parent[root(face)] = root(first.setdefault(key, face))
    out: dict[int, list[int]] = {}
    for face in corner_keys:
        out.setdefault(root(face), []).append(face)
    return list(out.values())


class _Map(NamedTuple):
    """The alpha of a decal's ``TexSlot1``, bottom row first, and whether it paints a marking."""

    alpha: Any
    is_marking: bool

    def at(self, uv: Any) -> Any:
        """The alpha at each row of ``uv``."""
        import numpy as np

        height, width = self.alpha.shape
        x = np.minimum((np.mod(uv[..., 0], 1.0) * width).astype(int), width - 1)
        y = np.minimum((np.mod(uv[..., 1], 1.0) * height).astype(int), height - 1)
        return self.alpha[y, x]


def _read_map(path: str) -> _Map | None:
    """The map in an image file. Its own datablock, removed again: the pixels are large."""
    import bpy
    import numpy as np

    image = bpy.data.images.load(path, check_existing=False)
    try:
        image.alpha_mode = "CHANNEL_PACKED"
        width, height = image.size
        if not width or not height:
            return None
        pixels = np.empty(width * height * image.channels, np.float32)
        image.pixels.foreach_get(pixels)
        alpha = pixels.reshape(height, width, -1)[..., 3] if image.channels == 4 else np.ones((height, width))
    finally:
        bpy.data.images.remove(image)
    step = max(1, -(-max(width, height) // MAX_MAP_SIDE))
    if step > 1 and width % step == 0 and height % step == 0:
        alpha = alpha.reshape(height // step, step, width // step, step).mean(axis=(1, 3))
    visible = int((alpha >= _VISIBLE_ALPHA).sum())
    return _Map(alpha, visible > 0 and 2 * int((alpha >= _OPAQUE_ALPHA).sum()) > visible)


class _Triangles(NamedTuple):
    """World corners, first UVs, polygon and normal (twice the area long, on the drawn side) of
    the loop triangles of one object."""

    points: Any
    uvs: Any
    polygons: Any
    normals: Any


def _triangles(obj: Any) -> _Triangles:
    import numpy as np

    mesh = obj.data
    mesh.calc_loop_triangles()
    count = len(mesh.loop_triangles)
    vertices, loops, polygons = np.empty(3 * count, np.int32), np.empty(3 * count, np.int32), np.empty(count, np.int32)
    mesh.loop_triangles.foreach_get("vertices", vertices)
    mesh.loop_triangles.foreach_get("loops", loops)
    mesh.loop_triangles.foreach_get("polygon_index", polygons)
    co = np.empty(3 * len(mesh.vertices), np.float64)
    mesh.vertices.foreach_get("co", co)
    matrix = np.array(obj.matrix_world)
    points = (co.reshape(-1, 3) @ matrix[:3, :3].T + matrix[:3, 3])[vertices].reshape(-1, 3, 3)
    layer = mesh.uv_layers.get(_UV_LAYER)
    uvs = np.zeros(2 * len(mesh.loops), np.float64)
    if layer is not None:
        layer.data.foreach_get("uv", uvs)
    normals = np.cross(points[:, 1] - points[:, 0], points[:, 2] - points[:, 0])
    if np.linalg.det(matrix[:3, :3]) < 0.0:  # a mirror turns the winding round
        normals = -normals
    return _Triangles(points, uvs.reshape(-1, 2)[loops].reshape(-1, 3, 2), polygons, normals)


def _lift(obj: Any) -> float:
    """How far (metres) above its stored faces the decal offset modifier draws a decal of ``obj``."""
    modifier = obj.modifiers.get(DECAL_OFFSET_MODIFIER_NAME)
    return 0.0 if modifier is None or not modifier.show_render else modifier.strength * max(abs(s) for s in obj.matrix_world.to_scale())


def light_lifts(obj: Any, vertices: Iterable[int]) -> list[float]:
    """How far (metres) the decal offset modifier lifts each of these ``vertices`` of a light: the
    exporter puts a glow card that lies over relief in the group of the decals, so the two keep their
    order (WOR-3725). 0 for a light that is not in the group."""
    vertices, lift = list(vertices), _lift(obj)
    group = obj.vertex_groups.get(obj.modifiers[DECAL_OFFSET_MODIFIER_NAME].vertex_group) if lift else None
    if group is None:
        return [0.0] * len(vertices)
    corners = obj.data.vertices
    return [lift * sum(g.weight for g in corners[v].groups if g.group == group.index) for v in vertices]


def _items(obj: Any) -> tuple[str, ...]:
    """The item instance ``obj`` belongs to, then the one that is mounted on, and so on; empty on
    the ship itself. The exporter marks the anchors of an item, one for each mesh."""
    out: list[str] = []
    while obj is not None:
        item = obj.get(PROP_ATTACHMENT_INSTANCE)
        if item is not None and item not in out:
            out.append(item)
        obj = obj.parent
    return tuple(out)


class Covers:
    """The lights and markings of ``meshes``. ``make_tree(meshes, slots)`` is the pass's
    ``_world_host_tree``: a ray tree, and (object number, loop triangle, slot) of its triangles."""

    def __init__(self, importer: Any, meshes: list[Any], make_tree: Callable[..., tuple[Any, list]]) -> None:
        self._importer, self._meshes = importer, meshes
        self._payloads: dict[Any, dict[str, Any]] = {}
        self._maps: dict[str, _Map | None] = {}
        self._slots = [
            {i: slot.material for i, slot in enumerate(obj.material_slots) if self._kind(slot.material) is not None}
            for obj in meshes
        ]
        self._items = [_items(obj) for obj in meshes]
        self._tree, self._owners = make_tree(meshes, self._slots)
        if self._tree is not None:
            self._load()

    def _payload(self, material: Any) -> dict[str, Any]:
        if material.name not in self._payloads:
            raw = material.get(PROP_SUBMATERIAL_JSON)
            self._payloads[material.name] = json.loads(raw) if isinstance(raw, str) and raw.strip() else {}
        return self._payloads[material.name]

    def _kind(self, material: Any) -> str | None:
        if material is None or self._importer._material_is_decal_host_variant(material):
            return None  # a host clone draws relief, whatever its host is
        return cover_kind(self._payload(material))

    def _map(self, material: Any) -> _Map | None:
        path = alpha_map_path(self._payload(material))
        if path is None:
            return None
        if path not in self._maps:
            resolved = self._importer.package.resolve_path(path)
            self._maps[path] = None if resolved is None else _read_map(str(resolved))
        return self._maps[path]

    def _is_cover(self, material: Any) -> bool:
        if self._kind(material) != "decal":
            return True
        alpha = self._map(material)
        return alpha is not None and (self._is_glow_decal(material) or alpha.is_marking)

    def _is_glow_decal(self, material: Any) -> bool:
        payload = self._payload(material)
        family = str(payload.get("shader_family", "")).strip()
        return self._kind(material) == "decal" and family == "Illum" and _glows(payload)

    def _load(self) -> None:
        """World corners, first UVs, normals and material number of each triangle of the tree."""
        import numpy as np

        owners = np.array(self._owners, np.int64)
        count = len(owners)
        self._points, self._uvs = np.empty((count, 3, 3)), np.empty((count, 3, 2))
        self._normals, self._material_of = np.empty((count, 3)), np.empty(count, np.int64)
        self._object_of = owners[:, 0]
        self._materials: list[Any] = []
        numbers: dict[str, int] = {}
        for number in np.unique(owners[:, 0]).tolist():
            rows = np.flatnonzero(owners[:, 0] == number)
            geometry = _triangles(self._meshes[number])
            wanted = owners[rows, 1]
            self._points[rows], self._uvs[rows] = geometry.points[wanted], geometry.uvs[wanted]
            self._normals[rows] = geometry.normals[wanted]
            for slot, material in self._slots[number].items():
                if material.name not in numbers:
                    numbers[material.name] = len(self._materials)
                    self._materials.append(material)
                self._material_of[rows[owners[rows, 2] == slot]] = numbers[material.name]
        self._lights = np.array([self._kind(material) == "light" for material in self._materials], bool)
        self._glow_decals = np.array([self._is_glow_decal(material) for material in self._materials], bool)
        # How far each light is lifted; a decal is lifted with the relief, so its stored place counts.
        self._lifts = np.zeros(count)
        rows = np.flatnonzero(self._lights[self._material_of])
        for number in np.unique(owners[rows, 0]).tolist():
            of_object = rows[owners[rows, 0] == number]
            mesh = self._meshes[number].data
            first = [mesh.loop_triangles[t].vertices[0] for t in owners[of_object, 1].tolist()]
            self._lifts[of_object] = light_lifts(self._meshes[number], first)

    def _near(self, corners: Any, centre: Any, radius: float, normal: Any, reach: float, lift: float) -> Any:
        """The tree triangles that face a relief triangle and meet the prism from ``lift`` above
        it to ``reach`` below it (by their extents). All corners are within ``radius`` of
        ``centre``."""
        import numpy as np
        from mathutils import Vector

        # A cover further from the centre than this is outside the prism.
        radius = (radius**2 + max(reach, lift) ** 2) ** 0.5
        if self._tree.find_nearest(Vector(centre), radius)[2] is None:  # most triangles
            return ()
        found = self._tree.find_nearest_range(Vector(centre), radius)
        rows = np.array([index for _location, _normal, index, _distance in found], np.int64)
        rows = rows[self._normals[rows] @ normal > 0.0]
        side = corners[1] - corners[0]
        axes = np.stack([side, np.cross(normal, side), normal])
        own, others = corners @ axes.T, self._points[rows] @ axes.T
        low, high = own.min(axis=0), own.max(axis=0)
        low[2], high[2] = low[2] - reach, high[2] + lift
        return rows[((others.min(axis=1) <= high) & (others.max(axis=1) >= low)).all(axis=1)]

    def _gaps(self, number: int, points: Any, normal: Any, reach: float, lift: float, near: Any) -> Any:
        """How far under each of ``points`` its first cover of the rows ``near`` is (metres;
        negative: above), inf when none is within ``reach``. One row each for the lights
        on object ``number`` itself, those on other objects, the glowing decals and the paint."""
        import numpy as np

        out = np.full((4, len(points)), np.inf)
        materials = self._material_of[near]
        decals = np.where(self._glow_decals[materials], 2, 3)
        kinds = np.where(self._lights[materials], (self._object_of[near] != number).astype(int), decals)
        for kind, material in np.unique(np.stack([kinds, self._material_of[near]], axis=1), axis=0).tolist():
            if self._is_cover(self._materials[material]):
                rows = near[(kinds == kind) & (self._material_of[near] == material)]
                gaps = self._gaps_of(material, rows, points, normal, reach, lift)
                out[kind] = np.minimum(out[kind], gaps)
        return out

    def _gaps_of(self, number: int, rows: Any, points: Any, normal: Any, reach: float, lift: float) -> Any:
        """``_gaps`` for the tree triangles ``rows``, all of material ``number``."""
        import numpy as np

        light = bool(self._lights[number])
        alpha = None if light else self._map(self._materials[number])
        a, b, c = (self._points[rows, k] for k in range(3))
        plane = np.cross(b - a, c - a)
        area = (plane**2).sum(axis=1)
        offset = points[:, None] - a[None]  # sample x triangle
        gap = (offset * plane).sum(axis=2) / (plane @ normal)
        hit = offset - gap[..., None] * normal
        gap = gap - self._lifts[rows]  # where it is drawn
        second = (np.cross(hit, (c - a)[None]) * plane).sum(axis=2) / area
        third = (np.cross((b - a)[None], hit) * plane).sum(axis=2) / area
        weights = np.stack([1.0 - second - third, second, third], axis=2)
        seen = (weights >= -1e-9).all(axis=2) & (gap > SAME_PLANE - lift if light else gap > SAME_PLANE) & (gap <= reach)
        if alpha is not None and seen.any():
            seen &= alpha.at((weights[..., None] * self._uvs[rows][None]).sum(axis=2)) >= _COVERING_ALPHA
        return np.where(seen, gap, np.inf).min(axis=1)

    def hidden_faces(
        self, number: int, decal_of: dict[int, Any], over: Iterable[int],
        host_at: Callable[[Any, Any, float, float], tuple[float, int, str] | None],
    ) -> set[int]:
        """The relief faces (of ``decal_of``: face -> decal) of each stamp of object ``number`` that has a face of
        ``over`` and would hide a cover, and each face that would close a hole.
        ``host_at(point, normal, reach, lift)``: how far under a point its host is (negative:
        above), the number of its object and the name of its material, None without one."""
        import numpy as np
        from mathutils import Vector

        over = set(over)
        if not over:
            return set()
        obj = self._meshes[number]
        geometry = _triangles(obj)
        triangles_of: dict[int, list[int]] = {}
        for triangle, face in enumerate(geometry.polygons.tolist()):
            if face in decal_of:
                triangles_of.setdefault(face, []).append(triangle)
        foreign = {t for face in over for t in triangles_of.get(face, ())}
        points, uvs = geometry.points.round(_KEY_DECIMALS) + 0.0, geometry.uvs.round(_KEY_DECIMALS) + 0.0
        keys = {
            face: [
                (decal_of[face].name, *points[t, k].tolist(), *uvs[t, k].tolist()) for t in triangles for k in range(3)
            ]
            for face, triangles in triangles_of.items()
        }
        corners = geometry.points
        lengths = np.linalg.norm(geometry.normals, axis=1)
        reaches = np.linalg.norm(corners - corners[:, :1], axis=2).max(axis=1).tolist()
        centres = corners.mean(axis=1)
        radii = np.linalg.norm(corners - centres[:, None], axis=2).max(axis=1).tolist()
        normals = geometry.normals / np.where(lengths > 0.0, lengths, 1.0)[:, None]
        weights, lift = np.array(grid_weights()), _lift(obj)
        largest_lift = LARGEST_DECAL_LIFT * max(abs(s) for s in obj.matrix_world.to_scale())
        mounted = mounted_on(self._items, number)
        out: set[int] = set()
        for stamp in stamps(keys):
            if over.isdisjoint(stamp):
                continue
            triangles = [t for face in stamp for t in triangles_of[face] if lengths[t] > 0.0]
            near_of = {
                t: () if self._tree is None else self._near(corners[t], centres[t], radii[t], normals[t], reaches[t], lift)
                for t in triangles
            }

            def host_of(t: int, point: Any) -> tuple[float, int, str]:
                return host_at(Vector(point), Vector(normals[t]), reaches[t], lift) or (np.inf, -1, "")

            under_centre = {t: host_of(t, centres[t]) for t in triangles}
            deep = any(
                largest_lift < under_centre[t][0] < np.inf and under_centre[t][1] in mounted
                for t in triangles if t in foreign
            )
            if not deep and not any(len(near) for near in near_of.values()):
                continue
            alpha = self._map(decal_of[stamp[0]])
            relief = {t: None if alpha is None else alpha.at(weights @ geometry.uvs[t]) for t in near_of}
            shows = 0.0 if alpha is None else min(_COVERING_ALPHA, 0.5 * max(float(a.max()) for a in relief.values()))
            if alpha is not None and shows == 0.0:
                continue  # a clear stamp draws nothing
            if deep:
                closing = hole_faces(
                    (
                        Sample(int(geometry.polygons[t]), lengths[t], *host_of(t, point))
                        for t in triangles
                        for point in (weights if alpha is None else weights[relief[t] >= shows]) @ corners[t]
                    ),
                    mounted, lift, largest_lift, MIN_HIDDEN_SHARE,
                )
                out.update(closing & over)
            covered, hidden = np.zeros(3), np.zeros(3)  # lights, paint, either under strong relief
            for t, near in near_of.items():
                normal, reach, area = normals[t], reaches[t], float(lengths[t])
                samples = weights @ corners[t]
                shown = strong = np.ones(len(samples), bool)
                if alpha is not None:
                    drawn = relief[t] > 0.0
                    samples, shown, strong = samples[drawn], relief[t][drawn] >= shows, relief[t][drawn] >= _COVERING_ALPHA
                covered += area * len(samples), area * int(shown.sum()), area * int(strong.sum())
                if not len(near) or not len(samples):
                    continue
                own_margin = -_SAME_SURFACE if t not in foreign else _SAME_SURFACE
                gaps = self._gaps(number, samples, normal, reach, lift, near)
                for index in np.flatnonzero(np.isfinite(gaps).any(axis=0)).tolist():
                    depth = host_of(t, samples[index])[0]
                    under = depth + (lift if depth < 0.0 else MIN_DECAL_LIFT)
                    own_light, other_light, glow, paint = gaps[:, index].tolist()
                    light = own_light < depth + own_margin or other_light < depth + _SAME_SURFACE or glow < under
                    painted = paint < under
                    hidden += area * light, area * (painted and shown[index]), area * ((light or painted) and strong[index])
            if ((hidden > 0.0) & (hidden >= MIN_HIDDEN_SHARE * covered)).any():
                out.update(stamp)
        return out
