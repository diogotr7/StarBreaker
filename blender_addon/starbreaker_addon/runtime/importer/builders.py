"""Material-builder mixin for :class:`PackageImporter`.

Shared lifecycle and identity are in ``material_build.py``. Contains the one
hand-made builder left, ``_build_principled_material``: only the families
excluded from the shader retirement reach it (``missing_data.EXCLUDED_FAMILIES``).
The rest of the mixin is the POM wiring (``_wire_runtime_parallax``), the
unreachable-node sweep, and the decal host variants: a decal material copied per
host material so it takes the host's colour (``_rebind_*_by_nearest_host``).
It depends on the group mixin (:class:`GroupsMixin`) for the shared
``_ensure_runtime_*_group`` node trees.
"""

from __future__ import annotations

import json
import uuid
from typing import Any

import bpy
from .strict_materials import legacy_builder
from .material_build import MaterialBuildMixin
from .game_normal import game_normal_color

try:
    from mathutils import kdtree as _mathutils_kdtree
except ImportError:  # pragma: no cover - Blender provides this at runtime.
    _mathutils_kdtree = None

from ..image_encoding import color_space_for_color_image
from ..constants import (
    MATERIAL_BUILT_HAND_PORT,
    MATERIAL_BUILT_MISSING_DATA,
    MATERIAL_BUILT_TRANSLATED,
    PROP_MATERIAL_SOURCE,
    POM_SCALE_MAX,
    POM_SCALE_MIN,
    POM_SCALE_MULTIPLIER,
    POM_VECTOR_LAYERS,
    NON_COLOR_INPUT_KEYWORDS,
    PROP_ASSEMBLY_KIND,
    PROP_DECAL_HOST_CHANNEL,
    PROP_DECAL_HOST_RGB,
    PROP_MATERIAL_IDENTITY,
    PROP_PACKAGE_ROOT,
    PROP_SHADER_FAMILY,
    PROP_TRANSLATED_VARIANT,
    PROP_SUBMATERIAL_JSON,
    PROP_TEMPLATE_KEY,
    PROP_HAS_POM,
)
from ..node_utils import _input_socket, _output_socket, _refresh_group_node_sockets
from ..record_utils import (
    _optional_float_public_param,
)
from .utils import _canonical_source_name
from ...manifest import PaletteRecord, SubmaterialRecord
from ...palette import (
    palette_color,
)
from ...templates import (
    representative_textures,
    template_plan_for_submaterial,
)
from .to_principled import TO_PRINCIPLED_PREFIX, to_principled_name


def _clamp_unit_float(value: float) -> float:
    return max(0.0, min(1.0, float(value)))


def _parallax_height_sampler_extension(uv_tile: float) -> str:
    """Wrap mode for the runtime POM height sampler — always ``REPEAT``.

    The POM ray-march walks the UV across the height field, so the height
    sampler must wrap. With ``CLIP``, samples that step outside the 0-1 range
    return transparent black, which collapses the march: the reference plane
    (Bias) goes inert and the parallax degenerates to a constant UV shift
    (decals render offset, e.g. "SEMI" reads as "EMI-F"). ``REPEAT`` matches the
    original StarFab / reference ``pom.blend`` behaviour. Cross-cell bleed on
    atlas decals is prevented instead by the background-referenced Bias keeping
    the parallax offset small (see ``_resolve_parallax_bias``), not by clamping
    the height sampler. ``uv_tile`` is retained for call-site compatibility.
    """

    return "REPEAT"


def _mesh_decal_pom_payload_is_control_only(payload: dict[str, Any]) -> bool:
    flags = payload.get("decoded_feature_flags") or {}
    if bool(flags.get("has_decal")) or bool(flags.get("has_stencil_map")):
        return False
    tokens = {
        str(token).strip().upper()
        for token in flags.get("tokens", []) or []
        if str(token).strip()
    }
    if tokens.intersection({"DECAL", "STENCIL_MAP", "DECAL_OPACITY_MAP"}):
        return False
    visible_roles = {
        "decal_sheet",
        "opacity",
        "stencil",
        "tint_mask",
        "tint_palette_decal",
        "render_to_texture",
    }
    for texture in payload.get("texture_slots", []) or []:
        if not isinstance(texture, dict):
            continue
        role = str(texture.get("role", "")).strip().lower()
        if role in visible_roles:
            return False
        slot = str(texture.get("slot", "")).strip().lower()
        if slot in {"texslot5", "texslot6", "texslot7", "texslot8"}:
            return False
    virtual_inputs = {
        str(value).strip().lower()
        for value in payload.get("virtual_inputs", []) or []
        if str(value).strip()
    }
    if virtual_inputs.intersection({"$tintpalettedecal", "$rendertotexture"}):
        return False
    return True


def _height_image_background_bias(image: Any) -> float | None:
    """Luminance of a height image's top-left pixel — its atlas background.

    Used as the POM reference plane (``Bias``) when no authored ``HeightBias``
    exists: a decal atlas's corner is the flat surface level, so referencing
    the parallax to it keeps the mid-level flush. Returns ``None`` when the
    image has no readable pixel data.
    """
    if image is None:
        return None
    cache_key = "starbreaker_pom_bg_bias"
    # Luminance is always >= 0, so a negative value is the sentinel for "this
    # image has no readable pixels". Without it every POM material re-ran the
    # images.load + full decode below on each rebuild.
    try:
        cached = image.get(cache_key)
        if cached is not None:
            cached = float(cached)
            return None if cached < 0.0 else cached
    except Exception:
        pass

    def _luma(buf) -> float | None:
        if buf is None or len(buf) < 4:
            return None
        return float(0.299 * buf[0] + 0.587 * buf[1] + 0.114 * buf[2])

    # Reading the existing datablock's ``pixels`` is unreliable during a full
    # import — Blender evicts image buffers under load pressure, so the read
    # returns empty and Bias falls back to 0.5. A fresh temporary load straight
    # from the source file decodes reliably; fall back to the shared buffer only
    # if the file can't be loaded.
    bias = None
    try:
        path = bpy.path.abspath(getattr(image, "filepath", "") or "")
        if path:
            tmp = bpy.data.images.load(path, check_existing=False)
            try:
                bias = _luma(tmp.pixels[0:4])
            finally:
                bpy.data.images.remove(tmp)
    except Exception:
        bias = None
    if bias is None:
        try:
            bias = _luma(image.pixels[0:4])
        except Exception:
            bias = None
    try:
        image[cache_key] = -1.0 if bias is None else bias
    except Exception:
        pass
    return bias


CONTROL_ONLY_POM_RELIEF_MODE = "control_only_pom_relief_v1"
CONTROL_ONLY_POM_HOST_MATERIAL_VARIANT_MODE = "control_only_pom_host_material_v5"


def _payload_tokens(payload: dict[str, Any]) -> set[str]:
    flags = payload.get("decoded_feature_flags") or {}
    return {
        str(token).strip().upper()
        for token in flags.get("tokens", []) or []
        if str(token).strip()
    }


def _payload_virtual_inputs(payload: dict[str, Any]) -> set[str]:
    return {
        str(value).strip().lower()
        for value in payload.get("virtual_inputs", []) or []
        if str(value).strip()
    }


