"""Translated-shader mixin for :class:`PackageImporter`.

The exporter translates a compiled shader to a shader graph
(``docs/shader-graph-contract.md``). This mixin builds a material from the
graph of its variant: shared node groups (``graph_emit.py``), the textures and
values of the material in its own tree, the palette group, then
``SB To Principled <type>`` (``to_principled.py``) and the Material Output.
The scene's wear slider gives the ``Instance Wear`` input; an Attribute node
(Object) gives ``Instance Glow`` from the object (``runtime/instance_glow.py``). A graph that is not a
compiled translation (``COMPAT_LIGHTING_TYPES``, lighting type ``hair_lobes``)
labels its ``SB To Principled`` node and the material (``PROP_TRANSLATED_CLASS``).
An input that a character's face control edits (``root_entity.character.controls``,
WOR-1670) is linked to the output of the character's controls group
(``character/face_nodes.py``); a sample of a texture slot with a pattern control keeps
its two images (the character file's, the engine default) for the panel's switch.
A sample of a texture slot with an engine default (``slot_defaults``) records its slot
(``starbreaker_texture_slot``) and takes the image of the character's face choice for
that slot, when one is stored on the package root (``character/choices.py``, WOR-1671).
The blend mode, the shadow mode, the backface setting and the shadowless wrapper
come from the template plan, through shared material settings and decal wiring.

``_build_translated_material`` is the entry: ``_build_managed_material`` calls
it before the hand-made builders, so the import, the material refresh and the
paint rebuild all use it. It returns ``False`` when the hand port must build
the material: the scene setting says so, or the material cannot use a graph.
That fallback is a complete second implementation, selected for a reason that
``translation_report`` shows. It is not a default that hides wrong data.
"""

from __future__ import annotations

import json
from collections import Counter
from typing import Any

import bpy
from .strict_materials import strict_translated
from .missing_data import MISSING_DATA_FIELD, MissingDataMixin, hidden_when_untranslated, record_missing_data

from ...character import face_nodes
from ...character.choices import (
    PROP_CHOICES,
    PROP_TEXTURE_SLOT,
    chosen_options,
    parse_choices,
    pattern_image,
    slot_default,
    slot_textures,
    stored_pattern,
)
from ...character.face_controls import PATTERN, Control, controls_for, parse_controls
from ...manifest import PaletteRecord, SubmaterialRecord
from ...palette import palette_authors_no_decal, palette_decal_color, palette_decal_texture, palette_finish_glossiness_factor, palette_finish_specular
from ..constants import (
    MATERIAL_BUILT_HAND_PORT,
    MATERIAL_BUILT_MISSING_DATA,
    MATERIAL_BUILT_TRANSLATED,
    PROP_IMAGE_NO_IMAGE,
    PROP_INSTANCE_GLOW_RGB,
    PROP_MATERIAL_SOURCE,
    PROP_PALETTE_ID,
    PROP_SUBMATERIAL_JSON,
    PROP_TEMPLATE_KEY,
    PROP_TRANSLATED_CLASS,
    PROP_TRANSLATED_VARIANT,
    PROP_TRANSLATED_WEAR,
    PROP_TRANSLATION_REPORT,
    SCENE_TRANSLATED_PARALLAX_DEFAULT,
    SCENE_TRANSLATED_PARALLAX_PROP,
)
from ..material_handoff import exporter_material_is_stale, with_exporter_report
from ..shader_graph import FLOAT, SURFACE_OUTPUTS, VECTOR, GraphError, GraphInput, ShaderGraph, load_graph
from ..shader_graph_plan import (
    PALETTE_ENTRY_CHANNELS,
    PALETTE_ENTRY_DECALS,
    PALETTE_WHOLE,
    COMPAT_LIGHTING_TYPES,
    COMPAT_NODE_LABEL,
    RENDER_TO_TEXTURE,
    GraphPlan,
    MaterialBinding,
    Source,
    TranslationRefused,
    check_binding,
    data_input,
    graph_relative_path,
    material_binding,
    palette_output,
    plan_graph,
)
from .graph_emit import UV_LAYERS, ensure_graph_groups, needs_pixel_driver_refresh, set_socket_value
from .graph_emit_mip import ensure_mip_group
from .graph_layout import arrange
from .specular_fresnel import is_full_reflection
from .to_principled import PRINT_LIGHTING_TYPES, TO_PRINCIPLED_INPUTS, ensure_to_principled_group

