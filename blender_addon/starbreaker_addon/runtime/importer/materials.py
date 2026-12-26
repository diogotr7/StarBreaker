"""Material lifecycle, low-level node helpers, and texture/socket utilities.

Extracted from ``runtime/_legacy.py``. Owns the bulk of ``PackageImporter``
helpers: ``material_for_submaterial`` + ``_reusable_material``, generic
node graph plumbing (mix/multiply/add color & value sockets, normal/bump,
image/tiled-image nodes, mask/alpha sockets), texture-reference lookups
(``_texture_path_for_slot``, ``_texture_reference_for_contract_input``,
``_smoothness_texture_reference``, ``_texture_alpha_socket``,
``_texture_export_path``, ``_texture_path_for_contract_input``),
contract-driven socket sources (``_contract_input_source_socket``,
``_roughness_group_source_socket``, ``_color_source_socket``,
``_alpha_source_socket``, ``_source_slot_alpha_socket``,
``_specular_socket_for_texture_path``, ``_roughness_socket_for_texture_reference``,
``_texture_reference_uses_packed_roughness_green``,
``_illum_emission_strength``, ``_create_surface_bsdf``,
``_value_socket``/``_value_color_socket``, ``_invert_value_socket``,
``_image_node``, ``_apply_material_node_layout``, ``_configure_material``,
``_link_color_output``, ``_clear_template_material_bindings``,
``_purge_unused_materials``, ``_set_socket_default``).

Cross-mixin calls (palette, decals, layers, builders, groups,
orchestration) resolve via composed MRO. Module-level helpers
(``_material_identity``, ``_material_name``, ``_material_is_compatible``,
``_derived_material_name``, ``_imported_slot_mapping_from_materials``,
``_contract_input_uses_color``) and the ``MATERIAL_NODE_LAYOUT`` constant
still living in ``_legacy.py`` are pulled in lazily via ``_legacy_attr``.
"""

from __future__ import annotations

import json
import os
from functools import lru_cache
from pathlib import Path
from typing import Any

import bpy

from ..image_encoding import COLOR_SPACE_SRGB, color_space_for_color_image
from ...manifest import (
    MaterialSidecar,
    PaletteRecord,
    SubmaterialRecord,
    TextureReference,
)
from ...templates import (
    material_palette_channels,
    smoothness_texture_reference,
    template_plan_for_submaterial,
)
from ..constants import (
    PROP_ASSEMBLY_KIND,
    PROP_IMAGE_PACKED_ALPHA,
    PROP_IMAGE_SOURCE_MTIME,
    PROP_IMAGE_STORED_VALUES,
    PROP_IMPORTED_SLOT_MAP,
    PROP_IMPORTED_SLOT_NAMES,
    PROP_MATERIAL_IDENTITY,
    PROP_TEMPLATE_KEY,
    STORED_VALUES_IMAGE_SUFFIX,
)
from ..node_utils import _output_socket, new_node
from ..paint_table import is_table_material
from ..record_utils import (
    _submaterial_texture_reference,
)
from .missing_data import has_missing_data
from .relief_pom_kind import mesh_decal_pom_payload_is_control_only
from .types import MATERIAL_NODE_LAYOUT
from .utils import (
    _derived_material_name,
    _imported_slot_mapping_from_materials,
    _material_identity,
    _material_is_compatible,
    _material_name,
)


_MESH_DECAL_CONTROL_ONLY_POM_TEXTURE_INPUTS = {
    "TexSlot1": "TexSlot1_DecalSource",
    "TexSlot3": "TexSlot3_NormalGloss",
    "TexSlot4": "TexSlot4_Height",
}
_CONTROL_ONLY_POM_RELIEF_MODE = "control_only_pom_relief_v1"


def _material_datablock_is_valid(material: bpy.types.Material | None) -> bool:
    if material is None:
        return False
    try:
        material.name
    except ReferenceError:
        return False
    return True


def _identity_conflicts(material: bpy.types.Material, material_identity: str) -> bool:
    """True when ``material`` was built for a *different* cache key.

    Reuse is keyed on the preferred material NAME, which is not unique per
    identity (e.g. two screen materials sharing a submaterial but differing in
    ``|ui:`` image path). Handing such a datablock back lets the second build
    overwrite it in place, silently changing the material of already-bound
    objects. Materials with no stored identity are legacy/hand-made and fall
    through to the full ``_material_is_compatible`` comparison.
    """
    existing_identity = material.get(PROP_MATERIAL_IDENTITY)
    return isinstance(existing_identity, str) and existing_identity != material_identity


def _illum_payload_is_local_opacity_decal(payload: dict[str, Any]) -> bool:
    if str(payload.get("shader_family", "")).strip() != "Illum":
        return False
    flags = payload.get("decoded_feature_flags") or {}
    tokens = {
        str(token).strip().upper()
        for token in flags.get("tokens", []) or []
        if str(token).strip()
    }
    if not bool(flags.get("has_decal")) or "DECAL_OPACITY_MAP" not in tokens:
        return False
    if bool(flags.get("has_parallax_occlusion_mapping")):
        return False
    virtual_inputs = {
        str(value).strip().lower()
        for value in payload.get("virtual_inputs", []) or []
        if str(value).strip()
    }
    if virtual_inputs.intersection({"$tintpalettedecal", "$rendertotexture"}):
        return False
    for texture in payload.get("texture_slots", []) or []:
        if not isinstance(texture, dict):
            continue
        role = str(texture.get("role", "")).strip().lower()
        if role == "tint_palette_decal" and bool(texture.get("is_virtual")):
            return False
    return True


