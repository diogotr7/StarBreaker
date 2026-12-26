"""Put the result of `character build` into the open scene.

`import_character` appends the package collection from the package's
`scene.blend` (the exporter's rig: one armature, skinned meshes linked from the
shared `Data/` files), records the export root on the package root, builds the
materials (`package_ops.refresh_materials_for_package_root`) and then removes the
character that it replaces. Each mesh's decal offset gets the same limit as an
item swapped in later (`link_item`, WOR-2310 / WOR-2317). If a step fails, it removes what it appended and the
scene stays as it was (WOR-1482). The scene.json importer (`package_ops.import_package`)
is not used: it builds no armature for a character package.
The caller makes the undo step (plan WOR-1431, section 4.2).
"""

from __future__ import annotations

from pathlib import Path

import bpy

from ..runtime.constants import PROP_EXPORT_ROOT, PROP_PACKAGE_ROOT
from ..runtime.decal_offset import limit_template_decal_offset


class CharacterImportError(RuntimeError):
    """The package cannot be put into the scene (a plain message)."""


def _is_package_root(obj: bpy.types.Object) -> bool:
    return bool(obj.get(PROP_PACKAGE_ROOT))


def _append_package_collection(blend: Path) -> tuple[bpy.types.Collection, bpy.types.Object]:
    """Append the collections of `blend`; keep the one that holds the package root."""
    with bpy.data.libraries.load(str(blend), link=False) as (src, dst):
        dst.collections = list(src.collections)
    loaded = [c for c in dst.collections if c is not None]
    nested = {child.as_pointer() for c in loaded for child in c.children_recursive}
    top = [c for c in loaded if c.as_pointer() not in nested]
    keep = [c for c in top if any(_is_package_root(o) for o in c.all_objects)]
    drop = [c for c in top if c not in keep]
    kept_objects = {o.as_pointer() for c in keep for o in c.all_objects}
    for collection in drop:
        for obj in list(collection.all_objects):
            if obj.as_pointer() not in kept_objects:
                bpy.data.objects.remove(obj, do_unlink=True)
        for child in [*collection.children_recursive, collection]:
            if bpy.data.collections.get(child.name) == child:
                bpy.data.collections.remove(child)
    roots = [o for c in keep for o in c.all_objects if _is_package_root(o) and o.parent is None]
    if len(keep) != 1 or len(roots) != 1:
        for collection in keep:
            remove_collection_tree(collection)
        raise CharacterImportError(
            f"{blend} holds {len(roots)} StarBreaker package roots; one was expected."
        )
    return keep[0], roots[0]


def remove_collection_tree(collection: bpy.types.Collection) -> None:
    """Delete a collection, its child collections and all their objects."""
    children = list(collection.children_recursive)
    for obj in list(collection.all_objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    for child in [*children, collection]:
        if bpy.data.collections.get(child.name) == child:
            bpy.data.collections.remove(child)


def remove_character(root: bpy.types.Object) -> None:
    """Delete a character: its objects, and its collections that are then empty."""
    collections = {c.as_pointer(): c for c in root.users_collection}
    for collection in list(collections.values()):
        for child in collection.children_recursive:
            collections[child.as_pointer()] = child
    for obj in [*root.children_recursive, root]:
        bpy.data.objects.remove(obj, do_unlink=True)
    for collection in collections.values():
        # The scene's master collection is not in bpy.data.collections.
        if bpy.data.collections.get(collection.name) == collection and not collection.all_objects:
            bpy.data.collections.remove(collection)


def import_character(
    context: bpy.types.Context,
    scene: bpy.types.Scene,
    export_root: str,
    scene_rel: str,
    replace: bpy.types.Object | None = None,
) -> bpy.types.Object:
    """Append the package of `scene_rel` to `scene`; return its package root."""
    from ..runtime.old_export import is_old_export
    from ..runtime.package_ops import refresh_materials_for_package_root

    root_dir = Path(export_root).resolve()
    blend = (root_dir / scene_rel).with_name("scene.blend")
    if not blend.is_file():
        raise CharacterImportError(f"The character package has no scene.blend: {blend}")
    collection, root = _append_package_collection(blend)
    try:
        scene.collection.children.link(collection)
        root[PROP_EXPORT_ROOT] = str(root_dir)
        for obj in collection.all_objects:
            limit_template_decal_offset(obj)
        if not is_old_export(root):  # an old StarBreaker program made it: the panel says so
            refresh_materials_for_package_root(context, root)
    except BaseException:
        # Leave the scene as it was: the old character stays (WOR-1482).
        remove_collection_tree(collection)
        raise
    if replace is not None and replace != root:
        remove_character(replace)
    return root
