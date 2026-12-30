"""The quick way to put the new export of a ship in the open file, when that is the ship's own `scene.blend` (WOR-4575).

An append of a ship takes minutes: Blender goes through the whole file for each block that it makes local, so the time
grows with the square of the size (`append_seconds`; `docs/agents/cycles-and-bpy-pitfalls.md`). To open a file takes
seconds. So `reopen` opens the new `scene.blend` and appends the work of the user to it, which is small:

1. The session is saved as a copy (`kept`): an open ends the undo steps. If a later step fails, that copy opens again.
   A copy does not have the changed pixels of a picture (`unsaved_pictures`), so the caller asks for these first.
2. `_strip` makes a skeleton of the old ship: only the parts that the user's things need or that hold a change of the
   user, with empty meshes and lamps.
3. All scenes, and the blocks of the user that only a fake user keeps, go to a small file beside `scene.blend`.
4. The new `scene.blend` opens, and the scenes come in from the small file. The new ship goes in each scene of the old
   one, and the scene of the exporter goes away.

From there the skeleton is the old ship, and the swap is the same as after an append (`ShipSwap`, `HandOver`).
"""

from __future__ import annotations

import os
import secrets
from pathlib import Path
from typing import Callable

import bpy

from ..runtime.constants import PROP_PACKAGE_ROOT
from ..runtime.container_scope import own_objects
from ..runtime.package_passes import complete_package
from .hand_over import base_name, is_ours, users_of
from .scene_import import link_in_place_of, loadable
from .ship_again import PROP_STOWED_HIDDEN, Path_, ShipSwap

#: Seconds of an append for each pair of (appended block, block of the file after it). Measured with Blender 5.3.1 on two
#: ships (3,200 and 6,800 blocks: 55 and 205 s). Only for the text that says how long the user has to wait.
_SECONDS_PER_PAIR = 3.7e-6
_MARK = "starbreaker_old_part"
#: The lists of `bpy.data` with no blocks of the user, or that the scenes bring.
_NOT_CARRIED = {"all_ids", "libraries", "scenes", "screens", "window_managers", "workspaces"}


def _block_lists() -> dict[str, list[bpy.types.ID]]:
    return {prop.identifier: list(getattr(bpy.data, prop.identifier)) for prop in bpy.data.bl_rna.properties
            if prop.type == "COLLECTION" and prop.identifier not in _NOT_CARRIED}


def _names_in(blend: Path) -> dict[str, list[str]]:
    """The names of the blocks in the file `blend`."""
    with loadable(blend) as path, bpy.data.libraries.load(str(path), link=True) as (src, _dst):
        return {kind: list(getattr(src, kind)) for kind in dir(src) if isinstance(getattr(src, kind), list)}


def append_seconds(blend: Path) -> float:
    """How long an append of the ship in `blend` takes, about."""
    ship = sum(map(len, _names_in(blend).values()))
    return _SECONDS_PER_PAIR * ship * (ship + sum(map(len, _block_lists().values())))


def can_reopen(old: bpy.types.Object, blend: Path) -> bool:
    """True when the open file is `blend` and holds little more than the ship: the rest of it must be appended."""
    if not bpy.data.filepath or Path(bpy.data.filepath).resolve() != blend.resolve():
        return False
    ship = set(own_objects(old))
    materials = {slot.material for obj in ship for slot in obj.material_slots}
    others = {slot.material for obj in bpy.data.objects if obj not in ship for slot in obj.material_slots}
    return len(others - materials) < len(materials)


def unsaved_pictures() -> list[str]:
    """The pictures with changes, such as paint, that a save of the file does not write: an open loses them."""
    return [image.name for image in bpy.data.images if image.is_dirty]


def _new_name(blend: Path) -> Path:
    """A free name beside `blend` for a write of Blender, which writes to `<name>@` first: no file can be there."""
    return blend.with_name(f".{blend.stem}.{secrets.token_hex(16)}.work.blend")


def _save_copy(blend: Path, kept: Path) -> None:
    """The session as the file `kept` in the folder of `blend`. A file that `kept` has stays, with a 1 after its name."""
    copy = _new_name(blend)
    try:
        if "FINISHED" not in bpy.ops.wm.save_as_mainfile(filepath=str(copy), copy=True, compress=True):
            raise RuntimeError(f"The open file cannot be saved as {kept.name}.")
        if kept.exists():
            os.replace(kept, f"{kept}1")
        os.replace(copy, kept)
    finally:
        copy.unlink(missing_ok=True)


