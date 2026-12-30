"""Remove what a change of materials leaves without a user.

Only datablocks of this add-on or of the exporter: each one is known by its name or its custom properties. No
clean-up touches what the user made or loaded.
"""

from __future__ import annotations

import bpy

from .constants import PROP_IMAGE_SOURCE_MTIME, PROP_IMAGE_STORED_VALUES


#: Name prefixes of runtime-owned node groups. Used by
#: :func:`_purge_orphaned_runtime_groups` to skip non-starbreaker groups.
_RUNTIME_GROUP_PREFIXES: tuple[str, ...] = (
    "StarBreaker Runtime LayerSurface",
    "StarBreaker Runtime HardSurface",
    "StarBreaker Runtime Glass",
    "StarBreaker Runtime NoDraw",
    "StarBreaker Runtime Screen",
    "StarBreaker Runtime Effect",
    "StarBreaker Runtime LayeredInputs",
    "StarBreaker Runtime Principled",
    "StarBreaker Runtime HardSurface Stencil",
    "StarBreaker Runtime Channel Split",
    "StarBreaker Runtime Smoothness To Roughness",
    "StarBreaker Runtime Color To Luma",
    "StarBreaker Runtime POM Detail",
    "StarBreaker Runtime Shadowless Wrapper",
    "StarBreaker Wear Input",
    "StarBreaker Iridescence Input",
    # The parallax groups of an older add-on (removed in WOR-3992).
    "StarBreaker POM [",
)


#: The custom properties that the exporter writes on the images of its materials, and the add-on on one that it
#: loads. The first one can be an empty text (an image of a palette).
_ADDON_IMAGE_STAMPS: tuple[str, ...] = (
    PROP_IMAGE_SOURCE_MTIME,
    PROP_IMAGE_STORED_VALUES,
    "starbreaker_gobo_mean_luminance",
)


def _batch_remove(ids: list) -> int:
    """Drop ``ids`` in one ``bpy.data.batch_remove`` call.

    Per-datablock ``.remove()`` re-runs Blender's internal user-remap
    bookkeeping every time; ``batch_remove`` does it once for the whole set.
    """
    if not ids:
        return 0
    bpy.data.batch_remove(ids=ids)
    return len(ids)


#: Name prefix and marker of the groups of the translated shaders (``crates/starbreaker-nodes``).
_TRANSLATED_GROUP_PREFIX = "SB "
_TRANSLATED_GROUP_PROP = "starbreaker_graph_emitter_version"


def _is_runtime_group(group) -> bool:
    name = group.name
    if any(name.startswith(prefix) for prefix in _RUNTIME_GROUP_PREFIXES):
        return True
    # A translated-shader group (`SB <Family> <key>`, `SB To Principled <type>`) has
    # no fixed name prefix: the family comes from the game. The writer marks each one.
    return name.startswith(_TRANSLATED_GROUP_PREFIX) and group.get(_TRANSLATED_GROUP_PROP) is not None


def _purge_orphaned_runtime_groups() -> int:
    return _batch_remove([
        group
        for group in bpy.data.node_groups
        if group.users == 0 and _is_runtime_group(group)
    ])


def _purge_orphaned_managed_materials() -> int:
    return _batch_remove([
        material
        for material in bpy.data.materials
        if material.users == 0 and material.get("starbreaker_material_identity")
    ])


def _purge_orphaned_file_backed_images() -> int:
    """Remove the picture files of the exporter that no material uses any more, with their memory.

    An image that the user loaded and left without a user has none of the stamps and stays, as do ``Render Result``
    and ``Viewer Node``."""
    return _batch_remove([
        image
        for image in bpy.data.images
        if image.users == 0
        and image.filepath
        and any(image.get(stamp) is not None for stamp in _ADDON_IMAGE_STAMPS)
    ])