def _texture_reference_uses_packed_roughness_green(texture: Any) -> bool:
    """Return true when a sidecar texture stores roughness in glTF MR green."""

    if texture is None:
        return False
    if getattr(texture, "role", None) != "roughness":
        return False
    if getattr(texture, "packed_texture_format", None) != "gltf_metallic_roughness":
        return False
    value_channel = getattr(texture, "value_channel", None)
    return value_channel is None or str(value_channel).lower() == "g"


@lru_cache(maxsize=None)
def _real_path(path: str) -> str:
    """``path`` with no ``..`` and no symlink in it, as ``PackageBundle.load`` resolves the export root.
    Cached: each search for an image asks it for each image of the file."""
    return os.path.realpath(path)


class MaterialsMixin:
    """Material lifecycle + node/socket utilities for ``PackageImporter``."""

    _LOCALIZED_COPY_PROP = "starbreaker_localized_copy"

    def material_for_submaterial(
        self,
        sidecar_path: str,
        sidecar: MaterialSidecar,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        ui_image_path: str | None = None,
    ) -> bpy.types.Material:
        palette_scope = self._palette_scope(palette)
        identity_cache = getattr(self, "material_identity_cache", None)
        expected_template_key = template_plan_for_submaterial(submaterial).template_key
        effective_ui_image_path = ui_image_path if expected_template_key == "screen_hud" else None
        identity_key = (
            sidecar_path,
            int(submaterial.index),
            palette_scope,
            effective_ui_image_path or "",
            has_missing_data(submaterial),  # one index: an object with a UI and one without
        )
        cache_key = identity_cache.get(identity_key) if identity_cache is not None else None
        if cache_key is None:
            cache_key = _material_identity(sidecar_path, sidecar, submaterial, palette, palette_scope)
            if effective_ui_image_path:
                cache_key = f"{cache_key}|ui:{effective_ui_image_path}"
            if identity_cache is not None:
                identity_cache[identity_key] = cache_key
        cached = self.material_cache.get(cache_key)
        if cached is not None:
            if _material_datablock_is_valid(cached) and not self._material_source_is_stale(cached, submaterial, palette):
                return cached
            self.material_cache.pop(cache_key, None)
            self.material_identity_index.pop(cache_key, None)

        reusable = self._reusable_material(sidecar_path, sidecar, submaterial, palette, palette_scope, cache_key)
        if is_table_material(self, reusable):
            self.material_cache[cache_key] = self.material_identity_index[cache_key] = reusable
            return reusable
        if reusable is not None:
            reusable, localized_copy = self._local_editable_material(reusable, cache_key)
            existing_identity = reusable.get(PROP_MATERIAL_IDENTITY)
            existing_template_key = reusable.get(PROP_TEMPLATE_KEY)
            if localized_copy:
                self._build_managed_material(
                    reusable,
                    sidecar_path,
                    sidecar,
                    submaterial,
                    palette,
                    cache_key,
                    ui_image_path=effective_ui_image_path,
                )
                try:
                    del reusable[self._LOCALIZED_COPY_PROP]
                except Exception:
                    pass
                self.material_cache[cache_key] = reusable
                self.material_identity_index[cache_key] = reusable
                return reusable
            if (
                isinstance(existing_identity, str)
                and existing_identity == cache_key
                and existing_template_key == expected_template_key
                and not self._material_source_is_stale(reusable, submaterial, palette)
                and not self._character_images_need_alpha_refresh(reusable, submaterial)
            ):
                self.material_cache[cache_key] = reusable
                self.material_identity_index[cache_key] = reusable
                return reusable
            if isinstance(existing_identity, str) and existing_identity != cache_key:
                self._build_managed_material(
                    reusable,
                    sidecar_path,
                    sidecar,
                    submaterial,
                    palette,
                    cache_key,
                    ui_image_path=effective_ui_image_path,
                )
                self.material_cache[cache_key] = reusable
                self.material_identity_index[cache_key] = reusable
                return reusable
            self._build_managed_material(
                reusable,
                sidecar_path,
                sidecar,
                submaterial,
                palette,
                cache_key,
                ui_image_path=effective_ui_image_path,
            )
            self.material_cache[cache_key] = reusable
            self.material_identity_index[cache_key] = reusable
            return reusable

        material_name = _material_name(sidecar_path, sidecar, submaterial, cache_key)
        material = bpy.data.materials.new(material_name)
        self._build_managed_material(
            material,
            sidecar_path,
            sidecar,
            submaterial,
            palette,
            cache_key,
            ui_image_path=effective_ui_image_path,
        )
        self.material_cache[cache_key] = material
        self.material_identity_index[cache_key] = material
        return material



    def _local_editable_material(
        self,
        material: bpy.types.Material,
        material_identity: str,
    ) -> tuple[bpy.types.Material, bool]:
        if getattr(material, "library", None) is None:
            return material, False

        self._ensure_material_identity_index()
        indexed_material = self.material_identity_index.get(material_identity)
        if indexed_material is not None and not _material_datablock_is_valid(indexed_material):
            self.material_identity_index.pop(material_identity, None)
            indexed_material = None
        if indexed_material is not None and getattr(indexed_material, "library", None) is None:
            return indexed_material, False

        for candidate in bpy.data.materials:
            if candidate is material:
                continue
            if getattr(candidate, "library", None) is not None:
                continue
            if candidate.get(PROP_MATERIAL_IDENTITY) == material_identity:
                self.material_identity_index[material_identity] = candidate
                return candidate, False

        local_material = material.copy()
        try:
            local_material.name = material.name
        except Exception:
            pass
        local_material[PROP_MATERIAL_IDENTITY] = material_identity
        local_material[self._LOCALIZED_COPY_PROP] = True
        self.material_identity_index[material_identity] = local_material
        return local_material, True



    def _package_uses_fps_weapon_pom_material_logic(self) -> bool:
        """Return whether FPS weapon-only MeshDecal POM refresh rules apply."""

        rebind_checker = getattr(self, "_package_uses_fps_weapon_pom_rebind", None)
        if callable(rebind_checker):
            try:
                return bool(rebind_checker())
            except TypeError:
                pass

        package = getattr(self, "package", None)
        scene = getattr(package, "scene", None)
        raw = getattr(scene, "raw", None)
        if isinstance(raw, dict):
            assembly_kind = str(raw.get("assembly_kind", "") or "").strip().lower()
            if assembly_kind:
                return assembly_kind == "fps_weapon"

        root = getattr(self, "package_root", None)
        if root is None or not hasattr(root, "get"):
            return False
        assembly_kind = str(root.get(PROP_ASSEMBLY_KIND, "") or "").strip().lower()
        return assembly_kind == "fps_weapon"


    @staticmethod
    def _mesh_decal_pom_required_texture_inputs(submaterial: SubmaterialRecord) -> set[str]:
        if submaterial.shader_family != "MeshDecal":
            return set()
        if not submaterial.decoded_feature_flags.has_parallax_occlusion_mapping:
            return set()
        raw = getattr(submaterial, "raw", None)
        if not isinstance(raw, dict) or not mesh_decal_pom_payload_is_control_only(raw):
            return set()
        required: set[str] = set()
        for texture in submaterial.texture_slots:
            input_name = _MESH_DECAL_CONTROL_ONLY_POM_TEXTURE_INPUTS.get(texture.slot)
            if input_name is None:
                continue
            if not texture.export_path:
                continue
            if texture.is_virtual:
                continue
            required.add(input_name)
        return required


    @staticmethod
    def _mesh_decal_pom_requires_decal_source_texture(submaterial: SubmaterialRecord) -> bool:
        return "TexSlot1_DecalSource" in MaterialsMixin._mesh_decal_pom_required_texture_inputs(submaterial)


    def _reusable_material(
        self,
        sidecar_path: str,
        sidecar: MaterialSidecar,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        palette_scope: str,
        material_identity: str,
    ) -> bpy.types.Material | None:
        ui_image_path = None
        if material_identity and "|ui:" in material_identity:
            ui_image_path = material_identity.split("|ui:", 1)[1]
        preferred_name = submaterial.blender_material_name or _derived_material_name(sidecar_path, sidecar, submaterial)
        preferred = bpy.data.materials.get(preferred_name)
        if preferred is not None and not _identity_conflicts(preferred, material_identity) and _material_is_compatible(
            preferred,
            self.package,
            sidecar_path,
            sidecar,
            submaterial,
            palette,
            palette_scope,
            ui_image_path=ui_image_path,
            material_identity=material_identity,
        ):
            return preferred

        self._ensure_material_identity_index()
        indexed_material = self.material_identity_index.get(material_identity)
        if indexed_material is not None and not _material_datablock_is_valid(indexed_material):
            self.material_identity_index.pop(material_identity, None)
            indexed_material = None
        if (
            indexed_material is not None
            and not _identity_conflicts(indexed_material, material_identity)
            and _material_is_compatible(
                indexed_material,
                self.package,
                sidecar_path,
                sidecar,
                submaterial,
                palette,
                palette_scope,
                ui_image_path=ui_image_path,
                material_identity=material_identity,
            )
        ):
            return indexed_material
        return None



    def _set_socket_default(self, socket: Any, value: Any) -> None:
        if socket is not None and hasattr(socket, "default_value"):
            socket.default_value = value



    def _roughness_socket_for_texture_reference(
        self,
        nodes: bpy.types.Nodes,
        texture: TextureReference | None,
        *,
        x: int,
        y: int,
    ) -> tuple[Any, bool]:
        if texture is None or texture.export_path is None:
            return None, False
        if _texture_reference_uses_packed_roughness_green(texture):
            roughness = self._metallic_roughness_green_socket(nodes, texture.export_path, x=x, y=y)
            if roughness is not None:
                return roughness, False
        if texture.alpha_semantic == "smoothness":
            smoothness = self._texture_alpha_socket(nodes, texture.export_path, x=x, y=y, is_color=False)
            if smoothness is not None:
                return smoothness, True
        image_node = self._image_node(nodes, texture.export_path, x=x, y=y, is_color=False)
        if image_node is None:
            return None, False
        return image_node.outputs[0], False

    def _image_mask_socket_from_node(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        image_node: bpy.types.ShaderNodeTexImage | None,
        *,
        x: int,
        y: int,
    ) -> Any:
        if image_node is None:
            return None
        rgb_to_bw = nodes.new("ShaderNodeRGBToBW")
        rgb_to_bw.location = (x, y)
        links.new(image_node.outputs[0], rgb_to_bw.inputs[0])
        alpha_socket = _output_socket(image_node, "Alpha")
        if alpha_socket is None:
            return rgb_to_bw.outputs[0]
        return self._multiply_value_socket(nodes, links, rgb_to_bw.outputs[0], alpha_socket, x=x + 180, y=y)



    def _masked_color_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        mask_socket: Any,
        color_value: tuple[float, float, float],
        *,
        x: int,
        y: int,
    ) -> Any:
        if mask_socket is None:
            return None
        tint_socket = self._value_color_socket(nodes, (*color_value, 1.0), x=x, y=y)
        black_socket = self._value_color_socket(nodes, (0.0, 0.0, 0.0, 1.0), x=x, y=y - 120)
        return self._mix_color_socket(nodes, links, black_socket, tint_socket, mask_socket, x=x + 180, y=y - 40)



    def _add_color_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        socket_a: Any,
        socket_b: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        if socket_a is None:
            return socket_b
        if socket_b is None:
            return socket_a
        add = nodes.new("ShaderNodeMixRGB")
        add.location = (x, y)
        add.blend_type = "ADD"
        add.inputs[0].default_value = 1.0
        self._link_color_output(socket_a, add.inputs[1])
        self._link_color_output(socket_b, add.inputs[2])
        return add.outputs[0]



    def _mix_color_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        socket_a: Any,
        socket_b: Any,
        factor_socket: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        if socket_a is None:
            return socket_b
        if socket_b is None:
            return socket_a
        if factor_socket is None:
            return socket_a
        mix = nodes.new("ShaderNodeMixRGB")
        mix.location = (x, y)
        mix.blend_type = "MIX"
        links.new(factor_socket, mix.inputs[0])
        self._link_color_output(socket_a, mix.inputs[1])
        self._link_color_output(socket_b, mix.inputs[2])
        return mix.outputs[0]



    def _multiply_color_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        socket_a: Any,
        socket_b: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        if socket_a is None:
            return socket_b
        if socket_b is None:
            return socket_a
        mix = nodes.new("ShaderNodeMixRGB")
        mix.location = (x, y)
        mix.blend_type = "MULTIPLY"
        mix.inputs[0].default_value = 1.0
        self._link_color_output(socket_a, mix.inputs[1])
        self._link_color_output(socket_b, mix.inputs[2])
        return mix.outputs[0]



    def _mix_value_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        socket_a: Any,
        socket_b: Any,
        factor_socket: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        if socket_a is None:
            return socket_b
        if socket_b is None:
            return socket_a
        if factor_socket is None:
            return socket_a
        mix = nodes.new("ShaderNodeMix")
        mix.location = (x, y)
        if hasattr(mix, "data_type"):
            mix.data_type = "FLOAT"
        links.new(factor_socket, mix.inputs[0])
        links.new(socket_a, mix.inputs[2])
        links.new(socket_b, mix.inputs[3])
        return mix.outputs[0]



    def _multiply_value_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        socket_a: Any,
        socket_b: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        if socket_a is None:
            return socket_b
        if socket_b is None:
            return socket_a
        multiply = nodes.new("ShaderNodeMath")
        multiply.location = (x, y)
        multiply.operation = "MULTIPLY"
        links.new(socket_a, multiply.inputs[0])
        links.new(socket_b, multiply.inputs[1])
        return multiply.outputs[0]



    def _add_clamped_value_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        socket_a: Any,
        socket_b: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        if socket_a is None:
            return socket_b
        if socket_b is None:
            return socket_a
        add = nodes.new("ShaderNodeMath")
        add.location = (x, y)
        add.operation = "ADD"
        add.use_clamp = True
        links.new(socket_a, add.inputs[0])
        links.new(socket_b, add.inputs[1])
        return add.outputs[0]



    def _bump_normal_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        height_socket: Any,
        base_normal_socket: Any,
        *,
        strength: float | None = None,
        strength_socket: Any = None,
        x: int,
        y: int,
    ) -> Any:
        if height_socket is None:
            return base_normal_socket
        bump = nodes.new("ShaderNodeBump")
        bump.location = (x, y)
        if strength_socket is not None:
            links.new(strength_socket, bump.inputs[0])
        elif strength is not None:
            bump.inputs[0].default_value = strength
        links.new(height_socket, bump.inputs[2])
        if base_normal_socket is not None:
            links.new(base_normal_socket, bump.inputs[3])
        return bump.outputs[0]



    def _combine_normal_socket(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        socket_a: Any,
        socket_b: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        if socket_a is None:
            return socket_b
        if socket_b is None:
            return socket_a
        add = nodes.new("ShaderNodeVectorMath")
        add.location = (x, y)
        add.operation = "ADD"
        links.new(socket_a, add.inputs[0])
        links.new(socket_b, add.inputs[1])
        normalize = nodes.new("ShaderNodeVectorMath")
        normalize.location = (x + 180, y)
        normalize.operation = "NORMALIZE"
        links.new(add.outputs[0], normalize.inputs[0])
        return normalize.outputs[0]



    def _roughness_group_source_socket(
        self,
        nodes: bpy.types.Nodes,
        submaterial: SubmaterialRecord,
        image_path: str | None,
        *,
        x: int,
        y: int,
    ) -> Any:
        if image_path:
            roughness_socket = self._metallic_roughness_green_socket(
                nodes,
                image_path,
                x=x,
                y=y,
            )
            if roughness_socket is not None:
                return roughness_socket

        smoothness_texture = self._smoothness_texture_reference(submaterial)
        if smoothness_texture is None:
            return None
        smoothness_alpha = self._texture_alpha_socket(
            nodes,
            smoothness_texture.export_path,
            x=x,
            y=y,
            is_color=False,
        )
        if smoothness_alpha is None:
            return None
        return self._invert_value_socket(nodes, smoothness_alpha, x=x + 180, y=y)


    def _metallic_roughness_green_socket(
        self,
        nodes: bpy.types.Nodes,
        image_path: str | None,
        *,
        x: int,
        y: int,
    ) -> Any:
        image_node = self._image_node(nodes, image_path, x=x, y=y, is_color=False)
        if image_node is None:
            return None
        image_node.label = "METALLIC ROUGHNESS"

        separate = nodes.new("ShaderNodeSeparateColor")
        separate.location = (x + 180, y)
        if hasattr(separate, "mode"):
            separate.mode = "RGB"
        image_node.id_data.links.new(image_node.outputs[0], separate.inputs[0])
        return _output_socket(separate, "Green")



    def _smoothness_texture_reference(self, submaterial: SubmaterialRecord) -> TextureReference | None:
        return smoothness_texture_reference(submaterial)



    def _texture_alpha_socket(
        self,
        nodes: bpy.types.Nodes,
        image_path: str | None,
        *,
        x: int,
        y: int,
        is_color: bool,
    ) -> Any:
        image_node = self._image_node(nodes, image_path, x=x, y=y, is_color=is_color)
        if image_node is None:
            return None
        return _output_socket(image_node, "Alpha")



    def _invert_value_socket(self, nodes: bpy.types.Nodes, source_socket: Any, *, x: int, y: int) -> Any:
        group_node = nodes.new("ShaderNodeGroup")
        group_node.location = (x, y)
        group_node.node_tree = self._ensure_runtime_ddna_roughness_group()
        group_node.label = "StarBreaker DDNA Roughness"
        group_node.id_data.links.new(source_socket, group_node.inputs["Smoothness"])
        return group_node.outputs["Roughness"]



    def _create_surface_bsdf(self, nodes: bpy.types.Nodes) -> bpy.types.ShaderNodeBsdfPrincipled:
        principled = new_node(nodes, "ShaderNodeBsdfPrincipled")
        principled.location = (420, 0)
        principled.label = "StarBreaker Surface"
        return principled



    def _value_socket(self, nodes: bpy.types.Nodes, value: float, *, x: int, y: int) -> Any:
        node = nodes.new("ShaderNodeValue")
        node.location = (x, y)
        node.outputs[0].default_value = value
        return node.outputs[0]



    def _value_color_socket(self, nodes: bpy.types.Nodes, value: tuple[float, float, float, float], *, x: int, y: int) -> Any:
        node = nodes.new("ShaderNodeRGB")
        node.location = (x, y)
        node.outputs[0].default_value = value
        return node.outputs[0]



    def _texture_export_path(self, submaterial: SubmaterialRecord, *roles: str) -> str | None:
        for texture in [*submaterial.texture_slots, *submaterial.direct_textures, *submaterial.derived_textures]:
            if texture.role in roles and texture.export_path:
                return texture.export_path
        return None



    def _alpha_source_socket(
        self,
        nodes: bpy.types.Nodes,
        submaterial: SubmaterialRecord,
        textures: dict[str, str | None],
        *,
        x: int,
        y: int,
    ) -> Any:
        stencil_alpha = self._stencil_alpha_source_socket(nodes, submaterial, x=x, y=y)
        if stencil_alpha is not None:
            return stencil_alpha

        opacity_path = textures.get("opacity")
        if opacity_path:
            opacity_node = self._image_node(nodes, opacity_path, x=x, y=y, is_color=False)
            if opacity_node is not None:
                return opacity_node.outputs[0]

        alpha_image_path = (
            textures.get("base_color")
            or self._texture_export_path(submaterial, "decal_sheet", "diffuse", "alternate_base_color")
        )
        alpha_node = self._image_node(nodes, alpha_image_path, x=x, y=y, is_color=True)
        if alpha_node is None:
            return None
        return _output_socket(alpha_node, "Alpha")

    def _stencil_alpha_source_socket(
        self,
        nodes: bpy.types.Nodes,
        submaterial: SubmaterialRecord,
        *,
        x: int,
        y: int,
    ) -> Any:
        if template_plan_for_submaterial(submaterial).template_key != "decal_stencil":
            return None
        if not submaterial.decoded_feature_flags.has_stencil_map:
            return None
        stencil_ref = _submaterial_texture_reference(
            submaterial,
            slots=("TexSlot7",),
            roles=("stencil",),
        )
        if stencil_ref is None:
            return None
        return self._texture_alpha_socket(nodes, stencil_ref.export_path, x=x, y=y, is_color=True)

    def _color_source_socket(
        self,
        nodes: bpy.types.Nodes,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        image_path: str | None,
        *,
        x: int,
        y: int,
    ) -> Any:
        image_node = self._image_node(nodes, image_path, x=x, y=y, is_color=True)
        channels = material_palette_channels(submaterial)
        active_channel = submaterial.palette_routing.material_channel or (channels[0] if channels else None)

        if image_node is None and active_channel is None:
            return None
        if active_channel is None or palette is None:
            return image_node.outputs[0] if image_node is not None else None

        palette_socket = self._palette_color_socket(nodes, palette, active_channel.name, x=x, y=y - 180)
        if image_node is None:
            return palette_socket

        mix = nodes.new("ShaderNodeMixRGB")
        mix.location = (x + 180, y)
        mix.blend_type = "MULTIPLY"
        mix.inputs[0].default_value = 1.0
        mix.inputs[1].default_value = (1.0, 1.0, 1.0, 1.0)
        self._link_color_output(image_node.outputs[0], mix.inputs[1])
        self._link_color_output(palette_socket, mix.inputs[2])
        return mix.outputs[0]

    def _image_node(
        self,
        nodes: bpy.types.Nodes,
        image_path: str | None,
        *,
        x: int,
        y: int,
        is_color: bool,
        reuse_any_existing: bool = False,
        alpha_mode: str | None = None,
    ) -> bpy.types.ShaderNodeTexImage | None:
        resolved = self.package.resolve_path(image_path)
        if resolved is None or not resolved.is_file():
            return None
        resolved_str = str(resolved)
        if alpha_mode == "CHANNEL_PACKED":
            # Character data images must not change a decal's shared PREMUL image.
            node = nodes.new("ShaderNodeTexImage")
            node.location = (x, y)
            node.image = self._load_image_for_color_space(resolved_str, is_color=is_color, channel_packed=True)
            return node
        if not self._package_uses_fps_weapon_pom_material_logic():
            for existing in nodes:
                if existing.bl_idname != "ShaderNodeTexImage":
                    continue
                image = getattr(existing, "image", None)
                if image is None:
                    continue
                if self._image_has_packed_alpha(image) or self._image_has_stored_values(image):
                    continue
                if not self._is_image_of_file(image, resolved_str):
                    continue
                if reuse_any_existing:
                    existing.location = (x, y)
                    return existing
                color_space = getattr(getattr(image, "colorspace_settings", None), "name", "")
                if is_color and color_space != "Non-Color":
                    self._apply_color_image_space(image, resolved_str)
                    existing.location = (x, y)
                    return existing
                if not is_color and color_space == "Non-Color":
                    existing.location = (x, y)
                    return existing
            node = nodes.new("ShaderNodeTexImage")
            node.location = (x, y)
            node.image = self._load_shared_image(resolved_str, is_color=is_color)
            self._refresh_image_source(node.image, resolved_str)
            if not is_color and node.image is not None and hasattr(node.image, "colorspace_settings"):
                node.image.colorspace_settings.name = "Non-Color"
            return node

        for existing in nodes:
            if existing.bl_idname != "ShaderNodeTexImage":
                continue
            image = getattr(existing, "image", None)
            if image is None:
                continue
            if self._image_has_packed_alpha(image) or self._image_has_stored_values(image):
                continue
            if not self._is_image_of_file(image, resolved_str):
                continue
            if reuse_any_existing:
                existing.location = (x, y)
                self._set_image_alpha_mode(image, alpha_mode)
                return existing
            if self._image_matches_color_space(image, is_color=is_color):
                existing.location = (x, y)
                self._set_image_alpha_mode(image, alpha_mode)
                return existing
        node = nodes.new("ShaderNodeTexImage")
        node.location = (x, y)
        node.image = self._load_image_for_color_space(resolved_str, is_color=is_color)
        self._set_image_alpha_mode(node.image, alpha_mode)
        return node


    @staticmethod
    def _image_matches_color_space(image: Any, *, is_color: bool) -> bool:
        color_space = getattr(getattr(image, "colorspace_settings", None), "name", "")
        return color_space != "Non-Color" if is_color else color_space == "Non-Color"


    @staticmethod
    def _image_file_path(image: Any) -> str:
        """The real path of an image. The exporter writes ``//../../Data/...`` in ``scene.blend``,
        and ``bpy.path.abspath`` keeps the ``..`` and each symlink in the path of the ``.blend``."""
        path = str(getattr(image, "filepath", "") or "")
        try:
            path = bpy.path.abspath(path, library=image.library)
        except Exception:
            pass
        return _real_path(path) if path else ""

    @classmethod
    def _is_image_of_file(cls, image: Any, resolved_path: str) -> bool:
        return cls._image_file_path(image) == _real_path(resolved_path)

    @staticmethod
    def _refresh_image_source(image: Any, resolved_path: str) -> None:
        """Reload a reused image datablock when its source file changed on disk and
        stamp the source mtime so re-exports pick up fresh pixels. Inert on objects
        that don't expose Blender ID-property access (e.g. test stubs)."""
        if image is None:
            return
        try:
            token = str(Path(resolved_path).stat().st_mtime_ns)
        except OSError:
            return
        getter = getattr(image, "get", None)
        current = getter(PROP_IMAGE_SOURCE_MTIME, "") if callable(getter) else ""
        if current and str(current) != token:
            reload_fn = getattr(image, "reload", None)
            if callable(reload_fn):
                reload_fn()
        try:
            # Blender ID properties use C-backed ints and can overflow on ns timestamps.
            image[PROP_IMAGE_SOURCE_MTIME] = token
        except TypeError:
            pass


    @staticmethod
    def _image_has_stored_values(image: Any) -> bool:
        getter = getattr(image, "get", None)
        return bool(getter(PROP_IMAGE_STORED_VALUES, False)) if callable(getter) else False

    @classmethod
    def _load_image_for_color_space(
        cls, resolved_path: str, *, is_color: bool, stored_values: bool = False, channel_packed: bool = False
    ) -> Any:
        """The image datablock of a file, for one colour space.

        ``stored_values``: the image of the translated shaders (``importer/translated.py``),
        with the alpha mode ``CHANNEL_PACKED``. The hand-made builders set other alpha
        modes on their images, so the two kinds never share a datablock.
        ``channel_packed`` keeps character alpha independent too, while retaining
        the colour encoding marked in the exported image."""
        for image in getattr(bpy.data, "images", []) or []:
            if not cls._is_image_of_file(image, resolved_path):
                continue
            if cls._image_has_stored_values(image) != stored_values:
                continue
            if cls._image_has_packed_alpha(image) != channel_packed:
                continue
            if cls._image_matches_color_space(image, is_color=is_color):
                cls._refresh_image_source(image, resolved_path)
                if is_color and not stored_values:
                    cls._apply_color_image_space(image, resolved_path)
                return image

        image = bpy.data.images.load(resolved_path, check_existing=False)
        cls._refresh_image_source(image, resolved_path)
        color_settings = getattr(image, "colorspace_settings", None)
        if color_settings is not None:
            try:
                # A translated material: `is_color` is the `srgb` encoding of its graph input.
                color_space = COLOR_SPACE_SRGB if stored_values else color_space_for_color_image(resolved_path)
                color_settings.name = color_space if is_color else "Non-Color"
            except Exception:
                if not is_color:
                    try:
                        color_settings.name = "Non-Color"
                    except Exception:
                        pass
        if stored_values:
            image[PROP_IMAGE_STORED_VALUES] = True
            image.name = f"{os.path.basename(resolved_path)}{STORED_VALUES_IMAGE_SUFFIX}"
            image.alpha_mode = "CHANNEL_PACKED"
        if channel_packed:
            image[PROP_IMAGE_PACKED_ALPHA] = True
            image.name = f"{image.name} [packed alpha]"
            image.alpha_mode = "CHANNEL_PACKED"
        return image

    @staticmethod
    def _image_has_packed_alpha(image: Any) -> bool:
        getter = getattr(image, "get", None)
        return bool(getter(PROP_IMAGE_PACKED_ALPHA, False)) if callable(getter) else False

    @classmethod
    def _character_images_need_alpha_refresh(cls, material: Any, submaterial: SubmaterialRecord) -> bool:
        """Rebuild older character trees that still mutate a shared image's alpha."""
        if submaterial.shader_family not in {"HairPBR", "HumanSkin_V2"}:
            return False
        tree = getattr(material, "node_tree", None)
        return any(
            getattr(image, "alpha_mode", None) == "CHANNEL_PACKED"
            and not cls._image_has_packed_alpha(image) and not cls._image_has_stored_values(image)
            for node in getattr(tree, "nodes", ())
            if (image := getattr(node, "image", None)) is not None
        )

    @classmethod
    def _load_shared_image(cls, resolved_path: str, *, is_color: bool) -> Any:
        """The first image of that file, whatever its settings, but never a stored-value image."""
        images = getattr(bpy.data, "images", None) or []
        image = next((image for image in images if cls._is_image_of_file(image, resolved_path)), None)
        if image is None:
            image = bpy.data.images.load(resolved_path, check_existing=False)
        if cls._image_has_stored_values(image) or cls._image_has_packed_alpha(image):
            image = cls._load_image_for_color_space(resolved_path, is_color=is_color)
        elif is_color:
            cls._apply_color_image_space(image, resolved_path)
        return image

    @classmethod
    def _load_canvas_image(cls, resolved_path: str) -> Any:
        """The picture of a hologram card: never the stored-value image of a screen that shows the
        same canvas, whatever loads first. The exporter also gives a card its own (WOR-3845)."""
        image = next((image for image in bpy.data.images if cls._is_image_of_file(image, resolved_path)
                      and not cls._image_has_stored_values(image) and not cls._image_has_packed_alpha(image)), None)
        if image is None:
            image = bpy.data.images.load(resolved_path, check_existing=False)
        image.colorspace_settings.name = color_space_for_color_image(resolved_path)
        return image

    @staticmethod
    def _apply_color_image_space(image: Any, resolved_path: str) -> None:
        """Give a colour image of the hand-made builders the colour space that the exporter
        wrote in its file (``runtime/image_encoding.py``): a colour texture is stored sRGB
        or linear. Also corrects an image that a saved scene has with the other colour space.

        A ``Non-Color`` image stays: a data use shares it."""
        settings = getattr(image, "colorspace_settings", None)
        if settings is None or settings.name == "Non-Color":
            return
        wanted = color_space_for_color_image(resolved_path)
        if settings.name != wanted:
            try:
                settings.name = wanted
            except Exception:
                pass


    @staticmethod
    def _set_image_alpha_mode(image: Any, alpha_mode: str | None) -> None:
        if image is None or not alpha_mode:
            return
        if not hasattr(image, "alpha_mode"):
            return
        try:
            image.alpha_mode = alpha_mode
        except Exception:
            return



    def _apply_material_node_layout(self, material: bpy.types.Material) -> None:
        node_tree = material.node_tree
        if node_tree is None:
            return

        nodes = node_tree.nodes
        links = node_tree.links
        layout = MATERIAL_NODE_LAYOUT

        output = next((node for node in nodes if node.bl_idname == "ShaderNodeOutputMaterial"), None)
        if output is not None:
            output.location = (layout.output_x, layout.output_y)

        primary_node = self._primary_surface_node(nodes, links, output)
        if primary_node is not None:
            primary_node.location = (layout.primary_x, layout.primary_y)
            if primary_node.bl_idname == "ShaderNodeGroup":
                primary_node.width = layout.group_width

        shadow_mix = next((node for node in nodes if node.bl_idname == "ShaderNodeMixShader" and node != primary_node), None)
        if shadow_mix is not None:
            shadow_mix.location = (layout.shadow_mix_x, layout.shadow_mix_y)

        shadow_transparent = next((node for node in nodes if node.bl_idname == "ShaderNodeBsdfTransparent"), None)
        if shadow_transparent is not None:
            shadow_transparent.location = (layout.shadow_transparent_x, layout.shadow_transparent_y)

        shadow_light_path = next((node for node in nodes if node.bl_idname == "ShaderNodeLightPath"), None)
        if shadow_light_path is not None:
            shadow_light_path.location = (layout.shadow_light_path_x, layout.shadow_light_path_y)

        texture_nodes = [node for node in nodes if node.bl_idname == "ShaderNodeTexImage"]
        texture_nodes.sort(key=lambda node: (float(node.location.y), node.name), reverse=True)
        next_y = layout.texture_start_y
        for node in texture_nodes:
            node.location = (layout.texture_x, next_y)
            node.width = layout.texture_width
            next_y -= layout.texture_vertical_step

        palette_groups = [
            node
            for node in nodes
            if node.bl_idname == "ShaderNodeGroup"
            and node != primary_node
            and getattr(getattr(node, "node_tree", None), "name", "").startswith("StarBreaker Palette ")
        ]
        palette_groups.sort(key=lambda node: node.name)
        palette_y = 120.0
        for node in palette_groups:
            node.location = (layout.primary_x - 620.0, palette_y)
            node.width = 240.0
            palette_y -= 220.0

        layer_groups = [
            node
            for node in nodes
            if node.bl_idname == "ShaderNodeGroup"
            and node != primary_node
            and getattr(getattr(node, "node_tree", None), "name", "").startswith("StarBreaker Runtime LayerSurface")
        ]
        layer_groups.sort(key=lambda node: float(node.location.y), reverse=True)
        layer_y = 80.0
        for node in layer_groups:
            node.location = (layout.primary_x - 300.0, layer_y)
            node.width = 320.0
            layer_y -= 240.0



    def _configure_material(self, material: bpy.types.Material, *, blend_method: str, shadow_method: str) -> None:
        if hasattr(material, "blend_method"):
            try:
                material.blend_method = blend_method
            except (AttributeError, TypeError):
                # Blender 4.2+ made ``blend_method`` read-only; the
                # modern property is ``surface_render_method`` below.
                pass
        if hasattr(material, "surface_render_method"):
            # Blender 5.x unified mapping:
            #   OPAQUE / CLIP / HASHED -> DITHERED
            #   BLEND                  -> BLENDED
            method = "BLENDED" if blend_method == "BLEND" else "DITHERED"
            try:
                material.surface_render_method = method
            except (AttributeError, TypeError):
                pass
        if hasattr(material, "shadow_method"):
            try:
                material.shadow_method = shadow_method
            except (AttributeError, TypeError):
                pass
        material.use_backface_culling = False
        self._sync_eevee_backface_shadow_culling(material)



    def _clear_template_material_bindings(self, objects: list[bpy.types.Object]) -> None:
        seen_meshes: set[int] = set()
        for obj in objects:
            if obj.type != "MESH" or obj.data is None:
                continue
            pointer = obj.data.as_pointer()
            if pointer in seen_meshes:
                continue
            seen_meshes.add(pointer)
            materials = getattr(obj.data, "materials", None)
            if materials is None:
                continue
            slot_mapping = _imported_slot_mapping_from_materials(materials)
            if slot_mapping is not None:
                obj.data[PROP_IMPORTED_SLOT_MAP] = json.dumps(slot_mapping)
            else:
                slot_names = [
                    material.name if material is not None and getattr(material, "name", None) else None
                    for material in materials
                ]
                if any(name is not None for name in slot_names):
                    obj.data[PROP_IMPORTED_SLOT_NAMES] = json.dumps(slot_names)
            for index in range(len(materials)):
                materials[index] = None



    def _purge_unused_materials(self, materials: list[bpy.types.Material]) -> None:
        # Phase B perf fix: defer the actual ``bpy.data.materials.remove``
        # to a single ``bpy.data.batch_remove`` at the end of the import.
        # The per-template path used to call ``remove`` once per orphan
        # which dominated 8s of wall on the Clipper. The orphan set is
        # re-checked for ``users == 0`` at flush time so any intervening
        # rebind still keeps the material alive.
        pending = getattr(self, "_pending_orphan_materials", None)
        if pending is None:
            for material in materials:
                if material is not None and material.users == 0:
                    bpy.data.materials.remove(material)
            return
        for material in materials:
            if material is not None and material.users == 0:
                pending.add(material)



    def _link_color_output(self, output: Any, input_socket: Any) -> None:
        output.node.id_data.links.new(output, input_socket)