#: The exporter's binding table gives the instance wear this name, the hand-made wear group
#: uses the same name, and the add-on controls it after import with the scene's wear slider.
INSTANCE_WEAR_INPUT = "Instance Wear"
#: The glow of the instance (WOR-1381): each object has its own, from the lights that
#: link to it, so a shared material reads it from the object at render time.
INSTANCE_GLOW_INPUT = "Instance Glow"
NO_GRAPH_REASON = "the package has no graph for this material"
#: The path of a texture whose image is the decal texture of the object's palette
#: (``docs/shader-graph-contract.md``, the material record).
PALETTE_DECAL_TEXTURE = "$TintPaletteDecal"
#: The image name of the render target of an object with no UI image.
NO_IMAGE_NAME = "SB Render Target No Image"


def render_target_no_image() -> Any:
    """The render target of an object with no UI image: one pixel, all four channels 0.

    The engine draws a UI into a render target only for an entity with a UI component
    (``CRenderToTextureLinks::LinkRTTObject``); another object's target has no image
    (``docs/decomposed-export-contract.md``, ``shader_graph`` textures; WOR-1416). A
    generated image keeps its colour in the file, so nothing is packed or written.
    Also the stencil of a palette that authors no decal texture (WOR-3106)."""
    for image in bpy.data.images:
        if image.get(PROP_IMAGE_NO_IMAGE):
            return image
    image = bpy.data.images.new(NO_IMAGE_NAME, 1, 1, alpha=True)
    image.generated_color = (0.0, 0.0, 0.0, 0.0)
    image.alpha_mode = "CHANNEL_PACKED"  # as the other images of the translated shaders
    image.colorspace_settings.name = "Non-Color"
    image[PROP_IMAGE_NO_IMAGE] = True
    return image


def _palette_parts(palette: PaletteRecord | None) -> dict[str, set[str]] | None:
    """For each palette channel: the parts that the package has a value for."""
    if palette is None:
        return None
    parts = {}
    for entry, channel in PALETTE_ENTRY_CHANNELS.items():
        parts[channel] = {"diffuse"}
        if palette_finish_specular(palette, channel) is not None:
            parts[channel].add("specular")
        if palette_finish_glossiness_factor(palette, channel) is not None:
            parts[channel].add("gloss")
        if palette_decal_color(palette, PALETTE_ENTRY_DECALS[entry]) is not None:
            parts[channel].add("decal")
    # The palette record always has a `glass` field in the dataclass (zeros when
    # the export has none), so the record's raw value tells if it was exported.
    raw = getattr(palette, "raw", None)
    if isinstance(raw, dict) and isinstance(raw.get("glass"), (list, tuple)):
        parts[PALETTE_WHOLE] = {"glass"}
    return parts


class _Translation:
    """What ``_build_translated_material`` needs for one material."""

    def __init__(self, plan: GraphPlan, binding: MaterialBinding, files: dict[str, str | None]) -> None:
        self.plan, self.binding, self.files = plan, binding, files


