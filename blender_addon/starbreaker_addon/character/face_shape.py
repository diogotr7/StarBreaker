"""The live face shape (WOR-1672): the data of `character.face_shape` and its maths (bpy-free).

The exporter writes, for a character package, one binary file of arrays and a
JSON block that describes them (`docs/decomposed-export-contract.md`,
`character.face_shape`). The neutral face is linear in the DNA matrix (one weight
for each (head, face part)): a mesh moves by `Σ coef[control] · move`, a joint by
`Σ coef · offset`, a fitted part by a fixed weighting of the head's move plus the
skin-weighted offsets of its joints (it is skinned against its own bind, WOR-2671).

- `FaceShape.load` reads the block and the arrays (numpy, read once).
- `dna_matrix` is the game's weight rule (the exporter's `dna_matrix/chf_weights.rs`
  and `top_k.rs`): clamp each weight to 0..1, normalise each face part, keep the 4
  largest heads, normalise again.
- `shaped_positions`, `fitted_positions`, `joint_offsets` give the new shape;
  `transfer_normals` turns the authored normals to it (the exporter's `normals.rs`).
- `anchors` gives the centre of each face part (the hotspots), `random_weights` a
  random face with the customizer's heads.

A face part's weights are a list of `(head, weight)` pairs, weight 0..1; the file's
are its blend values divided by 65535.
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np

KEEP_HEADS = 4  # the engine keeps the 4 largest heads of a face part (top_k.rs)
VALUE_SCALE = 65535.0  # a CHF blend value is a u16 fraction


@dataclass
class Region:
    index: int
    name: str
    label: str
    visible: bool
    symmetry: int | None

    @property
    def title(self) -> str:
        return self.label or self.name or f"Part {self.index + 1}"


@dataclass
class Mesh:
    entity: str
    kind: str  # "shaped" or "fitted"
    vertices: int
    spec: dict


@dataclass
class FaceShape:
    block: dict
    data: bytes
    regions: list[Region]
    heads: list[str]
    selectable: list[int]
    meshes: list[Mesh]
    _arrays: dict = field(default_factory=dict)

    @classmethod
    def from_block(cls, block: dict, data: bytes) -> "FaceShape":
        regions = [Region(i, r.get("name", ""), r.get("label", ""), bool(r.get("visible", True)), r.get("symmetry"))
                   for i, r in enumerate(block["regions"])]
        meshes = [Mesh(m["entity"], m["kind"], int(m["vertices"]), m) for m in block["meshes"]]
        return cls(block, data, regions, list(block["heads"]), [int(h) for h in block.get("selectable", [])], meshes)

    @classmethod
    def load(cls, scene_path: Path) -> "FaceShape | None":
        """The face shape of the package whose `scene.json` is `scene_path`, or None."""
        with Path(scene_path).open(encoding="utf-8") as handle:
            scene = json.load(handle)
        block = ((scene.get("root_entity") or {}).get("character") or {}).get("face_shape")
        if not block:
            return None
        data = (Path(scene_path).parent / block["data"]).read_bytes()
        return cls.from_block(block, data)

    @property
    def num_heads(self) -> int:
        return len(self.heads)

    @property
    def num_regions(self) -> int:
        return len(self.regions)

    def array(self, name: str) -> np.ndarray:
        cached = self._arrays.get(name)
        if cached is not None:
            return cached
        spec = self.block["arrays"][name]
        shape = tuple(int(d) for d in spec["shape"])
        count = int(np.prod(shape)) if shape else 1
        dtype = spec["dtype"]
        if dtype == "<u2/65535":
            raw = np.frombuffer(self.data, dtype="<u2", count=count, offset=int(spec["offset"]))
            value = raw.astype(np.float32) / np.float32(VALUE_SCALE)
        else:
            value = np.frombuffer(self.data, dtype=dtype, count=count, offset=int(spec["offset"]))
        value = value.reshape(shape)
        self._arrays[name] = value
        return value

    def mesh(self, entity: str) -> Mesh | None:
        return next((m for m in self.meshes if m.entity == entity), None)

    def file_weights(self) -> list[list[tuple[int, float]]]:
        """The character file's weights of each face part."""
        return [[(int(h), int(v) / VALUE_SCALE) for h, v in part] for part in self.block["file"]]


