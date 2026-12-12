"""Body sliders: the bone groups and bone scales (bpy-free; WOR-1673, plan WOR-1431 A.5 step A8).

The game has no body shape data (plan A.3): these sliders are our own. Their
bone groups come from the game's body mapping, which the exporter writes as
`root_entity.character.body` (`docs/decomposed-export-contract.md`): each
mapped joint with its body part (`partHealthStat`), hit-reaction region and
part. No bone name is in this file. The rule, with the skeleton tree:

- the mapping root: the one mapped joint with no mapped ancestor;
- the torso: the body part of the mapping root; the head: the joints of the
  region `Head`; a limb: any other body part, an arm when its region is
  `UpperBody`, a leg when it is `LowerBody`;
- Height: uniform, on the skeleton parent of the mapping root (the root
  itself when it has none); Head size: uniform, on the head's end joints
  (no mapped child);
- Shoulder width: length, on the torso joints with an arm joint as child;
- Chest / Waist: thickness, on the other torso joints of region `UpperBody`
  / `LowerBody`, but the mapping root; Hips: thickness, on the mapping root;
- Arm / Leg thickness: thickness, on the arm / leg joints but their end
  joints (hand, foot).

A joint's length axis is the axis of its rest frame that points to its
mapped children (those of its own body part first); an end joint takes its
mapped parent's. Length scales that axis; thickness scales the other two.

Bone scale and shear: Blender's `FULL` scale inheritance shears a child of a
non-uniform scale. Every bone gets `ALIGNED` inheritance (the parent's scale
on the child's own axes, no shear) and each mapped joint's pose scale
divides out what it inherits ([`pose_scales`]): a slider changes its own
group only, and a uniform slider still carries to every bone below it.
[`animation_safe`]: a slider is safe with the game's animations when it
moves no mapped joint against its mapped parent (other than uniformly);
thickness of a limb is, shoulder width is not.
"""

from __future__ import annotations

from dataclasses import dataclass

Vec = tuple[float, float, float]
ONE: Vec = (1.0, 1.0, 1.0)

# Region values of the game's hit-reaction regions (`BodyJoint.hitReactionRegion`).
REGION_HEAD = "Head"
REGION_UPPER = "UpperBody"
REGION_LOWER = "LowerBody"

# A joint "moves" when its offset changes by more than this (our limit, as the
# face shape test's): a bind pose has micrometre noise off a chain's axis.
MOVE_TOLERANCE_M = 1e-4


class BodyShapeError(ValueError):
    """The body mapping does not fit the skeleton (a plain message)."""


@dataclass(frozen=True)
class Slider:
    key: str
    label: str
    kind: str  # "uniform", "length" or "thickness"
    minimum: float
    maximum: float
    tip: str


# Our own controls; the ranges are UI choices, not game data (the game has none).
SLIDERS: tuple[Slider, ...] = (
    Slider("height", "Height", "uniform", 0.85, 1.15, "The whole body, head included"),
    Slider("head", "Head size", "uniform", 0.85, 1.15, "The head and face"),
    Slider("shoulders", "Shoulder width", "length", 0.8, 1.3, "The collar bones: the arms move out or in"),
    Slider("chest", "Chest", "thickness", 0.8, 1.3, "The upper torso"),
    Slider("waist", "Waist", "thickness", 0.8, 1.3, "The lower torso"),
    Slider("hips", "Hips", "thickness", 0.8, 1.3, "The pelvis: the legs move out or in"),
    Slider("arms", "Arm thickness", "thickness", 0.7, 1.5, "Upper and lower arms, not the hands"),
    Slider("legs", "Leg thickness", "thickness", 0.7, 1.5, "Upper and lower legs, not the feet"),
)
SLIDER_BY_KEY = {s.key: s for s in SLIDERS}


@dataclass(frozen=True)
class Joint:
    name: str
    body_part: str
    region: str
    part: str


@dataclass
class Skeleton:
    """The bones: each bone's parent (None at a root) and its rest head in its parent's rest frame.

    Bones are in parent-first order (the armature's order).
    """

    parents: dict[str, str | None]
    local_heads: dict[str, Vec]


def joints_of(block: dict | None) -> list[Joint]:
    return [Joint(str(j["name"]), str(j["body_part"]), str(j.get("region") or ""), str(j.get("part") or ""))
            for j in (block or {}).get("joints") or []]


