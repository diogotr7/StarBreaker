"""Sphere3D radar holograms for :class:`PackageImporter` (WOR-2208; contract ``holo_volume``, WOR-2200).

A ``Sphere3D`` map/radar display has no screen mesh: the engine builds the hologram at the
binding's helper. ``apply_holo_volumes`` runs at the end of an import and of each material
refresh, in both lighting modes (the hologram is scene content). For each binding that
``holo_volume_utils.sphere3d_bindings`` accepts it builds ``holo_<helper>`` under the helper
empty of the binding's entity: one card (``holo_volume_utils.card_vertices`` / ``card_frame``)
showing the binding's canvas.

The card is drawn with its own material, ``holo_volume.card_material_sidecar`` (shader
``UIPlane``, WOR-2220): it is built from its translated shader graph like any material, and the
canvas is read where that material reads the vertex colour (``holo_card_material``, WOR-2223).
When the export has no such sidecar (older exports), or the material is not translated, the card
shows the canvas as emitted light, see-through by the canvas alpha (``Emission`` over
``Transparent``). That glow goes through ``emission_gate``: the engine's UI
plane lights nothing, so in Game match it reaches camera rays and the first reflection only, and
``sync_emission_sampling`` finds the material by the gate's label. The radar is shown powered (``holo_volume.powered_view``),
like every other screen; the binding's ``default_state_is_off`` and pilot-view marks are copied
onto the card as on a screen mesh. The card casts no shadow: it is light, not a surface.

Each run removes the last run's objects first.
"""

from __future__ import annotations

from typing import Any

import bpy
import mathutils

from ..constants import (
    PROP_ENTITY_NAME,
    MATERIAL_BUILT_TRANSLATED,
    PROP_HOLO_VOLUME_ID,
    PROP_MATERIAL_SOURCE,
    PROP_SOURCE_NODE_NAME,
    PROP_UI_DEFAULT_STATE_IS_OFF,
    PROP_UI_PILOT_VIEW_ONLY,
)
from ..holo_volume_utils import card_frame, card_submaterial, card_vertices, is_helper_object, sphere3d_bindings
from ..image_encoding import color_space_for_color_image
from ..lighting_mode import is_pilot_view_only
from .emission_gate import emission_gate
from .holo_card_material import canvas_as_vertex_colour, remove_unused_card_groups

HOLO_MATERIAL_PREFIX = "SB Holo Volume "


def remove_holo_volumes(package_root: Any) -> None:
    for obj in [o for o in package_root.children_recursive if o.get(PROP_HOLO_VOLUME_ID)]:
        mesh, materials = obj.data, [slot.material for slot in obj.material_slots]
        bpy.data.objects.remove(obj)
        if mesh is not None and mesh.users == 0:
            bpy.data.meshes.remove(mesh)
        for material in materials:
            if material is not None and material.users == 0:
                bpy.data.materials.remove(material)
    remove_unused_card_groups()


def _owner_entity(obj: Any) -> str | None:
    """The entity name of the nearest object at or above ``obj`` that records one."""
    current = obj
    while current is not None:
        name = current.get(PROP_ENTITY_NAME)
        if isinstance(name, str) and name:
            return name
        current = current.parent
    return None


def _card_mesh(name: str, radius: float, aspect: float) -> Any:
    corners = card_vertices(radius, aspect)
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([xyz for xyz, _uv in corners], [], [(0, 1, 2, 3)])
    uv_layer = mesh.uv_layers.new(name="UVMap")
    for loop in mesh.loops:
        uv_layer.data[loop.index].uv = corners[loop.vertex_index][1]
    mesh.update()
    return mesh


def _card_material(name: str, image: Any) -> Any:
    """Canvas RGB emitted, over Transparent by the canvas alpha."""
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    if hasattr(material, "surface_render_method"):
        material.surface_render_method = "BLENDED"
    nodes, links = material.node_tree.nodes, material.node_tree.links
    nodes.clear()
    texture = nodes.new("ShaderNodeTexImage")
    texture.image = image
    texture.extension = "CLIP"
    emission = nodes.new("ShaderNodeEmission")
    # The engine draws the card as a UI plane, which lights nothing: in Game match the glow is
    # gated to camera rays and their first reflection, as every other glow (``emission_gate``).
    links.new(emission_gate(nodes, links), emission.inputs["Strength"])
    links.new(texture.outputs["Color"], emission.inputs["Color"])
    transparent = nodes.new("ShaderNodeBsdfTransparent")
    mix = nodes.new("ShaderNodeMixShader")
    links.new(texture.outputs["Alpha"], mix.inputs["Fac"])
    links.new(transparent.outputs["BSDF"], mix.inputs[1])
    links.new(emission.outputs["Emission"], mix.inputs[2])
    output = nodes.new("ShaderNodeOutputMaterial")
    links.new(mix.outputs["Shader"], output.inputs["Surface"])
    for index, node in enumerate((texture, emission, transparent, mix, output)):
        node.location = (index * 250, 0)
    return material


