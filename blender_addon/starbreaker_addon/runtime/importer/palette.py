"""Palette wiring helpers for ``PackageImporter``.

Extracted from ``runtime/_legacy.py``. Owns:

* The per-package ``StarBreaker Palette ...`` group builder, its
  decal-tint adaptor sub-group, and the per-material instance node.
* Per-channel socket lookups (``_palette_color_socket`` etc.) used by
  every other builder/mixin to source palette outputs.
* Post-build palette rewiring helpers
  (``_apply_palette_to_material``, ``_rewire_layer_palette_channels``,
  layer/hard-surface/virtual-tint palette default updaters,
  ``_apply_material_palette_tint``).
* The palette of the decal copies after a paint switch
  (``drawn_host_slots``, ``repaint_decal_copies``).
* The report of a palette finish that a material reads and the package
  does not have (``_report_missing_palette_finish``).

All cross-mixin calls (``self._image_node``,
``self._virtual_tint_palette_decal_defaults``, ``self._palette_scope``,
``self._multiply_color_socket``, ``self._set_socket_default``) resolve via
the composed ``PackageImporter`` MRO; they live in other mixins that the
class also inherits.

Module-level helpers still living in ``_legacy.py``
(``_palette_group_name``, ``_safe_identifier``,
``_palette_decal_or_fallback``, ``_palette_group_signature``,
``_palette_has_iridescence``) are pulled in via the lazy
``_legacy_attr`` shim so this module loads cleanly even when
``_legacy.py`` is being initialised at import time.
"""

from __future__ import annotations

import json
from typing import Any

import bpy

from ...manifest import PaletteRecord, SubmaterialRecord
from ...palette import (
    palette_color,
    palette_decal_color,
    palette_decal_texture,
    palette_finish_glossiness_factor,
    palette_finish_missing,
    palette_finish_specular,
)
from ..constants import (
    PROP_DECAL_HOST_MATERIAL_NAME,
    PROP_DECAL_PROJECTOR,
    PROP_PALETTE_FINISH_REPORT,
    PROP_PALETTE_ID,
    PROP_SUBMATERIAL_JSON,
)
from ..node_utils import _input_socket, _output_socket, _refresh_group_node_sockets, new_node
from ..package_ops import _string_prop
from ..paint_table import is_table_material
from ..palette_utils import (
    _palette_channel_has_iridescence,
    _palette_decal_or_fallback,
    _palette_group_signature,
    _palette_has_iridescence,
)
from ..receiver_groups import value_nodes
from .shared_groups import TINT_DECAL_ADAPTOR_GROUP, tree_to_rebuild
from .slot_ids import is_decal_host_variant
from .utils import _palette_group_name, _safe_identifier


#: Palette group output -> the stencil channel of its decal colour. The names
#: are ``shader_graph_plan.palette_output`` of the part ``decal``.
_DECAL_COLOR_OUTPUTS = {"Decal Red": "red", "Decal Green": "green", "Decal Blue": "blue"}


