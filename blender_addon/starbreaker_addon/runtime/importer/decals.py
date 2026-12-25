"""Decal/stencil and shadow-wiring helpers for ``PackageImporter``.

Extracted from ``runtime/_legacy.py``. Owns:

* Virtual-tint palette decal defaults (``_virtual_tint_palette_decal_defaults``).
* Surface→Output shadow and back-face wrapper wiring
  (``_plan_casts_no_shadows``, ``_engine_culls_back_faces``,
  ``_wire_surface_shader_to_output``, ``_shadowless_surface_output``) and the
  EEVEE shadow-pass cull flag of a back-face-culled material
  (``_sync_eevee_backface_shadow_culling``).
* Primary-surface-node introspection used by the export pipeline
  (``_primary_surface_node``, ``_is_shadow_wrapper_mix``).

Cross-mixin calls (``self._palette_group_node``, ``self._palette_color_socket``,
``self._ensure_runtime_shadowless_wrapper_group``) resolve via composed MRO.
"""

from __future__ import annotations

from typing import Any

import bpy

from ...manifest import PaletteRecord, SubmaterialRecord
from ...palette import palette_decal_texture
from ..node_utils import _input_socket, _output_socket, _refresh_group_node_sockets
from ..record_utils import (
    _authored_attribute_triplet,
    _optional_float_public_param,
    _public_param_triplet,
    _resolved_submaterial_palette_color,
)
from .relief_pom_kind import illum_pom_payload_is_relief_only, mesh_decal_pom_payload_is_control_only

BACKFACE_CULL_GROUP = "StarBreaker Runtime Backface Cull"


def _engine_culls_back_faces(submaterial: SubmaterialRecord | None) -> bool:
    """True when the sidecar says the engine culls this material's back faces.

    ``alpha_config.cull_back`` is the exporter's verdict: the MTL lacks 2SIDED and the
    variant's technique draws with ``CullMode = Back``. ``two_sided`` alone is not the
    rule (a HairPBR card has two_sided false and CullMode = None). An export without
    ``cull_back`` keeps both sides.
    """
    raw = getattr(submaterial, "raw", None) or {}
    alpha_config = raw.get("alpha_config")
    return isinstance(alpha_config, dict) and alpha_config.get("cull_back") is True


def _is_painted_decal(submaterial: SubmaterialRecord | None) -> bool:
    """True for a decal that draws its own surface and can float past the edge of the hull.

    That is each ``MeshDecal`` (WOR-3420) and each ``Illum`` decal with its own opacity map and
    no POM: the game may author it as a flat card over a curved skin (WOR-3331). A relief decal
    is not in the set: it multiplies the paint below it with its own active output, and Cycles
    would draw the decal's own surface instead (``_cut_relief_decal_at_hull_edge``).
    """
    if submaterial is None:
        return False
    if submaterial.shader_family == "MeshDecal":
        return not mesh_decal_pom_payload_is_control_only(submaterial.raw)
    if submaterial.shader_family != "Illum":
        return False
    flags = submaterial.decoded_feature_flags
    if not flags.has_decal or flags.has_parallax_occlusion_mapping or "DECAL_OPACITY_MAP" not in flags.tokens:
        return False
    return not illum_pom_payload_is_relief_only(submaterial.raw)