class HoloVolumesMixin:
    """Sphere3D radar holograms as emissive cards at their helpers."""

    def apply_holo_volumes(self, package_root: Any = None) -> list[str]:
        """Build the holograms of this package. Returns the names of the built objects."""
        package_root = package_root or self.package_root
        if package_root is None:
            return []
        remove_holo_volumes(package_root)
        scene = self.package.scene
        bindings = sphere3d_bindings([scene.root_entity, *scene.children])
        if not bindings:
            return []
        objects = package_root.children_recursive
        built: list[str] = []
        for entity_name, binding in bindings:
            helper = binding["helper_name"]
            matches = [
                obj
                for obj in objects
                if obj.type == "EMPTY"
                and is_helper_object(obj.name, obj.get(PROP_SOURCE_NODE_NAME), helper)
                and _owner_entity(obj) == entity_name
            ]
            image_path = self.package.resolve_path(binding["generated_image_path"])
            if len(matches) != 1 or image_path is None or not image_path.is_file():
                print(
                    f"StarBreaker holo volume skipped: {entity_name} {helper} "
                    f"({len(matches)} helper matches, image {'found' if image_path and image_path.is_file() else 'missing'})"
                )
                continue
            built.append(self._build_holo_volume(matches[0], binding, str(image_path)).name)
        print(f"StarBreaker holo volumes: {len(built)} built of {len(bindings)}")
        return built

    def _build_holo_volume(self, helper_obj: Any, binding: dict[str, Any], image_path: str) -> Any:
        holo = binding["holo_volume"]
        image = bpy.data.images.load(image_path, check_existing=True)
        image.colorspace_settings.name = color_space_for_color_image(image_path)
        width, height = image.size
        aspect = width / height if width and height else 1.0
        name = f"holo_{binding['helper_name']}"
        obj = bpy.data.objects.new(name, _card_mesh(name, float(holo["radius"]), aspect))
        material_name = f"{HOLO_MATERIAL_PREFIX}{binding['helper_name']}"
        material = self._translated_card_material(material_name, holo, image, binding["helper_name"])
        obj.data.materials.append(material or _card_material(material_name, image))
        collections = list(getattr(helper_obj, "users_collection", ()) or ()) or [self.collection]
        collections[0].objects.link(obj)
        obj.parent = helper_obj
        obj.matrix_parent_inverse.identity()
        obj.matrix_local = mathutils.Matrix(card_frame(holo))
        obj.visible_shadow = False
        obj[PROP_HOLO_VOLUME_ID] = binding["helper_name"]
        if binding.get("default_state_is_off"):
            obj[PROP_UI_DEFAULT_STATE_IS_OFF] = True
        if is_pilot_view_only(binding):
            obj[PROP_UI_PILOT_VIEW_ONLY] = True
        return obj

    def _translated_card_material(self, name: str, holo: dict[str, Any], image: Any, card_id: str) -> Any:
        """The card's own material (``card_material_sidecar``) with the canvas as its vertex colour,
        or ``None`` when the export has no such sidecar or the material is not translated."""
        sidecar_path = holo.get("card_material_sidecar")
        if not isinstance(sidecar_path, str) or not sidecar_path:
            return None
        sidecar = self.package.load_material_sidecar(sidecar_path)
        submaterial = card_submaterial(sidecar) if sidecar is not None else None
        if submaterial is None:
            print(f"StarBreaker holo volume: card material {sidecar_path} not loaded or not one submaterial")
            return None
        material = bpy.data.materials.new(name)
        self._build_managed_material(material, sidecar_path, sidecar, submaterial, None, f"{sidecar_path}|holo:{card_id}")
        replaced = canvas_as_vertex_colour(material, image, card_id)
        if material.get(PROP_MATERIAL_SOURCE) != MATERIAL_BUILT_TRANSLATED or not replaced:
            print(f"StarBreaker holo volume: card material {sidecar_path} not translated or reads no vertex colour")
            bpy.data.materials.remove(material)
            remove_unused_card_groups()
            return None
        return material
