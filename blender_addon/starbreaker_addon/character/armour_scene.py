"""Put an outfit on the character in the open scene (WOR-1444, plan C.2 points 2, 6, 7, 8).

`apply_outfit(context, root, outfit)` takes the character of the package root
`root` from the outfit it wears (the root's `starbreaker_character_outfit`, or
the package `scene.json` at first) to `outfit`, the `outfit` block of a
`character build` result (`docs/decomposed-export-contract.md`, "Character
pieces"). A swap writes no `scene.blend`, so the scene does what the exporter's
writer did for a fresh package:

- Bones: each bone of `outfit.bones` that the armature lacks, at its rest; one
  it has at another rest goes to the block's (a port helper the core gives over
  the undersuit's copy, WOR-2119).
- An item that came off: its objects go (the anchor and all below it).
- A new garment: the objects of its mesh asset are linked from the shared
  `Data/` file and made local (the mesh stays linked, as in `scene.blend`),
  under a new anchor (`link_item`), and bound to the armature by bone name (an
  Armature modifier: its vertex groups are bone names).
- Rigid items (a backpack, carried items and their loadout parts): by object
  name, placed on their port as the writer places them (`gear_scene.apply_rigid`).
- The materials come from the item files that the exporter wrote (`finished_items`, WOR-3920); the
  add-on builds only the slots that the exporter could not finish. An outfit of an older exporter
  names no such file: the materials of each new object are built (`refresh_materials_for_package_root`).
- Zones: each piece with the `starbreaker_zone` face attribute gets the Geometry
  Nodes modifier `StarBreaker Zones`, which deletes the faces of its
  `covered_zones` (step C1's measured choice); none when nothing is covered.
- `covered_objects` and the objects the face choices hide (`set_visibility`,
  `choices.hidden_names`; the chosen options are the root's
  `starbreaker_character_choices`): those objects are hidden; ones this module
  hid before and that are no longer hidden are shown again. A face choice runs
  the same path with the outfit worn (`refresh_visibility`).
  `worn_outfit(root)` is the outfit block it wears.

`slot_anchors(root, outfit)` gives the anchor bone of each worn piece, by port
key: a rigid item's port bone, or the bone with the largest skin weight over a
garment's vertices (the bone the piece hangs on most). The slot rows sort by it
and the hotspots sit on it (WOR-1511 design).

The caller makes the undo step.
"""

from __future__ import annotations

import json
from pathlib import Path

import bpy
from mathutils import Matrix

from ..runtime.constants import (
    PROP_ENTITY_NAME,
    PROP_EXPORT_ROOT,
    PROP_INSTANCE_JSON,
    PROP_MATERIAL_SIDECAR,
    PROP_MESH_ASSET,
    PROP_PACKAGE_NAME,
    PROP_PALETTE_ID,
    PROP_SCENE_PATH,
)
from ..runtime.decal_offset import limit_template_decal_offset
from . import armour, body_shape_scene, choices, finished_items, gear_scene, picture

PROP_OUTFIT = "starbreaker_character_outfit"
PROP_CHOICES = choices.PROP_CHOICES
PROP_HIDDEN_BY_OUTFIT = "starbreaker_hidden_by_outfit"
ZONE_ATTRIBUTE = "starbreaker_zone"
ZONE_MODIFIER = "StarBreaker Zones"
ARMATURE_MODIFIER = "Armature"


class OutfitError(RuntimeError):
    """The outfit cannot be put on the character (a plain message)."""


def _export_root(root: bpy.types.Object) -> Path:
    return Path(bpy.path.abspath(str(root.get(PROP_EXPORT_ROOT) or "")))


def _scene_json(root: bpy.types.Object) -> dict:
    path = _export_root(root) / str(root.get(PROP_SCENE_PATH) or "")
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        raise OutfitError(f"The package scene file cannot be read ({path}): {exc}.") from exc


def _previous_outfit(root: bpy.types.Object, scene: dict) -> dict:
    stored = root.get(PROP_OUTFIT)
    if stored:
        return json.loads(stored)
    return ((scene.get("root_entity") or {}).get("character") or {}).get("outfit") or {}


