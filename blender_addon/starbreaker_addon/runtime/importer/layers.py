"""Layer/wear/iridescence/detail/stencil-overlay helpers for ``PackageImporter``.

Extracted from ``runtime/_legacy.py``. Owns:

* Manifest layer surface group connection
  (``_connect_manifest_layer_surface_group``, ``_connect_layer_surface_group``,
  ``_link_group_input``).
* Detail texture wiring (``_detail_texture_channels``).
* HardSurface stencil overlay (``_hard_surface_stencil_overlay_sockets``).
* Wear/damage factor sockets (``_wear_strength``,
  ``_layered_wear_factor_socket``, ``_layered_damage_factor_socket``,
  ``_mix_layered_base_color``, ``_mix_layered_roughness``,
  ``_layered_wear_layer``, ``_layer_color_socket``, ``_layer_roughness_socket``).
* HardSurface angle/iridescence helpers (``_hard_surface_angle_factor_socket``,
  ``_iridescence_ramp_color_socket``).

All cross-mixin calls resolve via composed MRO; module-level helpers and
dataclasses still living in ``_legacy.py`` (``LayerSurfaceSockets``,
``StencilOverlaySockets``, ``SocketRef``) are pulled in via the lazy
``_legacy_attr`` shim.
"""

from __future__ import annotations

from typing import Any

import bpy

from ...manifest import LayerManifestEntry, PaletteRecord, SubmaterialRecord
from ..constants import SCENE_WEAR_STRENGTH_PROP
from ..paint_table import has_paint_table
from ..record_utils import (
    _mean_triplet,
)


def _stencil_override_selection(
    tint_override: float,
    *,
    is_virtual: bool,
    tint_1: tuple[float, float, float] | None,
    tint_2: tuple[float, float, float] | None,
    tint_3: tuple[float, float, float] | None,
    specular_1: tuple[float, float, float] | None,
    specular_2: tuple[float, float, float] | None,
    specular_3: tuple[float, float, float] | None,
    stencil_glossiness: float | None,
) -> tuple[tuple[float, float, float], tuple[float, float, float] | None, float, float]:
    """Resolve the single-tint stencil override settings.

    `StencilTintOverride` behaves like a tint-slot selector. For non-virtual
    HardSurface stencils, a selected tint that is still the neutral white
    default and has no authored gloss/specular should not create a diffuse
    color overlay; the stencil still remains useful as a factor source for the
    roughness path.
    """

    selected_index = int(round(float(tint_override)))
    if selected_index not in (1, 2, 3):
        selected_index = 1
    tint_options = (tint_1, tint_2, tint_3)
    specular_options = (specular_1, specular_2, specular_3)
    selected_tint = tint_options[selected_index - 1] or (1.0, 1.0, 1.0)
    selected_specular = specular_options[selected_index - 1]

    tint_is_neutral = all(abs(component - 1.0) <= 0.01 for component in selected_tint)
    has_selected_specular = (
        selected_specular is not None and (_mean_triplet(selected_specular) or 0.0) > 0.0
    )
    has_selected_gloss = stencil_glossiness is not None and stencil_glossiness > 0.0
    color_enable = 1.0
    tone_mode = 0.0
    if not is_virtual and tint_is_neutral and not has_selected_specular and not has_selected_gloss:
        color_enable = 0.0
        tone_mode = 1.0

    return selected_tint, selected_specular, color_enable, tone_mode


