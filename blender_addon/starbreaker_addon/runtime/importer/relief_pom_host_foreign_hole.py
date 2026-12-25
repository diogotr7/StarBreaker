"""Which faces of a relief stamp would close a hole with a host clone (WOR-3766). bpy-free.

A stamp can lie on a surface and span a hole in it. A host clone is opaque, so over the hole it is
a plate: a copy of the thruster 19 mm down in the hull of the Shiv was a pale triangle over it.
Those faces keep the multiply overlay, which hides nothing. The pass has cut the stamp at the
border of the hole, so the rest of it keeps the relief in its host.

Only a part of an item mounted on the stamp's own item (a thruster on the ship) can be in a hole:
the stamp was made without it. A deep surface in the stamp's own file is what the stamp was made
over: the damage mesh 13 mm under the hull panels of the Galaxy gives their relief its colour.

The stamp lies on a surface that is not above the drawn stamp and not farther under it than the
largest decal lift; a surface under that is deep. A deep surface is no hole when it is closed there and
the stamp floats over it (the slots of a latch 14 mm over the hull of the Galaxy were black
without the clone). All shares are areas of the relief that shows. No hole:

- where as much of the stamp is deep as lies on a surface: the stamp was made for the deep one,
  and a trim under one end of it changes nothing;
- over an object that the stamp also lies on, for ``share`` of it: that object curves away.
  Less is the rim of a part in the hole;
- over a material that the stamp lies on at least as much: a copy of the same paint is no plate.

- ``mounted_on(items, number)`` -> the objects of items mounted on the item of one object.
- ``hole_faces(samples, mounted, lift, largest_lift, share)`` -> the faces that must take no clone.
"""

from __future__ import annotations

from collections import defaultdict
from typing import Container, Hashable, Iterable, NamedTuple, Sequence


class Sample(NamedTuple):
    """A part of the relief that shows: its face, its area, and how far (metres) under the stored
    stamp its host is (negative: above; inf: no host), with the object and material of that host."""

    face: int
    area: float
    depth: float
    object: Hashable
    material: Hashable


def mounted_on(items: Sequence[tuple[Hashable, ...]], number: int) -> set[int]:
    """The numbers of the objects whose item is mounted, directly or not, on the item of object
    ``number``. ``items``: per object its own item, then the item that one is mounted on, and so on;
    empty on the ship itself."""
    own = items[number]
    return {n for n, chain in enumerate(items) if len(chain) > len(own) and chain[len(chain) - len(own):] == own}


def hole_faces(
    samples: Iterable[Sample], mounted: Container[Hashable], lift: float, largest_lift: float, share: float
) -> set[int]:
    """The faces of one stamp that would close a hole (see the module doc). ``mounted``: the objects
    of items mounted on the item of the stamp (``mounted_on``). ``lift``: how far above
    its stored faces the stamp is drawn; ``share``: the smallest part of the relief that counts, of the
    stamp or of one face."""
    faces: dict[int, float] = defaultdict(float)
    on_object: dict[Hashable, float] = defaultdict(float)
    on_material: dict[Hashable, float] = defaultdict(float)
    deep: dict[tuple[int, Hashable, Hashable], float] = defaultdict(float)
    deep_material: dict[Hashable, float] = defaultdict(float)
    for face, area, depth, obj, material in samples:
        faces[face] += area
        if largest_lift < depth < float("inf"):
            deep[face, obj, material] += area
            deep_material[material] += area
        elif -lift <= depth <= largest_lift:
            on_object[obj] += area
            on_material[material] += area
    if sum(on_object.values()) <= sum(deep_material.values()):
        return set()
    closed = share * sum(faces.values())
    hole: dict[int, float] = defaultdict(float)
    for (face, obj, material), area in deep.items():
        rim, same_paint = on_object.get(obj, 0.0), on_material.get(material, 0.0)
        if obj in mounted and rim < closed and same_paint < deep_material[material]:
            hole[face] += area
    return {face for face, area in hole.items() if area >= share * faces[face]}