def _anchors(root: bpy.types.Object) -> dict[str, bpy.types.Object]:
    """The top object of each mesh asset below `root` (the anchor the writer made)."""
    found: dict[str, bpy.types.Object] = {}
    for obj in root.children_recursive:
        asset = obj.get(PROP_MESH_ASSET)
        if asset and (obj.parent is None or obj.parent.get(PROP_MESH_ASSET) != asset):
            found.setdefault(str(asset), obj)
    return found


def _tree(anchor: bpy.types.Object) -> list[bpy.types.Object]:
    """The objects of one item: `anchor` and its descendants, not those of other items.

    The writer nests the armature below the head's anchor, and the rigid items
    below the armature: a walk stops at an armature and at another mesh asset.
    """
    asset = anchor.get(PROP_MESH_ASSET)
    found, stack = [anchor], list(anchor.children)
    while stack:
        obj = stack.pop()
        other = obj.get(PROP_MESH_ASSET)
        if obj.type == "ARMATURE" or (other and other != asset):
            continue
        found.append(obj)
        stack.extend(obj.children)
    return found


def _meshes(anchor: bpy.types.Object) -> list[bpy.types.Object]:
    return [o for o in _tree(anchor) if o.type == "MESH"]


def _remove(anchor: bpy.types.Object) -> None:
    for obj in reversed(_tree(anchor)):  # children first
        bpy.data.objects.remove(obj, do_unlink=True)


# --- bones ---------------------------------------------------------------


_REST_TOLERANCE = 1e-4  # metres; Blender keeps a rest matrix to about 3e-5


def _rest(bone: dict) -> Matrix:
    """The bone's rest in armature space: `rotation` is three columns, the bone along the second."""
    basis = Matrix(bone["rotation"]).transposed().to_4x4()
    basis.translation = bone["head"]
    return basis


def _moved(existing: bpy.types.Bone, bone: dict) -> bool:
    """`existing` is not at the rest of `bone` (another worn piece gives that bone now)."""
    if abs(existing.length - float(bone["length"])) > _REST_TOLERANCE:
        return True
    rest = _rest(bone)
    return any(abs(existing.matrix_local[r][c] - rest[r][c]) > _REST_TOLERANCE for r in range(4) for c in range(4))


def _add_bones(context: bpy.types.Context, armature: bpy.types.Object, bones: list[dict]) -> int:
    """Add each bone of `bones` the armature lacks, and put each it has at another rest at the block's.

    A bone of one name can be in several worn pieces at different places (a
    port helper of the undersuit and of the core over it); the outfit's
    `bones` has the copy of the piece that owns it now (WOR-2119).
    """
    existing = armature.data.bones
    changed = [b for b in bones if b["name"] not in existing or _moved(existing[b["name"]], b)]
    if not changed:
        return 0
    view_layer = context.view_layer
    previous_active = view_layer.objects.active
    previous_mode = context.mode
    hidden = armature.hide_get()
    armature.hide_set(False)
    view_layer.objects.active = armature
    with context.temp_override(active_object=armature, object=armature):
        if previous_mode != "OBJECT":
            bpy.ops.object.mode_set(mode="OBJECT")
        bpy.ops.object.mode_set(mode="EDIT")
        try:
            edit_bones = armature.data.edit_bones
            for bone in changed:  # parents first (contract)
                edit = edit_bones.get(bone["name"])
                if edit is None:
                    edit = edit_bones.new(bone["name"])
                    parent = bone.get("parent")
                    if parent:
                        edit.parent = edit_bones.get(parent)
                edit.head = (0.0, 0.0, 0.0)
                edit.tail = (0.0, float(bone["length"]), 0.0)
                edit.matrix = _rest(bone)
        finally:
            bpy.ops.object.mode_set(mode="OBJECT")
    armature.hide_set(hidden)
    view_layer.objects.active = previous_active
    return len(changed)


# --- items ---------------------------------------------------------------