def _is_print(graph: ShaderGraph, binding: MaterialBinding) -> bool:
    """Whether the material can be a print: no texture read reaches the graph's reflectance, and a colour
    that does reach it reflects all light (WOR-3546). The print group then finds the pixels where the
    reflection is full: a decal's reflectance can be a blend of its own colour and its wear colour.

    A reflectance from a texture is an authored one (a white metal on an atlas): not a print. Chrome and
    mirrors are prints too, with an albedo of 0: the sum adds nothing to them."""
    if graph.lighting_type not in PRINT_LIGHTING_TYPES or "reflectance" not in graph.outputs:
        return False
    ops = {op.id: op for op in graph.ops}
    seen: set[str] = set()
    pending, colours = [graph.outputs["reflectance"]], []
    while pending:
        ref = pending.pop()
        if ref.kind == "op" and ref.value not in seen:
            seen.add(ref.value)
            if ops[ref.value].texture is not None:
                return False
            pending += ops[ref.value].args
        elif ref.kind == VECTOR or ref.kind == FLOAT and ref is graph.outputs["reflectance"]:
            colours.append(ref.value)
        elif ref.kind == "input" and data_input(graph, ref.value).value_type == VECTOR and ref.value in binding.values:
            colours.append(binding.values[ref.value])
    return any(is_full_reflection(colour) for colour in colours)


def _uses_instance_wear(plan: GraphPlan) -> bool:
    return any(item.name == INSTANCE_WEAR_INPUT and item.input_class in ("parameter", "packed_field")
               for item in plan.graph.inputs)


