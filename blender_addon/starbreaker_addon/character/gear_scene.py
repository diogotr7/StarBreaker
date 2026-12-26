"""Rigid items on the character in the open scene: a backpack, carried items and their parts (WOR-1447).

`apply_rigid(context, root, entity_root, armature, previous, outfit)` takes the
rigid items of the character from the outfit `previous` to `outfit` (the
`outfit` blocks of `docs/decomposed-export-contract.md`, "Character pieces"):
each `rigid[]` item and each part of its `loadout` that has a package child
(`mesh_asset`; a part with none, such as a skipped node, is passed over). An
object is known by its package object name (`starbreaker_entity_name`), not by
its mesh asset: the same rifle can be on two ports. The writer makes one anchor
for each mesh object of an asset, so a package object can have several.

- An object that is not in `outfit` goes, parts before their item.
- A new object is linked from its shared `Data/` file (`armour_scene.link_item`).
- Each object of `outfit` is placed again, so an item follows its port when
  the port moves (a core swap, a backpack that takes the back ports). The rule
  is the `.blend` writer's for a package child: the anchor goes on the node
  `parent_node_name` of the object `parent_entity_name` (a backpack's port
  node, a rifle's magazine helper), at `local_transform_sc`; when that object
  has no such node, on the bone of that name of the character's armature, from
  the bone's head (a bone child sits at the tail); else on the entity root.

The caller makes the undo step and refreshes the materials of the returned meshes.
"""

from __future__ import annotations

import re

import bpy
from mathutils import Matrix

from ..runtime.constants import PROP_ENTITY_NAME, PROP_MESH_ASSET
from .body_shape_scene import unscale

# Blender's suffix for a second object of one name ("node.001").
_COPY_SUFFIX = re.compile(r"\.\d{3,}\Z")


def rigid_objects(outfit: dict | None) -> dict[str, dict]:
    """Object name to its outfit entry: each rigid item, then its loadout parts with a child."""
    found: dict[str, dict] = {}
    for item in (outfit or {}).get("rigid") or []:
        if item.get("mesh_asset"):
            found[str(item["object"])] = item
        for part in item.get("loadout") or []:
            if part.get("mesh_asset"):
                found[str(part["object"])] = part
    return found


def _owner_above(obj: bpy.types.Object) -> str | None:
    """The package object name of the nearest stamped ancestor of `obj` (node objects are not stamped)."""
    parent = obj.parent
    while parent is not None and not parent.get(PROP_ENTITY_NAME):
        parent = parent.parent
    return parent.get(PROP_ENTITY_NAME) if parent is not None else None


def entity_tops(root: bpy.types.Object) -> dict[str, list[bpy.types.Object]]:
    """The top objects (anchors) of each package object below `root`, by its name (`starbreaker_entity_name`).

    An object below another object of the same package object (a mesh below its
    unstamped asset wrapper, a second anchor below a node of the first) is not a top.
    """
    found: dict[str, list[bpy.types.Object]] = {}
    for obj in root.children_recursive:
        name = obj.get(PROP_ENTITY_NAME)
        if name and _owner_above(obj) != name:
            found.setdefault(str(name), []).append(obj)
    return found


def objects_of(top: bpy.types.Object) -> list[bpy.types.Object]:
    """`top` and its descendants up to another package object (a magazine below its rifle).

    Unlike `armour_scene._tree` this keeps an item's own armature (a rifle's).
    """
    name = top.get(PROP_ENTITY_NAME)
    found, stack = [top], list(top.children)
    while stack:
        obj = stack.pop()
        other = obj.get(PROP_ENTITY_NAME)
        if other and other != name:
            continue
        found.append(obj)
        stack.extend(obj.children)
    return found


def base_name(name: str) -> str:
    return _COPY_SUFFIX.sub("", name)


