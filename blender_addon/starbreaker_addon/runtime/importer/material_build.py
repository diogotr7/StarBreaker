"""Shared material lifecycle, metadata and NoDraw visibility handling.

Kept apart from family shading so translated imports retain this behaviour
when the owner permits removal of the hand-made builders.
"""
from __future__ import annotations

import json
import uuid
import bpy
from ...manifest import MaterialSidecar, SubmaterialRecord, PaletteRecord
from ...templates import template_plan_for_submaterial
from ..constants import (
    MATERIAL_BUILT_HAND_PORT, MATERIAL_BUILT_TRANSLATED, PROP_MATERIAL_SOURCE,
    PROP_TRANSLATED_VARIANT, PROP_SHADER_FAMILY, PROP_TEMPLATE_KEY,
    PROP_PALETTE_ID, PROP_PALETTE_SCOPE, PROP_PALETTE_SCOPE_MAP, PROP_MATERIAL_SIDECAR,
    PROP_MATERIAL_IDENTITY, PROP_SUBMATERIAL_JSON, PROP_SURFACE_SHADER_MODE,
    PROP_HAS_POM, SURFACE_SHADER_MODE_PRINCIPLED, SURFACE_SHADER_MODE_GLASS,
)
from ..package_ops import _string_prop
from ..skin_utils import HUMAN_SKIN_FAMILY
from ..hair_utils import is_hair_cap, is_hair_fibre
from ..node_utils import _refresh_group_node_sockets, _output_socket


def _canonical_material_sidecar_path(sidecar_path: str, sidecar: MaterialSidecar) -> str:
    return sidecar.normalized_export_relative_path or sidecar_path or sidecar.source_material_path or "material"


def _safe_identifier(value: str) -> str:
    safe = "".join(character if character.isalnum() else "_" for character in value)
    return safe.strip("_") or "value"


