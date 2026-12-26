"""Shared node groups that a paint table still uses (WOR-3626).

Materials share groups by name. A group of an older add-on is built again in place, and new sockets
cut the links of every material that uses it. The builder repairs the materials that it builds, but
it never builds the materials of a paint table (``runtime/paint_table.py``).

- ``tree_to_rebuild(tree)``: call it before you clear the sockets of a group that you found by name.
- ``group_base_name(name)``: compare group names with it. A group that stepped aside, or that came
  in with an appended package, has a Blender suffix.
- ``merge_double_groups()``: call it after an append, before a build. The builders look for a shared
  group by its exact name, so a second ``SB To Principled Standard.001`` is one they do not know.
- ``merge_double_images(loaded)``: call it after a load of materials from a file of this package.
"""

from __future__ import annotations

import os
import re
from typing import Any, Iterable

import bpy

from ..constants import PROP_IMAGE_STORED_VALUES
from ..paint_table import table_uses_group
from .graph_emit_mip import PROP_MIP_LEVEL

#: The palette tint of a decal. Its builder knows it by its name and nodes: it has no stamp.
TINT_DECAL_ADAPTOR_GROUP = "SB_Tint_Decal_Adaptor"
_BLENDER_SUFFIX = re.compile(r"\.\d{3,}$")
#: The suffix of a group, or of the image in ``SB Mip <image>``, ``StarBreaker POM [<image>] [REPEAT]`` and
#: the stamp ``<image>|REPEAT`` (the parallax groups in a file of an older add-on). The number of an image depends on what else its file has.
_INNER_SUFFIX = re.compile(r"\.\d{3,}(?=$|[\]|])")


def group_base_name(name: str) -> str:
    return _BLENDER_SUFFIX.sub("", name)


def tree_to_rebuild(tree: Any) -> Any:
    """``tree``, or ``None`` when a table material uses it: it then has a name with a Blender suffix,
    its content and users stay, and the caller makes a new group with the free name."""
    if tree is None or not table_uses_group(tree):
        return tree
    tree.name = f"{group_base_name(tree.name)}.001"  # Blender takes the next free number
    return None


def merge_double_groups() -> int:
    """Move the users of each double of a stamped group to one group, and remove the double.

    A double has the same name without the Blender suffix, the same stamp (the custom properties of
    the builder) and reads the same images, objects and groups (``_image_key``). A group with no stamp is not
    ours, and one of another version waits for its builder. Returns the number of removed groups."""
    kept: dict[Any, Any] = {}
    doubles = []
    signatures: dict[Any, Any] = {}
    # The exact name before .001: it is the name that the builders look for.
    for tree in sorted((t for t in bpy.data.node_groups if t.library is None), key=lambda t: (len(t.name), t.name)):
        stamped = any(key.startswith("starbreaker_") for key in tree.keys())
        if not stamped and group_base_name(tree.name) != TINT_DECAL_ADAPTOR_GROUP:
            continue
        first = kept.setdefault(_signature(tree, signatures), tree)
        if first != tree:
            doubles.append((tree, first))
    for tree, first in doubles:
        tree.user_remap(first)
    if doubles:
        bpy.data.batch_remove([tree for tree, _first in doubles])
    return len(doubles)


def merge_double_images(loaded: Iterable[Any]) -> int:
    """Move the users of each image in ``loaded`` to an older image of the same file, colour space, alpha mode
    and decode, and remove it. Returns the number of removed images."""
    loaded = set(loaded)
    if not loaded:
        return 0
    keys = {image: _shared_image_key(image) for image in bpy.data.images}  # once: a real path is slow to find
    loaded = {image for image in loaded if keys[image] is not None}
    kept = {key: image for image, key in keys.items() if image not in loaded}
    doubles = []
    for image in sorted(loaded, key=lambda i: (len(i.name), i.name)):
        first = kept.setdefault(keys[image], image)
        if first != image:
            image.user_remap(first)
            doubles.append(image)
    if doubles:
        bpy.data.batch_remove(doubles)
    return len(doubles)


def _shared_image_key(image: Any) -> Any:
    """``None``: not a plain picture file of this ``.blend``."""
    if image.library is not None or image.source != "FILE" or not image.filepath or image.packed_file or image.is_dirty:
        return None
    path = os.path.realpath(bpy.path.abspath(image.filepath))
    return path, image.colorspace_settings.name, image.alpha_mode, bool(image.get(PROP_IMAGE_STORED_VALUES))


def _signature(tree: Any, known: dict[Any, Any]) -> Any:
    if tree not in known:
        reads = []
        for node in tree.nodes:
            image, target, group = (getattr(node, name, None) for name in ("image", "object", "node_tree"))
            reads.append((
                node.bl_idname,
                image and _image_key(image),
                target and target.as_pointer(),
                group and _signature(group, known),
            ))
        stamp = sorted((key, _INNER_SUFFIX.sub("", str(value.to_list() if hasattr(value, "to_list") else value)))
                       for key, value in tree.items() if key.startswith("starbreaker_"))
        name = _INNER_SUFFIX.sub("", tree.name)
        known[tree] = hash((tree.bl_idname, name, tuple(stamp), tuple(reads), len(tree.links)))
    return known[tree]


def _image_key(image: Any) -> Any:
    """What an image shows, for a comparison of groups of two exports.

    A file counts by its path below the ``Data`` folder of its export: the game has different textures with
    one file name. Its colour space and alpha mode count too: one file can have an image for each. A packed
    mip image has no path. It counts by its level: its source is level 0 of the same group."""
    if image.get(PROP_MIP_LEVEL) is not None:
        return "mip", image[PROP_MIP_LEVEL]
    if not image.filepath:
        return "name", image.name
    path = bpy.path.abspath(image.filepath).replace("\\", "/")
    path = path.rpartition("/Data/")[2]  # the whole path when the file is not below Data
    return "file", path, image.colorspace_settings.name, image.alpha_mode