def dna_matrix(weights: list[list[tuple[int, float]]], num_heads: int) -> np.ndarray:
    """The DNA matrix `[head, face part]` (float32) of `weights`, by the game's rule.

    `chf_weights.rs`: add each weight to its cell, clamped to 0..1 after each add
    (a head listed twice), then divide each face part by its sum (float64).
    `top_k.rs`: to float32, drop the smallest head of a face part while it has more
    than 4 (the lowest head first on a tie), divide by the sum again.
    """
    parts = len(weights)
    cells = np.zeros((num_heads, parts), dtype=np.float64)
    for part, pairs in enumerate(weights):
        for head, weight in pairs:
            if weight == 0.0:
                continue
            if not 0 <= head < num_heads:
                raise ValueError(f"face part {part}: head {head} is not one of the {num_heads} heads")
            cells[head, part] = min(max(cells[head, part] + float(weight), 0.0), 1.0)
    sums = np.array([sum(cells[:, part].tolist()) for part in range(parts)])  # sequential, as the engine port
    cells = np.divide(cells, sums, out=np.zeros_like(cells), where=sums > 0)
    matrix = cells.astype(np.float32)
    for part in range(parts):
        column = matrix[:, part]
        while np.count_nonzero(column > 0) > KEEP_HEADS:
            active = np.flatnonzero(column > 0)
            column[active[np.argmin(column[active])]] = 0.0  # argmin: the lowest head on a tie
        total = np.float32(0.0)
        for value in column:  # sequential float32 sum, as the engine port
            total = np.float32(total + value)
        if total > 0:
            column /= total
    return matrix


def coefficients(matrix: np.ndarray) -> np.ndarray:
    """The coefficient of each control (`head × face parts + part`)."""
    return matrix.reshape(-1)


def _by_control(shape: FaceShape, table: dict, coef: np.ndarray, rows: int) -> np.ndarray:
    """`Σ coef[control] · delta` over a table by control, as a `rows × 3` float64 array."""
    ptr, index, delta = shape.array(table["ptr"]), shape.array(table["index"]), shape.array(table["delta"])
    out = np.zeros((rows, 3), dtype=np.float64)
    for control in np.flatnonzero(coef):
        start, end = int(ptr[control]), int(ptr[control + 1])
        if start != end:
            np.add.at(out, index[start:end].astype(np.int64), np.float64(coef[control]) * delta[start:end])
    return out


def shaped_move(shape: FaceShape, mesh: Mesh, coef: np.ndarray) -> np.ndarray:
    """The move of each vertex of a shaped mesh (float64, `vertices × 3`)."""
    return _by_control(shape, mesh.spec["moves"], coef, mesh.vertices)


def shaped_positions(shape: FaceShape, mesh: Mesh, coef: np.ndarray) -> np.ndarray:
    return shape.array(mesh.spec["base"]) + shaped_move(shape, mesh, coef)


def _weighted(shape: FaceShape, mesh: Mesh, table: dict, source: np.ndarray) -> np.ndarray:
    """`Σ weight · source[index]` per vertex over a sparse table (`ptr`, `index`, `weight`)."""
    key = table["ptr"] + "#rows"
    if key not in shape._arrays:  # the vertex of each entry, once per table
        ptr = shape.array(table["ptr"]).astype(np.int64)
        shape._arrays[key] = (np.repeat(np.arange(mesh.vertices), np.diff(ptr)),
                              shape.array(table["index"]).astype(np.int64),
                              shape.array(table["weight"]).astype(np.float64))
    rows, index, weight = shape._arrays[key]
    move = np.empty((mesh.vertices, 3), dtype=np.float64)
    for axis in range(3):
        move[:, axis] = np.bincount(rows, weights=weight * source[index, axis], minlength=mesh.vertices)
    return move


def fitted_positions(shape: FaceShape, mesh: Mesh, head_move: np.ndarray,
                     joint_move: np.ndarray | None = None) -> np.ndarray:
    """A fitted mesh's positions: its base plus the weighted head moves of each vertex, plus
    (with `joint_move`, `joint_moves`) the weighted offsets of its joints (`skin`, WOR-2671)."""
    positions = shape.array(mesh.spec["base"]) + _weighted(shape, mesh, mesh.spec["fit"], head_move)
    skin = mesh.spec.get("skin")  # absent before WOR-2671, null for a part with no skin
    if skin and joint_move is not None:
        positions += _weighted(shape, mesh, skin, joint_move)
    return positions


def joint_moves(shape: FaceShape, coef: np.ndarray) -> np.ndarray:
    """The world offset of each joint of `joints.names` (`joints × 3`, float64)."""
    return _by_control(shape, shape.block["joints"]["moves"], coef, len(shape.block["joints"]["names"]))


def joint_offsets(shape: FaceShape, coef: np.ndarray) -> dict[str, np.ndarray]:
    """The world offset of each moving joint from the base head's rest pose."""
    return dict(zip(shape.block["joints"]["names"], joint_moves(shape, coef)))