class LayersMixin:
    """Layer/wear/detail/stencil/iridescence wiring for ``PackageImporter``."""

    # ------------------------------------------------------------------
    # Manifest layer surface group plumbing
    # ------------------------------------------------------------------
    # ------------------------------------------------------------------
    # Detail texture wiring
    # ------------------------------------------------------------------
    # ------------------------------------------------------------------
    # Wear / damage / iridescence / angle factor sockets
    # ------------------------------------------------------------------
    def _wear_strength(self) -> float:
        """The wear of the package when it has a paint table, else the one of the scene."""
        if has_paint_table(self.package_root):
            from ..package_settings import package_wear

            return package_wear(self.package_root)
        raw_value = getattr(self.context.scene, SCENE_WEAR_STRENGTH_PROP, 0.0)
        try:
            value = float(raw_value)
        except (TypeError, ValueError):
            value = 0.0
        return max(0.0, min(1.0, value))

    def _mix_layered_base_color(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        base_socket: Any,
        wear_factor_socket: Any,
    ) -> Any:
        layer_color = self._layer_color_socket(nodes, submaterial, palette, x=40, y=320)
        if wear_factor_socket is None:
            return base_socket or layer_color
        if base_socket is None:
            return layer_color
        if layer_color is None:
            return base_socket

        mix = nodes.new("ShaderNodeMixRGB")
        mix.location = (320, 160)
        mix.blend_type = "MIX"
        links.new(wear_factor_socket, mix.inputs[0])
        self._link_color_output(base_socket, mix.inputs[1])
        self._link_color_output(layer_color, mix.inputs[2])
        return mix.outputs[0]

    def _mix_layered_roughness(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        submaterial: SubmaterialRecord,
        base_source: Any,
        wear_factor_socket: Any,
        *,
        default_value: float,
    ) -> Any:
        layer_source = self._layer_roughness_socket(nodes, submaterial, x=80, y=-500)
        if wear_factor_socket is None:
            return base_source or layer_source
        if base_source is None:
            base_source = self._value_socket(nodes, default_value, x=260, y=-120)
        if layer_source is None:
            return base_source

        mix = nodes.new("ShaderNodeMix")
        mix.location = (320, -260)
        if hasattr(mix, "data_type"):
            mix.data_type = "FLOAT"
        links.new(wear_factor_socket, mix.inputs[0])
        links.new(base_source, mix.inputs[2])
        links.new(layer_source, mix.inputs[3])
        return mix.outputs[0]

    def _layered_wear_layer(
        self, submaterial: SubmaterialRecord
    ) -> LayerManifestEntry | None:
        if len(submaterial.layer_manifest) > 1:
            return submaterial.layer_manifest[1]
        if submaterial.layer_manifest:
            return submaterial.layer_manifest[0]
        return None

    def _layer_color_socket(
        self,
        nodes: bpy.types.Nodes,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        *,
        x: int,
        y: int,
    ) -> Any:
        wear_layer = self._layered_wear_layer(submaterial)
        layer = (
            wear_layer if wear_layer is not None and wear_layer.diffuse_export_path else None
        )
        if layer is None:
            layer = next(
                (item for item in submaterial.layer_manifest if item.diffuse_export_path), None
            )
        if layer is None:
            return None

        source = self._image_node(nodes, layer.diffuse_export_path, x=x, y=y, is_color=True)
        if source is None:
            return None
        output = source.outputs[0]

        if layer.tint_color is not None and any(
            abs(channel - 1.0) > 1e-6 for channel in layer.tint_color
        ):
            tint = nodes.new("ShaderNodeRGB")
            tint.location = (x, y - 160)
            tint.outputs[0].default_value = (*layer.tint_color, 1.0)
            mix = nodes.new("ShaderNodeMixRGB")
            mix.location = (x + 180, y)
            mix.inputs[0].default_value = 1.0
            self._link_color_output(output, mix.inputs[1])
            self._link_color_output(tint.outputs[0], mix.inputs[2])
            output = mix.outputs[0]

        if layer.palette_channel is not None and palette is not None:
            palette_socket = self._palette_color_socket(
                nodes, palette, layer.palette_channel.name, x=x, y=y - 320
            )
            mix = nodes.new("ShaderNodeMixRGB")
            mix.location = (x + 360, y)
            mix.blend_type = "MULTIPLY"
            mix.inputs[0].default_value = 1.0
            self._link_color_output(output, mix.inputs[1])
            self._link_color_output(palette_socket, mix.inputs[2])
            output = mix.outputs[0]

        return output

    def _layer_roughness_socket(
        self,
        nodes: bpy.types.Nodes,
        submaterial: SubmaterialRecord,
        *,
        x: int,
        y: int,
    ) -> Any:
        wear_layer = self._layered_wear_layer(submaterial)
        layer = None
        if wear_layer is not None and (
            (wear_layer.roughness_texture is not None and wear_layer.roughness_texture.export_path)
            or wear_layer.roughness_export_path
            or any(
                texture.alpha_semantic == "smoothness" and texture.export_path
                for texture in wear_layer.texture_slots
            )
        ):
            layer = wear_layer
        if layer is None:
            layer = next(
                (
                    item
                    for item in submaterial.layer_manifest
                    if (item.roughness_texture is not None and item.roughness_texture.export_path)
                    or item.roughness_export_path
                    or any(
                        texture.alpha_semantic == "smoothness" and texture.export_path
                        for texture in item.texture_slots
                    )
                ),
                None,
            )
        if layer is None:
            return None
        if layer.roughness_texture is not None and layer.roughness_texture.export_path:
            roughness_socket, is_smoothness = self._roughness_socket_for_texture_reference(
                nodes,
                layer.roughness_texture,
                x=x,
                y=y,
            )
            if roughness_socket is not None:
                if is_smoothness:
                    return self._invert_value_socket(nodes, roughness_socket, x=x + 180, y=y)
                return roughness_socket
        roughness_export_path = layer.roughness_export_path
        if roughness_export_path:
            roughness_socket = self._metallic_roughness_green_socket(
                nodes,
                roughness_export_path,
                x=x,
                y=y,
            )
            if roughness_socket is not None:
                return roughness_socket
        smoothness_texture = next(
            (
                texture
                for texture in layer.texture_slots
                if texture.alpha_semantic == "smoothness" and texture.export_path
            ),
            None,
        )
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
