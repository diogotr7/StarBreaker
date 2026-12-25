"""Shared material lifecycle, metadata and NoDraw visibility handling.

Routes each material: the translated shader, else the missing-data group, else
NoDraw (also an inactive decal that does not translate), else (only an excluded
family) the glow surface builder (``glow_surfaces.py``) or the principled builder.
"""
from __future__ import annotations

import json
import uuid
import bpy
from ...manifest import MaterialSidecar, SubmaterialRecord, PaletteRecord
from ...templates import template_plan_for_submaterial
from ..constants import (
    MATERIAL_BUILT_HAND_PORT, MATERIAL_BUILT_MISSING_DATA, MATERIAL_BUILT_TRANSLATED, PROP_MATERIAL_SOURCE,
    PROP_TRANSLATED_VARIANT, PROP_SHADER_FAMILY, PROP_TEMPLATE_KEY,
    PROP_PALETTE_ID, PROP_PALETTE_SCOPE, PROP_PALETTE_SCOPE_MAP, PROP_MATERIAL_SIDECAR,
    PROP_MATERIAL_IDENTITY, PROP_SUBMATERIAL_JSON, PROP_SURFACE_SHADER_MODE,
    PROP_HAS_POM, PROP_MATERIAL_WRITER, SURFACE_SHADER_MODE_PRINCIPLED,
)
from ..material_handoff import mark_stale_materials
from ..paint_table import is_table_material
from ..package_ops import _string_prop
from .missing_data import hidden_when_untranslated
from ..node_utils import _refresh_group_node_sockets, _output_socket
from .relief_pom_overlay import relief_pom_multiply_overlay
from .utils import _material_identity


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
        if not getattr(self, "_stale_materials_marked", False):
            # Once, before this importer's first build changes a shared group (material_handoff.py).
            mark_stale_materials(m for m in bpy.data.materials if not is_table_material(self, m))
            self._stale_materials_marked = True
        material.use_nodes = True
        material.pop(PROP_MATERIAL_WRITER, None)  # no longer the exporter's (material_handoff.py)
        plan = template_plan_for_submaterial(submaterial)
        translated = plan.template_key != "nodraw" and self._build_translated_material(
            material, submaterial, palette, plan, ui_image_path, sidecar.source_material_path
        )
        missing_cause = None if plan.template_key == "nodraw" else self._missing_data_cause(submaterial, translated)
        if translated:
            pass  # built from the shader graph of its variant (importer/translated.py)
        elif missing_cause is not None:
            # Data the game does not have, or a retired family: the shared group (importer/missing_data.py).
            self._build_missing_data_material(material, submaterial, missing_cause)
        elif plan.template_key == "nodraw" or hidden_when_untranslated(submaterial, translated):
            # An untranslated inactive decal is NoDraw too: no report entry (importer/missing_data.py).
            self._translated_state()["report"].pop(material.name, None)
            self._build_nodraw_material(material)
        elif plan.template_key == "effects":
            # Ping and VFX_Transparent, the excluded families with a template of their own.
            self._build_glow_surface(material, submaterial, plan)
        else:
            # Only an excluded family (importer/missing_data.py) gets here: the others
            # have the missing-data group in place of a hand-made shader.
            self._build_principled_material(material, submaterial, palette, plan)

        if not translated and missing_cause is None:  # these builders arrange their own tree
            material.pop(PROP_TRANSLATED_VARIANT, None)
            self._apply_material_node_layout(material)
        self._sweep_unreachable_nodes(material)
        self._report_missing_palette_finish(material, palette)

        if missing_cause is not None:
            material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_MISSING_DATA
        else:
            material[PROP_MATERIAL_SOURCE] = MATERIAL_BUILT_TRANSLATED if translated else MATERIAL_BUILT_HAND_PORT
        material[PROP_SHADER_FAMILY] = submaterial.shader_family
        material[PROP_TEMPLATE_KEY] = plan.template_key
        material[PROP_PALETTE_ID] = palette_key
        material[PROP_PALETTE_SCOPE] = self._palette_scope(palette)
        material[PROP_MATERIAL_SIDECAR] = _canonical_material_sidecar_path(sidecar_path, sidecar)
        material[PROP_MATERIAL_IDENTITY] = material_identity
        material[PROP_SUBMATERIAL_JSON] = json.dumps(submaterial.raw, sort_keys=True)
        material[PROP_SURFACE_SHADER_MODE] = SURFACE_SHADER_MODE_PRINCIPLED
        material[PROP_HAS_POM] = bool(
            submaterial.decoded_feature_flags.has_parallax_occlusion_mapping
        )
        # A relief-only POM decal multiplies the surface below it (WOR-1378). Its test reads
        # the properties above, so it runs after them.
        if translated and self._relief_pom_multiplies_host(material) and relief_pom_multiply_overlay(material):
            if submaterial.shader_family == "MeshDecal":
                self._cut_relief_decal_at_hull_edge(material)
            self._sweep_unreachable_nodes(material)

    def _rebuild_for_palette(self, material: bpy.types.Material, palette: PaletteRecord) -> bool:
        """Build ``material`` again, in place, with another palette (WOR-3115).

        Its objects and slots stay as they are. The identity becomes the one of the
        new palette, so a later refresh does not take it for the old palette's.
        False when the package has no sidecar of the material."""
        sidecar_path = _string_prop(material, PROP_MATERIAL_SIDECAR)
        sidecar = self.package.load_material_sidecar(sidecar_path)
        if sidecar is None:
            return False
        submaterial = SubmaterialRecord.from_value(json.loads(material[PROP_SUBMATERIAL_JSON]))
        identity = _material_identity(sidecar_path, sidecar, submaterial, palette, self._palette_scope(palette))
        # A screen's image is a part of its identity (``material_for_submaterial``).
        _, marker, ui_image_path = (_string_prop(material, PROP_MATERIAL_IDENTITY) or "").partition("|ui:")
        self._build_managed_material(
            material, sidecar_path, sidecar, submaterial, palette, identity + marker + ui_image_path,
            ui_image_path=ui_image_path or None,
        )
        return True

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

