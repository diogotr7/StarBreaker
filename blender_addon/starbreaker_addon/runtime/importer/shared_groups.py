"""Shared node groups that a paint table still uses (WOR-3626).

Materials share groups by name. A group of an older add-on is built again in place, and new sockets
cut the links of every material that uses it. The builder repairs the materials that it builds, but
it never builds the materials of a paint table (``runtime/paint_table.py``).

- ``tree_to_rebuild(tree)``: call it before you clear the sockets of a group that you found by name.
- ``group_base_name(name)``: compare group names with it. A group that stepped aside, or that came
  in with an appended package, has a Blender suffix.
- ``merge_double_groups()``: call it after an append, before a build. The builders look for a shared
  group by its exact name, so a second ``SB To Principled Standard.001`` is one they do not know.
- ``load_shared(files)``: finished materials from files of this package, as local copies that use the
  groups and images that the scene has already (WOR-4002).
- ``load_meshes(files)``: meshes from such files, as local copies with empty slots (WOR-4064).
"""

from __future__ import annotations

import os
import re
from typing import Any

import bpy

from ..constants import PROP_IMAGE_STORED_VALUES
from ..paint_table import table_uses_group
from ..receiver_groups import is_receiver_group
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
    doubles = _shared_groups({})[1]
    for tree, first in doubles:
        tree.user_remap(first)
    if doubles:
        bpy.data.batch_remove([tree for tree, _first in doubles])
    return len(doubles)


def _shared_groups(signatures: dict[Any, Any]) -> tuple[dict[Any, Any], list[tuple[Any, Any]]]:
    """The first local group of each signature, and each double with the group that it repeats."""
    kept: dict[Any, Any] = {}
    doubles = []
    # The exact name before .001: it is the name that the builders look for.
    for tree in sorted((t for t in bpy.data.node_groups if t.library is None), key=lambda t: (len(t.name), t.name)):
        if _is_shared(tree):
            first = kept.setdefault(_signature(tree, signatures), tree)
            if first != tree:
                doubles.append((tree, first))
    return kept, doubles


def _is_shared(tree: Any) -> bool:
    """Not the receiver group of projected decals: it is of one material, and two can differ only in the value of a socket."""
    if is_receiver_group(tree):
        return False
    return any(key.startswith("starbreaker_") for key in tree.keys()) or group_base_name(tree.name) == TINT_DECAL_ADAPTOR_GROUP


def load_shared(files: dict[str, list[str]]) -> dict[str, Any]:
    """The materials ``files[path]`` of each file, by name, local. A group or an image that the scene or an earlier
    file has is not loaded again. The files hold only materials, node groups and images.

    It links the files, copies what is new and removes the links. Blender goes through all blocks of the scene for
    each block that an append makes local and for each ``user_remap`` (about 5 to 15 ms each); a copy takes about 1 ms."""
    if not files:
        return {}
    old = _loaded_blocks()
    linked: dict[str, Any] = {}
    for path, wanted in files.items():
        names = [name for name in wanted if name not in linked]
        with bpy.data.libraries.load(path, link=True) as (_source, target):
            target.materials = names[:]
        linked.update(zip(names, target.materials))
    signatures: dict[Any, Any] = {}
    groups = _shared_groups(signatures)[0]
    images = {key: image for image in bpy.data.images if image.library is None and (key := _shared_image_key(image)) is not None}
    local: dict[Any, Any] = {}  # linked block -> the local one
    named: list[tuple[Any, str]] = []

    def copy(block: Any) -> Any:
        new = block.copy()
        new.use_fake_user = block.use_fake_user
        named.append((new, block.name))
        return new

    def use_local(tree: Any) -> None:
        for node in tree.nodes:
            image, group = getattr(node, "image", None), getattr(node, "node_tree", None)
            if image is not None and image.library is not None:
                node.image = local_image(image)
            if group is not None and group.library is not None:
                node.node_tree = local_group(group)

    def local_image(image: Any) -> Any:
        if image not in local:
            key = _shared_image_key(image)
            local[image] = copy(image) if key is None else images.get(key) or images.setdefault(key, copy(image))
        return local[image]

    def local_group(tree: Any) -> Any:
        if tree not in local:
            key = _signature(tree, signatures) if _is_shared(tree) else tree
            if key not in groups:
                groups[key] = copy(tree)
                use_local(groups[key])
            local[tree] = groups[key]
        return local[tree]

    loaded = {}
    for name, material in linked.items():
        loaded[name] = copy(material)
        use_local(loaded[name].node_tree)
    _remove_links(old)
    for block, name in named:  # the linked block had it
        block.name = name
    return loaded


def load_meshes(files: dict[str, list[str]]) -> dict[tuple[str, str], Any]:
    """The meshes ``files[path]`` of each file, by path and name, local. Their slots are empty: the caller fills them."""
    old = _loaded_blocks()
    loaded = {}
    for path, names in files.items():
        with bpy.data.libraries.load(path, link=True) as (_source, target):
            target.meshes = names[:]
        for name, mesh in zip(names, target.meshes):
            copy = loaded[path, name] = mesh.copy()
            copy.use_fake_user = False
            for index in range(len(copy.materials)):
                copy.materials[index] = None
    _remove_links(old)
    return loaded


_LOADED_KINDS = ("meshes", "materials", "node_groups", "images", "libraries")


def _loaded_blocks() -> set[Any]:
    return {block for kind in _LOADED_KINDS for block in getattr(bpy.data, kind)}


def _remove_links(old: set[Any]) -> None:
    """Remove each linked block that is not in ``old``, and its library."""
    bpy.data.batch_remove([
        block for kind in _LOADED_KINDS for block in getattr(bpy.data, kind)
        if block not in old and (kind == "libraries" or block.library is not None)
    ])


def _shared_image_key(image: Any) -> Any:
    """``None``: not a plain picture file."""
    if image.source != "FILE" or not image.filepath or image.packed_file or image.is_dirty:
        return None
    path = os.path.realpath(bpy.path.abspath(image.filepath, library=image.library))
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
    path = bpy.path.abspath(image.filepath, library=image.library).replace("\\", "/")
    path = path.rpartition("/Data/")[2]  # the whole path when the file is not below Data
    return "file", path, image.colorspace_settings.name, image.alpha_mode
