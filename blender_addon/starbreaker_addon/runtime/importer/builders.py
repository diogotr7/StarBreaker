"""Material-builder mixin for :class:`PackageImporter`.

Shared lifecycle and identity are in ``material_build.py``. Contains the hand-made
builder ``_build_principled_material``: only the families excluded from the shader
retirement reach it (``missing_data.EXCLUDED_FAMILIES``), but for the glow surfaces
(``glow_surfaces.py``).
The rest of the mixin is the unreachable-node sweep, and the relief decals: a slot that
the exporter split per host draws a clone of its host's material with the relief in it (``_bind_split_pom_decal_slots``,
WOR-2511; ``relief_pom_host_binding.py``, WOR-1388). Any other decal keeps its material.
It depends on the group mixin (:class:`GroupsMixin`) for the shared
``_ensure_runtime_*_group`` node trees.
"""

from __future__ import annotations

import json
import uuid
from collections.abc import Collection
from typing import Any

import bpy
from .strict_materials import legacy_builder
from .material_build import MaterialBuildMixin
from .emission_gate import emission_gate
from .game_normal import game_normal_color

from ..material_handoff import is_finished_material
from ..constants import (
    MATERIAL_BUILT_HAND_PORT,
    MATERIAL_BUILT_TRANSLATED,
    PROP_MATERIAL_SOURCE,
    PROP_ASSEMBLY_KIND,
    PROP_MATERIAL_IDENTITY,
    PROP_PACKAGE_ROOT,
    PROP_SHADER_FAMILY,
    PROP_TRANSLATED_VARIANT,
    PROP_SUBMATERIAL_JSON,
    PROP_TEMPLATE_KEY,
    PROP_HAS_POM,
)
from ..node_utils import _input_socket, _output_socket
from ..paint_table import is_table_material
from ..source_mesh import keeps_shape
from .slot_ids import DECAL_HOST_VARIANT_MARKERS, is_decal_host_variant
from .utils import _canonical_source_name
from ...manifest import PaletteRecord, SubmaterialRecord
from ...templates import (
    FORWARD_TRANSPARENT_FAMILIES,
    representative_textures,
)
from .relief_pom_host_binding import decal_host_slots, ensure_relief_pom_host_clone
from .raised_sheets import clear_raised_sheet_shadows
from .relief_pom_host_foreign import bind_relief_pom_foreign_hosts
from .relief_pom_kind import (
    illum_payload_draws_blended,
    illum_pom_payload_is_relief_only,
    mesh_decal_pom_payload_is_control_only,
)