def _link_asset_objects(path: Path) -> dict[bpy.types.Object, str]:
    """The objects of a mesh asset `.blend` as local objects, each with its name in that file; their data stays linked."""
    if not path.is_file():
        raise OutfitError(f"The piece file does not exist: {path}.")
    with bpy.data.libraries.load(str(path), link=True, relative=bool(bpy.data.filepath)) as (src, dst):
        dst.objects = list(src.objects)
    linked = [o for o in dst.objects if o is not None]
    copies = {o.as_pointer(): o.copy() for o in linked}
    names = {copies[o.as_pointer()]: o.name for o in linked}
    for obj in linked:
        copy = copies[obj.as_pointer()]
        parent = copies.get(obj.parent.as_pointer()) if obj.parent is not None else None
        copy.parent = parent
        copy.matrix_parent_inverse = obj.matrix_parent_inverse.copy()
        copy.matrix_basis = obj.matrix_basis.copy()
    for obj in linked:
        bpy.data.objects.remove(obj)
    return names


def _stamp(obj: bpy.types.Object, root: bpy.types.Object, item: dict, source_name: str | None = None) -> None:
    """`source_name`: the name of the object in its mesh asset; without it a stored one stays."""
    source_name = source_name or finished_items.source_object_name(obj)
    sidecar = str(item.get("material_sidecar") or "")
    # The piece's tint palette in the package's palettes.json (WOR-1915). The material refresh
    # reads the property, as the exporter writes it.
    palette_id = item.get("palette_id") or None
    if palette_id is not None:
        obj[PROP_PALETTE_ID] = palette_id
    elif PROP_PALETTE_ID in obj:
        del obj[PROP_PALETTE_ID]
    obj[PROP_SCENE_PATH] = str(root.get(PROP_SCENE_PATH) or "")
    obj[PROP_EXPORT_ROOT] = str(root.get(PROP_EXPORT_ROOT) or "")
    obj[PROP_PACKAGE_NAME] = str(root.get(PROP_PACKAGE_NAME) or "")
    obj[PROP_ENTITY_NAME] = str(item.get("object") or "")
    obj[PROP_MESH_ASSET] = str(item["mesh_asset"])
    obj[PROP_MATERIAL_SIDECAR] = sidecar
    record = {
        "entity_name": str(item.get("object") or ""),
        "mesh_asset": str(item["mesh_asset"]),
        "material_sidecar": sidecar,
        "palette_id": palette_id,
    }
    if source_name:
        record["source_object_name"] = source_name  # as the exporter writes it
    obj[PROP_INSTANCE_JSON] = json.dumps(record, sort_keys=True)


def link_item(
    root: bpy.types.Object, entity_root: bpy.types.Object, item: dict
) -> tuple[bpy.types.Object, list[bpy.types.Object]]:
    """Put the objects of one item into the scene below a new anchor on `entity_root`; return the anchor and its meshes."""
    objects = _link_asset_objects(_export_root(root) / str(item["mesh_asset"]))
    anchor = bpy.data.objects.new(f"{item.get('object') or 'piece'}_anchor", None)
    anchor.empty_display_type = "PLAIN_AXES"
    collections = entity_root.users_collection
    for obj in [anchor, *objects]:
        for collection in collections:
            collection.objects.link(obj)
    anchor.parent = entity_root
    for obj in objects:
        if obj.parent is None:
            obj.parent = anchor
    meshes = [o for o in objects if o.type == "MESH"]
    for obj in meshes:
        limit_template_decal_offset(obj)  # as the ship importer does (WOR-2310)
    for obj in [anchor, *meshes]:
        _stamp(obj, root, item, objects.get(obj))
    return anchor, meshes


def _add_garment(
    root: bpy.types.Object, entity_root: bpy.types.Object, armature: bpy.types.Object, item: dict
) -> list[bpy.types.Object]:
    """Put one garment into the scene, bound to the armature; return its mesh objects."""
    _, meshes = link_item(root, entity_root, item)
    for obj in meshes:
        modifier = obj.modifiers.new(ARMATURE_MODIFIER, "ARMATURE")
        modifier.object = armature
        obj.modifiers.move(len(obj.modifiers) - 1, 0)
    return meshes


