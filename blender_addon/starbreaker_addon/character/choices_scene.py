"""Put a face choice on the character in the open scene (WOR-1671).

`character_choices(root)` reads the choices block of the package's `scene.json`
(`choices.parse_choices`, cached by file time) and the chosen options (the
root's `starbreaker_character_choices`). `choose(context, root, slot, option)`
stores the choice and changes the scene:

- An item option (a hair, beard or brow style): the objects of the slot are
  hidden or shown again by the one path of the outfit
  (`armour_scene.refresh_visibility`), and each `linked` object (the scalp)
  takes the material file of its `material_from` object and the finished materials
  of the table in the file (`choice_table`, WOR-3920). An option that the table does not
  have gets its materials built (`refresh_materials_for_package_root`).
- A pattern option (makeup, tattoo, blemish): each sample node of the slot's
  texture slot (`choices.PROP_TEXTURE_SLOT`, set by `importer/translated.py`
  from the record's `slot_defaults`) in the target submaterials gets the
  option's image, or the slot's engine default for the "none" option. The image
  keeps a fake user (a refresh purge and a save drop an image with no user).
  A node that the pattern switch of WOR-1670 also drives takes the image as its
  "on" image. A material build puts the chosen image on again
  (`translated.py`, `choices.stored_pattern`).

The caller makes the undo step.
"""

from __future__ import annotations

import json
from pathlib import Path

import bpy

from ..runtime.constants import (
    PROP_ENTITY_NAME,
    PROP_EXPORT_ROOT,
    PROP_INSTANCE_JSON,
    PROP_MATERIAL_SIDECAR,
    PROP_SCENE_PATH,
    PROP_SUBMATERIAL_JSON,
)
from . import armour, armour_scene, choice_table, choices, face_nodes
from .choices import ITEM, PROP_TEXTURE_SLOT, Choices, Slot

_scenes: dict[str, tuple[float, dict, Choices | None]] = {}
_sidecars: dict[str, tuple[float, str]] = {}


class ChoiceError(RuntimeError):
    """The choice cannot be put on the character (a plain message)."""


def _export_root(root: bpy.types.Object) -> Path:
    return Path(bpy.path.abspath(str(root.get(PROP_EXPORT_ROOT) or "")))


def package_scene(root: bpy.types.Object | None) -> tuple[dict, Choices | None]:
    """The `scene.json` of the package of `root` and its choices block (`{}`, `None`: none)."""
    if root is None or not root.get(PROP_SCENE_PATH):
        return {}, None
    path = _export_root(root) / str(root.get(PROP_SCENE_PATH))
    try:
        mtime = path.stat().st_mtime
    except OSError:
        return {}, None
    cached = _scenes.get(str(path))
    if cached is None or cached[0] != mtime:
        scene = json.loads(path.read_text(encoding="utf-8"))
        cached = (mtime, scene, choices.parse_choices(scene))
        _scenes[str(path)] = cached
    return cached[1], cached[2]


def character_choices(root: bpy.types.Object | None) -> tuple[Choices | None, dict[str, str]]:
    """The choices block of the character of `root` and the chosen option of each slot."""
    _, block = package_scene(root)
    return block, choices.chosen_options(block, root.get(armour_scene.PROP_CHOICES) if root else None)


# --- items -----------------------------------------------------------------


def _sidecar_of(scene: dict, name: str) -> str:
    root = scene.get("root_entity") or {}
    for entity in [root, *(scene.get("children") or [])]:
        if str(entity.get("entity_name")) == name:
            return str(entity.get("material_sidecar") or "")
    return ""


def _linked(root: bpy.types.Object, scene: dict, slot: Slot, option_id: str) -> list[bpy.types.Object]:
    """Give each linked object of the option the material file of its source; return the meshes to rebuild."""
    rebuild: list[bpy.types.Object] = []
    for name, source in choices.linked_swaps(slot, option_id):
        sidecar = _sidecar_of(scene, source)
        if not sidecar:
            raise ChoiceError(f"The package has no object {source} to take the material of {name} from.")
        objects = [o for o in root.children_recursive if o.get(PROP_ENTITY_NAME) == name]
        if not objects:
            raise ChoiceError(f"The character in the scene has no object {name}.")
        for obj in objects:
            if obj.get(PROP_MATERIAL_SIDECAR) == sidecar:
                continue
            obj[PROP_MATERIAL_SIDECAR] = sidecar
            if obj.get(PROP_INSTANCE_JSON):
                record = json.loads(obj[PROP_INSTANCE_JSON])
                record["material_sidecar"] = sidecar
                obj[PROP_INSTANCE_JSON] = json.dumps(record, sort_keys=True)
            if obj.type == "MESH":
                rebuild.append(obj)
    return rebuild


# --- patterns --------------------------------------------------------------