def _illum_payload_is_local_opacity_decal(payload: dict[str, Any]) -> bool:
    """Return whether an Illum payload is a local texture opacity decal.

    Star Engine's ``DECAL_OPACITY_MAP`` path uses the material's authored
    TexSlot1 RGB/alpha as a decal overlay. It must not be treated as a palette
    decal source; transparent pixels reveal the host surface while the decal
    colour and normal are suppressed by the same TexSlot1 alpha coverage.
    """

    if str(payload.get("shader_family", "")).strip() != "Illum":
        return False
    flags = payload.get("decoded_feature_flags") or {}
    tokens = _payload_tokens(payload)
    if not bool(flags.get("has_decal")) or "DECAL_OPACITY_MAP" not in tokens:
        return False
    if bool(flags.get("has_parallax_occlusion_mapping")):
        return False
    if _payload_virtual_inputs(payload).intersection({"$tintpalettedecal", "$rendertotexture"}):
        return False
    for texture in payload.get("texture_slots", []) or []:
        if not isinstance(texture, dict):
            continue
        role = str(texture.get("role", "")).strip().lower()
        if role == "tint_palette_decal" and bool(texture.get("is_virtual")):
            return False
    return True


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

    def _wire_runtime_parallax(
        self,
        material: bpy.types.Material,
        height_node: bpy.types.Node,
        target_image_nodes: list[bpy.types.Node],
        scale_value: float,
        bias_value: float | None = None,
        location: tuple[float, float] = (-1280, 720),
        uv_tile: float = 1.0,
    ) -> bpy.types.Node | None:
        """Insert the bundled ``POM_Vector`` production POM pipeline
        (30-step ray-march, authored in ``docs/StarBreaker/POM-test.blend``
        and bundled as ``resources/pom_library.blend``) between the
        material's UV source and ``target_image_nodes``' ``Vector``
        inputs.

        ``height_node`` must be a ``ShaderNodeTexImage`` whose ``image``
        slot holds the authored displacement map — its pixels drive the
        ray-march. Because ``POM_Vector``'s internal ``POM_disp`` /
        ``HeightMap`` groups contain sampler datablocks that Blender
        cannot override from outside the group, each unique displacement
        image gets its own appended copy of the whole POM chain (cached
        by image name, see ``_ensure_runtime_parallax_group``).

        Returns the newly-created parallax group node, or ``None`` if the
        material has no node tree, no height image is available, or the
        POM library could not be appended.

        ``scale_value`` is the authored ``PomDisplacement`` public param
        (typically 0.02–0.1 in CryEngine's units). It is scaled up to
        POM-test's ``Scale`` range (≈1.0–3.0) so a 0.05 PomDisplacement
        reads as ≈1.5 POM scale — the reference file's hand-tuned
        default. ``Layers`` is fixed at 40 and ``Bias`` defaults to 0.5,
        but authored height-bias overrides are preserved when available.

        ``uv_tile`` is the layer's UVTiling factor (default 1.0 = no
        tiling). The POM group incorporates the scale internally via its
        ``UV Scale X`` / ``UV Scale Y`` inputs so that both the starting
        UV and the ray-march delta are scaled consistently. Height-sampler
        wrap mode also mirrors this authored repeat intent: explicit tiling
        uses ``REPEAT`` while default UVs stay on ``CLIP`` to avoid atlas
        bleed. Any pre-existing Mapping chain on a target's Vector
        socket is removed before POM wiring so the orphaned nodes can be
        swept later by ``_sweep_unreachable_nodes``.
        """
        node_tree = material.node_tree
        if node_tree is None or height_node is None:
            return None
        if height_node.bl_idname != "ShaderNodeTexImage" or getattr(height_node, "image", None) is None:
            return None

        pom_tree = self._ensure_runtime_parallax_group(
            height_image=height_node.image,
            sampler_extension=_parallax_height_sampler_extension(uv_tile),
        )
        if pom_tree is None:
            return None

        nodes = node_tree.nodes
        links = node_tree.links
        parallax_node = nodes.new("ShaderNodeGroup")
        parallax_node.node_tree = pom_tree
        _refresh_group_node_sockets(parallax_node)
        parallax_node.location = (location[0], location[1])
        parallax_node.label = "StarBreaker POM"

        # POM_Vector inputs (original StarFab pipeline): Layers, Scale, Bias,
        # Non-planar. Layers is the ray-march resolution (reference = 40). Scale
        # is the parallax depth from the authored PomDisplacement, clamped into
        # the visible-but-stable range. Bias is the reference plane = the
        # height-map background so the mid-level renders flush and Scale stays
        # independent of depth (the compensation the broken UV-Scale variant
        # lost). See constants.py and ``_resolve_parallax_bias``.
        self._set_socket_default(_input_socket(parallax_node, "Layers"), POM_VECTOR_LAYERS)
        self._set_socket_default(
            _input_socket(parallax_node, "Scale"),
            max(POM_SCALE_MIN, min(POM_SCALE_MAX, scale_value * POM_SCALE_MULTIPLIER)),
        )
        self._set_socket_default(
            _input_socket(parallax_node, "Bias"),
            self._resolve_parallax_bias(bias_value, height_node),
        )
        # The background-bias read can fail at build time — Blender frees image
        # buffers under a full import's load pressure, so the top-left read
        # returns empty and Bias falls back to 0.5. Tag nodes that depend on the
        # background so a deferred post-import pass (when buffers reliably load)
        # can re-resolve them. See ``_apply_deferred_pom_background_bias``.
        _bg_image = getattr(height_node, "image", None)
        if (bias_value is None or bias_value <= 0.0) and _bg_image is not None:
            parallax_node["sb_pom_height_image"] = _bg_image.name
        self._set_socket_default(_input_socket(parallax_node, "Non-planar"), True)

        offset_vec = _output_socket(parallax_node, "Vector")
        if offset_vec is None:
            return parallax_node
        for tex_node in target_image_nodes:
            if tex_node is None:
                continue
            vector_input = tex_node.inputs.get("Vector")
            if vector_input is None:
                continue
            # Remove any existing link on the Vector socket so POM can take over.  UV scaling is
            # incorporated by the POM group internally via UV Scale X/Y;
            # orphaned Mapping nodes are swept by _sweep_unreachable_nodes.
            for existing_link in list(links):
                if existing_link.to_socket == vector_input:
                    links.remove(existing_link)
            links.new(offset_vec, vector_input)
        return parallax_node

    def _resolve_parallax_bias(
        self,
        bias_value: float | None,
        height_node: bpy.types.Node | None,
    ) -> float:
        """Resolve the POM reference plane (POM_Vector ``Bias``).

        Game-authored ``HeightBias`` wins when present; otherwise derive it from
        the height map's background — the top-left pixel luminance, which for a
        decal atlas is the flat surface level — so the mid-level sits flush
        (matching the original StarFab POM). Falls back to 0.5 if no pixels are
        readable.
        """
        if bias_value is not None and bias_value > 0.0:
            return max(0.0, min(1.0, bias_value))
        background = _height_image_background_bias(getattr(height_node, "image", None))
        if background is not None:
            return max(0.0, min(1.0, background))
        return 0.5

    def _apply_deferred_pom_background_bias(self) -> None:
        """Re-resolve POM ``Bias`` from the height-map background post-import.

        The build-time top-left read can return an empty buffer (Blender frees
        image buffers under the load pressure of a full import), leaving Bias at
        the 0.5 fallback. ``_wire_runtime_parallax`` tags every background-driven
        POM node with ``sb_pom_height_image``; by now the buffers load reliably,
        so recompute each tagged node's background and update its Bias once.
        """
        background_by_image: dict[str, float | None] = {}
        for material in bpy.data.materials:
            tree = getattr(material, "node_tree", None)
            if tree is None:
                continue
            for node in tree.nodes:
                if node.bl_idname != "ShaderNodeGroup":
                    continue
                image_name = node.get("sb_pom_height_image")
                if not image_name:
                    continue
                if image_name not in background_by_image:
                    background_by_image[image_name] = _height_image_background_bias(
                        bpy.data.images.get(image_name)
                    )
                background = background_by_image[image_name]
                if background is not None:
                    socket = _input_socket(node, "Bias")
                    if socket is not None and hasattr(socket, "default_value"):
                        socket.default_value = max(0.0, min(1.0, background))
                try:
                    del node["sb_pom_height_image"]
                except Exception:
                    pass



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
            if emission_color is not None:
                if base_socket is not None:
                    links.new(base_socket, emission_color)
                elif palette is not None and plan.uses_palette:
                    emissive = self._palette_color_socket(nodes, palette, "primary", x=80, y=300)
                    links.new(emissive, emission_color)
            emission_strength = _input_socket(principled, "Emission Strength")
            if emission_strength is not None:
                emission_strength.default_value = 2.0

        self._wire_surface_shader_to_output(nodes, links, surface_shader, output, plan, submaterial)

        self._configure_material(material, blend_method=plan.blend_method, shadow_method=plan.shadow_method)

    # ------------------------------------------------------------------
    # Option E2-Lite: per-(decal, host-channel) clones so each decal
    # object picks up the palette colour of its nearest paint material
    # instead of the palette's ship-UV-space ``Decal Color`` lookup.
    # ------------------------------------------------------------------

    _MESH_DECAL_HOST_CHANNEL_OUTPUT: dict[str, str] = {
        "primary": "Primary",
        "secondary": "Secondary",
        "tertiary": "Tertiary",
        "glass": "Glass Color",
    }

    # Suffix of the palette output for each channel's specular reflectance
    # colour and glossiness. Primary/Secondary/Tertiary expose
    # ``<Channel> SpecColor`` / ``<Channel> Glossiness``; glass exposes
    # ``Glass SpecColor`` / ``Glass Glossiness``.
    _MESH_DECAL_HOST_CHANNEL_SPEC: dict[str, str] = {
        "primary": "Primary SpecColor",
        "secondary": "Secondary SpecColor",
        "tertiary": "Tertiary SpecColor",
        "glass": "Glass SpecColor",
    }
    _MESH_DECAL_HOST_CHANNEL_GLOSS: dict[str, str] = {
        "primary": "Primary Glossiness",
        "secondary": "Secondary Glossiness",
        "tertiary": "Tertiary Glossiness",
        "glass": "Glass Glossiness",
    }
    _DECAL_HOST_VARIANT_MARKERS = ("__decal_", "__host_mat_", "__host_rgb_", "__host_")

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

    @classmethod
    def _object_material_signature(cls, obj: bpy.types.Object) -> tuple[int, tuple[int, ...]]:
        data_pointer = cls._id_pointer(getattr(obj, "data", None))
        material_pointers: list[int] = []
        for slot in getattr(obj, "material_slots", []) or []:
            mat = slot.material if slot is not None else None
            material_pointers.append(cls._id_pointer(mat))
        return data_pointer, tuple(material_pointers)

    @staticmethod
    def _stored_decal_host_channel(obj: bpy.types.Object | None) -> str | None:
        if obj is None or not hasattr(obj, "get"):
            return None
        channel = obj.get(PROP_DECAL_HOST_CHANNEL)
        if not isinstance(channel, str):
            return None
        normalized = channel.strip().lower()
        if normalized in {"primary", "secondary", "tertiary", "glass"}:
            return normalized
        return None

    @staticmethod
    def _stored_decal_host_rgb(obj: bpy.types.Object | None) -> tuple[float, float, float] | None:
        if obj is None or not hasattr(obj, "get"):
            return None
        rgb = obj.get(PROP_DECAL_HOST_RGB)
        if isinstance(rgb, str):
            try:
                rgb = json.loads(rgb)
            except Exception:
                return None
        if not isinstance(rgb, (list, tuple)) or len(rgb) < 3:
            return None
        try:
            return (float(rgb[0]), float(rgb[1]), float(rgb[2]))
        except (TypeError, ValueError):
            return None

    @staticmethod
    def _mesh_decal_pom_is_control_only(material: bpy.types.Material) -> bool:
        """Return whether a POM MeshDecal only carries control maps.

        Star Engine can apply MeshDecal POM height/normal into the host
        surface without authoring an additional decal colour. Those control
        layers carry POM plus diffuse/normal/height slots, but lack the
        structural decal/stencil/tint-mask signals used by visible decals.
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
        flags = payload.get("decoded_feature_flags") or {}
        if bool(flags.get("has_decal")) or bool(flags.get("has_stencil_map")):
            return False
        tokens = {
            str(token).strip().upper()
            for token in flags.get("tokens", []) or []
            if str(token).strip()
        }
        if tokens.intersection({"DECAL", "STENCIL_MAP", "DECAL_OPACITY_MAP"}):
            return False
        visible_roles = {
            "decal_sheet",
            "opacity",
            "stencil",
            "tint_mask",
            "tint_palette_decal",
            "render_to_texture",
        }
        for texture in payload.get("texture_slots", []) or []:
            if not isinstance(texture, dict):
                continue
            role = str(texture.get("role", "")).strip().lower()
            if role in visible_roles:
                return False
            slot = str(texture.get("slot", "")).strip().lower()
            if slot in {"texslot5", "texslot6", "texslot7", "texslot8"}:
                return False
        virtual_inputs = {
            str(value).strip().lower()
            for value in payload.get("virtual_inputs", []) or []
            if str(value).strip()
        }
        if virtual_inputs.intersection({"$tintpalettedecal", "$rendertotexture"}):
            return False
        return True

    def _mesh_decal_allows_rgb_host_variant(self, material: bpy.types.Material) -> bool:
        """Return whether a MeshDecal can safely use a fixed-RGB host tint."""

        if material is None or not hasattr(material, "get"):
            return False
        if material.get(PROP_SHADER_FAMILY) != "MeshDecal":
            return False
        return not self._mesh_decal_pom_is_control_only(material)

    @staticmethod
    def _illum_decal_needs_host_composite(material: bpy.types.Material) -> bool:
        if material is None or not hasattr(material, "get"):
            return False
        if material.get(PROP_SHADER_FAMILY) != "Illum":
            return False
        if bool(material.get(PROP_HAS_POM, False)):
            return False
        if material.get(PROP_TEMPLATE_KEY) != "decal_stencil":
            return False
        raw = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(raw, str) or not raw.strip():
            return False
        try:
            payload = json.loads(raw)
        except (TypeError, ValueError):
            return False
        return _illum_payload_is_local_opacity_decal(payload)

    def _material_palette_channel(self, material: bpy.types.Material | None) -> str | None:
        if material is None or not hasattr(material, "get"):
            return None
        raw = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(raw, str) or not raw.strip():
            return None
        try:
            payload = json.loads(raw)
        except (TypeError, ValueError):
            return None
        routing = payload.get("palette_routing") or {}
        material_channel = routing.get("material_channel") or {}
        name = material_channel.get("name")
        if isinstance(name, str) and name.lower() in {"primary", "secondary", "tertiary", "glass"}:
            return name.lower()
        for binding in routing.get("layer_channels", []) or []:
            channel = (binding or {}).get("channel") or {}
            name = channel.get("name")
            if isinstance(name, str) and name.lower() in {"primary", "secondary", "tertiary", "glass"}:
                return name.lower()
        return None

    @staticmethod
    def _polygon_center(obj: bpy.types.Object, polygon: Any) -> tuple[float, float, float] | None:
        vertices = getattr(getattr(obj, "data", None), "vertices", None)
        indices = getattr(polygon, "vertices", None)
        if vertices is None or indices is None:
            return None
        coords: list[tuple[float, float, float]] = []
        for index in indices:
            try:
                co = vertices[int(index)].co
                coords.append((float(co.x), float(co.y), float(co.z)))
            except Exception:
                return None
        if not coords:
            return None
        inv = 1.0 / float(len(coords))
        return (
            sum(co[0] for co in coords) * inv,
            sum(co[1] for co in coords) * inv,
            sum(co[2] for co in coords) * inv,
        )

    @staticmethod
    def _squared_distance(a: tuple[float, float, float], b: tuple[float, float, float]) -> float:
        return (
            (a[0] - b[0]) * (a[0] - b[0])
            + (a[1] - b[1]) * (a[1] - b[1])
            + (a[2] - b[2]) * (a[2] - b[2])
        )

    def _object_material_index_for_variant(
        self,
        obj: bpy.types.Object,
        material: bpy.types.Material,
    ) -> int | None:
        for index, slot in enumerate(getattr(obj, "material_slots", []) or []):
            if slot is not None and slot.material is material:
                return index
        mesh_materials = getattr(getattr(obj, "data", None), "materials", None)
        if mesh_materials is None or not hasattr(mesh_materials, "append"):
            return None
        try:
            mesh_materials.append(material)
            return len(mesh_materials) - 1
        except Exception:
            return None

    def _local_mesh_for_edit(self, obj: bpy.types.Object) -> Any:
        """Return ``obj``'s mesh, made local first when it is linked from a library.

        A package ``scene.blend`` links its meshes from the ``Data/`` libraries. Edits
        to a linked mesh (face slots, appended materials) live only in memory: a saved
        file reads the mesh from its library again and loses them (WOR-1367). Objects
        that share one linked mesh share its local copy.
        """
        mesh = getattr(obj, "data", None)
        if mesh is None or getattr(mesh, "library", None) is None:
            return mesh
        localized = getattr(self, "localized_meshes", None)
        if localized is None:
            localized = {}
            self.localized_meshes = localized
        pointer = self._id_pointer(mesh)
        local_mesh = localized.get(pointer)
        if local_mesh is None:
            local_mesh = mesh.copy()
            localized[pointer] = local_mesh
        obj.data = local_mesh
        return local_mesh

    def _restore_generated_decal_host_variant_polygons(
        self,
        obj: bpy.types.Object,
        *,
        protected_slot_count: int,
    ) -> int:
        """Move polygons from stale generated decal-host slots back to base slots.

        Palette/paint rebuilds replace the authored material slots first and
        then run the POM spatial rebind. Older imports may still have extra
        ``__host_*`` slots appended after the authored slots, with polygons
        pointing at those old clones. Fold those polygons back to the current
        sidecar's matching source material so the rebind can regenerate clones
        from the active paint variant instead of preserving old skin colours.
        """

        slots = list(getattr(obj, "material_slots", []) or [])
        if not slots:
            return 0
        protected_slot_count = max(0, min(int(protected_slot_count), len(slots)))
        base_slot_by_source: dict[str, int] = {}
        for slot_index, slot in enumerate(slots[:protected_slot_count]):
            material = slot.material if slot is not None else None
            if material is None:
                continue
            source_name = _canonical_source_name(material.name)
            if source_name:
                base_slot_by_source.setdefault(source_name, slot_index)

        if not base_slot_by_source:
            return 0

        restore_slot_by_stale_slot: dict[int, int] = {}
        for slot_index, slot in enumerate(slots[protected_slot_count:], start=protected_slot_count):
            material = slot.material if slot is not None else None
            if material is None or not self._material_is_decal_host_variant(material):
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
        for polygon in getattr(getattr(obj, "data", None), "polygons", []) or []:
            material_index = int(getattr(polygon, "material_index", 0))
            target_slot = restore_slot_by_stale_slot.get(material_index)
            if target_slot is None:
                continue
            polygon.material_index = target_slot
            changed += 1
        return changed

    @classmethod
    def _material_is_decal_host_variant(cls, material: bpy.types.Material) -> bool:
        if material is None or not hasattr(material, "get"):
            return False
        name = getattr(material, "name", "")
        if any(marker in name for marker in cls._DECAL_HOST_VARIANT_MARKERS):
            return True
        return any(
            material.get(prop) is not None
            for prop in (
                "starbreaker_decal_host_material_key",
                "starbreaker_decal_host_channel",
                "starbreaker_decal_host_rgb_key",
                "starbreaker_decal_host_composite_mode",
            )
        )

    def _material_is_mesh_decal_host_candidate(self, material: bpy.types.Material | None) -> bool:
        """Return whether ``material`` is a real receiver for MeshDecal POM."""

        if material is None or not hasattr(material, "get"):
            return False
        if self._material_is_decal_host_variant(material):
            return False
        shader_family = material.get(PROP_SHADER_FAMILY)
        if shader_family in {"MeshDecal", "Illum"}:
            return False
        return True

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
        result, and removing it would free a material that earlier objects still use."""
        if clone is None:
            return False
        identity = self._decal_host_variant_identity(*parts)
        if clone.get(PROP_MATERIAL_IDENTITY) != identity:
            return False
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

    @staticmethod
    def _translated_host_color_input(group_name: str) -> str | None:
        """The input of an ``SB To Principled`` group that is the host colour of a decal:
        ``Albedo``. Glass has none, as the hand port's glass (its group ``SB_GlassPBR_v1``
        has no host colour here)."""
        return None if group_name == to_principled_name("glass") else "Albedo"

    @staticmethod
    def _host_material_color_socket(material: bpy.types.Material | None) -> Any:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return None
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None:
                continue
            if tree.name == "StarBreaker Runtime Principled":
                target = node.inputs.get("Base Color")
            elif tree.name.startswith("StarBreaker Runtime Illum"):
                target = node.inputs.get("Primary Color")
            elif tree.name.startswith("StarBreaker Runtime HardSurface"):
                target = node.inputs.get("Primary Color")
            elif tree.name.startswith("StarBreaker Runtime Glass"):
                target = node.inputs.get("Base Color")
            elif tree.name.startswith(TO_PRINCIPLED_PREFIX):
                name = BuildersMixin._translated_host_color_input(tree.name)
                target = node.inputs.get(name) if name else None
            else:
                target = None
            source = BuildersMixin._socket_link_source(target)
            if source is not None:
                return source
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None:
                continue
            if tree.name in {
                "StarBreaker Runtime LayerSurface",
                "StarBreaker Runtime LayeredInputs",
            }:
                color = node.outputs.get("Color")
                if color is not None:
                    return color
        return None

    @staticmethod
    def _copy_socket_upstream_into_tree(
        source_socket: Any,
        target_tree: bpy.types.NodeTree,
        *,
        name_prefix: str = "SB_Copy_",
    ) -> Any:
        source_node = getattr(source_socket, "node", None)
        source_tree = getattr(source_node, "id_data", None)
        if source_node is None:
            return None
        if source_tree is None:
            # Unit-test fakes do not expose id_data; fall back to copying the
            # source node alone so tests can validate the wiring contract.
            source_tree = type("_SingleNodeTree", (), {"links": []})()

        copy_color_output_only = BuildersMixin._socket_is_color_output(source_socket)
        nodes_to_copy: list[Any] = []
        visited_nodes: set[int] = set()

        def visit(node: Any) -> None:
            node_key = id(node)
            if node_key in visited_nodes:
                return
            visited_nodes.add(node_key)
            for link in getattr(source_tree, "links", []) or []:
                if link.to_node is node:
                    if (
                        node is source_node
                        and copy_color_output_only
                        and not BuildersMixin._host_color_copy_allows_input_link(link)
                    ):
                        continue
                    visit(link.from_node)
            nodes_to_copy.append(node)

        visit(source_node)

        node_map: dict[Any, Any] = {}
        for node in nodes_to_copy:
            try:
                clone = target_tree.nodes.new(node.bl_idname)
            except Exception:
                continue
            node_map[node] = clone
            clone.name = f"{name_prefix}{getattr(node, 'name', clone.name)}"
            clone.label = getattr(node, "label", "")
            try:
                clone.location = (getattr(node.location, "x", 0.0) - 860.0, getattr(node.location, "y", 0.0) - 360.0)
            except Exception:
                pass
            for attr in (
                "blend_type",
                "operation",
                "use_clamp",
                "data_type",
                "factor_mode",
                "clamp_factor",
                "clamp_result",
                "extension",
                "interpolation",
                "projection",
            ):
                if hasattr(node, attr) and hasattr(clone, attr):
                    try:
                        setattr(clone, attr, getattr(node, attr))
                    except Exception:
                        pass
            if hasattr(node, "node_tree") and hasattr(clone, "node_tree"):
                try:
                    clone.node_tree = node.node_tree
                    _refresh_group_node_sockets(clone)
                except Exception:
                    pass
            if hasattr(node, "image") and hasattr(clone, "image"):
                try:
                    clone.image = node.image
                except Exception:
                    pass
            for source_input in getattr(node, "inputs", []) or []:
                target_input = clone.inputs.get(source_input.name)
                if target_input is None or not hasattr(source_input, "default_value"):
                    continue
                try:
                    target_input.default_value = source_input.default_value
                except Exception:
                    pass
            for source_output in getattr(node, "outputs", []) or []:
                target_output = clone.outputs.get(source_output.name)
                if target_output is None or not hasattr(source_output, "default_value"):
                    continue
                try:
                    target_output.default_value = source_output.default_value
                except Exception:
                    pass

        for link in getattr(source_tree, "links", []) or []:
            from_node = node_map.get(link.from_node)
            to_node = node_map.get(link.to_node)
            if from_node is None or to_node is None:
                continue
            from_socket = from_node.outputs.get(link.from_socket.name)
            to_socket = to_node.inputs.get(link.to_socket.name)
            if from_socket is None or to_socket is None:
                continue
            try:
                target_tree.links.new(from_socket, to_socket)
            except Exception:
                pass

        copied_source = node_map.get(source_node)
        if copied_source is None:
            return None
        copied_socket = copied_source.outputs.get(source_socket.name)
        if copied_socket is not None:
            return copied_socket
        try:
            index = list(source_node.outputs).index(source_socket)
            return copied_source.outputs[index]
        except Exception:
            return None

    @staticmethod
    def _socket_is_color_output(socket: Any) -> bool:
        name = str(getattr(socket, "name", "") or "").strip().lower()
        return name in {"color", "base color"} or name.endswith(" color")

    @staticmethod
    def _host_color_copy_allows_input_link(link: Any) -> bool:
        socket = getattr(link, "to_socket", None)
        name = str(getattr(socket, "name", "") or "").strip().lower()
        if not name:
            return True
        return not any(keyword in name for keyword in NON_COLOR_INPUT_KEYWORDS)

    @staticmethod
    def _socket_link_source(socket: Any) -> Any:
        if socket is None:
            return None
        links = getattr(socket, "links", None)
        if not links:
            return None
        try:
            return links[0].from_socket
        except Exception:
            return None

    @staticmethod
    def _socket_default_color_source(
        nodes: bpy.types.Nodes,
        socket: Any,
        *,
        name: str,
    ) -> Any:
        if socket is None or not hasattr(socket, "default_value"):
            return None
        try:
            value = socket.default_value
            if isinstance(value, (int, float)):
                color = (float(value), float(value), float(value), 1.0)
            else:
                parts = list(value)
                color = (
                    float(parts[0]),
                    float(parts[1]),
                    float(parts[2]),
                    float(parts[3]) if len(parts) > 3 else 1.0,
                )
        except Exception:
            return None
        try:
            rgb = nodes.new("ShaderNodeRGB")
            rgb.name = name
            rgb.label = name
            rgb.outputs[0].default_value = color
            return rgb.outputs[0]
        except Exception:
            return None

    @staticmethod
    def _illum_decal_overlay_factor(material: bpy.types.Material) -> float:
        raw = material.get(PROP_SUBMATERIAL_JSON) if hasattr(material, "get") else None
        if not isinstance(raw, str) or not raw.strip():
            return 1.0
        try:
            submaterial = SubmaterialRecord.from_value(json.loads(raw))
        except (TypeError, ValueError):
            return 1.0
        factor = 1.0
        for name in ("DecalDiffuseOpacity", "DecalAlphaMult"):
            value = _optional_float_public_param(submaterial, name)
            if value is not None:
                factor *= value
        return _clamp_unit_float(factor)

    @staticmethod
    def _illum_decal_surface_sources(
        material: bpy.types.Material,
    ) -> tuple[Any, Any, Any]:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return None, None, None
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None or not tree.name.startswith("StarBreaker Runtime Illum"):
                continue
            return (
                BuildersMixin._socket_link_source(node.inputs.get("Primary Color")),
                BuildersMixin._socket_link_source(node.inputs.get("Primary Alpha")),
                BuildersMixin._socket_link_source(node.inputs.get("Primary Normal")),
            )
        return None, None, None

    @staticmethod
    def _host_material_color_target(material: bpy.types.Material) -> tuple[Any, Any]:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return None, None
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None:
                continue
            if tree.name == "StarBreaker Runtime Principled":
                target = node.inputs.get("Base Color")
            elif tree.name.startswith("StarBreaker Runtime Illum"):
                target = node.inputs.get("Primary Color")
            elif tree.name.startswith("StarBreaker Runtime HardSurface"):
                target = node.inputs.get("Primary Color")
            elif tree.name.startswith("StarBreaker Runtime Glass"):
                target = node.inputs.get("Base Color")
            elif tree.name.startswith(TO_PRINCIPLED_PREFIX):
                name = BuildersMixin._translated_host_color_input(tree.name)
                target = node.inputs.get(name) if name else None
            else:
                target = None
            if target is not None:
                source = BuildersMixin._socket_link_source(target)
                if source is not None or hasattr(target, "default_value"):
                    return target, source
        return None, None

    @staticmethod
    def _host_material_normal_target(material: bpy.types.Material) -> tuple[Any, Any]:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return None, None
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None:
                continue
            if tree.name.startswith("StarBreaker Runtime Illum") or tree.name.startswith("StarBreaker Runtime HardSurface"):
                target = node.inputs.get("Primary Normal")
            elif tree.name == "StarBreaker Runtime Principled":
                target = node.inputs.get("Normal Color")
            else:
                target = None
            if target is not None:
                return target, BuildersMixin._socket_link_source(target)
        return None, None

    @staticmethod
    def _apply_illum_decal_normal_overlay(
        nodes: bpy.types.Nodes,
        links: bpy.types.NodeLinks,
        *,
        normal_target: Any,
        host_normal_source: Any,
        decal_normal_source: Any,
        factor_source: Any,
    ) -> None:
        if normal_target is None or host_normal_source is None or decal_normal_source is None or factor_source is None:
            return
        try:
            mix = nodes.new("ShaderNodeMix")
            mix.name = "SB_IllumDecalOverlayNormal"
            mix.label = "Illum decal normal over host"
            mix.data_type = "VECTOR"
            mix.factor_mode = "UNIFORM"
            factor_input = mix.inputs.get("Factor") or mix.inputs[0]
            a_input = mix.inputs.get("A") or mix.inputs[4]
            b_input = mix.inputs.get("B") or mix.inputs[5]
            result_output = mix.outputs.get("Result") or mix.outputs[1]
            links.new(factor_source, factor_input)
            links.new(host_normal_source, a_input)
            links.new(decal_normal_source, b_input)
            for link in list(normal_target.links):
                links.remove(link)
            links.new(result_output, normal_target)
        except Exception:
            return

    def _ensure_host_with_illum_decal_opacity_variant(
        self,
        decal_material: bpy.types.Material,
        host_material: bpy.types.Material,
    ) -> bpy.types.Material | None:
        """Disabled: Illum opacity decals keep their authored material.

        The previous implementation cloned the nearest host material into a
        ``__decal_*`` composite for every host/decal pair. That approximated a
        render-time overlay inside Blender's one-material-per-face model, but
        it multiplied material and node counts on dense optic meshes. Star
        Engine treats these entries as decal overlay materials; the importer
        should not replace them with host material clones.
        """

        return None

    def _ensure_illum_decal_host_material_variant(
        self,
        material: bpy.types.Material,
        host_material: bpy.types.Material,
    ) -> bpy.types.Material | None:
        return self._ensure_host_with_illum_decal_opacity_variant(material, host_material)

    def _rebind_illum_opacity_decals_by_nearest_host(
        self,
        obj: bpy.types.Object,
        palette: PaletteRecord | None,
        decal_slots: list[tuple[int, bpy.types.Material]],
    ) -> int:
        # Illum DECAL_OPACITY_MAP materials are authored overlay materials.
        # Do not clone nearby host materials into ``__decal_*`` composites:
        # that creates one material per host/decal pair and dominates import
        # time on optics with many small decal polygons.
        return 0

    def _rebind_mesh_pom_decals_by_nearest_host(
        self,
        obj: bpy.types.Object,
        palette: PaletteRecord | None,
        decal_slots: list[tuple[int, bpy.types.Material]],
        *,
        host_material_overlay: bool = True,
    ) -> int:
        """Bind each connected POM decal island to the host material nearest it.

        ``host_material_overlay`` (FPS weapons) clones the host material under a
        relief-only POM; otherwise the island takes the host's palette channel, or
        the host's authored tint when it has no channel.
        """
        data = getattr(obj, "data", None)
        polygons = list(getattr(data, "polygons", []) or [])
        if not polygons or not decal_slots:
            return 0

        host_materials_by_slot: dict[int, bpy.types.Material] = {}
        for slot_index, slot in enumerate(getattr(obj, "material_slots", []) or []):
            mat = slot.material if slot is not None else None
            if not self._material_is_mesh_decal_host_candidate(mat):
                continue
            host_materials_by_slot[slot_index] = mat
        if not host_materials_by_slot:
            return 0

        polygon_centers: dict[int, tuple[float, float, float]] = {}
        host_polygons: list[tuple[tuple[float, float, float], bpy.types.Material]] = []
        for polygon_index, polygon in enumerate(polygons):
            host_material = host_materials_by_slot.get(int(getattr(polygon, "material_index", 0)))
            if host_material is None:
                continue
            center = self._polygon_center(obj, polygon)
            if center is not None:
                polygon_centers[polygon_index] = center
                host_polygons.append((center, host_material))
        if not host_polygons:
            return 0
        host_kdtree = None
        if _mathutils_kdtree is not None:
            try:
                host_kdtree = _mathutils_kdtree.KDTree(len(host_polygons))
                for host_index, (center, _material) in enumerate(host_polygons):
                    host_kdtree.insert(center, host_index)
                host_kdtree.balance()
            except Exception:
                host_kdtree = None

        decal_materials_by_slot = {slot_index: material for slot_index, material in decal_slots}
        decal_slot_indices = set(decal_materials_by_slot)
        decal_polygon_indices: list[int] = []
        decal_vertices_by_index: dict[int, set[int]] = {}
        vertex_to_decal_indices: dict[int, list[int]] = {}
        for polygon_index, polygon in enumerate(polygons):
            source_slot = int(getattr(polygon, "material_index", 0))
            if source_slot not in decal_slot_indices:
                continue
            center = polygon_centers.get(polygon_index)
            if center is None:
                center = self._polygon_center(obj, polygon)
            if center is None:
                continue
            polygon_centers[polygon_index] = center
            decal_polygon_indices.append(polygon_index)
            vertices = {
                int(vertex_index)
                for vertex_index in (getattr(polygon, "vertices", []) or [])
            }
            decal_vertices_by_index[polygon_index] = vertices
            for vertex_index in vertices:
                vertex_to_decal_indices.setdefault(vertex_index, []).append(polygon_index)

        components: list[list[int]] = []
        visited: set[int] = set()
        for start_index in decal_polygon_indices:
            if start_index in visited:
                continue
            source_slot = int(getattr(polygons[start_index], "material_index", 0))
            stack = [start_index]
            visited.add(start_index)
            component: list[int] = []
            while stack:
                polygon_index = stack.pop()
                component.append(polygon_index)
                for vertex_index in decal_vertices_by_index.get(polygon_index, set()):
                    for neighbor_index in vertex_to_decal_indices.get(vertex_index, []):
                        if neighbor_index in visited:
                            continue
                        if int(getattr(polygons[neighbor_index], "material_index", 0)) != source_slot:
                            continue
                        visited.add(neighbor_index)
                        stack.append(neighbor_index)
            components.append(component)

        if components:
            # Same face order in the copy: the indices above still hold.
            polygons = list(getattr(self._local_mesh_for_edit(obj), "polygons", []) or [])

        variants_by_key: dict[tuple[str, str, int], int] = {}
        changed = 0
        for component in components:
            if not component:
                continue
            source_slot = int(getattr(polygons[component[0]], "material_index", 0))
            source_material = decal_materials_by_slot.get(source_slot)
            if source_material is None:
                continue
            host_scores: dict[int, tuple[bpy.types.Material, float, float]] = {}
            for polygon_index in component:
                center = polygon_centers.get(polygon_index)
                if center is None:
                    continue
                for host_center, candidate_host, distance in self._nearest_mesh_decal_host_candidates(
                    center,
                    host_polygons,
                    host_kdtree,
                ):
                    host_id = self._id_pointer(candidate_host)
                    weight = 1.0 / max(distance, 1.0e-12)
                    _mat, total_weight, total_distance = host_scores.get(
                        host_id,
                        (candidate_host, 0.0, 0.0),
                    )
                    host_scores[host_id] = (
                        candidate_host,
                        total_weight + weight,
                        total_distance + distance,
                    )
            if not host_scores:
                continue
            host_material, _total_weight, _total_distance = min(
                host_scores.values(),
                key=lambda item: (-item[1], item[2], self._decal_host_material_key(item[0])),
            )

            variant: bpy.types.Material | None = None
            variant_key: tuple[str, str, int] | None = None
            if host_material_overlay and self._mesh_decal_pom_is_control_only(source_material):
                host_key = self._decal_host_material_key(host_material)
                variant_key = ("host_material", host_key, id(source_material))
                target_index = variants_by_key.get(variant_key)
                if target_index is None:
                    variant = self._ensure_mesh_decal_host_material_variant(source_material, host_material)
            else:
                channel = self._material_palette_channel(host_material)
                if channel is not None and palette is not None:
                    variant_key = ("channel", channel, id(source_material))
                    target_index = variants_by_key.get(variant_key)
                    if target_index is None:
                        variant = self._ensure_mesh_decal_host_variant(source_material, channel, palette)
                else:
                    if host_material_overlay and not self._mesh_decal_allows_rgb_host_variant(source_material):
                        continue
                    rgb = self._read_paint_tint_rgb(host_material)
                    if rgb is None:
                        continue
                    rgb_key = self._rgb_variant_key(rgb)
                    variant_key = ("rgb", rgb_key, id(source_material))
                    target_index = variants_by_key.get(variant_key)
                    if target_index is None:
                        variant = self._ensure_mesh_decal_host_rgb_variant(source_material, rgb)
            if variant_key is None:
                continue
            target_index = variants_by_key.get(variant_key)
            if target_index is None:
                if variant is None:
                    continue
                target_index = self._object_material_index_for_variant(obj, variant)
                if target_index is None:
                    continue
                variants_by_key[variant_key] = target_index
            for polygon_index in component:
                polygon = polygons[polygon_index]
                if polygon.material_index != target_index:
                    polygon.material_index = target_index
                    changed += 1
        return changed

    def _nearest_mesh_decal_host_candidates(
        self,
        center: tuple[float, float, float],
        host_polygons: list[tuple[tuple[float, float, float], bpy.types.Material]],
        host_kdtree: object | None,
    ) -> list[tuple[tuple[float, float, float], bpy.types.Material, float]]:
        """Return a small local host neighborhood around a MeshDecal polygon."""

        if not host_polygons:
            return []
        count = min(8, len(host_polygons))
        candidates: list[tuple[tuple[float, float, float], bpy.types.Material, float]] = []
        if host_kdtree is not None and hasattr(host_kdtree, "find_n"):
            try:
                for _co, host_index, distance in host_kdtree.find_n(center, count):
                    host_center, candidate_host = host_polygons[int(host_index)]
                    candidates.append((host_center, candidate_host, float(distance) * float(distance)))
            except Exception:
                candidates = []
        if not candidates:
            nearest = sorted(
                host_polygons,
                key=lambda item: self._squared_distance(center, item[0]),
            )[:count]
            candidates = [
                (host_center, candidate_host, self._squared_distance(center, host_center))
                for host_center, candidate_host in nearest
            ]
        return candidates

    @staticmethod
    def _submaterial_palette_channel(submaterial: SubmaterialRecord) -> str | None:
        routing = getattr(submaterial, "palette_routing", None)
        material_channel = getattr(routing, "material_channel", None) if routing is not None else None
        if material_channel is not None:
            name = getattr(material_channel, "name", None)
            if isinstance(name, str) and name:
                return name.lower()
        for binding in getattr(routing, "layer_channels", []) or []:
            channel = getattr(binding, "channel", None)
            name = getattr(channel, "name", None) if channel is not None else None
            if isinstance(name, str) and name:
                return name.lower()
        return None

    @staticmethod
    def _submaterial_authored_tint_rgb(
        submaterial: SubmaterialRecord,
    ) -> tuple[float, float, float] | None:
        for layer in getattr(submaterial, "layer_manifest", []) or []:
            tint_color = getattr(layer, "tint_color", None)
            if isinstance(tint_color, (list, tuple)) and len(tint_color) >= 3:
                rgb = (float(tint_color[0]), float(tint_color[1]), float(tint_color[2]))
                if rgb != (1.0, 1.0, 1.0):
                    return rgb
            for attribute in getattr(layer, "authored_attributes", []) or []:
                name = str((attribute or {}).get("name", "")).lower()
                if name != "tintcolor":
                    continue
                value = (attribute or {}).get("value")
                if not isinstance(value, str):
                    continue
                parts = [part.strip() for part in value.split(",")]
                if len(parts) < 3:
                    continue
                try:
                    rgb = (float(parts[0]), float(parts[1]), float(parts[2]))
                except ValueError:
                    continue
                if rgb != (1.0, 1.0, 1.0):
                    return rgb
        return None

    @staticmethod
    def _submaterial_is_host_candidate(submaterial: SubmaterialRecord) -> bool:
        shader_family = getattr(submaterial, "shader_family", None)
        if shader_family == "MeshDecal":
            return False
        try:
            if template_plan_for_submaterial(submaterial).template_key == "decal_stencil":
                return False
        except Exception:
            pass
        return True

    def _polygon_counts_by_material_index(self, obj: bpy.types.Object) -> dict[int, int]:
        cache = getattr(self, "mesh_polygon_counts_cache", None)
        data = getattr(obj, "data", None)
        data_pointer = self._id_pointer(data)
        if cache is not None and data_pointer in cache:
            return cache[data_pointer]
        counts: dict[int, int] = {}
        polygons = getattr(data, "polygons", None) if data is not None else None
        if polygons is None:
            return counts
        for poly in polygons:
            idx = int(getattr(poly, "material_index", 0))
            counts[idx] = counts.get(idx, 0) + 1
        if cache is not None:
            cache[data_pointer] = counts
        return counts

    def _derive_decal_host_route_from_submaterials(
        self,
        obj: bpy.types.Object,
        slot_submaterials: list[SubmaterialRecord | None],
    ) -> tuple[str | None, tuple[float, float, float] | None]:
        priorities = ("primary", "secondary", "tertiary", "glass")
        slot_channels: dict[int, str] = {}
        slot_tints: dict[int, tuple[float, float, float]] = {}
        for slot_index, submaterial in enumerate(slot_submaterials):
            if submaterial is None or not self._submaterial_is_host_candidate(submaterial):
                continue
            channel = self._submaterial_palette_channel(submaterial)
            if channel in priorities:
                slot_channels[slot_index] = channel
            tint = self._submaterial_authored_tint_rgb(submaterial)
            if tint is not None:
                slot_tints[slot_index] = tint

        if slot_channels:
            unique_channels = set(slot_channels.values())
            if len(unique_channels) == 1:
                return next(iter(unique_channels)), None
            counts = self._polygon_counts_by_material_index(obj)
            channel_counts: dict[str, int] = {}
            for slot_index, channel in slot_channels.items():
                channel_counts[channel] = channel_counts.get(channel, 0) + max(1, counts.get(slot_index, 0))
            return (
                min(channel_counts, key=lambda channel: (-channel_counts[channel], priorities.index(channel))),
                None,
            )

        if slot_tints:
            if len(slot_tints) == 1:
                return None, next(iter(slot_tints.values()))
            counts = self._polygon_counts_by_material_index(obj)
            weighted_tints = [
                (max(1, counts.get(slot_index, 0)), tint)
                for slot_index, tint in slot_tints.items()
            ]
            weighted_tints.sort(key=lambda item: item[0], reverse=True)
            return None, weighted_tints[0][1]

        return None, None

    def _mesh_decal_host_channel_for_object(self, obj: bpy.types.Object) -> str | None:
        """Scan ``obj``'s material slots for a non-decal paint material
        with a palette channel assignment. Returns the canonical channel
        name ("primary" / "secondary" / "tertiary" / "glass") of the
        dominant paint coverage on the object, or None if no host paint
        material is found. Prefers explicit palette_routing metadata on
        the submaterial JSON; falls back to a material name heuristic
        ("_Paint_Primary" etc.). Falls through to the parent object's
        material slots when ``obj`` itself carries only decal
        materials (typical of ``dec_*`` children split off their host
        ``geo_*`` geometry).
        """
        stored = self._stored_decal_host_channel(obj)
        if stored is not None:
            return stored
        channel = self._scan_slots_for_host_channel(obj)
        if channel is not None:
            return channel
        parent = getattr(obj, "parent", None)
        if parent is not None:
            stored = self._stored_decal_host_channel(parent)
            if stored is not None:
                return stored
            channel = self._scan_slots_for_host_channel(parent)
        return channel

    def _scan_slots_for_host_channel(self, obj: bpy.types.Object) -> str | None:
        cache = getattr(self, "host_channel_cache", None)
        cache_key = self._object_material_signature(obj) if cache is not None else None
        if cache is not None and cache_key in cache:
            return cache[cache_key]

        priorities = ("primary", "secondary", "tertiary", "glass")
        slots = list(getattr(obj, "material_slots", []) or [])
        if not slots:
            if cache is not None and cache_key is not None:
                cache[cache_key] = None
            return None

        slot_channels: dict[int, str] = {}
        for index, slot in enumerate(slots):
            mat = slot.material if slot is not None else None
            if mat is None:
                continue
            family = mat.get("starbreaker_shader_family") if hasattr(mat, "get") else None
            if family == "MeshDecal":
                continue
            channel: str | None = None
            sj = mat.get("starbreaker_submaterial_json") if hasattr(mat, "get") else None
            if isinstance(sj, str):
                try:
                    parsed = json.loads(sj)
                except Exception:
                    parsed = None
                if isinstance(parsed, dict):
                    routing = parsed.get("palette_routing") or {}
                    mc = routing.get("material_channel") or {}
                    name = (mc.get("name") if isinstance(mc, dict) else None) or ""
                    if name:
                        channel = str(name).lower()
                    else:
                        for binding in routing.get("layer_channels", []) or []:
                            ch = (binding or {}).get("channel") or {}
                            nm = ch.get("name") if isinstance(ch, dict) else None
                            if nm:
                                channel = str(nm).lower()
                                break
            if channel is None:
                lname = mat.name.lower()
                for key in priorities:
                    if f"_paint_{key}" in lname or f"paint_{key}" in lname:
                        channel = key
                        break
            if channel is None:
                continue
            slot_channels[index] = channel

        if not slot_channels:
            if cache is not None and cache_key is not None:
                cache[cache_key] = None
            return None

        unique_channels = set(slot_channels.values())
        if len(unique_channels) == 1:
            result = next(iter(unique_channels))
            if cache is not None and cache_key is not None:
                cache[cache_key] = result
            return result

        counts: dict[int, int] = {}
        mesh = getattr(obj, "data", None)
        polygons = getattr(mesh, "polygons", None) if mesh is not None else None
        if polygons is not None:
            for poly in polygons:
                idx = int(getattr(poly, "material_index", 0))
                counts[idx] = counts.get(idx, 0) + 1

        channel_counts: dict[str, int] = {}
        for index, channel in slot_channels.items():
            channel_counts[channel] = channel_counts.get(channel, 0) + max(1, counts.get(index, 0))

        result = min(
            channel_counts,
            key=lambda channel: (-channel_counts[channel], priorities.index(channel)),
        )
        if cache is not None and cache_key is not None:
            cache[cache_key] = result
        return result

    def _mesh_decal_host_rgb_for_object(
        self, obj: bpy.types.Object
    ) -> tuple[float, float, float] | None:
        """Fallback for Phase 29: when an object carries only decal
        materials and neither it nor its parent exposes a palette
        channel, read the dominant non-decal paint material's authored
        tint and return it as an RGB triple. Picks the material that
        covers the most polygons on the source mesh (self → parent) to
        favour the main panel colour over structural accents. Returns
        None if no usable host colour can be read.
        """
        stored = self._stored_decal_host_rgb(obj)
        if stored is not None:
            return stored
        for candidate in (obj, getattr(obj, "parent", None)):
            if candidate is None:
                continue
            stored = self._stored_decal_host_rgb(candidate)
            if stored is not None:
                return stored
            rgb = self._dominant_paint_tint_for_object(candidate)
            if rgb is not None:
                return rgb
        return None

    def _dominant_paint_tint_for_object(
        self, obj: bpy.types.Object
    ) -> tuple[float, float, float] | None:
        cache = getattr(self, "host_rgb_cache", None)
        cache_key = self._object_material_signature(obj) if cache is not None else None
        if cache is not None and cache_key in cache:
            return cache[cache_key]

        slots = list(getattr(obj, "material_slots", []) or [])
        if not slots:
            if cache is not None and cache_key is not None:
                cache[cache_key] = None
            return None
        # Tally polygons per slot where possible.
        counts: dict[int, int] = {}
        mesh = getattr(obj, "data", None)
        polygons = getattr(mesh, "polygons", None) if mesh is not None else None
        if polygons is not None:
            for poly in polygons:
                idx = int(getattr(poly, "material_index", 0))
                counts[idx] = counts.get(idx, 0) + 1
        order = sorted(
            range(len(slots)),
            key=lambda i: counts.get(i, 0),
            reverse=True,
        )
        for i in order:
            mat = slots[i].material
            if mat is None or mat.node_tree is None:
                continue
            if mat.get("starbreaker_shader_family") == "MeshDecal":
                continue
            rgb = self._read_paint_tint_rgb(mat)
            if rgb is not None:
                if cache is not None and cache_key is not None:
                    cache[cache_key] = rgb
                return rgb
        if cache is not None and cache_key is not None:
            cache[cache_key] = None
        return None

    @staticmethod
    def _read_paint_tint_rgb(
        material: bpy.types.Material,
    ) -> tuple[float, float, float] | None:
        """Read a paint material's authored tint from its runtime group
        nodes. Tries ``Tint Color`` first (LayerSurface / HardSurface
        carry the baked-in per-layer tint there) then ``Primary
        Color`` / ``Base Color``. Returns None if the material has no
        recognisable runtime group or all candidate inputs are still
        at their default white.
        """
        submaterial_json = material.get(PROP_SUBMATERIAL_JSON) if hasattr(material, "get") else None
        if isinstance(submaterial_json, str):
            try:
                parsed = json.loads(submaterial_json)
            except Exception:
                parsed = None
            if isinstance(parsed, dict):
                for layer in parsed.get("layer_manifest", []) or []:
                    for attribute in layer.get("authored_attributes", []) or []:
                        if str((attribute or {}).get("name", "")).lower() != "tintcolor":
                            continue
                        value = (attribute or {}).get("value")
                        if not isinstance(value, str):
                            continue
                        parts = [part.strip() for part in value.split(",")]
                        if len(parts) < 3:
                            continue
                        try:
                            rgb = (float(parts[0]), float(parts[1]), float(parts[2]))
                        except ValueError:
                            continue
                        if rgb != (1.0, 1.0, 1.0):
                            return rgb
        preferred = ("Tint Color", "Primary Color", "Base Color")
        fallback: tuple[float, float, float] | None = None
        for node in material.node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None or not tree.name.startswith("StarBreaker Runtime"):
                continue
            for name in preferred:
                sock = node.inputs.get(name)
                if sock is None or not hasattr(sock, "default_value"):
                    continue
                try:
                    r, g, b, *_ = tuple(sock.default_value)
                except Exception:
                    continue
                if (r, g, b) == (1.0, 1.0, 1.0):
                    continue
                return (float(r), float(g), float(b))
        return fallback

    def _ensure_illum_pom_host_rgb_variant(
        self,
        material: bpy.types.Material,
        rgb: tuple[float, float, float],
    ) -> bpy.types.Material:
        """Clone an Illum POM decal material and tint its runtime
        LayerSurface inputs with a fixed host RGB.

        This mirrors the MeshDecal host-RGB fallback for decal materials
        that are authored as ``Illum`` + ``DECAL`` + ``POM`` rather than
        ``MeshDecal``. Those materials still need to inherit the host
        panel colour instead of rendering their white decal atlas at face
        value.
        """
        if material is None or material.node_tree is None:
            return material
        rgb_key = self._rgb_variant_key(rgb)
        base_material = self._decal_host_variant_base_material(material)
        clone_name = f"{self._decal_host_variant_base_name(material)}__host_rgb_{rgb_key}"
        clone = bpy.data.materials.get(clone_name)
        if clone is not None and clone.get("starbreaker_decal_host_rgb_key") == rgb_key:
            self._set_decal_host_variant_identity(clone, self._decal_host_material_key(base_material), rgb_key, "illum_pom_rgb")
            return clone
        if clone is None:
            clone = base_material.copy()
            clone.name = clone_name
        clone["starbreaker_decal_host_rgb_key"] = rgb_key
        self._set_decal_host_variant_identity(clone, self._decal_host_material_key(base_material), rgb_key, "illum_pom_rgb")

        for node in clone.node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None or tree.name != "StarBreaker Runtime LayerSurface":
                continue
            tint_socket = node.inputs.get("Tint Color")
            if tint_socket is not None:
                for link in list(tint_socket.links):
                    clone.node_tree.links.remove(link)
                try:
                    tint_socket.default_value = (rgb[0], rgb[1], rgb[2], 1.0)
                except Exception:
                    pass
        return clone

    def _ensure_illum_decal_host_rgb_variant(
        self,
        material: bpy.types.Material,
        rgb: tuple[float, float, float],
    ) -> bpy.types.Material:
        """Clone an Illum opacity decal and composite transparent areas over RGB.

        Some Star Engine decal faces are exported as standalone geometry. In
        game the transparent parts reveal the host surface; in Blender there
        may be no exact host face under the decal polygon, so using image alpha
        as material alpha creates holes. This variant uses the decal alpha as
        a color mix factor and leaves the material opaque.
        """

        if material is None or material.node_tree is None:
            return material
        rgb_key = self._rgb_variant_key(rgb)
        base_material = self._decal_host_variant_base_material(material)
        clone_name = f"{self._decal_host_variant_base_name(material)}__host_rgb_{rgb_key}"
        composite_mode = "illum_primary_color_v2"
        clone = bpy.data.materials.get(clone_name)
        if (
            clone is not None
            and clone.get("starbreaker_decal_host_rgb_key") == rgb_key
            and clone.get("starbreaker_decal_host_composite_mode") == composite_mode
        ):
            self._set_decal_host_variant_identity(clone, self._decal_host_material_key(base_material), rgb_key, composite_mode)
            return clone
        if clone is not None and clone.get("starbreaker_decal_host_composite_mode") != composite_mode:
            if getattr(clone, "users", 0) == 0:
                bpy.data.materials.remove(clone)
                clone = None
            elif base_material is not clone:
                clone = base_material.copy()
        if clone is None:
            clone = base_material.copy()
        clone.name = clone_name
        clone["starbreaker_decal_host_rgb_key"] = rgb_key
        clone["starbreaker_decal_host_composite"] = True
        clone["starbreaker_decal_host_composite_mode"] = composite_mode
        self._set_decal_host_variant_identity(clone, self._decal_host_material_key(base_material), rgb_key, composite_mode)

        nodes = clone.node_tree.nodes
        links = clone.node_tree.links
        illum_group = next(
            (
                node
                for node in nodes
                if node.bl_idname == "ShaderNodeGroup"
                and getattr(node, "node_tree", None) is not None
                and node.node_tree.name.startswith("StarBreaker Runtime Illum")
            ),
            None,
        )
        if illum_group is None:
            return clone
        primary_color = illum_group.inputs.get("Primary Color")
        primary_alpha = illum_group.inputs.get("Primary Alpha")
        if primary_color is None or primary_alpha is None:
            return clone
        color_link = primary_color.links[0] if primary_color.links else None
        alpha_link = primary_alpha.links[0] if primary_alpha.links else None
        if color_link is None or alpha_link is None:
            return clone
        color_source = color_link.from_socket
        alpha_source = alpha_link.from_socket
        for link in list(primary_color.links):
            links.remove(link)
        for link in list(primary_alpha.links):
            links.remove(link)

        host_node = nodes.get("SB_DecalHostCompositeColor")
        if host_node is None or host_node.bl_idname != "ShaderNodeRGB":
            host_node = nodes.new("ShaderNodeRGB")
            host_node.name = "SB_DecalHostCompositeColor"
            host_node.label = "Host composite color"
            host_node.location = (illum_group.location.x - 520.0, illum_group.location.y + 180.0)
        host_node.outputs[0].default_value = (rgb[0], rgb[1], rgb[2], 1.0)

        mix = nodes.get("SB_DecalHostCompositeMix")
        if mix is None or mix.bl_idname != "ShaderNodeMixRGB":
            mix = nodes.new("ShaderNodeMixRGB")
            mix.name = "SB_DecalHostCompositeMix"
            mix.label = "Decal over host"
            mix.blend_type = "MIX"
            mix.location = (illum_group.location.x - 280.0, illum_group.location.y + 120.0)
        for link in list(mix.inputs[0].links):
            links.remove(link)
        for link in list(mix.inputs[1].links):
            links.remove(link)
        for link in list(mix.inputs[2].links):
            links.remove(link)
        links.new(alpha_source, mix.inputs[0])
        links.new(host_node.outputs[0], mix.inputs[1])
        links.new(color_source, mix.inputs[2])
        links.new(mix.outputs[0], primary_color)
        if hasattr(primary_alpha, "default_value"):
            primary_alpha.default_value = 1.0
        clone.blend_method = "OPAQUE"
        clone.use_screen_refraction = False
        return clone

    def _ensure_mesh_decal_host_variant(
        self,
        material: bpy.types.Material,
        channel: str,
        palette: PaletteRecord | None,
    ) -> bpy.types.Material:
        """Return a cloned decal material keyed by ``channel`` whose
        ``Host Tint`` input is wired to the palette's per-channel colour
        output (``Primary`` / ``Secondary`` / ``Tertiary`` / ``Glass
        Color``) instead of the default ``Decal Color`` lookup. Cached
        in ``bpy.data.materials`` under ``<name>__host_<channel>``; the
        cache key is deterministic so repeat import calls reuse clones.
        """
        if palette is None or material is None or material.node_tree is None:
            return material
        output_name = self._MESH_DECAL_HOST_CHANNEL_OUTPUT.get(channel)
        if output_name is None:
            return material
        base_material = self._decal_host_variant_base_material(material)
        if base_material.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_MISSING_DATA:
            # The missing-data group has no host inputs: a clone would be the same material,
            # and no check below could find it current (WOR-1342).
            return base_material
        base_key = self._decal_host_material_key(base_material)
        clone_name = f"{self._decal_host_variant_base_name(material)}__host_{channel}"
        control_only_pom = self._mesh_decal_pom_is_control_only(base_material)
        # The relief inputs below belong to the hand-port decal group. A translated tree
        # never has them, so they cannot tell whether its variant is current.
        hand_port_pom = control_only_pom and base_material.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_TRANSLATED
        variant_mode = ""
        if control_only_pom:
            variant_mode = "control_only_pom_host_tinted_v8" if hand_port_pom else "translated_relief_pom_host_tint_v1"
        needs_decal_source = (
            hand_port_pom
            and self._mesh_decal_pom_material_requires_decal_source_texture(base_material)
        )
        clone = bpy.data.materials.get(clone_name)
        if self._decal_host_variant_was_issued(clone, base_key, channel, variant_mode) or (
            clone is not None
            and clone.get("starbreaker_decal_host_channel") == channel
            and clone.get("starbreaker_decal_host_base_key") == base_key
            and (
                not control_only_pom
                or (
                    clone.get("starbreaker_mesh_decal_variant_mode") == variant_mode
                    and (
                        not needs_decal_source
                        or self._mesh_decal_group_input_is_linked(clone, "TexSlot1_DecalSource")
                    )
                    and (not hand_port_pom or self._mesh_decal_pom_required_texture_inputs_are_linked(clone))
                )
            )
        ):
            self._set_decal_host_variant_identity(clone, base_key, channel, variant_mode)
            self._issue_decal_host_variant(clone)
            self._report_missing_palette_finish(clone, palette)
            return clone
        if (
            clone is not None
            and (
                clone.get("starbreaker_decal_host_base_key") != base_key
                or (
                    control_only_pom
                    and (
                        clone.get("starbreaker_mesh_decal_variant_mode") != variant_mode
                        or (
                            needs_decal_source
                            and not self._mesh_decal_group_input_is_linked(clone, "TexSlot1_DecalSource")
                        )
                    )
                )
            )
        ):
            try:
                bpy.data.materials.remove(clone, do_unlink=True)
                clone = None
            except TypeError:
                try:
                    bpy.data.materials.remove(clone)
                    clone = None
                except Exception:
                    if base_material is not clone:
                        clone = base_material.copy()
            except Exception:
                if base_material is not clone:
                    clone = base_material.copy()
        if clone is None:
            clone = base_material.copy()
        clone.name = clone_name
        clone["starbreaker_decal_host_channel"] = channel
        clone["starbreaker_decal_host_base_key"] = base_key
        if control_only_pom:
            clone["starbreaker_mesh_decal_variant_mode"] = variant_mode
        self._set_decal_host_variant_identity(clone, base_key, channel, variant_mode)
        self._issue_decal_host_variant(clone)
        self._wire_mesh_decal_host_variant(clone, channel, palette, output_name, control_only_pom)
        # The clone is made after the report on its base material, and it reads the
        # palette finish through links of its own (host specular tint, host roughness).
        self._report_missing_palette_finish(clone, palette)
        return clone

    def _wire_mesh_decal_host_variant(
        self,
        clone: bpy.types.Material,
        channel: str,
        palette: PaletteRecord,
        output_name: str,
        control_only_pom: bool,
    ) -> None:
        """Link the host inputs of the decal group in ``clone`` to the palette
        outputs of ``channel``: tint, specular tint, and roughness (1 - gloss)."""
        nodes = clone.node_tree.nodes
        links = clone.node_tree.links
        decal_group_node = next(
            (
                n
                for n in nodes
                if n.bl_idname == "ShaderNodeGroup"
                and getattr(n, "node_tree", None) is not None
                and n.node_tree.name.startswith("SB_MeshDecal")
            ),
            None,
        )
        translated_pom = control_only_pom and clone.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_TRANSLATED
        if decal_group_node is None and not translated_pom:
            return
        host_tint = None
        if decal_group_node is not None:
            if control_only_pom:
                self._configure_control_only_mesh_decal_host_variant(decal_group_node)
            host_tint = decal_group_node.inputs.get("Host Tint")
            if host_tint is None:
                return
        palette_group_node = next(
            (
                n
                for n in nodes
                if n.bl_idname == "ShaderNodeGroup"
                and getattr(n, "node_tree", None) is not None
                and n.node_tree.name.startswith("StarBreaker Palette ")
            ),
            None,
        )
        if palette_group_node is None:
            # No palette group in this material yet. Build one now so we
            # can source the per-channel colour.
            try:
                palette_group_node = self._palette_group_node(nodes, links, palette, x=-420, y=0)
            except Exception:
                palette_group_node = None
        if palette_group_node is None:
            return
        if host_tint is None:
            # A translated relief-only POM: the same host colour as the hand port's
            # Host Tint below, on the translated albedo.
            if self._palette_channel_is_black(palette, channel):
                self._tint_translated_relief_pom(clone, (1.0, 1.0, 1.0))
            else:
                new_source = _output_socket(palette_group_node, output_name)
                if new_source is not None:
                    self._tint_translated_relief_pom(clone, new_source)
            return
        # Drop any existing link into Host Tint, then rewire.
        for link in list(host_tint.links):
            links.remove(link)
        if control_only_pom and self._palette_channel_is_black(palette, channel):
            if hasattr(host_tint, "default_value"):
                host_tint.default_value = (1.0, 1.0, 1.0, 1.0)
        else:
            new_source = _output_socket(palette_group_node, output_name)
            if new_source is None:
                return
            links.new(new_source, host_tint)

        # Option E2-Lite metallic+roughness: also rewire Host Specular
        # Tint and Host Roughness from the matching palette outputs.
        spec_input = decal_group_node.inputs.get("Host Specular Tint")
        spec_output_name = self._MESH_DECAL_HOST_CHANNEL_SPEC.get(channel)
        if spec_input is not None and spec_output_name is not None:
            spec_source = _output_socket(palette_group_node, spec_output_name)
            if spec_source is not None:
                for link in list(spec_input.links):
                    links.remove(link)
                links.new(spec_source, spec_input)

        rough_input = decal_group_node.inputs.get("Host Roughness")
        gloss_output_name = self._MESH_DECAL_HOST_CHANNEL_GLOSS.get(channel)
        if rough_input is not None and gloss_output_name is not None:
            gloss_source = _output_socket(palette_group_node, gloss_output_name)
            if gloss_source is not None:
                for link in list(rough_input.links):
                    links.remove(link)
                # Invert glossiness to roughness via a math node cached
                # by name on the clone so repeat calls don't accumulate.
                inv_name = f"SB_DecalHostRoughInvert_{channel}"
                inv = nodes.get(inv_name)
                if inv is None or inv.bl_idname != "ShaderNodeMath":
                    inv = nodes.new("ShaderNodeMath")
                    inv.name = inv_name
                    inv.operation = "SUBTRACT"
                    inv.use_clamp = True
                    inv.label = "1 - glossiness (host)"
                    inv.location = (palette_group_node.location.x + 220.0, palette_group_node.location.y - 140.0)
                inv.inputs[0].default_value = 1.0
                # Clear any prior links into inputs[1] before rewiring.
                for link in list(inv.inputs[1].links):
                    links.remove(link)
                links.new(gloss_source, inv.inputs[1])
                links.new(inv.outputs[0], rough_input)

    def _ensure_mesh_decal_host_material_variant(
        self,
        material: bpy.types.Material,
        host_material: bpy.types.Material,
    ) -> bpy.types.Material:
        """Return a MeshDecal POM clone whose Host Tint samples host material color.

        Control-only MeshDecal POMs represent relief/detail projected over an
        already-rendered host surface.  Star Engine keeps the host surface
        color and applies the POM normal/height contribution over it.  Blender
        cannot assign two materials to one face, so the importer uses a clone
        of the POM material and copies the host material's color chain into
        ``Host Tint``.  This is intentionally keyed by host material identity,
        not palette channel, so skins with custom/layered material colors do
        not collapse to a plain Primary/Secondary palette color.
        """

        if material is None or host_material is None or material.node_tree is None:
            return material
        base_material = self._decal_host_variant_base_material(material)
        if not self._mesh_decal_pom_is_control_only(base_material):
            return material
        if base_material.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_MISSING_DATA:
            return base_material  # no host inputs to wire (see _ensure_mesh_decal_host_variant)

        host_key = self._decal_host_material_key(host_material)
        base_key = self._decal_host_material_key(base_material)
        variant_mode = CONTROL_ONLY_POM_HOST_MATERIAL_VARIANT_MODE
        clone_name = f"{self._decal_host_variant_base_name(material)}__host_{host_key}"
        clone = bpy.data.materials.get(clone_name)
        use_host_overlay = bool(self._control_only_pom_relief_sources(base_material))
        if self._decal_host_variant_was_issued(clone, base_key, host_key, variant_mode) or (
            clone is not None
            and clone.get("starbreaker_decal_host_material_key") == host_key
            and clone.get("starbreaker_decal_host_base_key") == base_key
            and clone.get("starbreaker_mesh_decal_variant_mode") == variant_mode
            and (
                (
                    use_host_overlay
                    and clone.get("starbreaker_control_only_pom_overlay_mode") == "host_material"
                    and self._control_only_pom_host_overlay_is_linked(clone, base_material)
                )
                or (
                    not use_host_overlay
                    and self._control_only_pom_host_color_is_linked(clone)
                    and (
                        base_material.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_TRANSLATED
                        or self._mesh_decal_pom_required_texture_inputs_are_linked(clone)
                    )
                )
            )
        ):
            self._set_decal_host_variant_identity(clone, base_key, host_key, variant_mode)
            self._issue_decal_host_variant(clone)
            return clone
        if clone is not None:
            try:
                bpy.data.materials.remove(clone, do_unlink=True)
                clone = None
            except TypeError:
                try:
                    bpy.data.materials.remove(clone)
                    clone = None
                except Exception:
                    clone = (host_material if use_host_overlay else base_material).copy()
            except Exception:
                clone = (host_material if use_host_overlay else base_material).copy()
        if clone is None:
            clone = (host_material if use_host_overlay else base_material).copy()
        clone.name = clone_name
        clone["starbreaker_decal_host_material_key"] = host_key
        clone["starbreaker_decal_host_base_key"] = base_key
        clone["starbreaker_decal_host_material_name"] = getattr(host_material, "name", "")
        clone["starbreaker_mesh_decal_variant_mode"] = variant_mode
        self._set_decal_host_variant_identity(clone, base_key, host_key, variant_mode)
        self._issue_decal_host_variant(clone)
        if use_host_overlay:
            clone["starbreaker_control_only_pom_overlay_mode"] = "host_material"

        if use_host_overlay and self._apply_control_only_pom_overlay_to_host_material(clone, base_material):
            return clone

        nodes = clone.node_tree.nodes
        links = clone.node_tree.links

        decal_group_node = next(
            (
                n
                for n in nodes
                if n.bl_idname == "ShaderNodeGroup"
                and getattr(n, "node_tree", None) is not None
                and n.node_tree.name.startswith("SB_MeshDecal")
            ),
            None,
        )
        if decal_group_node is None:
            if clone.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_TRANSLATED:
                return clone
            copied_color = self._copy_host_material_color_source_into_tree(nodes, clone.node_tree, host_material)
            if copied_color is not None:
                self._tint_translated_relief_pom(clone, copied_color)
            return clone
        self._configure_control_only_mesh_decal_host_variant(decal_group_node)
        host_tint = decal_group_node.inputs.get("Host Tint")
        if host_tint is None:
            return clone

        for link in list(host_tint.links):
            links.remove(link)

        copied_color = self._copy_host_material_color_source_into_tree(
            nodes,
            clone.node_tree,
            host_material,
        )
        if copied_color is not None:
            links.new(copied_color, host_tint)
        return clone

    def _apply_control_only_pom_overlay_to_host_material(
        self,
        clone: bpy.types.Material,
        pom_material: bpy.types.Material,
    ) -> bool:
        """Inject a control-only MeshDecal POM into a host-material clone.

        Star Engine applies these MeshDecal POM entries as control overlays: the
        host material stays the colour/specular owner while the decal contributes
        coverage, normal, and parallax-occlusion height. The ``clone`` is a copy
        of the host material (so it already owns the host colour/roughness/
        metallic chain); this routine rebuilds the full POM relief on top of it:
        fresh coverage/normal/height samplers, the bundled ``POM_Vector``
        parallax offset on their UVs, a host-normal overlay clipped by the decal
        coverage alpha, the height bump, and the shadowless wrapper. The earlier
        socket-copy approach dropped the height texture, never wired parallax,
        and skipped the wrapper, so the overlay is built explicitly here.
        """

        node_tree = getattr(clone, "node_tree", None)
        if node_tree is None:
            return False
        relief_images = self._control_only_pom_relief_image_nodes(pom_material)
        if not relief_images:
            return False
        nodes = node_tree.nodes
        links = node_tree.links

        def make_pom_tex(src_node: Any, y: int, *, is_color: bool) -> Any:
            if src_node is None:
                return None
            tex = nodes.new("ShaderNodeTexImage")
            tex.image = getattr(src_node, "image", None)
            tex.name = f"SB_POM_{getattr(src_node, 'name', 'tex')}"
            tex.label = "StarBreaker POM source"
            tex.location = (-1200, y)
            settings = getattr(getattr(tex, "image", None), "colorspace_settings", None)
            if settings is not None:
                try:
                    if is_color:
                        # The colour space that the exporter wrote in the file.
                        path = bpy.path.abspath(tex.image.filepath, library=tex.image.library)
                        settings.name = color_space_for_color_image(path)
                    else:
                        settings.name = "Non-Color"
                except Exception:
                    pass
            return tex

        coverage_node = make_pom_tex(relief_images.get("diff"), 360, is_color=True)
        normal_node = make_pom_tex(relief_images.get("normal"), 100, is_color=False)
        height_node = make_pom_tex(relief_images.get("height"), -180, is_color=False)

        coverage_alpha = _output_socket(coverage_node, "Alpha") if coverage_node is not None else None
        if coverage_alpha is not None:
            alpha_target = self._host_material_runtime_input(
                clone, ("Alpha", "Primary Alpha", "Base Alpha", "Top Alpha")
            )
            if alpha_target is not None:
                self._replace_socket_link(links, alpha_target, coverage_alpha)
                clone.blend_method = "HASHED"
                try:
                    clone.shadow_method = "HASHED"
                except Exception:
                    pass

        if normal_node is not None:
            normal_target, host_normal_source = self._host_material_normal_target(clone)
            decal_normal = _output_socket(normal_node, "Color")
            if normal_target is not None and decal_normal is not None:
                if host_normal_source is not None and coverage_alpha is not None:
                    self._apply_illum_decal_normal_overlay(
                        nodes,
                        links,
                        normal_target=normal_target,
                        host_normal_source=host_normal_source,
                        decal_normal_source=decal_normal,
                        factor_source=coverage_alpha,
                    )
                else:
                    self._replace_socket_link(links, normal_target, decal_normal)
                use_normal = self._host_material_runtime_input(clone, ("Use Normal",))
                if use_normal is not None and hasattr(use_normal, "default_value"):
                    use_normal.default_value = 1.0

        if height_node is not None:
            separate = nodes.new("ShaderNodeSeparateColor")
            separate.name = "SB_POM_POM Height Channel"
            separate.label = "POM height"
            separate.location = (-940, -180)
            links.new(_output_socket(height_node, "Color") or height_node.outputs[0], separate.inputs[0])
            height_socket = separate.outputs.get("Red") or separate.outputs[0]
            height_target = self._host_material_runtime_input(
                clone, ("Height", "Primary Height", "Displacement Height")
            )
            if height_target is not None:
                self._replace_socket_link(links, height_target, height_socket)
            use_bump = self._host_material_runtime_input(clone, ("Use Bump",))
            if use_bump is not None and hasattr(use_bump, "default_value"):
                use_bump.default_value = 1.0
            bump_strength = self._host_material_runtime_input(clone, ("Bump Strength", "POM Strength"))
            relief_bump = pom_material.get("starbreaker_pom_bump_strength")
            if (
                bump_strength is not None
                and hasattr(bump_strength, "default_value")
                and isinstance(relief_bump, (int, float))
                and float(relief_bump) > 0.0
            ):
                bump_strength.default_value = float(relief_bump)

        # True POM parallax: the height map drives the ray-march; the resulting
        # offset UVs feed the coverage + normal samplers so the decal reads as
        # parallax relief over the host surface rather than a flat bump.
        parallax_targets = [node for node in (coverage_node, normal_node) if node is not None]
        if height_node is not None and parallax_targets:
            pom_scale = pom_material.get("starbreaker_pom_displacement")
            if not isinstance(pom_scale, (int, float)) or pom_scale <= 0.0:
                pom_scale = 0.05
            pom_bias = pom_material.get("starbreaker_pom_bias")
            if not isinstance(pom_bias, (int, float)):
                # No authored HeightBias stashed -> resolve from the height-map
                # background (the flush mid-level), same as the relief material.
                pom_bias = None
            self._wire_runtime_parallax(
                clone,
                height_node=height_node,
                target_image_nodes=parallax_targets,
                scale_value=min(0.2, float(pom_scale)),
                bias_value=pom_bias,
                location=(-1700, 360),
            )

        # GBuffer control overlays do not cast shadows in Star Engine; wrap the
        # host surface shader so the relief stays shadow-invisible.
        self._insert_shadowless_wrapper(clone)
        return True

    @classmethod
    def _control_only_pom_relief_image_nodes(cls, material: bpy.types.Material) -> dict[str, Any]:
        """Return the POM source image nodes (``diff``/``normal``/``height``)
        wired into a control-only POM relief material's runtime group."""
        relief_group = cls._control_only_pom_relief_group_node(material)
        if relief_group is None:
            return {}

        def tex_behind(socket_name: str, through_separate: bool = False) -> Any:
            source = cls._socket_link_source(relief_group.inputs.get(socket_name))
            node = getattr(source, "node", None)
            if node is None:
                return None
            if through_separate and node.bl_idname == "ShaderNodeSeparateColor":
                upstream = cls._socket_link_source(node.inputs[0]) if node.inputs else None
                node = getattr(upstream, "node", None)
            if node is not None and node.bl_idname == "ShaderNodeTexImage":
                return node
            return None

        source_nodes = {
            "diff": tex_behind("Alpha"),
            "normal": tex_behind("Normal Color"),
            "height": tex_behind("Height", through_separate=True),
        }
        return {key: value for key, value in source_nodes.items() if value is not None}

    def _insert_shadowless_wrapper(self, material: bpy.types.Material) -> None:
        """Insert the shared Shadowless Wrapper between the material's surface
        shader and its Material Output, unless it is already wrapped."""
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return
        output = next(
            (n for n in node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial"), None
        )
        if output is None:
            return
        surface = output.inputs.get("Surface")
        if surface is None or not surface.is_linked:
            return
        link = surface.links[0]
        source_socket = link.from_socket
        source_node = link.from_node
        if (
            source_node.bl_idname == "ShaderNodeGroup"
            and getattr(getattr(source_node, "node_tree", None), "name", "")
            == "StarBreaker Runtime Shadowless Wrapper"
        ):
            return
        wrapper = node_tree.nodes.new("ShaderNodeGroup")
        wrapper.node_tree = self._ensure_runtime_shadowless_wrapper_group()
        _refresh_group_node_sockets(wrapper)
        wrapper.location = (output.location.x - 180, output.location.y - 140)
        wrapper.label = "StarBreaker Shadowless"
        for existing in list(surface.links):
            node_tree.links.remove(existing)
        node_tree.links.new(source_socket, wrapper.inputs["Shader"])
        node_tree.links.new(wrapper.outputs["Shader"], surface)

    @staticmethod
    def _control_only_pom_relief_group_node(material: bpy.types.Material) -> Any:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return None
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            group_tree = getattr(node, "node_tree", None)
            if group_tree is None or group_tree.name != "StarBreaker Runtime Principled":
                continue
            if (
                node.get("starbreaker_mesh_decal_material_mode") == CONTROL_ONLY_POM_RELIEF_MODE
                or material.get("starbreaker_mesh_decal_material_mode") == CONTROL_ONLY_POM_RELIEF_MODE
                or getattr(node, "label", "") == "StarBreaker POM Relief"
            ):
                return node
        return None

    @classmethod
    def _control_only_pom_host_color_is_linked(cls, material: bpy.types.Material) -> bool:
        if material.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_TRANSLATED:
            tree = material.node_tree
            tint = tree.nodes.get(cls.TRANSLATED_RELIEF_POM_TINT)
            if tint is None or not tint.inputs[2].links:
                return False
            return any(link.from_socket == tint.outputs[0] for link in tree.links)
        relief_group = cls._control_only_pom_relief_group_node(material)
        if relief_group is not None:
            base_color = relief_group.inputs.get("Base Color")
            return bool(base_color is not None and getattr(base_color, "links", ()))
        return cls._mesh_decal_group_input_is_linked(material, "Host Tint")

    @classmethod
    def _control_only_pom_relief_sources(cls, material: bpy.types.Material) -> dict[str, Any]:
        relief_group = cls._control_only_pom_relief_group_node(material)
        if relief_group is None:
            return {}
        sources: dict[str, Any] = {}
        alpha = cls._socket_link_source(relief_group.inputs.get("Alpha"))
        normal = cls._socket_link_source(relief_group.inputs.get("Normal Color"))
        height = cls._socket_link_source(relief_group.inputs.get("Height"))
        if alpha is not None:
            sources["alpha"] = alpha
        if normal is not None:
            sources["normal"] = normal
        if height is not None:
            sources["height"] = height
        bump_strength = relief_group.inputs.get("Bump Strength")
        if bump_strength is not None and hasattr(bump_strength, "default_value"):
            try:
                sources["bump_strength"] = float(bump_strength.default_value)
            except (TypeError, ValueError):
                pass
        return sources

    @staticmethod
    def _host_material_runtime_input(material: bpy.types.Material, names: tuple[str, ...]) -> Any:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return None
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            tree = getattr(node, "node_tree", None)
            if tree is None or not str(getattr(tree, "name", "")).startswith("StarBreaker Runtime"):
                continue
            for name in names:
                socket = node.inputs.get(name)
                if socket is not None:
                    return socket
        return None

    @staticmethod
    def _replace_socket_link(links: bpy.types.NodeLinks, target_socket: Any, source_socket: Any) -> None:
        if target_socket is None or source_socket is None:
            return
        for link in list(getattr(target_socket, "links", ()) or ()):
            links.remove(link)
        links.new(source_socket, target_socket)

    @classmethod
    def _control_only_pom_host_overlay_is_linked(
        cls,
        material: bpy.types.Material,
        pom_material: bpy.types.Material,
    ) -> bool:
        required_inputs = cls._mesh_decal_pom_required_material_texture_inputs(pom_material)
        if "TexSlot1_DecalSource" in required_inputs:
            alpha = cls._host_material_runtime_input(
                material,
                ("Alpha", "Primary Alpha", "Base Alpha", "Top Alpha"),
            )
            if alpha is None or not getattr(alpha, "links", ()):
                return False
        if "TexSlot3_NormalGloss" in required_inputs:
            normal, _source = cls._host_material_normal_target(material)
            if normal is None or not getattr(normal, "links", ()):
                return False
        if "TexSlot4_Height" in required_inputs:
            height = cls._host_material_runtime_input(
                material,
                ("Height", "Primary Height", "Displacement Height"),
            )
            if height is None or not getattr(height, "links", ()):
                return False
        return True

    def _copy_host_material_color_source_into_tree(
        self,
        nodes: bpy.types.Nodes,
        target_tree: bpy.types.NodeTree,
        host_material: bpy.types.Material,
    ) -> Any:
        host_color_source = self._host_material_color_socket(host_material)
        if host_color_source is not None:
            return self._copy_socket_upstream_into_tree(
                host_color_source,
                target_tree,
                name_prefix="SB_HostMaterial_",
            )
        host_color_target, existing_host_source = self._host_material_color_target(host_material)
        if existing_host_source is not None:
            return self._copy_socket_upstream_into_tree(
                existing_host_source,
                target_tree,
                name_prefix="SB_HostMaterial_",
            )
        return self._socket_default_color_source(
            nodes,
            host_color_target,
            name="SB_HostMaterialDefaultColor",
        )

    @staticmethod
    def _configure_control_only_mesh_decal_host_variant(decal_group_node: bpy.types.Node) -> None:
        """Make a control-only POM decal keep authored texture and relief.

        Matched ``__host_*`` variants must not sample the host colour chain,
        but they still need their own TexSlot1 alpha/diffuse and DDNA/height
        inputs visible so Blender can show the authored control surface.
        """

        decal_source = decal_group_node.inputs.get("TexSlot1_DecalSource")
        if (
            decal_source is not None
            and hasattr(decal_source, "default_value")
            and not getattr(decal_source, "links", ())
        ):
            decal_source.default_value = (1.0, 1.0, 1.0, 1.0)
        for name in ("Param_DecalDiffuseOpacity", "Param_DecalAlphaMultiplier"):
            socket = decal_group_node.inputs.get(name)
            if socket is not None and hasattr(socket, "default_value"):
                socket.default_value = 1.0

    #: The node that tints the albedo of a translated relief-only POM decal.
    TRANSLATED_RELIEF_POM_TINT = "SB_ReliefPOMHostTint"

    @staticmethod
    def _tint_translated_relief_pom(clone: bpy.types.Material, host_color: Any) -> bool:
        """Multiply the albedo of a translated relief-only MeshDecal POM by the host colour.

        Add-on rule, not in the shader (WOR-854): the game's decal writes its own
        diffuse (light grey) into the colour target. The hand port tints that diffuse
        with the colour of the host (its ``Host Tint``), and the translated decal does
        the same. ``host_color`` is a socket or an RGB tuple. The node is reused, so a
        second call only changes the host colour. False if ``clone`` is not translated.
        """

        if clone is None or clone.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_TRANSLATED:
            return False
        node_tree = getattr(clone, "node_tree", None)
        if node_tree is None:
            return False
        nodes, links = node_tree.nodes, node_tree.links
        surface = next(
            (
                n
                for n in nodes
                if n.bl_idname == "ShaderNodeGroup"
                and getattr(n, "node_tree", None) is not None
                and n.node_tree.name.startswith(TO_PRINCIPLED_PREFIX)
            ),
            None,
        )
        name = BuildersMixin._translated_host_color_input(surface.node_tree.name) if surface is not None else None
        albedo = surface.inputs.get(name) if name else None
        if albedo is None:
            return False
        tint = nodes.get(BuildersMixin.TRANSLATED_RELIEF_POM_TINT)
        if tint is None:
            source = BuildersMixin._socket_link_source(albedo)
            if source is None:
                return False
            tint = nodes.new("ShaderNodeMixRGB")
            tint.name = BuildersMixin.TRANSLATED_RELIEF_POM_TINT
            tint.label = "Host tint (add-on rule, WOR-854)"
            tint.blend_type = "MULTIPLY"
            tint.inputs[0].default_value = 1.0
            tint.location = (surface.location.x - 220.0, surface.location.y + 260.0)
            links.new(source, tint.inputs[1])
            links.new(tint.outputs[0], albedo)
        for link in list(tint.inputs[2].links):
            links.remove(link)
        if isinstance(host_color, tuple):
            tint.inputs[2].default_value = (*host_color[:3], 1.0)
        else:
            links.new(host_color, tint.inputs[2])
        return True

    @staticmethod
    def _mesh_decal_group_input_is_linked(material: bpy.types.Material, input_name: str) -> bool:
        node_tree = getattr(material, "node_tree", None)
        if node_tree is None:
            return False
        for node in node_tree.nodes:
            if node.bl_idname != "ShaderNodeGroup":
                continue
            group_tree = getattr(node, "node_tree", None)
            if group_tree is None or not group_tree.name.startswith("SB_MeshDecal"):
                continue
            socket = node.inputs.get(input_name)
            return bool(socket is not None and getattr(socket, "links", ()))
        return False

    @classmethod
    def _mesh_decal_pom_required_texture_inputs_are_linked(cls, material: bpy.types.Material) -> bool:
        required_inputs = BuildersMixin._mesh_decal_pom_required_material_texture_inputs(material)
        if not required_inputs:
            return True
        relief_group = cls._control_only_pom_relief_group_node(material)
        if relief_group is not None:
            relief_input_names = {
                "TexSlot1_DecalSource": "Alpha",
                "TexSlot3_NormalGloss": "Normal Color",
                "TexSlot4_Height": "Height",
            }
            for required_input in required_inputs:
                relief_input_name = relief_input_names.get(required_input)
                if relief_input_name is None:
                    continue
                socket = relief_group.inputs.get(relief_input_name)
                if socket is None or not getattr(socket, "links", ()):
                    return False
            return True
        return all(cls._mesh_decal_group_input_is_linked(material, name) for name in required_inputs)

    @staticmethod
    def _mesh_decal_pom_required_material_texture_inputs(material: bpy.types.Material) -> set[str]:
        if material is None or not hasattr(material, "get"):
            return set()
        raw = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(raw, str) or not raw.strip():
            return set()
        try:
            payload = json.loads(raw)
        except (TypeError, ValueError):
            return set()
        if not _mesh_decal_pom_payload_is_control_only(payload):
            return set()
        slots_to_inputs = {
            "texslot1": "TexSlot1_DecalSource",
            "texslot3": "TexSlot3_NormalGloss",
            "texslot4": "TexSlot4_Height",
        }
        required: set[str] = set()
        for texture in payload.get("texture_slots", []) or []:
            if not isinstance(texture, dict):
                continue
            if bool(texture.get("is_virtual", False)):
                continue
            if not str(texture.get("export_path", "")).strip():
                continue
            input_name = slots_to_inputs.get(str(texture.get("slot", "")).strip().lower())
            if input_name is not None:
                required.add(input_name)
        return required

    @staticmethod
    def _mesh_decal_pom_material_requires_decal_source_texture(material: bpy.types.Material) -> bool:
        if material is None or not hasattr(material, "get"):
            return False
        raw = material.get(PROP_SUBMATERIAL_JSON)
        if not isinstance(raw, str) or not raw.strip():
            return False
        try:
            payload = json.loads(raw)
        except (TypeError, ValueError):
            return False
        for texture in payload.get("texture_slots", []) or []:
            if not isinstance(texture, dict):
                continue
            if str(texture.get("slot", "")).strip().lower() != "texslot1":
                continue
            if not str(texture.get("export_path", "")).strip():
                continue
            if bool(texture.get("is_virtual", False)):
                continue
            return True
        return False

    @staticmethod
    def _palette_channel_is_black(palette: PaletteRecord | None, channel: str) -> bool:
        rgb = palette_color(palette, channel)
        if rgb is None:
            return False
        return all(float(component) <= 1e-5 for component in rgb)

    def _rebind_mesh_decal_for_host(
        self,
        obj: bpy.types.Object,
        palette: PaletteRecord | None,
        *,
        host_channel: str | None = None,
        fallback_rgb: tuple[float, float, float] | None = None,
    ) -> int:
        """Post-pass called after all slots on ``obj`` have been
        assigned. For each slot carrying a MeshDecal material, detect
        the object's nearest paint channel and swap the slot to a
        channel-keyed clone. Returns the number of slots rebinded.

        Phase 29 extensions:
        - Walks up to ``obj.parent`` when ``obj`` has no paint of its
          own (covers ``dec_*`` children split off their ``geo_*``
          host).
        - Falls back to an RGB variant (``__host_rgb_<hex>``) that
          wires Host Tint to the dominant host paint's authored tint
          when no palette channel can be identified.
        """
        decal_slots: list[tuple[bpy.types.MaterialSlot, bpy.types.Material, str]] = []
        mesh_pom_slots: list[tuple[int, bpy.types.Material]] = []
        fps_weapon_pom_logic = self._package_uses_fps_weapon_pom_rebind(obj)
        rebound = 0
        for real_slot_index, slot in enumerate(getattr(obj, "material_slots", []) or []):
            mat = slot.material if slot is not None else None
            if mat is None:
                continue
            # SB_MissingData marks a material with no shader to build: it has no decal
            # inputs to wire to a host, so it gets no host variant (WOR-1320).
            if mat.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_MISSING_DATA:
                continue
            if fps_weapon_pom_logic and self._material_is_decal_host_variant(mat):
                base_material = self._decal_host_variant_base_material(mat)
                if base_material is not mat and self._mesh_decal_pom_is_control_only(base_material):
                    slot.material = base_material
                    mat = base_material
                    rebound += 1
                else:
                    continue
            shader_family = mat.get("starbreaker_shader_family")
            is_mesh_decal = shader_family == "MeshDecal"
            has_pom = bool(mat.get(PROP_HAS_POM, False))
            is_illum_pom_decal = (
                shader_family == "Illum"
                and has_pom
                and mat.get(PROP_TEMPLATE_KEY) == "decal_stencil"
            )
            is_illum_opacity_decal = self._illum_decal_needs_host_composite(mat)
            if not is_mesh_decal and not is_illum_pom_decal and not is_illum_opacity_decal:
                continue
            if is_illum_opacity_decal:
                # Keep the original Illum opacity decal material. Generating
                # host-material composite variants here creates
                # ``<host>__decal_*`` materials and heavy node duplication.
                continue
            if is_illum_pom_decal:
                # Illum POM decals are authored overlay materials in the
                # source shader. Rebinding them to host RGB clones flattens
                # their own texture stack and produces synthetic
                # ``Poms__host_rgb_*`` materials instead of the game-style
                # original-material overlay.
                continue
            # Host-tint rebinding is only meaningful for POM-family decal
            # overlays. Non-POM branding/text decals author their own
            # colour and must not be retinted by the host.
            if not has_pom:
                continue
            kind = "mesh"
            # A MeshDecal blends over the G-buffer of the surface under each pixel
            # (MeshDecalZPassPS -> SetGBufferBlending), so each POM island takes the
            # host nearest it. On ships, islands whose host has no colour keep the
            # base slot, which the object-wide route below still tints (WOR-1334).
            mesh_pom_slots.append((real_slot_index, mat))
            decal_slots.append((slot, mat, kind))

        if mesh_pom_slots:
            rebound += self._rebind_mesh_pom_decals_by_nearest_host(
                obj,
                palette,
                mesh_pom_slots,
                host_material_overlay=fps_weapon_pom_logic,
            )
        if rebound > 0 and fps_weapon_pom_logic:
            mesh_pom_slot_indices = {slot_index for slot_index, _mat in mesh_pom_slots}
            slots = list(getattr(obj, "material_slots", []) or [])
            decal_slots = [
                (slot, mat, kind)
                for slot, mat, kind in decal_slots
                if not (kind == "mesh" and any(index < len(slots) and slots[index] is slot for index in mesh_pom_slot_indices))
            ]
        elif rebound > 0:
            # Only POM slots that still own faces (islands with no host colour)
            # take the object-wide route.
            used_slot_indices = {
                int(getattr(polygon, "material_index", 0))
                for polygon in getattr(getattr(obj, "data", None), "polygons", []) or []
            }
            slots = list(getattr(obj, "material_slots", []) or [])
            emptied = {
                index
                for index, _mat in mesh_pom_slots
                if index not in used_slot_indices and index < len(slots)
            }
            decal_slots = [
                (slot, mat, kind)
                for slot, mat, kind in decal_slots
                if not any(slots[index] is slot for index in emptied)
            ]

        if not decal_slots:
            return rebound

        channel = host_channel if palette is not None else None
        if channel is None and palette is not None:
            channel = self._mesh_decal_host_channel_for_object(obj)
        resolved_fallback_rgb = fallback_rgb
        if channel is None and resolved_fallback_rgb is None:
            resolved_fallback_rgb = self._mesh_decal_host_rgb_for_object(obj)
        if channel is None and resolved_fallback_rgb is None:
            return 0
        for slot, mat, kind in decal_slots:
            if kind == "mesh" and channel is not None:
                if fps_weapon_pom_logic and self._mesh_decal_pom_is_control_only(mat):
                    host_material = self._mesh_decal_host_material_for_channel(obj, channel)
                    if host_material is None:
                        base_material = self._decal_host_variant_base_material(mat)
                        if base_material is not mat:
                            slot.material = base_material
                            rebound += 1
                        continue
                    host_key = self._decal_host_material_key(host_material)
                    if mat.get("starbreaker_decal_host_material_key") == host_key:
                        continue
                    variant = self._ensure_mesh_decal_host_material_variant(mat, host_material)
                else:
                    if mat.get("starbreaker_decal_host_channel") == channel:
                        continue
                    variant = self._ensure_mesh_decal_host_variant(mat, channel, palette)
            else:
                variant_rgb = None
                if channel is not None and palette is not None:
                    variant_rgb = palette_color(palette, channel)
                if variant_rgb is None:
                    variant_rgb = resolved_fallback_rgb
                if variant_rgb is None:
                    continue
                if (
                    kind == "mesh"
                    and fps_weapon_pom_logic
                    and not self._mesh_decal_allows_rgb_host_variant(mat)
                ):
                    continue
                key = mat.get("starbreaker_decal_host_rgb_key")
                rgb_key = self._rgb_variant_key(variant_rgb)
                if key == rgb_key:
                    continue
                if kind == "mesh":
                    variant = self._ensure_mesh_decal_host_rgb_variant(mat, variant_rgb)
                else:
                    variant = self._ensure_illum_decal_host_rgb_variant(mat, variant_rgb)
            if variant is not mat:
                slot.material = variant
                rebound += 1
        return rebound

    def _mesh_decal_host_material_for_channel(
        self,
        obj: bpy.types.Object,
        channel: str,
    ) -> bpy.types.Material | None:
        """Find the actual host material for a precomputed decal channel."""

        visited: set[int] = set()
        current = obj
        while current is not None and id(current) not in visited:
            visited.add(id(current))
            for slot in getattr(current, "material_slots", []) or []:
                mat = slot.material if slot is not None else None
                if not self._material_is_mesh_decal_host_candidate(mat):
                    continue
                if self._material_palette_channel(mat) == channel:
                    return mat
            current = getattr(current, "parent", None)
        return None

    @staticmethod
    def _rgb_variant_key(rgb: tuple[float, float, float]) -> str:
        r, g, b = rgb
        return f"{int(round(r * 255)):02x}{int(round(g * 255)):02x}{int(round(b * 255)):02x}"

    def _ensure_mesh_decal_host_rgb_variant(
        self,
        material: bpy.types.Material,
        rgb: tuple[float, float, float],
    ) -> bpy.types.Material:
        """Clone a decal material and set its ``Host Tint`` input to a
        fixed RGB (no palette link). Used as a Phase 29 fallback when
        the host uses fixed-colour paint that isn't routed through any
        palette channel. Clones are cached in ``bpy.data.materials``
        under ``<name>__host_rgb_<hex>`` so repeat import calls reuse
        them.
        """
        if material is None or material.node_tree is None:
            return material
        rgb_key = self._rgb_variant_key(rgb)
        base_material = self._decal_host_variant_base_material(material)
        if base_material.get(PROP_MATERIAL_SOURCE) == MATERIAL_BUILT_MISSING_DATA:
            return base_material  # no host inputs to tint (see _ensure_mesh_decal_host_variant)
        clone_name = f"{self._decal_host_variant_base_name(material)}__host_rgb_{rgb_key}"
        clone = bpy.data.materials.get(clone_name)
        relief_pom = self._mesh_decal_pom_is_control_only(base_material)
        if clone is not None and clone.get("starbreaker_decal_host_rgb_key") == rgb_key:
            self._set_decal_host_variant_identity(clone, self._decal_host_material_key(base_material), rgb_key, "mesh_rgb")
            if relief_pom:
                self._tint_translated_relief_pom(clone, tuple(rgb))
            return clone
        if clone is None:
            clone = base_material.copy()
            clone.name = clone_name
        clone["starbreaker_decal_host_rgb_key"] = rgb_key
        self._set_decal_host_variant_identity(clone, self._decal_host_material_key(base_material), rgb_key, "mesh_rgb")
        if relief_pom and self._tint_translated_relief_pom(clone, tuple(rgb)):
            return clone
        nodes = clone.node_tree.nodes
        links = clone.node_tree.links
        decal_group_node = next(
            (
                n
                for n in nodes
                if n.bl_idname == "ShaderNodeGroup"
                and getattr(n, "node_tree", None) is not None
                and n.node_tree.name.startswith("SB_MeshDecal")
            ),
            None,
        )
        if decal_group_node is None:
            return clone
        host_tint = decal_group_node.inputs.get("Host Tint")
        if host_tint is None:
            return clone
        for link in list(host_tint.links):
            links.remove(link)
        try:
            host_tint.default_value = (rgb[0], rgb[1], rgb[2], 1.0)
        except Exception:
            pass
        return clone