class BodyRig:
    """The slider groups and length axes of one skeleton (see the module doc)."""

    def __init__(self, joints: list[Joint], skeleton: Skeleton):
        self.skeleton = skeleton
        self.joints = {j.name: j for j in joints}
        missing = [n for n in self.joints if n not in skeleton.parents]
        if missing:
            raise BodyShapeError(f"The armature has no bone {', '.join(missing)} of the body mapping")
        self.mapped_parent = {n: self._mapped_ancestor(n) for n in self.joints}
        self.mapped_children: dict[str, list[str]] = {n: [] for n in self.joints}
        for name, parent in self.mapped_parent.items():
            if parent is not None:
                self.mapped_children[parent].append(name)
        roots = [n for n, p in self.mapped_parent.items() if p is None]
        if len(roots) != 1:
            raise BodyShapeError(f"The body mapping has {len(roots)} root joints ({', '.join(roots)}), not one")
        self.root = roots[0]
        self.axes = self._axes()
        self.groups = self._groups()

    def _mapped_ancestor(self, name: str) -> str | None:
        parent = self.skeleton.parents.get(name)
        while parent is not None and parent not in self.joints:
            parent = self.skeleton.parents.get(parent)
        return parent

    def _offset(self, child: str) -> Vec:
        """`child`'s rest head in the frame of its mapped parent (through any unmapped bones between)."""
        offset = self.skeleton.local_heads[child]
        parent = self.skeleton.parents[child]
        if parent != self.mapped_parent[child]:
            raise BodyShapeError(f"The mapped joint {child} does not hang directly on its mapped parent")
        return offset

    def _axes(self) -> dict[str, int]:
        axes: dict[str, int] = {}
        for name in self.skeleton.parents:  # parents first
            if name not in self.joints:
                continue
            children = self.mapped_children[name]
            own = [c for c in children if self.joints[c].body_part == self.joints[name].body_part]
            found = {_dominant(self._offset(c)) for c in (own or children)}
            if len(found) > 1:
                raise BodyShapeError(f"The mapped children of {name} do not lie on one axis")
            if found:
                axes[name] = found.pop()
            elif self.mapped_parent[name] is not None:
                axes[name] = axes[self.mapped_parent[name]]
            else:
                raise BodyShapeError(f"The body mapping root {name} has no mapped child")
        return axes

    def _groups(self) -> dict[str, list[str]]:
        joints, torso = self.joints, self.joints[self.root].body_part
        head = [n for n, j in joints.items() if j.region == REGION_HEAD]
        limbs = {n for n, j in joints.items() if j.body_part != torso and j.region != REGION_HEAD}
        arms = {n for n in limbs if joints[n].region == REGION_UPPER}
        legs = {n for n in limbs if joints[n].region == REGION_LOWER}
        torso_joints = [n for n, j in joints.items() if j.body_part == torso]
        shoulders = [n for n in torso_joints if any(c in arms for c in self.mapped_children[n])]
        end = {n for n in joints if not self.mapped_children[n]}
        height_bone = self.skeleton.parents.get(self.root) or self.root
        return {
            "height": [height_bone],
            "head": [n for n in head if n in end],
            "shoulders": shoulders,
            "chest": [n for n in torso_joints if joints[n].region == REGION_UPPER and n not in shoulders],
            "waist": [n for n in torso_joints if joints[n].region == REGION_LOWER and n != self.root],
            "hips": [self.root],
            "arms": sorted(arms - end),
            "legs": sorted(legs - end),
        }

    def _factor(self, slider: Slider, bone: str, value: float) -> Vec:
        if slider.kind == "uniform":
            return (value, value, value)
        axis = self.axes[bone]
        if slider.kind == "length":
            return tuple(value if i == axis else 1.0 for i in range(3))  # type: ignore[return-value]
        return tuple(1.0 if i == axis else value for i in range(3))  # type: ignore[return-value]

    def effective(self, values: dict[str, float]) -> tuple[dict[str, Vec], dict[str, Vec]]:
        """Each bone's wanted scale (on its own axes) and its uniform part, from the slider `values`."""
        uniform: dict[str, float] = {}
        own: dict[str, Vec] = {}
        for slider in SLIDERS:
            value = float(values.get(slider.key, 1.0))
            if value == 1.0:
                continue
            for bone in self.groups[slider.key]:
                if slider.kind == "uniform":
                    uniform[bone] = uniform.get(bone, 1.0) * value
                else:
                    own[bone] = _mul(own.get(bone, ONE), self._factor(slider, bone, value))
        wanted: dict[str, Vec] = {}
        carried: dict[str, Vec] = {}  # the uniform scale from the bone and above
        for name, parent in self.skeleton.parents.items():  # parents first
            u = uniform.get(name, 1.0)
            up = carried[parent] if parent is not None else ONE
            carried[name] = _mul(up, (u, u, u))
            if name in own or name in self.joints:
                wanted[name] = _mul(carried[name], own.get(name, ONE))
            else:  # an unmapped bone takes its parent's scale (a corrective bone thickens with its limb)
                wanted[name] = _mul(wanted[parent] if parent is not None else ONE, (u, u, u))
        return wanted, carried


def pose_scales(rig: BodyRig, values: dict[str, float]) -> dict[str, Vec]:
    """The pose scale of each bone under `ALIGNED` inheritance: wanted / inherited, axis by axis."""
    wanted, _ = rig.effective(values)
    out: dict[str, Vec] = {}
    for name, parent in rig.skeleton.parents.items():
        inherited = wanted[parent] if parent is not None else ONE
        out[name] = tuple(w / i for w, i in zip(wanted[name], inherited))  # type: ignore[assignment]
    return out


def moved_joints(rig: BodyRig, values: dict[str, float], tolerance: float = MOVE_TOLERANCE_M) -> list[str]:
    """The mapped joints whose rest offset from their mapped parent changes other than uniformly."""
    wanted, carried = rig.effective(values)
    moved = []
    for name, parent in rig.mapped_parent.items():
        if parent is None:
            continue
        offset = rig.skeleton.local_heads[name]
        scaled = _mul(wanted[parent], offset)
        uniform = tuple(carried[parent][0] * o for o in offset)
        if max(abs(a - b) for a, b in zip(scaled, uniform)) > tolerance:
            moved.append(name)
    return moved


def animation_safe(rig: BodyRig, key: str) -> bool:
    """True when the slider `key`, alone at its maximum, moves no mapped joint (see the module doc)."""
    return not moved_joints(rig, {key: SLIDER_BY_KEY[key].maximum})


def _dominant(v: Vec) -> int:
    return max(range(3), key=lambda i: abs(v[i]))


def _mul(a: Vec, b: Vec) -> Vec:
    return (a[0] * b[0], a[1] * b[1], a[2] * b[2])