class DecalsMixin:
    """Decal/stencil sources and shadow-wrapper wiring for ``PackageImporter``."""

    def _has_palette_decal_texture(self, palette: PaletteRecord | None) -> bool:
        return (
            palette is not None
            and self.package.resolve_path(palette_decal_texture(palette)) is not None
        )

    # ------------------------------------------------------------------
    # Virtual-tint palette decal sources
    # ------------------------------------------------------------------
    def _virtual_tint_palette_decal_defaults(
        self,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        *,
        has_decal_texture: bool = True,
    ) -> tuple[tuple[float, float, float], float]:
        color = (
            _public_param_triplet(
                submaterial,
                "StencilDiffuseColor1",
                "StencilDiffuse1",
                "StencilTintColor",
                "TintColor",
                "StencilDiffuseColor",
            )
            or _resolved_submaterial_palette_color(submaterial, palette)
            or _authored_attribute_triplet(submaterial, "Diffuse")
            or (1.0, 1.0, 1.0)
        )
        alpha = _optional_float_public_param(
            submaterial, "StencilOpacity", "DecalDiffuseOpacity", "DecalAlphaMult"
        )
        if alpha is None:
            flags = submaterial.decoded_feature_flags
            is_decal_surface = (
                submaterial.shader_family == "MeshDecal"
                or flags.has_decal
                or flags.has_stencil_map
            )
            if is_decal_surface and not has_decal_texture:
                alpha = 0.0
            else:
                alpha = 0.85 if submaterial.shader_family == "MeshDecal" else 0.5
        return color, max(0.0, min(1.0, alpha))

    # ------------------------------------------------------------------
    # Shadow-ray wrapper wiring
    # ------------------------------------------------------------------
    def _primary_surface_node(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        output: bpy.types.Node | None,
    ) -> bpy.types.Node | None:
        if output is None:
            return None

        surface_input = _input_socket(output, "Surface")
        if surface_input is None or not surface_input.is_linked:
            return None

        primary_node = next(
            (
                link.from_node
                for link in links
                if link.to_node == output and link.to_socket == surface_input
            ),
            None,
        )
        if primary_node is None:
            return None

        if self._is_shadow_wrapper_mix(primary_node):
            shader_input = primary_node.inputs[2]
            if shader_input.is_linked:
                return shader_input.links[0].from_node

        return primary_node

    def _is_shadow_wrapper_mix(self, node: bpy.types.Node | None) -> bool:
        if node is None or node.bl_idname != "ShaderNodeMixShader":
            return False

        factor_input = node.inputs[0]
        transparent_input = node.inputs[1]
        shader_input = node.inputs[2]
        if (
            not factor_input.is_linked
            or not transparent_input.is_linked
            or not shader_input.is_linked
        ):
            return False

        return (
            factor_input.links[0].from_node.bl_idname == "ShaderNodeLightPath"
            and transparent_input.links[0].from_node.bl_idname == "ShaderNodeBsdfTransparent"
        )

    def _plan_casts_no_shadows(
        self, plan: Any, submaterial: SubmaterialRecord | None = None
    ) -> bool:
        template_key = getattr(plan, "template_key", "")
        # ``decal_stencil`` is always a thin overlay — never cast shadows.
        if template_key == "decal_stencil":
            return True
        if submaterial is not None and submaterial.shader_family == "MeshDecal":
            return True
        # ``parallax_pom`` is used both for genuine POM decals (thin
        # overlays that should let host shadows through) and for opaque
        # HardSurface panels that happen to use POM for surface detail.
        # Only the former should be shadowless; opaque POM panels that
        # self-shadow properly render much darker and closer to the
        # in-game look (otherwise shadow rays pass through and Cycles
        # GI lifts the surface to a uniform mid-grey even when the
        # palette tint is near-black).
        if template_key == "parallax_pom" and submaterial is not None:
            flags = submaterial.decoded_feature_flags
            if flags.has_decal or flags.has_stencil_map:
                return True
            if submaterial.shader_family == "MeshDecal":
                return True
            return False
        # Legacy behaviour for callers that invoke without a submaterial
        # (early bring-up paths) — preserve the historical default.
        if template_key == "parallax_pom":
            return True
        return False

    def _wire_surface_shader_to_output(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        surface_shader: Any,
        output_node: bpy.types.Node,
        plan: Any,
        submaterial: SubmaterialRecord | None = None,
    ) -> None:
        """Link *surface_shader* to *output_node*'s Surface socket.

        If ``_plan_casts_no_shadows(plan, submaterial)`` is True, insert the
        shared ``StarBreaker Runtime Shadowless Wrapper`` group so the
        surface becomes invisible to shadow rays while preserving top-level
        graph hygiene. A material whose sidecar has ``alpha_config.cull_back``
        then goes through ``StarBreaker Runtime Backface Cull``: the engine
        draws it with ``CullMode = Back`` (WOR-1379). Otherwise link directly.

        A painted decal also gets a second output, for Cycles only, that hides the part with
        no surface behind it (WOR-3353).
        """
        if surface_shader is None:
            return
        wrappers = []
        if self._plan_casts_no_shadows(plan, submaterial):
            wrappers.append((self._ensure_runtime_shadowless_wrapper_group(), "StarBreaker Shadowless"))
        if _engine_culls_back_faces(submaterial):
            wrappers.append((self._ensure_runtime_backface_cull_group(), "StarBreaker Backface Cull"))
        for step, (group, label) in enumerate(wrappers):
            wrapper = nodes.new("ShaderNodeGroup")
            wrapper.node_tree = group
            _refresh_group_node_sockets(wrapper)
            wrapper.location = (output_node.location.x - 180 * (len(wrappers) - step), output_node.location.y - 140)
            wrapper.label = label
            links.new(surface_shader, wrapper.inputs["Shader"])
            surface_shader = wrapper.outputs["Shader"]
        links.new(surface_shader, output_node.inputs[0])
        if _is_painted_decal(submaterial):
            self._add_cycles_edge_output(nodes, links, surface_shader, output_node)

    def _add_cycles_edge_output(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        shader: Any,
        output_node: bpy.types.Node,
        camera_mix: bpy.types.Node | None = None,
    ) -> None:
        """Add an output for Cycles only that draws *shader* where a surface is behind it.

        *output_node* keeps the decal whole: EEVEE's ray is in screen space and finds nothing
        behind any decal, so there the test would hide them all. *camera_mix* is the Mix Shader
        that draws *shader* only for a camera ray on the decal: its copy goes around the test,
        so Cycles casts no extra ray for the other hits.
        """
        if not hasattr(bpy.types, "ShaderNodeRaycast"):
            return  # an older Blender (the add-on allows 4.2): the decal shows past the edge
        x, y = output_node.location.x, output_node.location.y - 280
        edge = nodes.new("ShaderNodeGroup")
        edge.node_tree = self._ensure_runtime_decal_card_edge_group()
        _refresh_group_node_sockets(edge)
        edge.location = (x, y)
        edge.label = "StarBreaker Decal Card Edge"
        links.new(shader, edge.inputs["Shader"])
        drawn = edge.outputs["Shader"]
        if camera_mix is not None:
            mix = nodes.new("ShaderNodeMixShader")
            mix.location = (x + 180, y)
            mix.label = camera_mix.label
            for index in (0, 1):
                links.new(camera_mix.inputs[index].links[0].from_socket, mix.inputs[index])
            links.new(drawn, mix.inputs[2])
            drawn = mix.outputs[0]
        cycles_output = nodes.new("ShaderNodeOutputMaterial")
        cycles_output.target = "CYCLES"
        cycles_output.is_active_output = False
        cycles_output.location = (x + 360, y)
        links.new(drawn, cycles_output.inputs[0])

    def _cut_relief_decal_at_hull_edge(self, material: bpy.types.Material) -> None:
        """Cut a relief decal at the edge of the hull in Cycles (WOR-3420; ``Illum`` too, WOR-3745).

        *material* is the multiply overlay (``relief_pom_overlay.py``) or the host clone
        (``relief_pom_host_material.py``). In both, the active output draws a Mix Shader:
        clear, or the decal for a camera ray.
        """
        tree = material.node_tree
        output = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial" and n.is_active_output)
        camera_mix = output.inputs[0].links[0].from_node
        shader = camera_mix.inputs[2].links[0].from_socket
        self._add_cycles_edge_output(tree.nodes, tree.links, shader, output, camera_mix)

    @staticmethod
    def _sync_eevee_backface_shadow_culling(material: bpy.types.Material) -> None:
        """Cull the light's back faces in EEVEE's shadow pass when the material carries
        the Backface Cull group.

        EEVEE renders shadows from the light (Cycles traces from the point to the light);
        the group tells the two apart by ``Ray Depth`` (WOR-2450). The flag makes EEVEE
        cull the faces that the light sees from behind also with
        ``use_transparent_shadow`` off, as the engine's ``CullMode = Back`` shadow pass
        does. Cycles ignores the flag (WOR-2445).
        """
        if not hasattr(material, "use_backface_culling_shadow"):
            return
        node_tree = getattr(material, "node_tree", None)
        material.use_backface_culling_shadow = node_tree is not None and any(
            node.bl_idname == "ShaderNodeGroup"
            and getattr(getattr(node, "node_tree", None), "name", "") == BACKFACE_CULL_GROUP
            for node in node_tree.nodes
        )

    def _shadowless_surface_output(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        surface_shader: Any,
    ) -> Any:
        light_path = nodes.new("ShaderNodeLightPath")
        transparent = nodes.new("ShaderNodeBsdfTransparent")
        mix = nodes.new("ShaderNodeMixShader")
        shadow_ray = _output_socket(light_path, "Is Shadow Ray")
        if shadow_ray is None:
            return surface_shader
        links.new(shadow_ray, mix.inputs[0])
        links.new(surface_shader, mix.inputs[1])
        links.new(transparent.outputs[0], mix.inputs[2])
        return mix.outputs[0]