class PaletteMixin:
    """``PackageImporter`` mixin owning palette node groups and palette wiring."""

    # ------------------------------------------------------------------
    # Per-material palette application (post-build pass)
    # ------------------------------------------------------------------
    def _apply_palette_to_material(
        self,
        material: bpy.types.Material,
        palette: PaletteRecord,
        palette_group: bpy.types.ShaderNodeTree,
    ) -> None:
        node_tree = material.node_tree
        if node_tree is None:
            return

        palette_node: bpy.types.Node | None = None
        for node in value_nodes(material):
            if node.bl_idname != "ShaderNodeGroup":
                continue
            node_tree_name = getattr(getattr(node, "node_tree", None), "name", "")
            if node_tree_name.startswith("StarBreaker Palette "):
                if node.node_tree != palette_group:  # the decals on one material share the node, and a write updates all
                    node.node_tree = palette_group
                    node.label = f"StarBreaker Palette {palette.id}"
                palette_node = node
                continue
            if node_tree_name.startswith("StarBreaker Runtime LayerSurface"):
                self._update_layer_surface_palette_defaults(node, palette)
            if node_tree_name.startswith("StarBreaker Runtime HardSurface"):
                self._update_runtime_hard_surface_palette_defaults(node, palette)

        if palette_node is not None:
            self._rewire_layer_palette_channels(material, palette, palette_node)

        self._update_virtual_tint_palette_decal_nodes(material, palette)
        material[PROP_PALETTE_ID] = palette.id
        self._report_missing_palette_finish(material, palette)

    @staticmethod
    def drawn_host_slots(package_root: bpy.types.Object) -> dict[str, tuple[bpy.types.Object, int]]:
        """Material name -> (object, slot index) that draws it, for materials that are not decal copies."""
        slots: dict[str, tuple[bpy.types.Object, int]] = {}
        for obj in package_root.children_recursive:
            if obj.get(PROP_DECAL_PROJECTOR) is not None:
                continue
            for index, slot in enumerate(obj.material_slots):
                if slot.material is not None and not is_decal_host_variant(slot.material):
                    slots.setdefault(slot.material.name, (obj, index))
        return slots

    def repaint_decal_copies(
        self, package_root: bpy.types.Object, slots_before: dict[str, tuple[bpy.types.Object, int]]
    ) -> None:
        """Give each decal copy of a material its palette after a paint switch (WOR-3588).

        A decal-host clone and a projected-decal material are copies: a colour-only paint
        recolours them with the material. The rebuild on the way back does not: it finds a
        clone by the key of its base, which has no palette, and skips a projected decal.

        A copy that records its host material takes the palette of that host, which can be on
        another part. Any other copy takes the palette of its object (a projected decal: of its
        receiver). ``slots_before`` is ``drawn_host_slots`` from before the switch: a slot that
        draws another material now is still the host, and the copy records the new name."""
        slots_now = self.drawn_host_slots(package_root)
        for obj in package_root.children_recursive:
            projected = obj.get(PROP_DECAL_PROJECTOR) is not None
            for slot in obj.material_slots:
                material = slot.material
                if material is None or not (projected or is_decal_host_variant(material)):
                    continue
                if is_table_material(self, material):  # the exporter's, for one paint of its table
                    continue
                source = obj.parent if projected else obj
                host_name = _string_prop(material, PROP_DECAL_HOST_MATERIAL_NAME)
                if host_name is not None:
                    host, index = slots_now.get(host_name) or slots_before.get(host_name) or (None, 0)
                    source = host.material_slots[index].material if host is not None else None
                    if source is None:
                        continue
                    material[PROP_DECAL_HOST_MATERIAL_NAME] = source.name
                palette_id = _string_prop(source, PROP_PALETTE_ID)
                palette = self.package.palettes.get(palette_id) if palette_id is not None else None
                if palette is not None and material.get(PROP_PALETTE_ID) != palette.id:
                    self._apply_palette_to_material(material, palette, self._ensure_palette_group(palette))

    def _report_missing_palette_finish(
        self,
        material: bpy.types.Material,
        palette: PaletteRecord | None,
    ) -> None:
        """Record on the package root the finish parts that this material reads from
        the palette group and that the package has no value for, and print them.

        The palette group has no value node for such a part. Its output then gives
        the default of the interface socket: 0.0 for a gloss, black for a specular.
        ``StarBreaker Runtime LayerSurface`` does not apply a missing gloss (its
        ``Palette Gloss Weight`` is 0) and adds a black specular, which is no
        change. The mesh-decal host clone gets roughness 1.0 and a black specular
        tint. Only a new export of the package gives the value."""
        read = [
            socket.name
            for node in value_nodes(material)
            if node.bl_idname == "ShaderNodeGroup"
            and getattr(getattr(node, "node_tree", None), "name", "").startswith("StarBreaker Palette ")
            for socket in node.outputs
            if socket.is_linked
        ]
        missing = palette_finish_missing(palette, read) if palette is not None else []
        package_root = getattr(self, "package_root", None)
        if package_root is not None and (missing or package_root.get(PROP_PALETTE_FINISH_REPORT)):
            try:
                report = dict(json.loads(package_root.get(PROP_PALETTE_FINISH_REPORT) or "{}"))
            except (ValueError, TypeError):
                report = {}
            report.pop(material.name, None)
            if missing:
                report[material.name] = {"palette": palette.id, "missing": missing}
            if report:
                package_root[PROP_PALETTE_FINISH_REPORT] = json.dumps(report, sort_keys=True)
            else:
                del package_root[PROP_PALETTE_FINISH_REPORT]
        if missing:
            print(
                f"StarBreaker: material {material.name} reads the {', '.join(missing)} of palette {palette.id}. "
                "The package has no value for it, so the add-on does not apply it, or applies gloss 0 or a black specular. Export the package again."
            )

    def _rewire_layer_palette_channels(
        self,
        material: bpy.types.Material,
        palette: PaletteRecord,
        palette_node: bpy.types.Node,
    ) -> None:
        payload = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(payload, str):
            return
        try:
            SubmaterialRecord.from_value(json.loads(payload))
        except Exception:
            return
        node_tree = material.node_tree
        if node_tree is None:
            return
        channel_socket_name = {
            "primary": "Primary",
            "secondary": "Secondary",
            "tertiary": "Tertiary",
            "glass": "Glass Color",
        }
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            node_tree_name = getattr(getattr(node, "node_tree", None), "name", "")
            if not node_tree_name.startswith("StarBreaker Runtime LayerSurface"):
                continue
            finish_channel = node.get("starbreaker_palette_finish_channel")
            if not isinstance(finish_channel, str) or finish_channel not in channel_socket_name:
                continue
            target_socket_name = channel_socket_name.get(finish_channel, "Primary")
            palette_color_input = _input_socket(node, "Palette Color")
            if palette_color_input is None:
                continue
            current_source = (
                palette_color_input.links[0].from_socket.name
                if palette_color_input.is_linked
                else None
            )
            if current_source == target_socket_name:
                continue
            if palette_color_input.is_linked:
                node_tree.links.remove(palette_color_input.links[0])
            source_socket = _output_socket(palette_node, target_socket_name)
            if source_socket is not None:
                node_tree.links.new(source_socket, palette_color_input)

    def _update_layer_surface_palette_defaults(
        self,
        group_node: bpy.types.Node,
        palette: PaletteRecord,
    ) -> None:
        from ..record_utils import _mean_triplet

        channel_name = group_node.get("starbreaker_palette_finish_channel")
        if not isinstance(channel_name, str) or channel_name not in {
            "primary",
            "secondary",
            "tertiary",
            "glass",
        }:
            palette_color_input = _input_socket(group_node, "Palette Color")
            if palette_color_input is None or not palette_color_input.is_linked:
                return

            source_socket_name = palette_color_input.links[0].from_socket.name
            channel_name = {
                "Primary": "primary",
                "Secondary": "secondary",
                "Tertiary": "tertiary",
                "Glass Color": "glass",
            }.get(source_socket_name)
        if channel_name is None:
            return

        glossiness = palette_finish_glossiness_factor(palette, channel_name)
        # No palette gloss in the package: weight 0, the group does not apply it.
        self._set_socket_default(
            _input_socket(group_node, "Palette Glossiness"),
            glossiness if glossiness is not None else 1.0,
        )
        self._set_socket_default(
            _input_socket(group_node, "Palette Gloss Weight"),
            0.0 if glossiness is None else 1.0,
        )
        self._set_socket_default(
            _input_socket(group_node, "Palette Specular"),
            _mean_triplet(palette_finish_specular(palette, channel_name)) or 0.0,
        )

    def _update_runtime_hard_surface_palette_defaults(
        self,
        group_node: bpy.types.Node,
        palette: PaletteRecord,
    ) -> None:
        if not bool(group_node.get("starbreaker_angle_shift_enabled", False)):
            return
        channel_name = group_node.get("starbreaker_angle_shift_channel")
        if isinstance(channel_name, str) and channel_name:
            iridescence_active = _palette_channel_has_iridescence(palette, channel_name)
        else:
            iridescence_active = _palette_has_iridescence(palette)
        factor_socket = _input_socket(group_node, "Iridescence Factor")
        if factor_socket is not None and hasattr(factor_socket, "default_value"):
            factor_socket.default_value = 1.0 if iridescence_active else 0.0

    def _update_virtual_tint_palette_decal_nodes(
        self,
        material: bpy.types.Material,
        palette: PaletteRecord,
    ) -> None:
        node_tree = material.node_tree
        if node_tree is None:
            return

        color_node = next(
            (
                node
                for node in node_tree.nodes
                if node.bl_idname == "ShaderNodeRGB"
                and getattr(node, "name", "") == "STARBREAKER_VIRTUAL_TINT_PALETTE_DECAL_COLOR"
            ),
            None,
        )
        alpha_node = next(
            (
                node
                for node in node_tree.nodes
                if node.bl_idname == "ShaderNodeValue"
                and getattr(node, "name", "") == "STARBREAKER_VIRTUAL_TINT_PALETTE_DECAL_ALPHA"
            ),
            None,
        )
        if color_node is None and alpha_node is None:
            return

        payload = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(payload, str):
            return
        try:
            submaterial = SubmaterialRecord.from_value(json.loads(payload))
        except Exception:
            return

        color, alpha = self._virtual_tint_palette_decal_defaults(
            submaterial,
            palette,
            has_decal_texture=self._has_palette_decal_texture(palette),
        )
        if color_node is not None:
            color_node.outputs[0].default_value = (*color, 1.0)
        if alpha_node is not None:
            alpha_node.outputs[0].default_value = alpha

    # ------------------------------------------------------------------
    # Per-material palette tint helper
    # ------------------------------------------------------------------
    def _apply_material_palette_tint(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        color_socket: Any,
        *,
        x: int,
        y: int,
    ) -> Any:
        channel = submaterial.palette_routing.material_channel
        if color_socket is None or channel is None or palette is None:
            return color_socket
        palette_socket = self._palette_color_socket(nodes, palette, channel.name, x=x, y=y)
        return self._multiply_color_socket(
            nodes, links, color_socket, palette_socket, x=x + 180, y=y
        )

    # ------------------------------------------------------------------
    # Palette node group: builder, instance, per-channel socket lookups
    # ------------------------------------------------------------------
    def _ensure_tint_decal_adaptor_group(self) -> bpy.types.ShaderNodeTree:
        group_name = TINT_DECAL_ADAPTOR_GROUP
        group = bpy.data.node_groups.get(group_name)
        if group is not None:
            existing_inputs = {
                item.name
                for item in group.interface.items_tree
                if getattr(item, "item_type", None) == "SOCKET"
                and getattr(item, "in_out", None) == "INPUT"
            }
            existing_outputs = {
                item.name
                for item in group.interface.items_tree
                if getattr(item, "item_type", None) == "SOCKET"
                and getattr(item, "in_out", None) == "OUTPUT"
            }
            expected_inputs = {"Image", "Decal Red Tint", "Decal Green Tint", "Decal Blue Tint"}
            expected_outputs = {"Color", "Alpha"}
            has_map_range = any(node.bl_idname == "ShaderNodeMapRange" for node in group.nodes)
            channel_mix_nodes = [
                node
                for node in group.nodes
                if node.bl_idname == "ShaderNodeMix"
                and getattr(node, "label", "") in {"Red Mix", "Green Mix", "Blue Mix"}
            ]
            mixes_are_add = len(channel_mix_nodes) == 3 and all(
                getattr(node, "blend_type", "") == "ADD" for node in channel_mix_nodes
            )
            if (
                expected_inputs.issubset(existing_inputs)
                and expected_outputs.issubset(existing_outputs)
                and has_map_range
                and mixes_are_add
            ):
                return group
        group = tree_to_rebuild(group)
        if group is None:
            group = bpy.data.node_groups.new(group_name, "ShaderNodeTree")
        for item in list(group.interface.items_tree):
            group.interface.remove(item)
        group.nodes.clear()
        group.interface.new_socket(name="Image", in_out="INPUT", socket_type="NodeSocketColor")
        for tint_name in ("Decal Red Tint", "Decal Green Tint", "Decal Blue Tint"):
            sock = group.interface.new_socket(
                name=tint_name, in_out="INPUT", socket_type="NodeSocketColor"
            )
            if hasattr(sock, "default_value"):
                sock.default_value = (1.0, 1.0, 1.0, 1.0)
        group.interface.new_socket(name="Color", in_out="OUTPUT", socket_type="NodeSocketColor")
        group.interface.new_socket(name="Alpha", in_out="OUTPUT", socket_type="NodeSocketFloat")

        group_input = group.nodes.new("NodeGroupInput")
        group_input.location = (-380, 200)
        group_output = group.nodes.new("NodeGroupOutput")
        group_output.location = (660, 140)

        separate_rgb = group.nodes.new("ShaderNodeSeparateColor")
        separate_rgb.location = (-140, 300)
        if hasattr(separate_rgb, "mode"):
            separate_rgb.mode = "RGB"

        map_range = group.nodes.new("ShaderNodeMapRange")
        map_range.location = (-360, 380)
        if hasattr(map_range, "data_type"):
            map_range.data_type = "FLOAT"
        if hasattr(map_range, "clamp"):
            map_range.clamp = True
        group.links.new(group_input.outputs["Image"], map_range.inputs["Value"])
        group.links.new(map_range.outputs["Result"], separate_rgb.inputs[0])

        separate_hsv = group.nodes.new("ShaderNodeSeparateColor")
        separate_hsv.location = (460, 60)
        if hasattr(separate_hsv, "mode"):
            separate_hsv.mode = "HSV"
        group.links.new(map_range.outputs["Result"], separate_hsv.inputs[0])

        red_mix = new_node(group.nodes, "ShaderNodeMix")
        red_mix.label = "Red Mix"
        red_mix.location = (60, 340)
        red_mix.data_type = "RGBA"
        red_mix.blend_type = "ADD"
        red_mix.clamp_factor = True
        red_mix.inputs[6].default_value = (0.0, 0.0, 0.0, 1.0)
        group.links.new(_output_socket(separate_rgb, "Red", "R"), red_mix.inputs[0])
        group.links.new(group_input.outputs["Decal Red Tint"], red_mix.inputs[7])

        green_mix = new_node(group.nodes, "ShaderNodeMix")
        green_mix.label = "Green Mix"
        green_mix.location = (260, 320)
        green_mix.data_type = "RGBA"
        green_mix.blend_type = "ADD"
        green_mix.clamp_factor = True
        group.links.new(_output_socket(separate_rgb, "Green", "G"), green_mix.inputs[0])
        group.links.new(red_mix.outputs[2], green_mix.inputs[6])
        group.links.new(group_input.outputs["Decal Green Tint"], green_mix.inputs[7])

        blue_mix = new_node(group.nodes, "ShaderNodeMix")
        blue_mix.label = "Blue Mix"
        blue_mix.location = (460, 300)
        blue_mix.data_type = "RGBA"
        blue_mix.blend_type = "ADD"
        blue_mix.clamp_factor = True
        group.links.new(_output_socket(separate_rgb, "Blue", "B"), blue_mix.inputs[0])
        group.links.new(green_mix.outputs[2], blue_mix.inputs[6])
        group.links.new(group_input.outputs["Decal Blue Tint"], blue_mix.inputs[7])

        group.links.new(blue_mix.outputs[2], group_output.inputs["Color"])
        group.links.new(
            _output_socket(separate_hsv, "Value", "V", "Blue"), group_output.inputs["Alpha"]
        )

        return group

    def _ensure_palette_group(self, palette: PaletteRecord) -> bpy.types.ShaderNodeTree:
        group_name = _palette_group_name(self.package.package_name, self._palette_scope(palette))
        group_signature = _palette_group_signature(palette)
        group = bpy.data.node_groups.get(group_name)
        if group is None:
            group = bpy.data.node_groups.new(group_name, "ShaderNodeTree")

        existing_outputs = {
            item.name
            for item in group.interface.items_tree
            if getattr(item, "item_type", None) == "SOCKET"
            and getattr(item, "in_out", None) == "OUTPUT"
        }
        existing_inputs = {
            item.name
            for item in group.interface.items_tree
            if getattr(item, "item_type", None) == "SOCKET"
            and getattr(item, "in_out", None) == "INPUT"
        }

        expected_inputs: set[str] = {"Decal UV"}
        expected_outputs = {
            "Decal Color",
            "Decal Alpha",
            "Primary",
            "Primary SpecColor",
            "Primary Glossiness",
            "Secondary",
            "Secondary SpecColor",
            "Secondary Glossiness",
            "Tertiary",
            "Tertiary SpecColor",
            "Tertiary Glossiness",
            "Glass Color",
            "Glass SpecColor",
            "Glass Glossiness",
            *_DECAL_COLOR_OUTPUTS,
        }
        _stale_outputs = {
            "Palette Decal Color",
            "Palette Decal Alpha",
            "Iridescence Facing Color",
            "Iridescence Grazing Color",
            "Iridescence Strength",
        }
        if (
            group.get("starbreaker_palette_signature") == group_signature
            and expected_inputs.issubset(existing_inputs)
            and expected_outputs.issubset(existing_outputs)
            and not _stale_outputs.intersection(existing_outputs)
        ):
            return group
        # The colours change too: a paint table keeps the ones that its materials were made with.
        group = tree_to_rebuild(group)
        if group is None:
            group = bpy.data.node_groups.new(group_name, "ShaderNodeTree")
            existing_inputs = existing_outputs = set()

        channel_specs = (
            ("Primary", "primary", 240),
            ("Primary SpecColor", "primary", 120),
            ("Primary Glossiness", "primary", 0),
            ("Secondary", "secondary", -140),
            ("Secondary SpecColor", "secondary", -260),
            ("Secondary Glossiness", "secondary", -380),
            ("Tertiary", "tertiary", -520),
            ("Tertiary SpecColor", "tertiary", -640),
            ("Tertiary Glossiness", "tertiary", -760),
            ("Glass Color", "glass", -900),
            ("Glass SpecColor", "glass", -1020),
            ("Glass Glossiness", "glass", -1140),
        )
        for socket_name in (
            "Decal Color",
            "Decal Alpha",
            *_DECAL_COLOR_OUTPUTS,
        ):
            if socket_name not in existing_outputs:
                group.interface.new_socket(
                    name=socket_name,
                    in_out="OUTPUT",
                    socket_type="NodeSocketFloat"
                    if socket_name.endswith("Alpha")
                    else "NodeSocketColor",
                )
        for socket_name, _channel_name, _y in channel_specs:
            if socket_name not in existing_outputs:
                socket_type = (
                    "NodeSocketFloat" if "Glossiness" in socket_name else "NodeSocketColor"
                )
                group.interface.new_socket(
                    name=socket_name, in_out="OUTPUT", socket_type=socket_type
                )
        if "Decal UV" not in existing_inputs:
            group.interface.new_socket(
                name="Decal UV", in_out="INPUT", socket_type="NodeSocketVector"
            )

        for item in list(group.interface.items_tree):
            if (
                getattr(item, "item_type", None) == "SOCKET"
                and getattr(item, "in_out", None) == "OUTPUT"
                and item.name in _stale_outputs
            ):
                group.interface.remove(item)

        group.nodes.clear()

        group_input = group.nodes.new("NodeGroupInput")
        group_input.location = (-900, -120)
        output = group.nodes.new("NodeGroupOutput")
        output.location = (520, -120)

        primary_color = (*_palette_decal_or_fallback(palette, "red"), 1.0)
        secondary_color = (*_palette_decal_or_fallback(palette, "green"), 1.0)
        tertiary_color = (*_palette_decal_or_fallback(palette, "blue"), 1.0)

        palette_decal_node = self._image_node(
            group.nodes, palette_decal_texture(palette), x=-900, y=-520, is_color=True
        )
        if palette_decal_node is not None:
            decal_uv_socket = group_input.outputs.get("Decal UV")
            decal_vector_socket = palette_decal_node.inputs.get("Vector")
            if decal_uv_socket is not None and decal_vector_socket is not None:
                group.links.new(decal_uv_socket, decal_vector_socket)
            adaptor_tree = self._ensure_tint_decal_adaptor_group()
            decal_converter = group.nodes.new("ShaderNodeGroup")
            decal_converter.name = "DecalConverter"
            decal_converter.node_tree = adaptor_tree
            decal_converter.location = (-420, -420)
            group.links.new(palette_decal_node.outputs[0], decal_converter.inputs["Image"])
            decal_converter.inputs["Decal Red Tint"].default_value = primary_color
            decal_converter.inputs["Decal Green Tint"].default_value = secondary_color
            decal_converter.inputs["Decal Blue Tint"].default_value = tertiary_color
            group.links.new(decal_converter.outputs["Color"], output.inputs["Decal Color"])
            group.links.new(decal_converter.outputs["Alpha"], output.inputs["Decal Alpha"])

        for socket_name, channel_name, y in channel_specs:
            if socket_name.endswith("SpecColor"):
                # The package has no value: the group makes no value node. The output
                # stays (a palette change keeps the links of the materials). It gives
                # the default of the interface socket (0.0, black) to a material that
                # links it, so ``_report_missing_palette_finish`` names each such material.
                spec = palette_finish_specular(palette, channel_name)
                if spec is None:
                    continue
                rgb = group.nodes.new("ShaderNodeRGB")
                rgb.location = (120, y)
                rgb.label = socket_name
                rgb.outputs[0].default_value = (*spec, 1.0)
                group.links.new(rgb.outputs[0], output.inputs[socket_name])
            elif socket_name.endswith("Glossiness"):
                # As for the specular: no value in the package, no value node.
                gloss = palette_finish_glossiness_factor(palette, channel_name)
                if gloss is None:
                    continue
                value = group.nodes.new("ShaderNodeValue")
                value.location = (120, y)
                value.label = socket_name
                value.outputs[0].default_value = gloss
                group.links.new(value.outputs[0], output.inputs[socket_name])
            else:
                rgb = group.nodes.new("ShaderNodeRGB")
                rgb.location = (120, y)
                rgb.label = socket_name
                color_rgb = _palette_output_color(
                    channel_name,
                    palette_color(palette, channel_name),
                )
                rgb.outputs[0].default_value = (*color_rgb, 1.0)
                group.links.new(rgb.outputs[0], output.inputs[socket_name])

        for index, (socket_name, decal_channel) in enumerate(_DECAL_COLOR_OUTPUTS.items()):
            # The decal colour of one stencil channel, for a translated shader. As for the
            # finish: no value in the package, no value node (the material is refused).
            decal = palette_decal_color(palette, decal_channel)
            if decal is None:
                continue
            rgb = group.nodes.new("ShaderNodeRGB")
            rgb.location = (120, -1280 - 120 * index)
            rgb.label = socket_name
            rgb.outputs[0].default_value = (*decal, 1.0)
            group.links.new(rgb.outputs[0], output.inputs[socket_name])

        group["starbreaker_palette_signature"] = group_signature
        return group

    def _palette_group_node(
        self,
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        palette: PaletteRecord,
        *,
        x: int,
        y: int,
    ) -> bpy.types.Node:
        expected_name = f"STARBREAKER_PALETTE_{_safe_identifier(self._palette_scope(palette)).upper()}"
        existing = next(
            (
                node
                for node in nodes
                if node.bl_idname == "ShaderNodeGroup"
                and getattr(node, "name", "") == expected_name
                and getattr(getattr(node, "node_tree", None), "name", "")
                == _palette_group_name(self.package.package_name, self._palette_scope(palette))
            ),
            None,
        )
        group_node = existing or nodes.new("ShaderNodeGroup")
        group_node.node_tree = self._ensure_palette_group(palette)
        _refresh_group_node_sockets(group_node)
        decal_uv_input = group_node.inputs.get("Decal UV")
        if decal_uv_input is not None and not decal_uv_input.is_linked:
            uv_node = next(
                (
                    node
                    for node in nodes
                    if node.bl_idname == "ShaderNodeUVMap"
                    and getattr(node, "name", "") == "STARBREAKER_PALETTE_DECAL_UV"
                ),
                None,
            )
            if uv_node is None:
                uv_node = nodes.new("ShaderNodeUVMap")
                uv_node.name = "STARBREAKER_PALETTE_DECAL_UV"
                uv_node.label = "StarBreaker Palette Decal UV"
                uv_node.uv_map = "UVMap"
                uv_node.location = (x - 220, y - 180)
            uv_socket = _output_socket(uv_node, "UV")
            if uv_socket is not None:
                links.new(uv_socket, decal_uv_input)
        group_node.location = (x, y)
        group_node.label = "StarBreaker Palette"
        group_node.name = expected_name
        return group_node

    def _palette_color_socket(
        self,
        nodes: bpy.types.Nodes,
        palette: PaletteRecord,
        channel_name: str,
        *,
        x: int,
        y: int,
    ) -> Any:
        group_node = self._palette_group_node(nodes, nodes.id_data.links, palette, x=x, y=y)
        socket_name = {
            "primary": "Primary",
            "secondary": "Secondary",
            "tertiary": "Tertiary",
            "glass": "Glass Color",
        }.get(channel_name, "Primary")
        return _output_socket(group_node, socket_name)

def _palette_output_color(
    channel_name: str,
    color_rgb: tuple[float, float, float],
) -> tuple[float, float, float]:
    """Return the authored palette color for a node-group output channel.

    Glass palette colors must stay authored here. Any visual softening needed for
    transmission should happen inside the glass shader itself, not by mutating the
    palette group output and losing the true exported color.
    """

    return color_rgb