def _source_material(root: bpy.types.Object, sidecar: str) -> str:
    """The `.mtl` path of a material sidecar (`source_material_path`), read once per file time."""
    path = _export_root(root) / sidecar
    try:
        mtime = path.stat().st_mtime
    except OSError:
        return ""
    cached = _sidecars.get(str(path))
    if cached is None or cached[0] != mtime:
        data = json.loads(path.read_text(encoding="utf-8"))
        cached = (mtime, str(data.get("source_material_path") or ""))
        _sidecars[str(path)] = cached
    return cached[1]


def _image(path: str, like: bpy.types.Image | None) -> bpy.types.Image:
    """The image of the file `path` as the translated material loads it, in the colour space of `like`."""
    from ..runtime.importer.materials import MaterialsMixin

    is_color = like is None or like.colorspace_settings.name != "Non-Color"
    image = MaterialsMixin._load_image_for_color_space(path, is_color=is_color, stored_values=True)
    image.use_fake_user = True
    return image


def set_pattern(root: bpy.types.Object, slot: Slot, option_id: str) -> int:
    """Put the image of `option_id` on each sample node of the slot in its targets; return the nodes changed.

    Each image is checked before a node changes: a fault changes nothing."""
    export_root = _export_root(root)
    wanted = choices.pattern_image(slot, option_id)
    work: list[tuple[bpy.types.Node, str]] = []
    for material in bpy.data.materials:
        tree = material.node_tree
        sidecar = str(material.get(PROP_MATERIAL_SIDECAR) or "")
        if tree is None or not sidecar or not material.get(PROP_SUBMATERIAL_JSON):
            continue
        record = json.loads(material[PROP_SUBMATERIAL_JSON])
        if not choices.targets_material(slot, _source_material(root, sidecar), int(record.get("index", -1))):
            continue
        nodes = [n for n in tree.nodes if n.bl_idname == "ShaderNodeTexImage"
                 and str(n.get(PROP_TEXTURE_SLOT) or "").lower() == slot.input.lower()]
        if not nodes:
            continue
        relative = wanted or choices.slot_default(record, slot.input)
        if not relative:
            raise ChoiceError(f"{material.name} has no engine default image for {slot.input}.")
        # The exporter gives a new file the case of the first file in its folder: any case.
        found = armour.resolve_any_case(export_root, relative)
        if found is None:
            raise ChoiceError(f"The image {relative} is not in the export folder.")
        work += [(node, str(found)) for node in nodes]
    for node, path in work:
        image = _image(path, node.image)
        if node.get(face_nodes.PROP_PATTERN_ON):
            # The pattern switch of WOR-1670 drives this node too: the choice is its "on" image.
            node[face_nodes.PROP_PATTERN_ON] = image.name
            group = bpy.data.node_groups.get(str(node.get(face_nodes.PROP_PATTERN_GROUP) or ""))
            key = face_nodes.PROP_PATTERN + str(node.get(face_nodes.PROP_PATTERN_CONTROL) or "")
            if group is not None and not group.get(key, True):
                continue  # switched off: the node keeps the engine default
        node.image = image
    return len(work)


# --- the choice -----------------------------------------------------------


def choose(context: bpy.types.Context, root: bpy.types.Object, slot_id: str, option_id: str) -> str:
    """Put option `option_id` of slot `slot_id` on the character of `root`; return a plain message."""
    scene, block = package_scene(root)
    slot = block.slot(slot_id) if block is not None else None
    if slot is None:
        raise ChoiceError("The character has no such choice: export it again.")
    option = slot.option(option_id)
    if option is None:
        raise ChoiceError(f"{slot.title} has no option {option_id}.")
    if not option.exported:
        raise ChoiceError(choices.not_exported_message(slot, option))
    chosen = choices.chosen_options(block, root.get(armour_scene.PROP_CHOICES))
    chosen[slot.id] = option.id
    if slot.kind == ITEM:
        try:
            finished = choice_table.read(root, slot.id, option.id)  # before the first change
        except choice_table.ChoiceTableError as exc:
            raise ChoiceError(str(exc)) from exc
        rebuild = _linked(root, scene, slot, option.id)
        root[armour_scene.PROP_CHOICES] = choices.stored_text(chosen)
        armour_scene.refresh_visibility(root)
        if rebuild and all(obj in finished for obj in rebuild):
            choice_table.apply(context, root, {obj: finished[obj] for obj in rebuild})
        elif rebuild:
            from ..runtime.package_ops import refresh_materials_for_package_root

            refresh_materials_for_package_root(context, root, target_objects=rebuild)
    else:
        if not set_pattern(root, slot, option.id):
            raise ChoiceError(f"No material of the character samples {slot.input}: refresh the materials.")
        root[armour_scene.PROP_CHOICES] = choices.stored_text(chosen)
    return f"{slot.title}: {option.title}."
