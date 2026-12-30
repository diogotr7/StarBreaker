"""Blender side of ``ready_file_check.py``: write the material state of one .blend as JSON.

    blender -b --factory-startup --disable-autoexec --python-exit-code 1 \
        --python ready_file_snapshot.py -- <file.blend> <out.json>

The StarBreaker add-on is not registered: the snapshot holds what is saved in the file and
never what the add-on would build. Shared data (materials, node trees, nodes, images,
meshes, lamps) goes once into ``table`` under a content digest, and every user holds the
reference ``@<kind>:<digest>``. Two files are the same when their references are; the
compare side opens the table only where they differ.

Left out on purpose: node positions, sizes, colours and selection (editor layout), and the
values in ``PER_RUN_PROPS``, hashes of a palette scope. The add-on draws a scope at random on
every run and puts it in names too: there it reads as the id of its palette. Animation curves
are not read either, only drivers.

The number of copies is NOT compared: 100 equal copies of one material (or node tree, mesh, image)
read the same as one shared block. The picture is the same, but the file is bigger and opens
slower, so measure open time and block counts apart from this check.
"""

from __future__ import annotations

from collections import Counter
import functools
import gc
import hashlib
import json
import os
import re
import struct
import sys

import bpy
import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # Blender does not add it
import ready_file_mesh  # noqa: E402

PALETTE_SCOPE = "starbreaker_palette_scope"
PALETTE_SCOPE_MAP = "starbreaker_palette_scope_map"
PER_RUN_PROPS = {
    "starbreaker_material_identity",
    "starbreaker_decal_host_material_key",
    "starbreaker_decal_host_base_key",
}
NODE_LAYOUT = frozenset({
    "name", "inputs", "outputs", "internal_links", "parent", "location", "location_absolute",
    "width", "width_hidden", "height", "dimensions", "color", "color_tag", "use_custom_color",
    "select", "show_options", "show_preview", "show_texture", "hide", "warning_propagation",
})
# Lists of what is NOT read, so that a setting nobody thought of is compared.
BLOCK_STATE = frozenset({
    "name", "tag", "use_fake_user", "use_extra_user", "is_runtime_data", "asset_data",
})
OBJECT_ELSEWHERE = BLOCK_STATE | {
    # The two matrices and the parent row hold these.
    "location", "rotation_quaternion", "rotation_axis_angle", "rotation_euler", "scale",
    "delta_location", "delta_rotation_euler", "delta_rotation_quaternion", "delta_scale",
    "dimensions", "matrix_world", "matrix_local", "matrix_basis", "matrix_parent_inverse",
    "parent_type", "parent_bone",
    # What is active in the editor.
    "active_material_index", "active_shape_key_index", "active_selection_set",
}
MATERIAL_EDITOR = BLOCK_STATE | {
    "preview_render_type", "use_preview_world", "paint_active_slot", "paint_clone_slot",
}
CURVE_EDITOR = frozenset({
    "data_path", "array_index", "driver", "keyframe_points", "group", "color_mode", "color",
    "select", "lock", "hide", "is_valid",
})
LIGHT_ELSEWHERE = frozenset({
    "name", "name_full", "animation_data", "preview", "asset_data", "library", "library_weak_reference",
    "override_library", "original", "users", "tag", "session_uid", "use_fake_user",
})
COLLECTION_EDITOR = BLOCK_STATE | {"color_tag", "active_exporter_index"}
MODIFIER_STATE = frozenset({
    "execution_time", "persistent_uid", "is_active", "show_expanded", "bakes", "panels", "node_warnings",
})
INTERFACE_LAYOUT = frozenset({"parent", "interface_items", "index", "position", "default_closed"})
DRIVER_ELSEWHERE = frozenset({"variables", "is_valid"})
TARGET_ELSEWHERE = frozenset({"id"})
FILE_SOURCES = {"FILE", "MOVIE", "SEQUENCE", "TILED"}
MAX_DEPTH = 6