class BuildersMixin(MaterialBuildMixin):
    def _sweep_unreachable_nodes(self, material: bpy.types.Material) -> None:
        """Remove nodes that cannot be reached by walking backwards from the
        ``ShaderNodeOutputMaterial`` output(s).

        VRAM optimization: after a material has been built, some sampler
        nodes (`ShaderNodeTexImage`) and their helpers
        (`ShaderNodeMapping`, `ShaderNodeTexCoord`, `ShaderNodeNormalMap`,
        …) may have been created by builders that then chose not to wire
        them — typically because a feature flag resolved to ``False``
        after the node was already created (or because a fallback path
        short-circuited wiring). Such nodes have no effect on the
        rendered output but still cause Cycles to load their images into
        VRAM.

        This pass performs a standard dead-code-elimination sweep: start
        from every ``ShaderNodeOutputMaterial``, walk *upstream* through
        ``node_tree.links``, mark every visited node as reachable, then
        remove every unmarked node.

        Safe for paint switching — ``rebuild_object_materials`` always
        calls ``nodes.clear()`` at the start of each builder, so no
        builder relies on finding pre-existing nodes from a prior build.
        """
        node_tree = material.node_tree
        if node_tree is None:
            return
        nodes = node_tree.nodes
        links = node_tree.links

        # Build reverse-adjacency: for each node, the set of nodes feeding it.
        incoming: dict[bpy.types.Node, set[bpy.types.Node]] = {}
        for link in links:
            incoming.setdefault(link.to_node, set()).add(link.from_node)

        reachable: set[bpy.types.Node] = set()
        stack: list[bpy.types.Node] = [n for n in nodes if n.bl_idname == "ShaderNodeOutputMaterial"]
        while stack:
            node = stack.pop()
            if node in reachable:
                continue
            reachable.add(node)
            for predecessor in incoming.get(node, ()):
                if predecessor not in reachable:
                    stack.append(predecessor)

        for node in list(nodes):
            if node in reachable:
                continue
            # Frame nodes hold no logic but parent other nodes visually;
            # preserving them would anchor removed children, so drop them too.
            nodes.remove(node)

    @legacy_builder
    # TODO(WOR-1049, Radagast): prove the retained fallback constants from
    # source or retire this route. See docs/retirement/retained-input-provenance.json.
    def _build_principled_material(
        self,
        material: bpy.types.Material,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        plan: Any,
    ) -> None:
        nodes = material.node_tree.nodes
        links = material.node_tree.links
        nodes.clear()

        output = nodes.new("ShaderNodeOutputMaterial")
        output.location = (700, 0)
        principled = self._create_surface_bsdf(nodes)
        surface_shader = principled.outputs[0]

        textures = representative_textures(submaterial)
        base_socket = self._color_source_socket(nodes, submaterial, palette, textures["base_color"], x=40, y=140)
        if base_socket is None and palette is not None and plan.uses_palette:
            primary = self._palette_color_socket(nodes, palette, "primary", x=80, y=120)
            base_socket = primary

        if base_socket is not None:
            links.new(base_socket, _input_socket(principled, "Base Color"))

        if plan.uses_alpha:
            alpha_socket = _input_socket(principled, "Alpha")
            alpha_source = self._alpha_source_socket(nodes, submaterial, textures, x=80, y=20)
            if alpha_socket is not None and alpha_source is not None:
                links.new(alpha_source, alpha_socket)

        roughness_socket = _input_socket(principled, "Roughness")
        roughness_default = 0.45
        roughness_source = self._roughness_group_source_socket(
            nodes,
            submaterial,
            textures["roughness"],
            x=80,
            y=-120,
        )
        if roughness_socket is not None:
            if roughness_source is not None:
                links.new(roughness_source, roughness_socket)
            else:
                roughness_socket.default_value = roughness_default

        normal_input = _input_socket(principled, "Normal")
        normal_node = self._image_node(nodes, textures["normal"], x=80, y=-280, is_color=False)
        bump_node = None
        if textures["height"] or plan.template_key == "parallax_pom":
            bump_node = nodes.new("ShaderNodeBump")
            bump_node.location = (240, -320)
            bump_input = _input_socket(bump_node, "Height")
            bump_input.default_value = 0.02
            height_node = self._image_node(nodes, textures["height"] or textures["mask"], x=40, y=-420, is_color=False)
            if height_node is not None:
                links.new(height_node.outputs[0], bump_input)
        if normal_node is not None:
            normal_map = nodes.new("ShaderNodeNormalMap")
            normal_map.location = (240, -220)
            normal_color = game_normal_color(nodes, links, normal_node.outputs[0], location=(180, -220))
            links.new(normal_color, _input_socket(normal_map, "Color"))
            if bump_node is not None:
                links.new(_output_socket(normal_map, "Normal"), _input_socket(bump_node, "Normal"))
            elif normal_input is not None:
                links.new(_output_socket(normal_map, "Normal"), normal_input)
        if bump_node is not None and normal_input is not None:
            links.new(_output_socket(bump_node, "Normal"), normal_input)

        if plan.uses_emission:
            emission_color = _input_socket(principled, "Emission Color", "Emission")
            emissive = None
            if base_socket is not None:
                emissive = base_socket
            elif palette is not None and plan.uses_palette:
                emissive = self._palette_color_socket(nodes, palette, "primary", x=80, y=300)
            if emission_color is not None and emissive is not None:
                # In Game match the glow is seen by camera rays and their first reflection only: it casts no light (WOR-1973, WOR-2041).
                gated = nodes.new("ShaderNodeVectorMath")
                gated.operation, gated.label = "SCALE", "Emission Gated"
                links.new(emissive, gated.inputs[0])
                links.new(emission_gate(nodes, links), gated.inputs[3])
                links.new(gated.outputs[0], emission_color)
            emission_strength = _input_socket(principled, "Emission Strength")
            if emission_strength is not None:
                emission_strength.default_value = 2.0

        self._wire_surface_shader_to_output(nodes, links, surface_shader, output, plan, submaterial)

        self._configure_material(material, blend_method=plan.blend_method, shadow_method=plan.shadow_method)

    _DECAL_HOST_VARIANT_MARKERS = DECAL_HOST_VARIANT_MARKERS

    @classmethod
    def _decal_host_variant_base_name(cls, material: bpy.types.Material) -> str:
        base_name = material.name
        for marker in cls._DECAL_HOST_VARIANT_MARKERS:
            index = base_name.find(marker)
            if index >= 0:
                return base_name[:index]
        return base_name

    @classmethod
    def _decal_host_variant_base_material(cls, material: bpy.types.Material) -> bpy.types.Material:
        base_name = cls._decal_host_variant_base_name(material)
        if base_name == material.name:
            return material
        materials = getattr(getattr(bpy, "data", None), "materials", None)
        if materials is None or not hasattr(materials, "get"):
            return material
        base_material = materials.get(base_name)
        if base_material is not None and getattr(base_material, "node_tree", None) is not None:
            return base_material
        return material

    @staticmethod
    def _id_pointer(data_block: object | None) -> int:
        if data_block is None:
            return 0
        as_pointer = getattr(data_block, "as_pointer", None)
        if callable(as_pointer):
            return int(as_pointer())
        return id(data_block)

    @staticmethod
    def _mesh_decal_pom_is_control_only(material: bpy.types.Material) -> bool:
        """Return whether a POM MeshDecal only carries control maps.

        Star Engine can apply MeshDecal POM height/normal into the host
        surface without authoring an additional decal colour. Those control
        layers carry POM plus diffuse/normal/height slots, but lack the
        structural decal/stencil/tint-mask signals used by visible decals.
        A tint mask in TexSlot6 is no such signal when ``MtlFlags`` has the
        relief bit (``relief_pom_kind.py``): the gun gimbals' ``Decal_POM``
        darkens the surface below it (WOR-3325).
        """

        if material is None or not hasattr(material, "get"):
            return False
        if material.get(PROP_SHADER_FAMILY) != "MeshDecal":
            return False
        if not bool(material.get(PROP_HAS_POM, False)):
            return False
        raw = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(raw, str) or not raw.strip():
            return False
        try:
            payload = json.loads(raw)
        except (TypeError, ValueError):
            return False
        return mesh_decal_pom_payload_is_control_only(payload)

    def _restore_generated_decal_host_variant_polygons(
        self,
        obj: bpy.types.Object,
        *,
        protected_slot_count: int,
        finished_slots: Collection[int] = (),
    ) -> int:
        """Move polygons from stale generated decal-host slots back to base slots.

        Palette/paint rebuilds replace the authored material slots first and
        then run the POM spatial rebind. Older imports may still have extra
        ``__host_*`` slots appended after the authored slots, with polygons
        pointing at those old clones. Fold those polygons back to the current
        sidecar's matching source material so the rebind can regenerate clones
        from the active paint variant instead of preserving old skin colours.
        A clone in ``finished_slots`` is current (``material_handoff.py``) and keeps its faces.
        """

        slots = list(getattr(obj, "material_slots", []) or [])
        if not slots:
            return 0
        protected_slot_count = max(0, min(int(protected_slot_count), len(slots)))
        base_slot_by_source: dict[str, int] = {}
        for slot_index, slot in enumerate(slots[:protected_slot_count]):
            material = slot.material if slot is not None else None
            if material is None or self._material_is_decal_host_variant(material):
                continue
            source_name = _canonical_source_name(material.name)
            if source_name:
                base_slot_by_source.setdefault(source_name, slot_index)

        if not base_slot_by_source:
            return 0

        # Every generated slot, also one inside the mapped range: a mesh built once
        # keeps its clone slots, and its slot map lists them as unmapped (WOR-1549).
        restore_slot_by_stale_slot: dict[int, int] = {}
        for slot_index, slot in enumerate(slots):
            material = slot.material if slot is not None else None
            if slot_index in finished_slots or material is None or not self._material_is_decal_host_variant(material):
                continue
            base_name = self._decal_host_variant_base_name(material)
            source_name = _canonical_source_name(base_name)
            target_slot = base_slot_by_source.get(source_name)
            if target_slot is None or target_slot == slot_index:
                continue
            restore_slot_by_stale_slot[slot_index] = target_slot

        if not restore_slot_by_stale_slot:
            return 0

        changed = 0
        with keeps_shape(obj.data):
            for polygon in obj.data.polygons:
                target_slot = restore_slot_by_stale_slot.get(polygon.material_index)
                if target_slot is not None:
                    polygon.material_index = target_slot
                    changed += 1
        return changed

    @classmethod
    def _material_is_decal_host_variant(cls, material: bpy.types.Material) -> bool:
        return is_decal_host_variant(material)

    def _material_is_mesh_decal_host_candidate(self, material: bpy.types.Material | None) -> bool:
        """Return whether ``material`` is a real receiver for MeshDecal POM.

        A MeshDecal is a deferred decal: a forward-drawn transparent surface (glass)
        writes no G-buffer and never gets it (WOR-2488), and neither does an Illum that
        blends (WOR-3174). A NoDraw material draws nothing, so the decal shows on the
        surface under it (WOR-3705). A material with no shader family is not a game surface:
        the add-on made it for a fog, hologram or probe volume (WOR-3710).
        """

        if material is None or not hasattr(material, "get"):
            return False
        if self._material_is_decal_host_variant(material) or material.get(PROP_TEMPLATE_KEY) == "nodraw":
            return False
        shader_family = material.get(PROP_SHADER_FAMILY)
        if shader_family is None:
            return False
        if shader_family == "Illum":
            raw = material.get(PROP_SUBMATERIAL_JSON)
            return bool(raw) and not illum_payload_draws_blended(json.loads(raw))
        return shader_family != "MeshDecal" and shader_family not in FORWARD_TRANSPARENT_FAMILIES

    def _package_uses_fps_weapon_pom_rebind(self, obj: bpy.types.Object | None = None) -> bool:
        """Return whether current package should use FPS weapon POM rebinding."""

        package = getattr(self, "package", None)
        scene = getattr(package, "scene", None)
        raw = getattr(scene, "raw", None)
        if isinstance(raw, dict):
            assembly_kind = str(raw.get("assembly_kind", "") or "").strip().lower()
            if assembly_kind:
                return assembly_kind == "fps_weapon"

        root = getattr(self, "package_root", None)
        if root is None:
            current = obj
            visited: set[int] = set()
            while current is not None and id(current) not in visited:
                visited.add(id(current))
                if hasattr(current, "get") and bool(current.get(PROP_PACKAGE_ROOT)):
                    root = current
                    break
                current = getattr(current, "parent", None)
        if root is None or not hasattr(root, "get"):
            return False
        assembly_kind = str(root.get(PROP_ASSEMBLY_KIND, "") or "").strip().lower()
        return assembly_kind == "fps_weapon"

    @staticmethod
    def _decal_host_variant_identity(*parts: object) -> str:
        """Hash semantic base/host keys, never Blender's mutable display names."""
        encoded = ":".join(str(part) for part in parts if part is not None)
        return f"decal_host_variant:{uuid.uuid5(uuid.NAMESPACE_URL, encoded).hex}"

    @classmethod
    def _set_decal_host_variant_identity(cls, material: bpy.types.Material, *parts: object) -> None:
        if material is None or not hasattr(material, "__setitem__"):
            return
        material[PROP_MATERIAL_IDENTITY] = cls._decal_host_variant_identity(*parts)

    def _issue_decal_host_variant(self, clone: bpy.types.Material) -> None:
        """Record that this import handed ``clone`` out: objects and the slot-layout
        cache now hold it, so this import must not remove it (WOR-1323)."""
        issued = getattr(self, "_issued_decal_host_variants", None)
        if issued is None:
            issued = self._issued_decal_host_variants = set()
        issued.add((self._id_pointer(clone), clone.get(PROP_MATERIAL_IDENTITY)))

    def _decal_host_variant_was_issued(self, clone: bpy.types.Material | None, *parts: object) -> bool:
        """True when this import already handed out ``clone`` for these identity parts.
        It is current by construction: a rebuild from the same base gives the same
        result, and removing it would free a material that earlier objects still use.
        A clone in a paint table is the exporter's and also stays (``paint_table.py``), and so
        does a finished one with this identity while a load keeps finished slots (WOR-3845)."""
        if clone is None:
            return False
        if is_table_material(self, clone):
            return True
        identity = self._decal_host_variant_identity(*parts)
        if clone.get(PROP_MATERIAL_IDENTITY) != identity:
            return False
        if getattr(self, "keep_finished_slots", False) and is_finished_material(clone):
            return True
        return (self._id_pointer(clone), identity) in (getattr(self, "_issued_decal_host_variants", None) or ())

    @classmethod
    def _decal_host_material_key(cls, material: bpy.types.Material) -> str:
        identity = material.get(PROP_MATERIAL_IDENTITY) if hasattr(material, "get") else None
        if isinstance(identity, str) and identity:
            # The identity does not change when Refresh Materials builds the material from
            # the other source or another translated variant: the key must.
            source = f"{identity}:{material.get(PROP_MATERIAL_SOURCE) or MATERIAL_BUILT_HAND_PORT}"
            variant = material.get(PROP_TRANSLATED_VARIANT)
            if variant:
                source = f"{source}:{variant}"
        else:
            source = f"{getattr(material, 'name', 'material')}:{cls._id_pointer(material)}"
        return uuid.uuid5(uuid.NAMESPACE_URL, source).hex[:8]

    def _bind_split_pom_decal_slots(
        self,
        obj: bpy.types.Object,
        decal_slots: list[tuple[int, bpy.types.Material]],
    ) -> set[int]:
        """Give each split relief decal slot the clone of the host material under it
        (``ensure_relief_pom_host_clone``); return the slots bound (WOR-2511).

        The exporter binds each face to the host surface under it (WOR-1377) in the mesh
        asset: the slot's host slot is in ``starbreaker_decal_host_slots``
        (``relief_pom_host_binding.decal_host_slots``). So only the slot material changes and
        the mesh stays linked.
        """
        host_slots = decal_host_slots(getattr(obj, "data", None))
        slots = list(getattr(obj, "material_slots", []) or [])
        bound: set[int] = set()
        for slot_index, decal in decal_slots:
            host_index = host_slots[slot_index] if slot_index < len(host_slots) else -1
            if not 0 <= host_index < len(slots):
                continue
            host = slots[host_index].material
            if not self._material_is_mesh_decal_host_candidate(host):
                continue
            variant = ensure_relief_pom_host_clone(self, decal, host)
            if variant is not None:
                # On the object, or the edit lands in the linked mesh and is lost (WOR-1367).
                slots[slot_index].link = "OBJECT"
                slots[slot_index].material = variant
                bound.add(slot_index)
        return bound

    def apply_relief_pom_foreign_hosts(self, package_root: bpy.types.Object) -> int:
        """Bind the relief POM decal faces over another object to its host; return the faces
        bound (``relief_pom_host_foreign.py``, WOR-2528). Idempotent."""
        return bind_relief_pom_foreign_hosts(self, package_root)

    def apply_raised_sheet_shadows(self, package_root: bpy.types.Object) -> int:
        """Opaque sheets a few millimetres above a panel cast no shadow; return the slots
        cleared (``raised_sheets.py``, WOR-3324). Idempotent."""
        view_layer = getattr(self.context, "view_layer", None)
        if view_layer is not None:
            view_layer.update()  # the scale of the new decal meshes: without it Blender gives 1
        return clear_raised_sheet_shadows(self, package_root)

    def _relief_pom_multiplies_host(self, material: bpy.types.Material | None) -> bool:
        """True for a translated relief-only POM decal: a multiply over the surface below
        (``relief_pom_overlay.py``, WOR-1378), and on a host with a translated material a
        clone of that material with the decal in it (``relief_pom_host_binding.py``,
        WOR-1388). The decal material itself takes no host input. It replaces the host-tint
        rule (WOR-854). An Illum relief decal (``relief_pom_kind.py``, WOR-2435) is one
        too (WOR-3529)."""
        if material is None or material.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_TRANSLATED:
            return False
        return self._mesh_decal_pom_is_control_only(material) or self._illum_pom_is_relief_only(material)

    @staticmethod
    def _illum_pom_is_relief_only(material: bpy.types.Material) -> bool:
        if material.get(PROP_SHADER_FAMILY) != "Illum":
            return False
        raw = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(raw, str) or not raw.strip():
            return False
        try:
            payload = json.loads(raw)
        except (TypeError, ValueError):
            return False
        return illum_pom_payload_is_relief_only(payload)

    def _rebind_mesh_decal_for_host(
        self,
        obj: bpy.types.Object,
        *,
        finished_slots: Collection[int] = (),
    ) -> int:
        """After all slots of ``obj`` are assigned: give each relief decal slot the copy of its host
        with the relief in it; return the slots changed.

        Any other decal keeps its material. The game blends it over the surface under it, and so
        does the material (WOR-3904). A clone in ``finished_slots`` is already bound
        (``material_handoff.py``). A finished decal that is not a clone gets its host like any other.
        """
        relief_slots: list[tuple[int, bpy.types.Material]] = []
        fps_weapon = self._package_uses_fps_weapon_pom_rebind(obj)
        rebound = 0
        for slot_index, slot in enumerate(getattr(obj, "material_slots", []) or []):
            mat = slot.material if slot is not None else None
            is_variant = mat is not None and self._material_is_decal_host_variant(mat)
            if mat is None or (slot_index in finished_slots and is_variant):
                continue
            if fps_weapon and is_variant:
                base_material = self._decal_host_variant_base_material(mat)
                if base_material is mat or not self._relief_pom_multiplies_host(base_material):
                    continue
                slot.material = mat = base_material
                rebound += 1
            # With or without parallax. A slot with no host keeps the multiply overlay (WOR-3529).
            if self._relief_pom_multiplies_host(mat):
                relief_slots.append((slot_index, mat))
        return rebound + len(self._bind_split_pom_decal_slots(obj, relief_slots))