# --- zones and covered objects --------------------------------------------


def _zone_group(obj: bpy.types.Object, values: list[int]) -> bpy.types.NodeTree:
    """A node group that deletes the faces whose zone is one of `values`."""
    name = f"{ZONE_MODIFIER} {obj.name}"
    group = bpy.data.node_groups.get(name)
    if group is None or group.library is not None:
        group = bpy.data.node_groups.new(name, "GeometryNodeTree")
        group.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
        group.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    nodes, links = group.nodes, group.links
    nodes.clear()
    group_in = nodes.new("NodeGroupInput")
    group_out = nodes.new("NodeGroupOutput")
    zone = nodes.new("GeometryNodeInputNamedAttribute")
    zone.data_type = "INT"
    zone.inputs["Name"].default_value = ZONE_ATTRIBUTE
    delete = nodes.new("GeometryNodeDeleteGeometry")
    delete.domain = "FACE"
    selection = None
    for value in values:
        equal = nodes.new("FunctionNodeCompare")
        equal.data_type = "INT"
        equal.operation = "EQUAL"
        links.new(zone.outputs["Attribute"], equal.inputs["A"])  # by name: `inputs[0]` is the float socket up to 5.1
        equal.inputs["B"].default_value = value
        if selection is None:
            selection = equal.outputs["Result"]
            continue
        either = nodes.new("FunctionNodeBooleanMath")
        either.operation = "OR"
        links.new(selection, either.inputs[0])
        links.new(equal.outputs["Result"], either.inputs[1])
        selection = either.outputs["Boolean"]
    links.new(group_in.outputs[0], delete.inputs["Geometry"])
    if selection is not None:
        links.new(selection, delete.inputs["Selection"])
    links.new(delete.outputs["Geometry"], group_out.inputs[0])
    return group


def _set_zones(obj: bpy.types.Object, zones: list[int]) -> None:
    modifier = obj.modifiers.get(ZONE_MODIFIER)
    if not zones or ZONE_ATTRIBUTE not in obj.data.attributes:
        if modifier is not None:
            group = modifier.node_group
            obj.modifiers.remove(modifier)
            if group is not None and group.users == 0:
                bpy.data.node_groups.remove(group)
        return
    if modifier is None:
        modifier = obj.modifiers.new(ZONE_MODIFIER, "NODES")
        # Before the Armature modifier: the deleted faces need not be deformed.
        obj.modifiers.move(len(obj.modifiers) - 1, 0)
    modifier.node_group = _zone_group(obj, armour.zone_values(zones))


def _set_hidden(obj: bpy.types.Object, hidden: bool) -> None:
    if hidden:
        if obj.hide_get() and obj.hide_render:
            return
        obj[PROP_HIDDEN_BY_OUTFIT] = True
    elif not obj.get(PROP_HIDDEN_BY_OUTFIT):
        return
    else:
        del obj[PROP_HIDDEN_BY_OUTFIT]
    obj.hide_set(hidden)
    obj.hide_render = hidden


def set_visibility(root: bpy.types.Object, outfit: dict, scene: dict) -> None:
    """Hide what `outfit` covers and what the face choices of `root` hide; show the rest
    that this module hid before (the one path of both, WOR-1671)."""
    block = choices.parse_choices(scene)
    chosen = choices.chosen_options(block, root.get(PROP_CHOICES))
    covered = set(outfit.get("covered_objects") or [])
    hidden = armour.covered_assets(outfit, scene) | armour.assets_of(
        choices.hidden_names(block, chosen, covered), outfit, scene)
    for asset, anchor in _anchors(root).items():
        for obj in _tree(anchor):
            _set_hidden(obj, asset in hidden)


def worn_outfit(root: bpy.types.Object) -> dict:
    """The outfit block the character of `root` wears."""
    return _previous_outfit(root, _scene_json(root))


def refresh_visibility(root: bpy.types.Object) -> None:
    """Hide again with the outfit the character wears (after a face choice)."""
    scene = _scene_json(root)
    set_visibility(root, _previous_outfit(root, scene), scene)


# --- the outfit ----------------------------------------------------------