def stable_name(name: str) -> str:
    """The name without the parts that change between runs (``.001``, ``#hash``, ``_hash``)."""
    return re.sub(r"(_[0-9a-f]{8})?(\.\d{3,})?$", "", re.sub(r"#[0-9a-f]{8}", "", name))


def stable_value(value):
    """A custom property value with per-run name parts removed, JSON text opened."""
    if isinstance(value, str):
        if value[:1] in "{[":
            try:
                return {"json": stable_value(json.loads(value))}
            except ValueError:
                pass
        return re.sub(r"#[0-9a-f]{8}", "", value)
    if isinstance(value, dict):
        # Pairs, not a dict: two keys can be equal once their hash is gone.
        return sorted(([stable_value(str(k)), stable_value(v)] for k, v in value.items()), key=json.dumps)
    if isinstance(value, (list, tuple)):
        return [stable_value(item) for item in value]
    return value


def palette_scopes(objects) -> dict[str, str]:
    """Each random palette scope in the file -> a name for it that is the same in every run."""
    scopes = {}
    for obj in objects:
        if obj.get(PALETTE_SCOPE):
            scopes[obj[PALETTE_SCOPE]] = "<package palette>"
        for palette, scope in json.loads(obj.get(PALETTE_SCOPE_MAP) or "{}").items():
            scopes[scope] = f"<palette {palette}>"
    return scopes


class ScopeNames:
    """Replaces every palette scope in a text, keys too, by its name."""

    def __init__(self, scopes: dict[str, str]) -> None:
        self.scopes = scopes
        self.pattern = re.compile("|".join(map(re.escape, scopes)), re.IGNORECASE) if scopes else None
        # JSON writes such a scope as it is, so a search in the JSON text finds it.
        self.plain = all(re.fullmatch(r"[0-9a-z_-]+", scope) for scope in scopes)
        self.text = functools.lru_cache(maxsize=None)(self._text)

    def _text(self, value: str) -> str:
        return self.pattern.sub(lambda match: self.scopes[match.group().lower()], value)

    def in_json(self, text: str) -> bool:
        """False only when no scope is in this JSON text."""
        if not self.plain:
            return True
        text = text.lower()
        return any(scope in text for scope in self.scopes)

    def replace(self, value):
        if self.pattern is None:
            return value
        if isinstance(value, str):
            return self.text(value)
        if isinstance(value, dict):
            out = {self.replace(key): self.replace(item) for key, item in value.items()}
            if len(out) != len(value):
                raise ValueError(f"two names became one without their palette scope: {sorted(value)}")
            return out
        if isinstance(value, (list, tuple)):
            return [self.replace(item) for item in value]
        return value


def missing_library(block) -> bool:
    return bool(getattr(block, "is_missing", False))