class MaterialBuildMixin:
    """Route shading, then apply common layout and identity metadata."""

    def _build_managed_material(
        self,
        material: bpy.types.Material,
        sidecar_path: str,
        sidecar: MaterialSidecar,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        material_identity: str,
        ui_image_path: str | None = None,
    ) -> None:
        palette_key = palette.id if palette is not None else "none"
        material.use_nodes = True
        plan = template_plan_for_submaterial(submaterial)
        surface_mode = SURFACE_SHADER_MODE_PRINCIPLED
        translated = plan.template_key != "nodraw" and self._build_translated_material(
            material, submaterial, palette, plan, ui_image_path
        )
        if translated:
            pass  # built from the shader graph of its variant (importer/translated.py)
        elif plan.template_key == "nodraw":
            self._build_nodraw_material(material)
        elif submaterial.shader_family == "HardSurface":
            self._build_hard_surface_material(material, submaterial, palette, plan)
        elif submaterial.shader_family == "Illum":
            self._build_illum_material(material, submaterial, palette, plan)
        elif submaterial.shader_family == HUMAN_SKIN_FAMILY:
            self._build_human_skin_material(material, sidecar, submaterial, plan)
        elif is_hair_cap(submaterial):
            self._build_hair_cap_material(material, submaterial, plan)
        elif is_hair_fibre(submaterial):
            self._build_hair_fibre_material(material, sidecar, submaterial, plan)
        else:
            group_contract = None if plan.template_key == "layered_wear" else self._group_contract_for_submaterial(submaterial)
            if plan.template_key == "screen_hud":
                self._build_screen_material(material, submaterial, palette, plan, ui_image_path)
            elif group_contract is not None and self._build_contract_group_material(material, submaterial, palette, plan, group_contract):
                if submaterial.shader_family == "GlassPBR":
                    surface_mode = SURFACE_SHADER_MODE_GLASS
            elif submaterial.shader_family == "GlassPBR":
                self._build_glass_material(material, submaterial, palette, plan)
                surface_mode = SURFACE_SHADER_MODE_GLASS
            elif plan.template_key == "effects":
                self._build_effect_material(material, submaterial, palette, plan)
            else:
                self._build_principled_material(material, submaterial, palette, plan)

        if not translated:  # the translated builder arranges its own tree
            material.pop(PROP_TRANSLATED_VARIANT, None)
            self._apply_material_node_layout(material)
        self._sweep_unreachable_nodes(material)
        self._report_missing_palette_finish(material, palette)

        material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_TRANSLATED if translated else MATERIAL_BUILT_HAND_PORT
        material[PROP_SHADER_FAMILY] = submaterial.shader_family
        material[PROP_TEMPLATE_KEY] = plan.template_key
        material[PROP_PALETTE_ID] = palette_key
        material[PROP_PALETTE_SCOPE] = self._palette_scope(palette)
        material[PROP_MATERIAL_SIDECAR] = _canonical_material_sidecar_path(sidecar_path, sidecar)
        material[PROP_MATERIAL_IDENTITY] = material_identity
        material[PROP_SUBMATERIAL_JSON] = json.dumps(submaterial.raw, sort_keys=True)
        material[PROP_SURFACE_SHADER_MODE] = surface_mode
        material[PROP_HAS_POM] = bool(
            submaterial.decoded_feature_flags.has_parallax_occlusion_mapping
        )

    def _build_nodraw_material(self, material: bpy.types.Material) -> None:
        nodes = material.node_tree.nodes
        links = material.node_tree.links
        nodes.clear()
        output = nodes.new("ShaderNodeOutputMaterial")
        output.location = (250, 0)
        shader_group = nodes.new("ShaderNodeGroup")
        shader_group.node_tree = self._ensure_runtime_nodraw_group()
        _refresh_group_node_sockets(shader_group)
        shader_group.location = (0, 0)
        shader_group.label = "StarBreaker NoDraw"
        surface = _output_socket(shader_group, "Shader")
        if surface is not None:
            links.new(surface, output.inputs[0])
        self._configure_material(material, blend_method="CLIP", shadow_method="NONE")

    def _palette_scope(self, palette: PaletteRecord | None = None) -> str:
        """Return a stable per-``palette.id`` scope UUID for this package.

        Each distinct ``palette_id`` within a package gets its own UUID,
        persisted on the package root as a JSON map under
        ``PROP_PALETTE_SCOPE_MAP``. This is what lets the importer emit
        one ``StarBreaker Palette`` node group per palette scope (for
        example one for the exterior `palette/rsi_aurora_mk2` and one
        for the interior `palette/rsi_interior_default`).

        ``palette=None`` falls back to the legacy per-package scope
        stored under ``PROP_PALETTE_SCOPE``; callers that operate
        without a palette (glass, nodraw, etc.) keep working
        unchanged.
        """
        package_root = self.package_root
        if package_root is None:
            return _safe_identifier(self.package.package_name)

        palette_id = palette.id if palette is not None else None
        if palette_id:
            scope_map_json = _string_prop(package_root, PROP_PALETTE_SCOPE_MAP) or "{}"
            try:
                scope_map: dict[str, str] = json.loads(scope_map_json)
                if not isinstance(scope_map, dict):
                    scope_map = {}
            except (ValueError, TypeError):
                scope_map = {}
            scope = scope_map.get(palette_id)
            if not scope:
                scope = uuid.uuid4().hex
                scope_map[palette_id] = scope
                package_root[PROP_PALETTE_SCOPE_MAP] = json.dumps(scope_map, sort_keys=True)
            return scope

        # Fallback: single legacy scope for palette-less materials.
        palette_scope = _string_prop(package_root, PROP_PALETTE_SCOPE)
        if palette_scope:
            return palette_scope
        palette_scope = uuid.uuid4().hex
        package_root[PROP_PALETTE_SCOPE] = palette_scope
        return palette_scope

