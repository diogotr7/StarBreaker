"""Group-builder mixin for :class:`PackageImporter`.

Extracted in Phase 7.5 from ``runtime/_legacy.py``. Contains the 16
``_ensure_runtime_*_group`` methods plus the two helpers that manage the
lifecycle of shared runtime shader groups (``_begin_runtime_shared_group``,
``_invalidate_runtime_group_if_unexpected``).

Each ``_ensure_*`` method creates (or reuses) a ``bpy.types.ShaderNodeTree``
for a specific part of the material authoring contract. They operate
purely on ``bpy.data`` node groups; they do not touch per-material node
trees. The mixin is stateless beyond what :class:`PackageImporter`
initialises (``runtime_shared_groups_ready`` etc.).
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import bpy

from .emission_gate import view_through_glass
from .shared_groups import tree_to_rebuild
from ..constants import DECAL_CARD_RAY_LENGTH
from ..node_utils import (
    _output_socket,
    _set_group_input_default,
)

_POM_LIBRARY_PATH = Path(__file__).resolve().parent.parent.parent / "resources" / "pom_library.blend"
#: Stamped on an appended POM root group with the ``(height image, sampler
#: extension)`` its internal samplers were last bound to, so a cache hit can
#: skip the whole-chain re-walk.
_POM_SAMPLER_SIGNATURE_PROP = "starbreaker_pom_sampler_signature"
_POM_LIBRARY_ROOT_GROUPS = (
    "POM_Vector",
    "POM_10x_Layer_Steps",
    "POM_parallax",
    "POM_disp",
    "HeightMap",
    "Clamp",
    "tangent_space",
)


class GroupsMixin:
    def _begin_runtime_shared_group(
        self,
        group_name: str,
        *,
        signature: str,
        inputs: list[tuple[str, str]],
        outputs: list[tuple[str, str]],
    ) -> tuple[bpy.types.ShaderNodeTree, bpy.types.Node, bpy.types.Node]:
        group_tree = bpy.data.node_groups.get(group_name)
        if group_tree is None:
            group_tree = bpy.data.node_groups.new(group_name, "ShaderNodeTree")
        existing_signature = group_tree.get("starbreaker_runtime_signature")
        built_signature = group_tree.get("starbreaker_runtime_built_signature")
        group_input = next((node for node in group_tree.nodes if node.bl_idname == "NodeGroupInput"), None)
        group_output = next((node for node in group_tree.nodes if node.bl_idname == "NodeGroupOutput"), None)
        if (
            existing_signature == signature
            and built_signature == signature
            and group_input is not None
            and group_output is not None
        ):
            return group_tree, group_input, group_output
        group_tree = tree_to_rebuild(group_tree)
        if group_tree is None:
            group_tree = bpy.data.node_groups.new(group_name, "ShaderNodeTree")
        group_tree.use_fake_user = False
        group_tree.nodes.clear()
        for item in list(group_tree.interface.items_tree):
            group_tree.interface.remove(item)
        for socket_name, socket_type in inputs:
            sock = group_tree.interface.new_socket(name=socket_name, in_out="INPUT", socket_type=socket_type)
            if "Normal" in socket_name and hasattr(sock, "default_value"):
                if socket_type == "NodeSocketColor":
                    sock.default_value = (0xBC / 255, 0xBC / 255, 1.0, 1.0)
                elif socket_type == "NodeSocketVector":
                    sock.default_value = (0xBC / 255, 0xBC / 255, 1.0)
        for socket_name, socket_type in outputs:
            group_tree.interface.new_socket(name=socket_name, in_out="OUTPUT", socket_type=socket_type)

        group_input = group_tree.nodes.new("NodeGroupInput")
        group_input.location = (-980, 0)
        group_output = group_tree.nodes.new("NodeGroupOutput")
        group_output.location = (980, 0)
        group_tree["starbreaker_runtime_signature"] = signature
        group_tree["starbreaker_runtime_built_signature"] = ""
        return group_tree, group_input, group_output

    def _invalidate_runtime_group_if_unexpected(
        self,
        group_name: str,
        signature: str,
        expected_node_counts: dict[str, int],
    ) -> None:
        group_tree = bpy.data.node_groups.get(group_name)
        if group_tree is None or group_tree.get("starbreaker_runtime_signature") != signature:
            return
        for bl_idname, expected_count in expected_node_counts.items():
            actual_count = sum(1 for node in group_tree.nodes if node.bl_idname == bl_idname)
            if actual_count != expected_count:
                group_tree["starbreaker_runtime_built_signature"] = ""
                return

    def _ensure_runtime_nodraw_group(self) -> bpy.types.ShaderNodeTree:
        """Thin wrapper around BsdfTransparent so nodraw materials keep their top level clean."""
        self._invalidate_runtime_group_if_unexpected(
            "StarBreaker Runtime NoDraw",
            "nodraw_v1",
            {
                "NodeGroupInput": 1,
                "NodeGroupOutput": 1,
                "ShaderNodeBsdfTransparent": 1,
            },
        )
        group_tree, group_input, group_output = self._begin_runtime_shared_group(
            "StarBreaker Runtime NoDraw",
            signature="nodraw_v1",
            inputs=[],
            outputs=[("Shader", "NodeSocketShader")],
        )
        if group_tree.get("starbreaker_runtime_built_signature") == "nodraw_v1":
            return group_tree
        nodes = group_tree.nodes
        links = group_tree.links
        transparent = nodes.new("ShaderNodeBsdfTransparent")
        transparent.location = (0, 0)
        links.new(transparent.outputs[0], group_output.inputs["Shader"])
        group_tree["starbreaker_runtime_built_signature"] = "nodraw_v1"
        return group_tree

    def _ensure_runtime_ddna_roughness_group(self) -> bpy.types.ShaderNodeTree:
        """Map DDNA-authored smoothness into roughness inside shared runtime groups."""

        self._invalidate_runtime_group_if_unexpected(
            "StarBreaker Runtime DDNA Roughness",
            "ddna_roughness_v2",
            {
                "NodeGroupInput": 1,
                "NodeGroupOutput": 1,
                "ShaderNodeMath": 2,
            },
        )
        group_tree, group_input, group_output = self._begin_runtime_shared_group(
            "StarBreaker Runtime DDNA Roughness",
            signature="ddna_roughness_v2",
            inputs=[
                ("Smoothness", "NodeSocketFloat"),
            ],
            outputs=[
                ("Roughness", "NodeSocketFloat"),
            ],
        )
        if group_tree.get("starbreaker_runtime_built_signature") == "ddna_roughness_v2":
            return group_tree
        nodes = group_tree.nodes
        links = group_tree.links

        _set_group_input_default(group_input, "Smoothness", 0.5)

        invert_node = nodes.new("ShaderNodeMath")
        invert_node.location = (-200, 0)
        invert_node.operation = "SUBTRACT"
        invert_node.use_clamp = True
        invert_node.inputs[0].default_value = 1.0
        links.new(_output_socket(group_input, "Smoothness"), invert_node.inputs[1])

        sqrt_node = nodes.new("ShaderNodeMath")
        sqrt_node.location = (0, 0)
        sqrt_node.operation = "SQRT"
        sqrt_node.use_clamp = True
        links.new(invert_node.outputs[0], sqrt_node.inputs[0])
        links.new(sqrt_node.outputs[0], group_output.inputs["Roughness"])

        group_tree["starbreaker_runtime_built_signature"] = "ddna_roughness_v2"
        return group_tree

    def _ensure_runtime_shadowless_wrapper_group(self) -> bpy.types.ShaderNodeTree:
        """Wrap a decal shader so only camera rays and front-face bounces see it.

        Shadow rays pass (``BsdfTransparent``), so the decal casts no shadow.
        Bounce rays (diffuse / glossy / transmission) that hit the back face pass
        too: the engine paints a decal into its host surface, so nothing ever sees
        its underside, but the exported decal floats a little above the host and
        the host's grazing reflection rays hit that underside (a dark band beside
        the letters, WOR-2487). Camera rays keep the material's sidedness.
        Factor: ``max(backfacing * (1 - camera), shadow)``.

        This exists as a standalone wrapper so the main surface groups
        (``StarBreaker Runtime Principled``, ``StarBreaker Runtime
        HardSurface``) do not have to carry the ``LightPath`` /
        ``MixShader`` / ``BsdfTransparent`` chain unconditionally. Cycles
        must compile both branches of every ``MixShader`` (the factor is
        runtime-variable), so keeping the chain out of the always-
        instantiated surface groups avoids inflating kernel memory for the
        majority of materials that do cast shadows normally.
        """
        signature = "shadowless_wrapper_v2"
        name = "StarBreaker Runtime Shadowless Wrapper"
        self._invalidate_runtime_group_if_unexpected(
            name,
            signature,
            {
                "NodeGroupInput": 1,
                "NodeGroupOutput": 1,
                "ShaderNodeLightPath": 1,
                "ShaderNodeNewGeometry": 1,
                "ShaderNodeMath": 3,
                "ShaderNodeBsdfTransparent": 1,
                "ShaderNodeMixShader": 1,
            },
        )
        group_tree, group_input, group_output = self._begin_runtime_shared_group(
            name,
            signature=signature,
            inputs=[("Shader", "NodeSocketShader")],
            outputs=[("Shader", "NodeSocketShader")],
        )
        if group_tree.get("starbreaker_runtime_built_signature") == signature:
            return group_tree
        nodes = group_tree.nodes
        links = group_tree.links

        light_path = nodes.new("ShaderNodeLightPath")
        light_path.location = (-600, -200)
        geometry = nodes.new("ShaderNodeNewGeometry")
        geometry.location = (-600, -450)
        not_camera = nodes.new("ShaderNodeMath")
        not_camera.operation = "SUBTRACT"
        not_camera.use_clamp = False
        not_camera.inputs[0].default_value = 1.0
        not_camera.location = (-400, -100)
        back_bounce = nodes.new("ShaderNodeMath")
        back_bounce.operation = "MULTIPLY"
        back_bounce.use_clamp = False
        back_bounce.location = (-200, -200)
        passed = nodes.new("ShaderNodeMath")
        passed.operation = "MAXIMUM"
        passed.use_clamp = False
        passed.location = (0, -100)
        transparent = nodes.new("ShaderNodeBsdfTransparent")
        transparent.location = (0, -300)
        mix_shader = nodes.new("ShaderNodeMixShader")
        mix_shader.location = (200, 0)
        links.new(_output_socket(light_path, "Is Camera Ray"), not_camera.inputs[1])
        links.new(_output_socket(geometry, "Backfacing"), back_bounce.inputs[0])
        links.new(not_camera.outputs[0], back_bounce.inputs[1])
        links.new(back_bounce.outputs[0], passed.inputs[0])
        links.new(_output_socket(light_path, "Is Shadow Ray"), passed.inputs[1])
        links.new(passed.outputs[0], mix_shader.inputs[0])
        links.new(_output_socket(group_input, "Shader"), mix_shader.inputs[1])
        links.new(transparent.outputs[0], mix_shader.inputs[2])
        links.new(mix_shader.outputs[0], group_output.inputs["Shader"])

        group_tree["starbreaker_runtime_built_signature"] = signature
        return group_tree

    def _ensure_runtime_backface_cull_group(self) -> bpy.types.ShaderNodeTree:
        """Wrap a shader so the rays that the engine's culling drops pass through.

        The engine draws a material with ``CullMode = Back`` in the camera pass and
        in the shadow pass unless the MTL sets 2SIDED (WOR-1379). A camera ray
        passes a back face, and so does the view through a refracting glass
        (``view_through_glass``): the picture behind the pane is the same camera pass, so the
        inner pane of a canopy, which faces the pilot, is not drawn from outside (WOR-3470).
        A shadow ray runs from the point to the light, so it passes a face that it sees
        from the FRONT: the light sees that face from behind. Bounce rays keep both sides (the engine has no such rays).
        EEVEE draws its shadow pass from the light, so there ``Backfacing`` already
        means "the light sees the back". It gives that pass ``Ray Depth`` 0, while a
        Cycles shadow ray has 1 or more (WOR-2450 probe, Blender 5.3.1); a camera ray
        has 0 in both. Factor:
        ``|backfacing - shadow * (ray_depth > 0)| * (camera + shadow + view_through_glass)``.
        """
        signature = "backface_cull_v3"
        name = "StarBreaker Runtime Backface Cull"
        self._invalidate_runtime_group_if_unexpected(
            name,
            signature,
            {
                "NodeGroupInput": 1,
                "NodeGroupOutput": 1,
                "ShaderNodeLightPath": 1,
                "ShaderNodeNewGeometry": 1,
                "ShaderNodeMath": 10,
                "ShaderNodeBsdfTransparent": 1,
                "ShaderNodeMixShader": 1,
            },
        )
        group_tree, group_input, group_output = self._begin_runtime_shared_group(
            name,
            signature=signature,
            inputs=[("Shader", "NodeSocketShader")],
            outputs=[("Shader", "NodeSocketShader")],
        )
        if group_tree.get("starbreaker_runtime_built_signature") == signature:
            return group_tree
        nodes = group_tree.nodes
        links = group_tree.links
        light_path = nodes.new("ShaderNodeLightPath")
        light_path.location = (-600, -200)
        geometry = nodes.new("ShaderNodeNewGeometry")
        geometry.location = (-600, -450)

        def math(operation: str, location: tuple[float, float]):
            node = nodes.new("ShaderNodeMath")
            node.operation = operation
            node.use_clamp = False
            node.location = location
            return node

        def glass_math(operation: str, first: Any, second: Any, label: str = ""):
            node = math(operation, (-400, 150))
            node.label = label
            for index, operand in enumerate((first, second)):
                if isinstance(operand, float):
                    node.inputs[index].default_value = operand
                else:
                    links.new(operand, node.inputs[index])
            return node.outputs[0]

        traced = math("GREATER_THAN", (-400, -200))
        traced.inputs[1].default_value = 0.0
        traced_shadow = math("MULTIPLY", (-300, -200))
        facing = math("SUBTRACT", (-200, -300))
        facing_abs = math("ABSOLUTE", (0, -300))
        seen_ray = math("ADD", (-200, 50))
        culled_ray = math("ADD", (-200, -50))
        culled = math("MULTIPLY", (200, -200))
        transparent = nodes.new("ShaderNodeBsdfTransparent")
        transparent.location = (200, -400)
        mix_shader = nodes.new("ShaderNodeMixShader")
        mix_shader.location = (400, 0)
        links.new(_output_socket(light_path, "Ray Depth"), traced.inputs[0])
        links.new(_output_socket(geometry, "Backfacing"), facing.inputs[0])
        links.new(traced.outputs[0], traced_shadow.inputs[0])
        links.new(_output_socket(light_path, "Is Shadow Ray"), traced_shadow.inputs[1])
        links.new(traced_shadow.outputs[0], facing.inputs[1])
        links.new(facing.outputs[0], facing_abs.inputs[0])
        links.new(_output_socket(light_path, "Is Camera Ray"), seen_ray.inputs[0])
        links.new(view_through_glass(light_path, glass_math), seen_ray.inputs[1])
        links.new(seen_ray.outputs[0], culled_ray.inputs[0])
        links.new(_output_socket(light_path, "Is Shadow Ray"), culled_ray.inputs[1])
        links.new(facing_abs.outputs[0], culled.inputs[0])
        links.new(culled_ray.outputs[0], culled.inputs[1])
        links.new(culled.outputs[0], mix_shader.inputs[0])
        links.new(_output_socket(group_input, "Shader"), mix_shader.inputs[1])
        links.new(transparent.outputs[0], mix_shader.inputs[2])
        links.new(mix_shader.outputs[0], group_output.inputs["Shader"])
        group_tree["starbreaker_runtime_built_signature"] = signature
        return group_tree

    def _ensure_runtime_decal_card_edge_group(self) -> bpy.types.ShaderNodeTree:
        """Wrap a decal so that a ray which finds no surface behind it passes through.

        Some painted decals are flat cards over a curved skin, up to 0.1 m above it (WOR-3331).
        At a flat angle a part of the card has only sky behind it, and there is no
        surface there to paint. The ray goes from the decal point away from the viewer.
        """
        signature = "decal_card_edge_v1"
        name = "StarBreaker Runtime Decal Card Edge"
        self._invalidate_runtime_group_if_unexpected(
            name,
            signature,
            {
                "NodeGroupInput": 1,
                "NodeGroupOutput": 1,
                "ShaderNodeNewGeometry": 1,
                "ShaderNodeVectorMath": 1,
                "ShaderNodeRaycast": 1,
                "ShaderNodeBsdfTransparent": 1,
                "ShaderNodeMixShader": 1,
            },
        )
        group_tree, group_input, group_output = self._begin_runtime_shared_group(
            name,
            signature=signature,
            inputs=[("Shader", "NodeSocketShader")],
            outputs=[("Shader", "NodeSocketShader")],
        )
        if group_tree.get("starbreaker_runtime_built_signature") == signature:
            return group_tree
        nodes = group_tree.nodes
        links = group_tree.links
        geometry = nodes.new("ShaderNodeNewGeometry")
        geometry.location = (-600, -200)
        away = nodes.new("ShaderNodeVectorMath")
        away.operation = "SCALE"
        away.inputs["Scale"].default_value = -1.0
        away.location = (-400, -200)
        raycast = nodes.new("ShaderNodeRaycast")
        raycast.inputs["Length"].default_value = DECAL_CARD_RAY_LENGTH
        raycast.location = (-200, -200)
        transparent = nodes.new("ShaderNodeBsdfTransparent")
        transparent.location = (0, -300)
        mix_shader = nodes.new("ShaderNodeMixShader")
        mix_shader.location = (200, 0)
        links.new(_output_socket(geometry, "Incoming"), away.inputs[0])
        links.new(_output_socket(away, "Vector"), raycast.inputs["Direction"])
        links.new(_output_socket(raycast, "Is Hit"), mix_shader.inputs[0])
        links.new(transparent.outputs[0], mix_shader.inputs[1])
        links.new(_output_socket(group_input, "Shader"), mix_shader.inputs[2])
        links.new(mix_shader.outputs[0], group_output.inputs["Shader"])
        group_tree["starbreaker_runtime_built_signature"] = signature
        return group_tree

    def _ensure_runtime_parallax_group(
        self,
        height_image: bpy.types.Image | None = None,
        sampler_extension: str = "CLIP",
    ) -> bpy.types.ShaderNodeTree | None:
        """Phase 12 (POM plan, Phase 1 — revised): return a per-height-image
        copy of the production-quality POM pipeline authored in
        ``docs/StarBreaker/POM-test.blend``.

        A true parallax-occlusion effect requires a ray-march over the
        height field, which Blender's shader graph cannot express as a
        runtime loop — the reference file unrolls it as ~30 sampling
        steps via nested ``POM_Vector`` → ``POM_10x_Layer_Steps`` →
        ``POM_parallax`` → ``POM_disp`` groups. Because ``POM_disp``
        contains a ``ShaderNodeTexImage`` sampler and Blender shader
        groups cannot accept a sampler datablock as an *input*, every
        material that uses a different height map needs its own copy of
        ``POM_disp`` — and, transitively, its own copies of every group
        that references ``POM_disp`` up the chain.

        This helper appends the bundled ``POM_Vector`` + dependencies
        from ``starbreaker_addon/resources/pom_library.blend`` once per
        *(height image, wrap mode)* pair, renames the appended chain
        with a stable ``StarBreaker POM …`` prefix that encodes the
        image name plus sampler extension, and patches the embedded
        ``HeightMap`` / ``POM_disp`` tex samplers to point at that
        image. Subsequent calls with the same image and wrap mode
        return the cached copy.

        Returns ``None`` when no height image is supplied (single-sample
        offset mapping is no longer used — silent no-op signals the
        caller to skip parallax wiring).
        """
        if height_image is None:
            return None
        image_key = height_image.name
        sampler_extension = "REPEAT" if str(sampler_extension).upper() == "REPEAT" else "CLIP"
        cached_name = f"StarBreaker POM [{image_key}] [{sampler_extension}]"
        cached = bpy.data.node_groups.get(cached_name)

        def _configure_pom_sampler_nodes(root_tree: bpy.types.ShaderNodeTree) -> None:
            """Bind the cached height image and set the sampler wrap mode.

            The POM ray-march walks the UV across the height field, so the
            height sampler must wrap (``REPEAT`` — see
            ``_parallax_height_sampler_extension``). CLIP returns black outside
            0-1 and collapses the march (inert reference plane + constant UV
            shift), so callers always pass REPEAT here.
            """

            # The DFS below touches every node of every group in the POM chain.
            # Stamp what it configured on the root so a cache hit that would
            # re-assign the identical image/extension can skip the walk.
            signature = f"{height_image.name}|{sampler_extension}"
            if root_tree.get(_POM_SAMPLER_SIGNATURE_PROP) == signature:
                return

            seen: set[int] = set()
            stack: list[bpy.types.ShaderNodeTree] = [root_tree]
            while stack:
                tree = stack.pop()
                pointer = tree.as_pointer()
                if pointer in seen:
                    continue
                seen.add(pointer)
                for node in tree.nodes:
                    if node.bl_idname == "ShaderNodeTexImage":
                        node.image = height_image
                        node.extension = sampler_extension
                    elif node.bl_idname == "ShaderNodeGroup" and node.node_tree is not None:
                        stack.append(node.node_tree)
            try:
                root_tree[_POM_SAMPLER_SIGNATURE_PROP] = signature
            except Exception:
                pass

        if cached is not None:
            _configure_pom_sampler_nodes(cached)
            return cached

        library_path = _POM_LIBRARY_PATH
        if not library_path.is_file():
            return None

        # Snapshot existing group names so we can tell which ones were
        # created by this append (Blender auto-suffixes duplicates).
        before = {g.name for g in bpy.data.node_groups}
        with bpy.data.libraries.load(str(library_path), link=False) as (src, dst):
            # Appending the root also pulls in every group it references
            # transitively; request the full set explicitly so the
            # reference graph stays intact even when ``POM_Vector`` has
            # already been appended previously.
            dst.node_groups = [name for name in _POM_LIBRARY_ROOT_GROUPS if name in src.node_groups]
        added = [g for g in bpy.data.node_groups if g.name not in before]

        # Find the newly-appended ``POM_Vector`` — Blender will have
        # renamed it to ``POM_Vector.001`` etc. if the name collided.
        pom_vector_new = None
        for g in added:
            if g.name.startswith("POM_Vector"):
                pom_vector_new = g
                break
        if pom_vector_new is None:
            # No ``POM_Vector`` appended — treat as silent failure so
            # the caller falls back to no parallax wiring.
            for g in added:
                g.use_fake_user = False
                if g.users == 0:
                    bpy.data.node_groups.remove(g, do_unlink=True)
            return None

        # Patch every internal sampler in the newly-appended chain.
        _configure_pom_sampler_nodes(pom_vector_new)

        # Phase 17 — share samplerless, reference-less helpers across
        # every POM instance. Blender shader groups cannot accept an
        # ImageTexture datablock as a socket input, so groups that
        # contain a sampler (``POM_disp``) — and any group that
        # references them transitively (``POM_parallax``,
        # ``POM_10x_Layer_Steps``, ``POM_Vector``) — must remain
        # per-image. Pure-math helpers like ``tangent_space`` and
        # ``Clamp`` hold no sampler and reference no other groups, so
        # we can collapse every copy back onto a canonical shared
        # version, dropping ~one node group per POM-using material.
        _CANONICAL_SHARED = {"tangent_space", "Clamp"}
        # The eligibility scan reads every node of every group in the file, and
        # this runs once per POM material while ``bpy.data.node_groups`` grows
        # with each append. Nothing but this function creates or removes the
        # shared helpers, so scan once per importer and carry the map (plus the
        # canonicals promoted below) across subsequent appends.
        canonical_by_base = getattr(self, "_pom_canonical_by_base", None)
        if canonical_by_base is None:
            canonical_by_base = {}
            for existing in bpy.data.node_groups:
                base = existing.name.rsplit(".", 1)[0]
                if (
                    base in _CANONICAL_SHARED
                    and existing not in added
                    and not any(n.bl_idname == "ShaderNodeTexImage" for n in existing.nodes)
                    and not any(
                        n.bl_idname == "ShaderNodeGroup" and n.node_tree is not None
                        for n in existing.nodes
                    )
                ):
                    canonical_by_base.setdefault(base, existing)
            self._pom_canonical_by_base = canonical_by_base

        redundant: list[bpy.types.ShaderNodeTree] = []
        promoted: list[bpy.types.ShaderNodeTree] = []
        for new_group in list(added):
            base = new_group.name.rsplit(".", 1)[0]
            if base not in _CANONICAL_SHARED:
                continue
            if any(n.bl_idname == "ShaderNodeTexImage" for n in new_group.nodes):
                continue
            if any(
                n.bl_idname == "ShaderNodeGroup" and n.node_tree is not None
                for n in new_group.nodes
            ):
                continue
            canonical = canonical_by_base.get(base)
            if canonical is None:
                # First time we've seen this helper — promote the
                # newly-appended copy to the canonical and keep it
                # under its bare name (no ``StarBreaker POM [...]``
                # prefix) so subsequent imports find it on sight.
                new_group.name = base
                new_group.use_fake_user = True
                canonical_by_base[base] = new_group
                promoted.append(new_group)
                continue
            # Rewire every reference from the redundant copy to the
            # canonical, then mark it for removal.
            for g in added:
                for n in g.nodes:
                    if (
                        n.bl_idname == "ShaderNodeGroup"
                        and n.node_tree is new_group
                    ):
                        n.node_tree = canonical
            redundant.append(new_group)

        for new_group in redundant:
            added.remove(new_group)
            if new_group.users == 0:
                bpy.data.node_groups.remove(new_group, do_unlink=True)
        # Promoted canonicals keep their bare base name and must not be
        # rewritten by the prefix rename below.
        for new_group in promoted:
            if new_group in added:
                added.remove(new_group)

        # Rename the root (and keep the internal chain under a prefix
        # so it's obvious in the node-group browser which copies belong
        # to which image).
        pom_vector_new.name = cached_name
        pom_vector_new.use_fake_user = False
        prefix = f"StarBreaker POM [{image_key}] / "
        for g in added:
            if g is pom_vector_new:
                continue
            # Strip any ``.001``-style suffix Blender added.
            base = g.name.rsplit(".", 1)[0]
            # Only prefix copies we appended as part of the POM chain;
            # shared helpers that happened to already exist would have
            # been excluded by the ``before`` snapshot above.
            g.name = f"{prefix}{base}"
            g.use_fake_user = False

        return pom_vector_new

    def _ensure_runtime_gobo_group(self) -> bpy.types.ShaderNodeTree:
        """Shared shader group for spot-light gobo (projector) textures.

        Exposes two inputs:

        - ``Gobo Image`` (NodeSocketColor): sampled texture colour.
        - ``Strength`` (NodeSocketFloat): emission strength multiplier.

        Output ``Shader`` is a ``ShaderNodeEmission`` driven by the gobo
        image colour. Intended to live inside a light's node tree; the
        caller (``create_light``) feeds the image via a
        ``ShaderNodeTexImage`` that samples ``Texture Coordinate > UV``.

        See ``docs/star-citizen-lighting-research.md``.
        """
        self._invalidate_runtime_group_if_unexpected(
            "StarBreaker Runtime Gobo",
            "gobo_v1",
            {
                "NodeGroupInput": 1,
                "NodeGroupOutput": 1,
                "ShaderNodeEmission": 1,
            },
        )
        group_tree, group_input, group_output = self._begin_runtime_shared_group(
            "StarBreaker Runtime Gobo",
            signature="gobo_v1",
            inputs=[
                ("Gobo Image", "NodeSocketColor"),
                ("Strength", "NodeSocketFloat"),
            ],
            outputs=[("Shader", "NodeSocketShader")],
        )
        if group_tree.get("starbreaker_runtime_built_signature") == "gobo_v1":
            return group_tree
        _set_group_input_default(group_input, "Gobo Image", (1.0, 1.0, 1.0, 1.0))
        _set_group_input_default(group_input, "Strength", 1.0)
        nodes = group_tree.nodes
        links = group_tree.links
        emission = nodes.new("ShaderNodeEmission")
        emission.location = (0, 0)
        links.new(group_input.outputs["Gobo Image"], emission.inputs["Color"])
        links.new(group_input.outputs["Strength"], emission.inputs["Strength"])
        links.new(emission.outputs[0], group_output.inputs["Shader"])
        group_tree["starbreaker_runtime_built_signature"] = "gobo_v1"
        return group_tree