class Snapshot:
    def __init__(self) -> None:
        self.table: dict[str, object] = {}
        self.refs: dict[int, str] = {}  # block pointer -> reference
        self.vertex_groups: dict[int, dict] = {}  # mesh pointer -> its groups
        self.reached: set[int] = set()
        self.problems: list[str] = []
        self.features: Counter = Counter()
        self.scopes = ScopeNames(palette_scopes(bpy.data.objects))
        self.names: dict[tuple, tuple] = {}  # RNA type and what to skip -> what to read

    # -- plain values --------------------------------------------------------------

    def intern(self, kind: str, content) -> str:
        text = json.dumps(content, sort_keys=True)
        if self.scopes.in_json(text):
            content = self.scopes.replace(content)
            text = json.dumps(content, sort_keys=True)
        ref = f"@{kind}:{hashlib.sha256(text.encode()).hexdigest()[:24]}"
        self.table.setdefault(ref, content)
        return ref

    def block(self, block):
        """A reference to the content of a block, or its type and name."""
        if block is None:
            return None
        builder = {
            "Material": self._material, "Image": self._image, "World": self._world,
            "Mesh": self._mesh,
        }.get(block.bl_rna.identifier)
        if isinstance(block, bpy.types.NodeTree):
            builder = self._tree
        elif isinstance(block, bpy.types.Light):
            builder = self._light
        if builder is None:
            exact = isinstance(block, (bpy.types.Object, bpy.types.Collection))
            return [block.bl_rna.identifier, block.name if exact else stable_name(block.name)]
        key = block.as_pointer()
        if key not in self.refs:
            self.reached.add(key)
            if missing_library(block):
                self.problems.append(f"{block.bl_rna.identifier} {block.name!r}: its library file is missing")
            self.refs[key] = self.intern(block.bl_rna.identifier, builder(block))
        return self.refs[key]

    def value(self, value, depth: int = 0):
        if value is None or isinstance(value, (bool, int, float, str)):
            return value
        if isinstance(value, bpy.types.Text) and value.keys():  # a list of materials: as the group of an older file (WOR-4551)
            return {k: self.value(v, depth + 1) for k, v in value.items()}
        if isinstance(value, bpy.types.ID):
            return self.block(value)
        if isinstance(value, bpy.types.Node):
            return ["node", value.name]
        if isinstance(value, (set, frozenset)):
            return sorted(value)
        if isinstance(value, bpy.types.bpy_struct):
            return self.settings(value, depth=depth + 1) if depth < MAX_DEPTH else None
        if hasattr(value, "to_dict"):
            return {k: self.value(v, depth + 1) for k, v in value.items()}
        if hasattr(value, "to_list"):  # an array in a custom property has no __iter__
            return value.to_list()
        if hasattr(value, "__iter__"):
            return [self.value(item, depth + 1) for item in value]
        return str(value)

    def _names(self, struct_, skip: frozenset, nested: bool) -> tuple:
        """The settings to read of a struct, each with True when its value is a plain one."""
        rna = struct_.bl_rna
        key = (rna.as_pointer(), skip, nested)
        names = self.names.get(key)
        if names is None:
            names = tuple(
                (prop.identifier, prop.type not in {"POINTER", "COLLECTION"}
                 and not getattr(prop, "is_array", False) and not getattr(prop, "is_enum_flag", False))
                for prop in rna.properties
                if prop.identifier not in skip and prop.identifier not in {"rna_type", "id_data"}
                and not prop.identifier.startswith("bl_")
                and (prop.type in {"POINTER", "COLLECTION"} if prop.is_readonly else True)
                and (nested or prop.type not in {"POINTER", "COLLECTION"})
            )
            # Only a type of Blender itself: one that is made for a node group can go, and its address be used again.
            known = getattr(bpy.types, rna.identifier, None)
            if known is not None and known.bl_rna.as_pointer() == key[0]:
                self.names[key] = names
        return names

    def settings(self, struct_, skip=frozenset(), depth: int = 0, nested: bool = True) -> dict:
        """Every setting of an RNA struct. Read-only plain values are derived, so left out."""
        out = {}
        for name, is_plain in self._names(struct_, skip, nested):
            value = getattr(struct_, name, None)
            out[name] = value if is_plain else self.value(value, depth)
        return out

    def plain(self, struct_, skip) -> dict:
        """The settings that are values, not pointers or lists of other structs."""
        return self.settings(struct_, skip, nested=False)

    def custom(self, block) -> dict:
        """Custom properties, and the registered ones (saved apart from them in Blender 5)."""
        out = {}
        system = getattr(block, "bl_system_properties_get", lambda: None)()
        for label, group in (("", block), ("registered:", system)):
            for key in group.keys() if group is not None else ():
                if key == "cycles" or key == "_RNA_UI":
                    continue
                out[label + key] = "<per run>" if key in PER_RUN_PROPS else stable_value(self.value(group[key]))
        return out

    # -- shared blocks -------------------------------------------------------------

    def _image(self, image) -> dict:
        content = {
            "name": stable_name(image.name), "source": image.source, "type": image.type,
            "colour_space": image.colorspace_settings.name, "alpha_mode": image.alpha_mode,
            "custom": self.custom(image),
        }
        if image.packed_file is not None:
            content["packed"] = hashlib.sha256(image.packed_file.data).hexdigest()
        elif image.source in FILE_SOURCES:
            path = os.path.normpath(bpy.path.abspath(image.filepath, library=image.library))
            tiles = [str(tile.number) for tile in image.tiles] if image.source == "TILED" else [""]
            files = [path.replace("<UDIM>", tile) for tile in tiles]
            content["files"] = [{"path": f, "bytes": os.path.getsize(f) if os.path.isfile(f) else None} for f in files]
            for f in files:
                if not os.path.isfile(f):
                    self.problems.append(f"Image {image.name!r}: file is missing: {f}")
        else:
            content["generated"] = [image.generated_type, list(image.generated_color), image.is_float]
        content["size"] = self._image_size(image, content)
        if content["size"] == [0, 0] and image.source in FILE_SOURCES:
            self.problems.append(f"Image {image.name!r}: Blender cannot read it (size 0 x 0)")
        return content

    @staticmethod
    def _image_size(image, content) -> list[int]:
        files = content.get("files")
        if files and files[0]["bytes"]:
            # The PNG header gives the size without a decode of the pixels.
            with open(files[0]["path"], "rb") as handle:
                head = handle.read(24)
            if len(head) == 24 and head[:8] == b"\x89PNG\r\n\x1a\n":
                return list(struct.unpack(">II", head[16:24]))
        size = list(image.size)
        if image.source in FILE_SOURCES:
            image.buffers_free()
        return size

    def _socket(self, socket) -> list:
        default = self.value(socket.default_value) if hasattr(socket, "default_value") else None
        return [socket.name, socket.bl_idname, socket.enabled, socket.hide_value, default]

    def _node(self, node) -> str:
        return self.intern("Node", {
            "type": node.bl_idname,
            "settings": self.settings(node, NODE_LAYOUT),
            "inputs": {s.identifier: self._socket(s) for s in node.inputs},
            "outputs": {s.identifier: self._socket(s) for s in node.outputs},
            "custom": self.custom(node),
        })

    def _tree(self, tree) -> dict:
        links: dict[str, list] = {}
        for link in tree.links:
            key = f"{link.to_node.name} [{link.to_socket.identifier}]"
            links.setdefault(key, []).append((
                link.multi_input_sort_id,
                f"{link.from_node.name} [{link.from_socket.identifier}]" + (" (muted)" if link.is_muted else ""),
            ))
        interface = [
            self.settings(item, INTERFACE_LAYOUT)
            | {"kind": item.item_type, "identifier": getattr(item, "identifier", None)}
            for item in tree.interface.items_tree
        ]
        return {
            "name": stable_name(tree.name), "type": tree.bl_idname,
            "nodes": {node.name: self._node(node) for node in tree.nodes},
            "links": {key: [source for _, source in sorted(sources)] for key, sources in links.items()},
            "interface": interface, "drivers": self._drivers(tree), "custom": self.custom(tree),
        }

    def _material(self, material) -> dict:
        tree = material.node_tree
        if material.surface_render_method == "BLENDED":
            self.features["transparent"] += 1
        if any(key.startswith("starbreaker_pom_") for key in material.keys()) or material.get("starbreaker_has_pom"):
            self.features["pom"] += 1
        self.features["raised_sheets"] += material.get("starbreaker_raised_sheet_source") is not None
        return {
            "name": stable_name(material.name),
            "library": stable_name(os.path.basename(material.library.filepath)) if material.library else None,
            "settings": self.plain(material, MATERIAL_EDITOR),
            "cycles": self.settings(material.cycles) if hasattr(material, "cycles") else None,
            "tree": self.block(tree), "drivers": self._drivers(material), "custom": self.custom(material),
        }

    def _world(self, world) -> dict:
        return {
            "name": stable_name(world.name), "tree": self.block(world.node_tree),
            "settings": self.plain(world, BLOCK_STATE), "custom": self.custom(world),
            "drivers": self._drivers(world),
            "cycles": self.settings(world.cycles) if hasattr(world, "cycles") else None,
            "ray_visibility": self.settings(world.cycles_visibility) if hasattr(world, "cycles_visibility") else None,
        }

    def _light(self, light) -> dict:
        return {"settings": self.settings(light, LIGHT_ELSEWHERE), "drivers": self._drivers(light), "custom": self.custom(light)}

    def _mesh(self, mesh) -> dict:
        if mesh.get("starbreaker_decal_host_slots") is not None:
            self.features["pom_host_slots"] += 1
        return {
            "name": stable_name(mesh.name), "shape": ready_file_mesh.geometry(mesh),
            "slots": [self.block(material) for material in mesh.materials],
            "custom": self.custom(mesh),
        }

    # -- objects and scene ---------------------------------------------------------

    def _vertex_groups(self, obj) -> dict:
        """The groups are saved in the mesh, but only an object of it gives their names."""
        key = obj.data.as_pointer()
        if key not in self.vertex_groups:
            self.vertex_groups[key] = ready_file_mesh.vertex_groups(obj)
        return self.vertex_groups[key]

    def _drivers(self, block) -> list:
        animation = getattr(block, "animation_data", None)
        rows = [
            {
                "path": curve.data_path, "index": curve.array_index,
                # The curve maps the driver's result to the value.
                "curve": self.settings(curve, CURVE_EDITOR),
                "keys": [[list(key.co), key.interpolation] for key in curve.keyframe_points],
                # ``is_valid`` is the result of the last evaluation.
                "driver": self.settings(curve.driver, DRIVER_ELSEWHERE),
                "variables": [
                    {"name": v.name, "type": v.type, "targets": [self._driver_target(t) for t in v.targets]}
                    for v in curve.driver.variables
                ],
            }
            for curve in (animation.drivers if animation else ())
        ]
        return sorted(rows, key=lambda row: (row["path"], row["index"]))

    def _driver_target(self, target) -> dict:
        # The type and name of its block, not the content: that can hold this very driver.
        name = target.id and target.id.name
        if name and not isinstance(target.id, (bpy.types.Object, bpy.types.Collection)):
            name = stable_name(name)
        return self.settings(target, TARGET_ELSEWHERE) | {"id": name}

    def _linking(self, obj) -> dict:
        out = {}
        for role in ("receiver", "blocker"):
            collection = getattr(obj.light_linking, f"{role}_collection")
            if collection is not None:
                members = [
                    [item.name, state.light_linking.link_state]
                    for item, state in zip(collection.objects, collection.collection_objects)
                ]
                children = [
                    [item.name, state.light_linking.link_state]
                    for item, state in zip(collection.children, collection.collection_children)
                ]
                out[role] = self.intern("Collection", {
                    "name": stable_name(collection.name), "objects": sorted(members),
                    "children": sorted(children), "custom": self.custom(collection)})
        return out

    @staticmethod
    def _sets_materials(tree, seen) -> bool:
        if tree is None or tree.as_pointer() in seen:
            return False
        seen.add(tree.as_pointer())
        return any(
            node.bl_idname == "GeometryNodeSetMaterial"
            or Snapshot._sets_materials(getattr(node, "node_tree", None), seen)
            for node in tree.nodes
        )

    def _evaluated_slots(self, obj) -> dict | None:
        """Slots and faces per slot after the modifiers, where a modifier sets materials."""
        trees = [m.node_group for m in obj.modifiers if m.type == "NODES" and m.show_render]
        if not any(self._sets_materials(tree, set()) for tree in trees):
            return None
        evaluated = obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
        mesh = evaluated.to_mesh()
        index = np.zeros(len(mesh.polygons), dtype=np.int32)
        mesh.polygons.foreach_get("material_index", index)
        out = {
            "slots": [stable_name(m.name) if m else None for m in mesh.materials],
            "faces_per_slot": {str(k): int(v) for k, v in zip(*np.unique(index, return_counts=True))},
        }
        evaluated.to_mesh_clear()
        return out

    def _object(self, obj, collections) -> dict:
        sidecar = obj.get("starbreaker_material_sidecar") is not None and obj.library is None
        slots = []
        for number, slot in enumerate(obj.material_slots):
            material = slot.material
            slots.append({"link": slot.link, "material": self.block(material)})
            if material is None:
                continue
            tree = material.node_tree
            if tree is None or not len(tree.nodes) or material.library is not None:
                if sidecar:
                    self.features["unbuilt_slots"] += 1
                continue
            self.features["built_slots"] += 1
            output = tree.get_output_node("CYCLES")
            if output is None or not any(socket.is_linked for socket in output.inputs):
                self.problems.append(f"Object {obj.name!r} slot {number}: material {material.name!r} has no linked output")
        self._count_features(obj)
        mesh_like = obj.type in {"MESH", "LIGHT"}
        return {
            "type": obj.type, "data": self.block(obj.data) if mesh_like else obj.data and stable_name(obj.data.name),
            "parent": [obj.parent.name, obj.parent_type, obj.parent_bone] if obj.parent else None,
            "matrix_basis": [list(row) for row in obj.matrix_basis],
            "matrix_parent_inverse": [list(row) for row in obj.matrix_parent_inverse],
            "instance_collection": obj.instance_collection and obj.instance_collection.name,
            "collections": sorted(collections), "slots": slots,
            "settings": self.plain(obj, OBJECT_ELSEWHERE),
            "cycles": self.settings(obj.cycles) if hasattr(obj, "cycles") else None,
            "hidden_in": sorted(f"{scene.name}/{layer.name}" for scene in bpy.data.scenes
                                for layer in scene.view_layers if obj.hide_get(view_layer=layer)),
            "light_linking": self._linking(obj),
            "modifiers": [self._modifier(modifier) for modifier in obj.modifiers],
            "vertex_groups": self._vertex_groups(obj) if obj.type == "MESH" else None,
            "evaluated_slots": self._evaluated_slots(obj) if obj.type == "MESH" else None,
            "drivers": self._drivers(obj), "custom": self.custom(obj),
        }

    def _modifier(self, modifier) -> dict:
        out = self.settings(modifier, MODIFIER_STATE) | {"type": modifier.type}
        # Blender 5.3 has the node group inputs in ``properties``, a setting like any other. Older
        # versions keep them as custom properties, which no other modifier type can have.
        if modifier.type == "NODES" and not hasattr(modifier, "properties"):
            out["inputs"] = self.custom(modifier)
        return out

    def _count_features(self, obj) -> None:
        for prop, feature in (
            ("starbreaker_fog_volume_id", "fog"), ("starbreaker_holo_volume_id", "holo"),
            ("starbreaker_env_probe_id", "probes"), ("starbreaker_skin_medium_host", "skin"),
            ("starbreaker_instance_glow_rgb", "instance_glow"),
            ("starbreaker_engine_glow_control", "engine_glow"),
            ("starbreaker_shared_glow_control", "shared_glow"),
        ):
            self.features[feature] += prop in obj
        self.features["projected_decals"] += obj.type == "MESH" and "starbreaker_decal_projector" in obj
        self.features["lamps"] += obj.type == "LIGHT"
        self.features["linked_lamps"] += bool(
            obj.light_linking.receiver_collection or obj.light_linking.blocker_collection)

    def _collection(self, collection) -> dict:
        return {
            "settings": self.plain(collection, COLLECTION_EDITOR),
            "children": sorted(child.name for child in collection.children),
            "custom": self.custom(collection),
        }

    def _layer(self, layer) -> dict:
        """The view layer's own switches (exclude, hide, holdout, indirect only) per collection."""
        return self.plain(layer, frozenset()) | {
            "children": {child.collection.name: self._layer(child) for child in layer.children}}

    def take(self) -> dict:
        members: dict[int, list[str]] = {}
        for collection in bpy.data.collections:
            for obj in collection.objects:
                members.setdefault(obj.as_pointer(), []).append(collection.name)
        objects = {}
        for obj in bpy.data.objects:
            library = f" ({os.path.basename(obj.library.filepath)})" if obj.library else ""
            objects[obj.name + library] = self._object(obj, members.get(obj.as_pointer(), ()))
        collections = {}
        for collection in bpy.data.collections:
            library = f" ({os.path.basename(collection.library.filepath)})" if collection.library else ""
            collections[collection.name + library] = self._collection(collection)
        scenes = {
            scene.name: {
                "world": self.block(scene.world), "custom": self.custom(scene),
                "cycles": self.settings(scene.cycles), "engine": scene.render.engine,
                "view": self.plain(scene.view_settings, frozenset()), "drivers": self._drivers(scene),
                "collection": self._collection(scene.collection),
                "layers": {layer.name: self._layer(layer.layer_collection) for layer in scene.view_layers},
                "layer_cycles": {layer.name: self.settings(layer.cycles) for layer in scene.view_layers},
                "frame_rate": {"fps": scene.render.fps, "fps_base": scene.render.fps_base},
            }
            for scene in bpy.data.scenes if scene.library is None
        }
        skybox = any(scene.world and "starbreaker_skybox_environment" in scene.world for scene in bpy.data.scenes)
        # A lamp or probe in a room has "<interior>/<room>"; one in no room has "outside" (Game match only).
        rooms = {str(obj.get("starbreaker_area_light_room", "")) for obj in bpy.data.objects}
        self.features["rooms"] += sum("/" in room for room in rooms)
        self.features["skybox"] += skybox
        self.features["no_skybox"] += not skybox
        for library in bpy.data.libraries:
            path = bpy.path.abspath(library.filepath)
            if not os.path.isfile(path):
                self.problems.append(f"Library file is missing: {path}")
        # What the cleanup pass should have removed: local blocks that nothing above uses.
        unused = {
            kind: dict(sorted(Counter(
                stable_name(block.name) for block in getattr(bpy.data, kind)
                if block.library is None and block.as_pointer() not in self.reached
                and not (kind == "images" and block.source == "VIEWER")
            ).items()))
            for kind in ("materials", "node_groups", "images", "worlds")
        }
        unused["actions"] = dict(sorted(Counter(a.name for a in bpy.data.actions if a.users == a.use_fake_user).items()))
        return {
            "blend": bpy.data.filepath, "blender": bpy.app.version_string,
            "saved_by": ".".join(map(str, bpy.data.version)),
            "content": self.scopes.replace({"objects": objects, "collections": collections, "scenes": scenes,
                                            "unused": unused}),
            "table": self.table, "problems": sorted(set(self.problems)), "features": dict(self.features),
            "libraries": sorted({os.path.normpath(bpy.path.abspath(library.filepath, library=library.parent))
                                 for library in bpy.data.libraries}),
        }


if __name__ == "__main__":
    source, target = sys.argv[sys.argv.index("--") + 1:]
    # The operator, not a command line file: it raises when the file cannot be opened.
    bpy.ops.wm.open_mainfile(filepath=os.path.abspath(source), load_ui=False)
    gc.disable()  # millions of small values and no cycles worth a search
    snapshot = Snapshot().take()
    with open(target, "w", encoding="utf-8") as handle:
        handle.write(json.dumps(snapshot))  # json.dump writes piece by piece: 3 times slower