def reopen(swap: ShipSwap, blend: Path, kept: Path, before_replace: Callable[[bpy.types.Object], None],
           finish: Callable[[bpy.types.Object], list[str]]) -> list[str]:
    """Open `blend` with the new ship in the place of the old one (`swap.old`). `before_replace(new)` runs while the
    skeleton of the old ship is still there, `finish(new)` after it; the result is the one of `finish`."""
    from .panel import work_in

    _save_copy(blend, kept)
    carrier = _new_name(blend)
    try:
        old_name = swap.old.name
        windows = [(window.scene.name, window.view_layer.name) for window in bpy.context.window_manager.windows]
        lone = {kind: [i for i in blocks if i.use_fake_user and i.library is None and not is_ours(i)]
                for kind, blocks in _block_lists().items()}
        paths = _strip(swap, set(_names_in(blend)["objects"]))
        scenes = [scene for scene in bpy.data.scenes if scene.library is None]
        scene_names = [scene.name for scene in scenes]
        home = swap.old.users_scene[0].name
        lone_names = {kind: [i.name for i in blocks] for kind, blocks in lone.items() if blocks}
        bpy.data.libraries.write(str(carrier), {*scenes, *(i for blocks in lone.values() for i in blocks)}, compress=False)

        bpy.ops.wm.open_mainfile(filepath=str(blend), load_ui=False)  # a blocked script stays blocked
        exported = list(bpy.data.scenes)
        for scene in exported:
            scene.name = "StarBreaker export"  # the names are for the scenes, worlds and collections of the user
            if scene.world is not None:
                scene.world.name = scene.name
            bpy.data.batch_remove([c for c in scene.collection.children if not c.all_objects])
        with bpy.data.libraries.load(str(carrier), link=False) as (_src, dst):
            dst.scenes = list(scene_names)  # Blender puts the blocks in the list itself
            for kind, names in lone_names.items():
                setattr(dst, kind, list(names))
        for kind in lone_names:
            for block in getattr(dst, kind):
                block.use_fake_user = True  # an append takes it away, and then the next save drops the block
        scene_of = dict(zip(scene_names, dst.scenes))
        for window, (scene_name, layer) in zip(bpy.context.window_manager.windows, windows):
            window.scene = scene_of.get(scene_name, scene_of[home])
            window.view_layer = window.scene.view_layers.get(layer) or window.scene.view_layers[0]
        skeleton = {obj[_MARK]: obj for obj in bpy.data.objects if _MARK in obj}
        swap.continue_with({path: skeleton[index] for index, path in enumerate(paths)}, old_name)
        new = _move_ship(exported, swap.old)
        with work_in(bpy.context, scene_of[home]):
            complete_package(bpy.context, new, appended=True)
            before_replace(new)
            swap.remove_old()
            return finish(new)
    except Exception as exc:
        bpy.ops.wm.open_mainfile(filepath=str(kept), load_ui=False)
        raise RuntimeError(f"{exc} Your file with the old ship is open now as {kept.name}.") from exc
    finally:
        carrier.unlink(missing_ok=True)


def _move_ship(exported: list[bpy.types.Scene], old: bpy.types.Object) -> bpy.types.Object:
    """Put the ship of the scenes `exported` in the place of `old` and delete these scenes; the package root of the ship."""
    roots = [obj for scene in exported for obj in scene.objects if obj.get(PROP_PACKAGE_ROOT) and obj.parent is None]
    if len(roots) != 1:
        raise RuntimeError(f"The new export has {len(roots)} StarBreaker package roots; one was expected.")
    for scene in exported:
        for collection in list(scene.collection.children):
            link_in_place_of(collection, old)
        world = scene.world
        bpy.data.scenes.remove(scene)
        if world is not None and not world.users:
            bpy.data.worlds.remove(world)
    return roots[0]


# --- the skeleton of the old ship ---------------------------------------------------


def _parts(old: bpy.types.Object, new_names: set[str]) -> list[bpy.types.Object]:
    """The objects of the old ship itself. The file is the one of the exporter, so its parts have their exact names; a
    part that the new export does not have has a property of StarBreaker. All below an object of the user is the user's."""
    parts, of_the_user = [old], set()
    for obj in own_objects(old)[1:]:
        ours = obj.name in new_names or (is_ours(obj) and base_name(obj) not in new_names)
        if obj.parent in of_the_user or not ours:
            of_the_user.add(obj)
        else:
            parts.append(obj)
    return parts


def _of_the_exporter(constraint: bpy.types.Constraint, parts: set[bpy.types.Object]) -> bool:
    """The exporter lets a part follow the bone of its hardpoint. It gives the constraint no mark, and a ship has
    hundreds: with all of them the skeleton is as big as the ship."""
    return constraint.type == "COPY_TRANSFORMS" and bool(constraint.subtarget) and constraint.target in parts


def _is_changed(obj: bpy.types.Object, parts: set[bpy.types.Object]) -> bool:
    """Something of `obj` itself can be the user's: `ShipSwap` and `HandOver` must see it."""
    return bool(
        obj.animation_data is not None or obj.rigid_body_constraint is not None
        or any(not _of_the_exporter(constraint, parts) for constraint in obj.constraints)
        or any(not modifier.name.startswith("StarBreaker") for modifier in obj.modifiers)
        or obj.get(PROP_STOWED_HIDDEN)
        or any(bone.constraints or not bone.matrix_basis.is_identity for bone in (obj.pose.bones if obj.pose else ()))
    )


def _strip(swap: ShipSwap, new_names: set[str]) -> list[Path_]:
    """Delete all that the swap does not need. The paths of the parts that stay: `_MARK` of a part is its index here, as
    the names change in the next file."""
    old, path_of = swap.old, {obj: path for path, obj in swap.old_objects.items()}
    parts = _parts(old, new_names)
    pointed_at = {part for part, users in users_of(parts).items() if users}
    needed, own = {old}, set(parts)
    for part in parts:
        if part in pointed_at or _is_changed(part, own):
            while part not in needed:
                needed.add(part)
                part = part.parent
    mesh, lamps = bpy.data.meshes.new("Old part"), {}
    for part in needed:
        for modifier in [m for m in part.modifiers if m.name.startswith("StarBreaker")]:
            part.modifiers.remove(modifier)
        part.light_linking.receiver_collection = part.light_linking.blocker_collection = None
        for key in list(part.keys()):  # a block, or a group that can hold one, brings the old materials
            if not isinstance(part[key], (str, int, float)):
                del part[key]
        if part.type == "MESH":
            part.data = mesh
        elif part.type == "LIGHT":
            kind = part.data.type
            part.data = lamps[kind] = lamps.get(kind) or bpy.data.lights.new("Old lamp", kind)
    stay = [part for part in parts if part in needed]  # parents first
    for index, part in enumerate(stay):
        part[_MARK] = index
    bpy.data.batch_remove([part for part in parts if part not in needed])
    return [path_of[part] for part in stay]