def _welded_normals(positions: np.ndarray, triangles: np.ndarray, weld: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Area-weighted vertex normals summed over each weld group, and which are valid."""
    a, b, c = (positions[triangles[:, k]] for k in range(3))
    face = np.cross(b - a, c - a)
    groups = np.zeros((int(weld.max()) + 1 if weld.size else 0, 3), dtype=np.float64)
    for k in range(3):
        np.add.at(groups, weld[triangles[:, k]], face)
    normals = groups[weld]
    length = np.linalg.norm(normals, axis=1)
    valid = length > 1e-12
    normals[valid] /= length[valid, None]
    return normals, valid


def transfer_normals(base: np.ndarray, moved: np.ndarray, triangles: np.ndarray,
                     authored: np.ndarray, weld: np.ndarray) -> np.ndarray:
    """The authored normals turned by the change of the welded geometric normal (`normals.rs`)."""
    weld = weld.astype(np.int64)
    before, ok0 = _welded_normals(base.astype(np.float64), triangles, weld)
    after, ok1 = _welded_normals(moved.astype(np.float64), triangles, weld)
    v = authored.astype(np.float64)
    axis = np.cross(before, after)
    cos = np.sum(before * after, axis=1)
    turn = ok0 & ok1 & (cos > -1.0 + 1e-6)  # antiparallel: no defined axis, keep the normal
    kdv = np.sum(axis * v, axis=1) / np.where(turn, 1.0 + cos, 1.0)
    turned = v * cos[:, None] + np.cross(axis, v) + axis * kdv[:, None]
    length = np.linalg.norm(turned, axis=1)
    keep = turn & (length > 1e-12)
    out = v.copy()
    out[keep] = turned[keep] / length[keep, None]
    return out


def anchors(shape: FaceShape, head_positions: np.ndarray) -> np.ndarray:
    """The centre of each face part: its vertices weighted by the head's face part weights."""
    weights = shape.array(shape.block["region_weights"]).astype(np.float64)
    total = weights.sum(axis=0)
    centre = weights.T @ head_positions.astype(np.float64)
    return np.divide(centre, total[:, None], out=np.zeros_like(centre), where=total[:, None] > 0)


def mirror_partners(regions: list[Region]) -> dict[int, list[int]]:
    """For each face part, the parts that mirror it (`symmetryRegion` of either side)."""
    partners: dict[int, list[int]] = {r.index: [] for r in regions}
    for r in regions:
        if r.symmetry is not None and r.symmetry != r.index:
            partners[r.index].append(r.symmetry)
            partners.setdefault(r.symmetry, []).append(r.index)
    return {k: sorted(set(v)) for k, v in partners.items()}


def shown_regions(regions: list[Region], symmetric: bool) -> list[Region]:
    """The face parts the panel shows: with symmetry, a hidden mirror of a shown part follows it."""
    if not symmetric:
        return list(regions)
    followers = {r.index for r in regions if not r.visible and r.symmetry is not None
                 and regions[r.symmetry].visible}
    return [r for r in regions if r.index not in followers]


def row_titles(regions: list[Region]) -> dict[int, str]:
    """The title of each row: its label, with its name when two rows share a label (both sides shown)."""
    counts: dict[str, int] = {}
    for r in regions:
        counts[r.title] = counts.get(r.title, 0) + 1
    return {r.index: r.title if counts[r.title] == 1 else f"{r.title} ({r.name})" for r in regions}


def symmetric_copy(weights: list[list[tuple[int, float]]], regions: list[Region], part: int) -> list[list[tuple[int, float]]]:
    """`weights` with the weights of `part` copied to the parts that mirror it."""
    out = [list(p) for p in weights]
    for other in mirror_partners(regions).get(part, []):
        out[other] = list(weights[part])
    return out


def random_weights(rng: np.random.Generator, heads: list[int], regions: list[Region],
                   symmetric: bool) -> list[list[tuple[int, float]]]:
    """A random face: 1 to 4 of `heads` for each face part, with random weights."""
    if not heads:
        raise ValueError("no heads to choose from")
    out: list[list[tuple[int, float]]] = [[] for _ in regions]
    partners = mirror_partners(regions)
    for region in shown_regions(regions, symmetric):
        count = int(rng.integers(1, min(KEEP_HEADS, len(heads)) + 1))
        picked = rng.choice(len(heads), size=count, replace=False)
        pairs = [(int(heads[i]), float(rng.uniform(0.05, 1.0))) for i in picked]
        out[region.index] = pairs
        if symmetric:
            for other in partners.get(region.index, []):
                if not out[other]:
                    out[other] = list(pairs)
    return out