def _node_name(obj: bpy.types.Object, instances: list[str]) -> str:
    """The node name of an object of a package object: the name the writer gave it
    (`<instance>_<index>_<node>`, `<instance>` an anchor's name less `_anchor`) or
    the asset's (`<node>`; a second copy `<node>.001`)."""
    name = base_name(obj.name)
    for instance in instances:
        if name.startswith(f"{instance}_"):
            index, _, node = name[len(instance) + 1:].partition("_")
            if index.isdigit() and node:
                return node
    return name


def find_node(tops: list[bpy.types.Object], node: str) -> bpy.types.Object | None:
    """The object of node `node` among the objects of one package object (its anchors `tops`); any letter case."""
    instances = [base_name(t.name).removesuffix("_anchor") for t in tops]
    objects = [o for top in tops for o in objects_of(top)]
    exact = [o for o in objects if _node_name(o, instances) == node]
    if exact:
        return exact[0]
    return next((o for o in objects if _node_name(o, instances).lower() == node.lower()), None)


def _local(item: dict) -> Matrix:
    rows = item.get("local_transform_sc")
    if not rows:
        raise ValueError(f"{item.get('object')} has no local_transform_sc: the result is from an older exporter.")
    basis = item.get("source_transform_basis")
    if basis != "gltf_y_up":  # the only basis a decomposed package writes
        raise ValueError(f"{item.get('object')} has the transform basis {basis!r}; the add-on reads gltf_y_up.")
    return Matrix(rows).transposed()  # the rows are the columns


def place(
    anchor: bpy.types.Object,
    item: dict,
    tops: dict[str, list[bpy.types.Object]],
    armature: bpy.types.Object,
    entity_root: bpy.types.Object,
) -> None:
    """Put `anchor` where the writer puts the package child `item` (see the module doc)."""
    entity = str(item.get("parent_entity_name") or "")
    node = str(item.get("parent_node_name") or "")
    target = find_node(tops[entity], node) if entity in tops and node else None
    bone = armature.data.bones.get(node) if node and target is None else None
    if target is not None:
        anchor.parent, anchor.parent_type = target, "OBJECT"
        anchor.matrix_parent_inverse = Matrix.Identity(4)
    elif bone is not None:
        anchor.parent, anchor.parent_type, anchor.parent_bone = armature, "BONE", bone.name
        # A bone child sits at the bone's tail: go back to its head (`parent_to_bone`),
        # and keep the item's size under the body sliders (`body_shape_scene.unscale`).
        anchor.matrix_parent_inverse = Matrix.Translation((0.0, -bone.length, 0.0)) @ unscale(armature, bone.name)
    else:
        anchor.parent, anchor.parent_type = entity_root, "OBJECT"
        anchor.matrix_parent_inverse = Matrix.Identity(4)
    anchor.matrix_basis = _local(item)


def _remove(tops: list[bpy.types.Object]) -> None:
    for top in tops:
        for obj in reversed(objects_of(top)):  # children first
            bpy.data.objects.remove(obj, do_unlink=True)


def apply_rigid(
    root: bpy.types.Object,
    entity_root: bpy.types.Object,
    armature: bpy.types.Object,
    previous: dict | None,
    outfit: dict,
) -> list[bpy.types.Object]:
    """Take the rigid items from `previous` to `outfit`; return the meshes it added."""
    from .armour_scene import link_item

    old, new = rigid_objects(previous), rigid_objects(outfit)
    tops = entity_tops(root)
    for name in reversed(list(old)):  # parts before their item
        if name not in new and name in tops:
            _remove(tops.pop(name))
    for name, found in list(tops.items()):  # same name, another mesh: put in again
        if name in new and any(t.get(PROP_MESH_ASSET) != new[name]["mesh_asset"] for t in found):
            _remove(tops.pop(name))
    added: list[bpy.types.Object] = []
    for name, item in new.items():  # link all first: an item's new owner can come after it
        if name not in tops:
            anchor, meshes = link_item(root, entity_root, item)
            tops[name] = [anchor]
            added += meshes
    for name, item in new.items():
        for anchor in tops[name]:
            place(anchor, item, tops, armature, entity_root)
    return added