class TranslatedMixin(MissingDataMixin):
    """Builds a material from the shader graph of its variant."""

    def _translated_state(self) -> dict[str, Any]:
        state = getattr(self, "_translated_state_store", None)
        if state is None:
            state = {"plans": {}, "groups": {}, "decisions": {}, "report": {}, "images": {}, "files": {}}
            self._translated_state_store = state
        return state

    def _translated_parallax(self) -> bool:
        scene = getattr(getattr(self, "context", None), "scene", None)
        return bool(getattr(scene, SCENE_TRANSLATED_PARALLAX_PROP, SCENE_TRANSLATED_PARALLAX_DEFAULT))

    # -- decision --------------------------------------------------------------

    def _graph_plan(self, variant_key: str) -> GraphPlan:
        plans = self._translated_state()["plans"]
        if variant_key not in plans:
            relative = graph_relative_path(variant_key)
            path = self.package.export_root / relative
            try:
                if not path.is_file():
                    raise TranslationRefused(f"graph file `{relative}` is not in the export")
                try:
                    plans[variant_key] = plan_graph(load_graph(path))
                except GraphError as error:
                    raise TranslationRefused(f"graph file `{relative}` is refused ({error.code})") from error
            except TranslationRefused as refused:
                plans[variant_key] = refused
        if isinstance(plans[variant_key], TranslationRefused):
            raise plans[variant_key]
        return plans[variant_key]

    def _translation_for(
        self, material_name: str, submaterial: SubmaterialRecord, palette: PaletteRecord | None
    ) -> _Translation | None:
        """The translation of this material, or ``None``: the hand port builds it. Goes into the report."""
        state = self._translated_state()
        # The record is kept with its decision: `id` is unique only while the object lives.
        parallax = self._translated_parallax()
        decision_key = (id(submaterial), palette.id if palette is not None else None, parallax)
        if decision_key not in state["decisions"]:
            try:
                binding = material_binding(submaterial.raw, parallax)
                if binding is None:
                    raise TranslationRefused(NO_GRAPH_REASON)
                plan = self._graph_plan(binding.variant_key)
                check_binding(plan.graph, binding, _palette_parts(palette))
                files: dict[str, str | None] = {}
                for name, relative in binding.textures.items():
                    if relative == RENDER_TO_TEXTURE:
                        files[name] = RENDER_TO_TEXTURE  # the object's UI image, at build time
                        continue
                    if relative == PALETTE_DECAL_TEXTURE:
                        # The image is the decal texture of the object's palette.
                        relative = palette_decal_texture(palette)
                        if palette_authors_no_decal(palette) and submaterial.activation_state == "active":
                            # An empty stencil (`None`: all channels 0): the decal's own texture still
                            # draws. An inactive decal has none and is NoDraw (missing_data.py).
                            files[name] = None
                            continue
                        if not relative:
                            raise TranslationRefused("the palette has no decal texture")
                    # Many materials name the same file: one look at the disk for each.
                    if relative not in state["files"]:
                        resolved = self.package.resolve_path(relative)
                        state["files"][relative] = str(resolved) if resolved is not None and resolved.is_file() else None
                    if state["files"][relative] is None:
                        raise TranslationRefused(f"texture file `{relative}` is not in the export")
                    files[name] = state["files"][relative]
                state["decisions"][decision_key] = (submaterial, _Translation(plan, binding, files))
            except TranslationRefused as refused:
                state["decisions"][decision_key] = (submaterial, refused)
        decision = state["decisions"][decision_key][1]
        refused = isinstance(decision, TranslationRefused)
        state["report"][material_name] = {
            "material": material_name,
            "submaterial": submaterial.submaterial_name,
            "family": submaterial.shader_family,
            "source": MATERIAL_BUILT_HAND_PORT if refused else MATERIAL_BUILT_TRANSLATED,
            "reason": decision.reason if refused else None,
        }
        missing = submaterial.raw.get(MISSING_DATA_FIELD)
        if not refused and isinstance(missing, dict):
            # A screen with a UI and no glow: drawn from its graph, still reported (WOR-3226).
            state["report"][material_name].update(
                source=MATERIAL_BUILT_MISSING_DATA, reason=missing.get("cause"), detail=missing.get("reason")
            )
        return None if refused else decision

    def _reads_palette_decal(self, material: bpy.types.Material) -> bool:
        """True when the record of ``material`` binds the decal texture of the palette, also when
        the material is now NoDraw or missing data. The image is in the material, not in the
        palette group: another palette needs a new build (WOR-3115)."""
        payload = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(payload, str) or PALETTE_DECAL_TEXTURE not in payload:
            return False
        try:
            binding = material_binding(json.loads(payload), self._translated_parallax())
        except TranslationRefused:
            return False
        return binding is not None and PALETTE_DECAL_TEXTURE in binding.textures.values()

    def _material_source_is_stale(
        self, material: bpy.types.Material, submaterial: SubmaterialRecord, palette: PaletteRecord | None
    ) -> bool:
        """True when the material was built from another source than its record now gives."""
        if exporter_material_is_stale(material):
            return True
        if material.get(PROP_TEMPLATE_KEY) == "nodraw":
            # As its build (importer/material_build.py): no graph, no report entry. A
            # material whose plan is no longer nodraw is rebuilt by its template key.
            return False
        if palette is not None and material.get(PROP_PALETTE_ID) != palette.id:
            # A colour-only paint recoloured it in place: its identity is still the one of
            # the palette it was built with (WOR-3588).
            return True
        translation = self._translation_for(material.name, submaterial, palette)
        if hidden_when_untranslated(submaterial, translation is not None):
            # Built as NoDraw, with no report entry (importer/material_build.py).
            self._translated_state()["report"].pop(material.name, None)
            return material.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_HAND_PORT
        wanted = MATERIAL_BUILT_HAND_PORT if translation is None else MATERIAL_BUILT_TRANSLATED
        cause = self._missing_data_cause(submaterial, False) if translation is None else None
        if cause is not None:
            wanted = MATERIAL_BUILT_MISSING_DATA
            # A reused material is not built again: its report entry is the shared group's.
            record_missing_data(self._translated_state()["report"][material.name], cause)
        if strict_translated() and translation is None and wanted == MATERIAL_BUILT_HAND_PORT:
            return True  # Rebuild cached hand ports so the builder guard verifies them too.
        if (material.get(PROP_MATERIAL_SOURCE) or MATERIAL_BUILT_HAND_PORT) != wanted:
            return True
        # Same source: a translated material is also stale when another graph (with or
        # without parallax) is selected now.
        if translation is None:
            return False
        if material.get(PROP_TRANSLATED_VARIANT) != translation.binding.variant_key:
            return True
        if needs_pixel_driver_refresh(getattr(material, "node_tree", None)):
            return True
        return _uses_instance_wear(translation.plan) and material.get(PROP_TRANSLATED_WEAR) != self._wear_strength()

    # -- build -----------------------------------------------------------------

    def _translated_image(self, path: str | None, source: GraphInput) -> Any:
        # The contract: alpha is the stored value, and so is the colour. With another alpha
        # mode Blender multiplies the colour by the alpha when it loads an 8-bit file, and
        # a texel with alpha 0 has no colour. The hand-made builders use other alpha modes
        # on their images, so a translated material has its own image of the file.
        # One search of the images of the file for each image of this run.
        if path is None:
            return render_target_no_image()
        images = self._translated_state()["images"]
        key = (path, source.encoding == "srgb")
        if key not in images:
            images[key] = self._load_image_for_color_space(path, is_color=key[1], stored_values=True)
        return images[key]

    def _face_controls(self, material_path: str | None, index: int) -> tuple[dict[str, Control], Any]:
        """The face controls of one submaterial by input name, and the character's controls group."""
        state = self._translated_state()
        if "face_controls" not in state:
            controls = parse_controls(getattr(self.package.scene, "raw", None))
            tree = face_nodes.ensure_group(self.package.package_name, controls) if controls else None
            state["face_controls"] = (controls, tree)
        controls, tree = state["face_controls"]
        return controls_for(controls, material_path, index), tree

    def _chosen_pattern_image(
        self, submaterial: SubmaterialRecord, material_path: str | None, slot_name: str, source: GraphInput
    ) -> Any:
        """The image of the face choice (WOR-1671) that fills `slot_name` of this submaterial, when the
        package root stores one other than the file's; `None` keeps the record's image."""
        state = self._translated_state()
        if "choices" not in state:
            state["choices"] = parse_choices(getattr(self.package.scene, "raw", None))
        root = getattr(self, "package_root", None)
        chosen = chosen_options(state["choices"], root.get(PROP_CHOICES) if root is not None else None)
        found = stored_pattern(state["choices"], chosen, material_path, submaterial.index, slot_name)
        if found is None:
            return None
        relative = pattern_image(*found) or slot_default(submaterial.raw, slot_name)
        resolved = self.package.resolve_path(relative) if relative else None
        if resolved is None or not resolved.is_file():
            return None  # the option's image is not in the export: the record's image stays
        image = self._translated_image(str(resolved), source)
        image.use_fake_user = True  # the record's image may come back: keep both
        return image

    def _pattern_off_image(self, submaterial: SubmaterialRecord, texture: str, source: GraphInput) -> tuple[str, Any] | None:
        """The texture slot of the image `texture` and the engine default image of the slot, if it has one."""
        record = (submaterial.raw.get("shader_graph") or {}).get("slot_defaults") or {}
        entry = record.get(texture)
        if not isinstance(entry, dict) or not entry.get("slot") or not entry.get("image"):
            return None
        resolved = self.package.resolve_path(entry["image"])
        if resolved is None or not resolved.is_file():
            return None
        return entry["slot"], self._translated_image(str(resolved), source)

    def _build_translated_material(
        self,
        material: bpy.types.Material,
        submaterial: SubmaterialRecord,
        palette: PaletteRecord | None,
        plan: Any,
        ui_image_path: str | None = None,
        material_path: str | None = None,
    ) -> bool:
        translation = self._translation_for(material.name, submaterial, palette)
        if translation is None:
            return False
        graph_plan, binding, files = translation.plan, translation.binding, translation.files
        if RENDER_TO_TEXTURE in files.values():
            # A screen: its render target is the UI image of this object (one material per image).
            # An object with no UI image reads the image with all channels 0 (`None`, WOR-1416).
            resolved = self.package.resolve_path(ui_image_path) if ui_image_path else None
            target = str(resolved) if resolved is not None and resolved.is_file() else None
            files = {name: target if path == RENDER_TO_TEXTURE else path for name, path in files.items()}
        graph = graph_plan.graph
        groups = self._translated_state()["groups"]
        if graph.variant_key not in groups:
            groups[graph.variant_key] = ensure_graph_groups(
                graph_plan, lambda source: self._translated_image(files[source.name], source)
            )

        tree = material.node_tree
        nodes, links = tree.nodes, tree.links
        nodes.clear()
        stage_nodes = []
        for group in groups[graph.variant_key]:
            node = nodes.new("ShaderNodeGroup")
            node.node_tree = group
            stage_nodes.append(node)
        controls, controls_tree = self._face_controls(material_path, submaterial.index) if material_path else ({}, None)
        texture_slots = slot_textures(submaterial.raw)
        sample_nodes = {}
        for sample in graph_plan.samples:
            source_input = data_input(graph, sample.op.texture)
            image = self._translated_image(files[sample.op.texture], source_input)
            slot_name = texture_slots.get(sample.op.texture)
            if sample.level is not None:
                # A `sample_level` read (WOR-2664): the mip group of the image, made at import.
                # It has no texture slot mark and no live pattern binding: a later image change
                # (`PROP_TEXTURE_SLOT` swaps, face patterns) would not make its mip chain again.
                chosen = self._chosen_pattern_image(submaterial, material_path, slot_name, source_input) if slot_name else None
                node = nodes.new("ShaderNodeGroup")
                node.node_tree = ensure_mip_group(chosen if chosen is not None else image)
                node.label = sample.op.label or sample.op.texture
                sample_nodes[sample.op.id] = node
                continue
            node = nodes.new("ShaderNodeTexImage")
            node.extension = "REPEAT"
            node.image = image
            node.label = sample.op.label or sample.op.texture
            sample_nodes[sample.op.id] = node
            if slot_name:
                node[PROP_TEXTURE_SLOT] = slot_name
                chosen = self._chosen_pattern_image(submaterial, material_path, slot_name, source_input)
                if chosen is not None:
                    node.image = chosen
            off = self._pattern_off_image(submaterial, sample.op.texture, source_input) if controls else None
            pattern = controls.get(off[0]) if off is not None else None
            if pattern is not None and pattern.kind == PATTERN:
                face_nodes.bind_pattern(node, controls_tree, pattern, node.image, off[1])
        uv_nodes: dict[str, Any] = {}
        palette_node: list[Any] = []
        glow_node: list[Any] = []

        def palette_socket(source: GraphInput) -> Any:
            if not palette_node:
                palette_node.append(self._palette_group_node(nodes, links, palette, x=0, y=0))
            return palette_node[0].outputs[palette_output(source.entry, source.part)]

        def connect(source: Source, socket: Any, value_type: str) -> None:
            if source.kind == "const":
                set_socket_value(socket, source.value, value_type)
            elif source.kind == "data":
                item = data_input(graph, source.value)
                if item.input_class == "palette_entry":
                    links.new(palette_socket(item), socket)
                elif item.name == INSTANCE_WEAR_INPUT and item.input_class in ("parameter", "packed_field"):
                    set_socket_value(socket, self._wear_strength(), value_type)
                elif item.input_class == "parameter" and item.name in controls and controls[item.name].kind != PATTERN:
                    links.new(face_nodes.control_socket(nodes, controls_tree, controls[item.name]), socket)
                elif item.name == INSTANCE_GLOW_INPUT and item.input_class == "parameter" and value_type == VECTOR:
                    if not glow_node:
                        glow_node.append(nodes.new("ShaderNodeAttribute"))
                        glow_node[0].attribute_type = "OBJECT"
                        glow_node[0].attribute_name = PROP_INSTANCE_GLOW_RGB
                        glow_node[0].label = INSTANCE_GLOW_INPUT
                    links.new(glow_node[0].outputs["Vector"], socket)
                else:
                    set_socket_value(socket, binding.values[item.name], value_type)
            elif source.kind == "sample":
                links.new(sample_nodes[source.value].outputs[source.index], socket)
            elif source.kind == "stage":
                links.new(stage_nodes[source.value].outputs[source.index], socket)
            else:  # a UV layer, in Blender's convention
                if source.value not in uv_nodes:
                    uv_nodes[source.value] = nodes.new("ShaderNodeUVMap")
                    uv_nodes[source.value].uv_map = UV_LAYERS[source.value]
                links.new(uv_nodes[source.value].outputs[0], socket)

        for node, stage in zip(stage_nodes, graph_plan.stages):
            for index, socket in enumerate(stage.inputs):
                connect(socket.source, node.inputs[index], socket.value_type)
        for sample in graph_plan.samples:
            connect(sample.uv, sample_nodes[sample.op.id].inputs[0], VECTOR)
            if sample.level is not None:
                connect(sample.level, sample_nodes[sample.op.id].inputs[1], FLOAT)
        lighting = nodes.new("ShaderNodeGroup")
        lighting.node_tree = ensure_to_principled_group(graph.lighting_type, _is_print(graph, binding))
        compat_class = COMPAT_LIGHTING_TYPES.get(graph.lighting_type)
        if compat_class is not None:
            lighting.label = COMPAT_NODE_LABEL
        for name, source in graph_plan.outputs.items():
            connect(source, lighting.inputs[TO_PRINCIPLED_INPUTS[name]], SURFACE_OUTPUTS[name])
        output = nodes.new("ShaderNodeOutputMaterial")
        self._wire_surface_shader_to_output(nodes, links, lighting.outputs[0], output, plan, submaterial)
        arrange(tree)
        self._configure_material(material, blend_method=plan.blend_method, shadow_method=plan.shadow_method)
        material[PROP_TRANSLATED_VARIANT] = graph.variant_key
        if compat_class is not None:
            material[PROP_TRANSLATED_CLASS] = compat_class
        else:
            material.pop(PROP_TRANSLATED_CLASS, None)
        if _uses_instance_wear(graph_plan):
            material[PROP_TRANSLATED_WEAR] = self._wear_strength()
        else:
            material.pop(PROP_TRANSLATED_WEAR, None)
        return True

    # -- report ----------------------------------------------------------------

    def translation_report(self) -> dict[str, Any]:
        """The materials of this run: how many are translated, and each fallback with its reason."""
        entries = list(self._translated_state()["report"].values())
        fallbacks = [entry for entry in entries if entry["source"] == MATERIAL_BUILT_HAND_PORT]
        missing = [entry for entry in entries if entry["source"] == MATERIAL_BUILT_MISSING_DATA]
        return {
            "translated": len(entries) - len(fallbacks) - len(missing),
            "fallbacks": sorted(fallbacks, key=lambda entry: (entry["reason"], entry["material"])),
            # The shared missing-data group, by cause (importer/missing_data.py). Not fallbacks.
            "missing_data": dict(sorted(Counter(entry["reason"] for entry in missing).items())),
            # For each cause, the first refusal (by material) that says which file or field is wrong.
            "missing_data_examples": {
                entry["reason"]: f"{entry['submaterial']}: {entry['detail']}"
                for entry in sorted(missing, key=lambda entry: entry["material"], reverse=True)
                if entry.get("detail")
            },
        }

    def publish_translation_report(self, exporter_report: dict[str, Any] | None = None) -> dict[str, Any]:
        """Store the report on the package root and print its counts. ``exporter_report`` has the
        counts of the materials that this run kept (``material_handoff.py``)."""
        report = with_exporter_report(exporter_report, self.translation_report())
        package_root = getattr(self, "package_root", None)
        if package_root is None:
            return report
        package_root[PROP_TRANSLATION_REPORT] = json.dumps(report, sort_keys=True)
        by_reason = Counter(entry["reason"] for entry in report["fallbacks"])
        missing = sum(report["missing_data"].values())
        print(f"StarBreaker translated shaders: {report['translated']} translated, {len(report['fallbacks'])} hand port, {missing} missing data")
        for cause, count in report["missing_data"].items():
            print(f"  missing data, {cause}: {count}")
            if cause in report["missing_data_examples"]:
                print(f"    for example {report['missing_data_examples'][cause]}")
        for reason, count in by_reason.items():
            print(f"  hand port, {reason}: {count}")
        return report