def apply_outfit(context: bpy.types.Context, root: bpy.types.Object, outfit: dict | None) -> list[str]:
    """Put `outfit` (`None`: the one it wears) on the character of `root`; return the mesh assets it added."""
    scene = _scene_json(root)
    previous = _previous_outfit(root, scene)
    outfit = outfit or previous
    if not armour.items(outfit):
        return []  # a package with no outfit block (made before step C1)
    armature = picture.armature_of(root)
    if armature is None:
        raise OutfitError("The character has no armature.")
    anchors = _anchors(root)
    body = (outfit.get("body") or {}).get("mesh_asset")
    if body not in anchors:
        raise OutfitError("The character in the scene has no body object.")
    entity_root = anchors[body].parent
    present = {asset: str(a.get(PROP_MATERIAL_SIDECAR) or "") for asset, a in anchors.items()}
    change = armour.plan_change(previous, outfit, present)
    new_items = armour.garments(outfit)
    try:
        finished = finished_items.plan(root, _export_root(root), previous, outfit)  # before the first change
    except finished_items.ItemFileError as exc:
        raise OutfitError(str(exc)) from exc

    for asset in change.remove:
        _remove(anchors.pop(asset))
    _add_bones(context, armature, outfit.get("bones") or [])
    refresh: list[bpy.types.Object] = []
    for asset in change.add:
        refresh += _add_garment(root, entity_root, armature, new_items[asset])
    try:
        refresh += gear_scene.apply_rigid(root, entity_root, armature, previous, outfit)
    except ValueError as exc:
        raise OutfitError(str(exc)) from exc
    anchors = _anchors(root)
    for asset in change.restyle:
        for obj in [anchors[asset], *_meshes(anchors[asset])]:
            _stamp(obj, root, new_items[asset])
        refresh += _meshes(anchors[asset])

    for asset, item in new_items.items():
        for obj in _meshes(anchors[asset]):
            _set_zones(obj, list(item.get("covered_zones") or []))
    set_visibility(root, outfit, scene)

    if finished is not None:
        try:
            finished_items.apply(context, root, finished, refresh)
        except finished_items.ItemFileError as exc:
            raise OutfitError(str(exc)) from exc
    elif refresh:
        from ..runtime.package_ops import refresh_materials_for_package_root

        refresh_materials_for_package_root(context, root, target_objects=refresh)
    root[PROP_OUTFIT] = json.dumps(outfit, sort_keys=True)
    if any(v != 1.0 for v in body_shape_scene.values(root).values()):
        body_shape_scene.apply(root)  # a new piece's bones get the body scales too
    return change.add


# --- slot anchors ----------------------------------------------------------


def _main_bone(meshes: list[bpy.types.Object], bones) -> str:
    """The bone with the largest skin weight summed over the vertices of `meshes`."""
    totals: dict[str, float] = {}
    for obj in meshes:
        names = {g.index: g.name for g in obj.vertex_groups if g.name in bones}
        for vertex in obj.data.vertices:
            for weight in vertex.groups:
                name = names.get(weight.group)
                if name is not None:
                    totals[name] = totals.get(name, 0.0) + weight.weight
    return max(totals, key=lambda n: (totals[n], n)) if totals else ""


def slot_anchors(root: bpy.types.Object, outfit: dict | None) -> dict[str, str]:
    """Port key (`armour.SEP`-joined port path) to the anchor bone of the piece worn there."""
    armature = picture.armature_of(root)
    if armature is None or not outfit:
        return {}
    bones = armature.data.bones
    anchors = _anchors(root)
    found: dict[str, str] = {}
    for item in outfit.get("rigid") or []:
        if item.get("port_path") and item.get("bone") in bones:
            found[armour.SEP.join(item["port_path"])] = str(item["bone"])
    for item in outfit.get("pieces") or []:
        anchor = anchors.get(str(item.get("mesh_asset")))
        if item.get("port_path") and anchor is not None:
            bone = _main_bone(_meshes(anchor), bones)
            if bone:
                found[armour.SEP.join(item["port_path"])] = bone
    return found
