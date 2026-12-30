"""The picture of the character in the panel's slot map (WOR-1511).

`render(scene, root)` draws the character of `root` from the front (the
package's forward axis, +Y of the root), orthographic, in a plain clay look on a
clear background, with Workbench in a temporary scene. The PNG goes to Blender's
temporary folder; `icon_id(scene)` loads it into a preview collection for
`UILayout.template_icon`. A draw function cannot render, so the panel shows a
button (`STARBREAKER_OT_character_picture`) when no picture exists yet;
`render_later` draws it from a timer after an import.
`anchor_heights(root)` gives the height of each bone over the root, for the
order of the slot rows.
"""

from __future__ import annotations

import os

import bpy
import bpy.utils.previews
from mathutils import Matrix, Vector

from ..runtime.container_scope import own_objects
from . import state

_previews = None
# Pixels of the picture. Square: a preview icon is square, and the arms of the
# rest pose make the figure nearly as wide as high.
SIZE = (512, 512)


def _path(scene: bpy.types.Scene) -> str:
    # Keyed by the scene name: a renamed scene loses its picture until it is drawn
    # again (WOR-1511 review, left for C3 / WOR-1444, which redraws after each change).
    safe = "".join(c if c.isalnum() else "_" for c in scene.name)
    return os.path.join(bpy.app.tempdir, f"starbreaker_character_{safe}.png")


def _objects(root: bpy.types.Object) -> list[bpy.types.Object]:
    return [root, *root.children_recursive]


def armature_of(root: bpy.types.Object | None) -> bpy.types.Object | None:
    if root is None:
        return None
    return next((o for o in own_objects(root) if o.type == "ARMATURE"), None)


def anchor_heights(root: bpy.types.Object | None) -> dict[str, float]:
    armature = armature_of(root)
    if armature is None:
        return {}
    up = (root.matrix_world.to_3x3() @ Vector((0, 0, 1))).normalized()
    return {b.name: (armature.matrix_world @ b.head).dot(up) for b in armature.pose.bones}


def render(scene: bpy.types.Scene, root: bpy.types.Object) -> str:
    """Render the front picture of the character; returns the PNG path."""
    depsgraph = bpy.context.evaluated_depsgraph_get()
    corners = [
        o.matrix_world @ Vector(c)
        for o in _objects(root)
        if o.type == "MESH" and not o.hide_render
        for c in o.evaluated_get(depsgraph).bound_box
    ]
    if not corners:
        raise ValueError("The character has no mesh to draw.")
    basis = root.matrix_world.to_3x3().normalized()
    forward, up = basis @ Vector((0, 1, 0)), basis @ Vector((0, 0, 1))
    right = up.cross(forward)
    centre = sum(corners, Vector()) / len(corners)
    height = max(c.dot(up) for c in corners) - min(c.dot(up) for c in corners)
    width = max(c.dot(right) for c in corners) - min(c.dot(right) for c in corners)
    depth = max(c.dot(forward) for c in corners) - min(c.dot(forward) for c in corners)
    mid = (max(c.dot(up) for c in corners) + min(c.dot(up) for c in corners)) / 2
    centre = centre + up * (mid - centre.dot(up))

    temp = bpy.data.scenes.new("StarBreaker character picture")
    camera_data = bpy.data.cameras.new(temp.name)
    camera = bpy.data.objects.new(temp.name, camera_data)
    try:
        for obj in _objects(root):
            temp.collection.objects.link(obj)
        temp.collection.objects.link(camera)
        temp.camera = camera
        camera_data.type = "ORTHO"
        # Fit the figure with a small margin.
        camera_data.ortho_scale = 1.04 * max(height, width)
        camera_data.clip_end = 10 * (depth + height)
        # The camera looks along -Z: put +Z on the character's forward axis, +Y up.
        camera.matrix_world = Matrix.Translation(centre + forward * (depth + height)) @ Matrix(
            (right, up, forward)
        ).transposed().to_4x4()
        render_settings = temp.render
        render_settings.engine = "BLENDER_WORKBENCH"
        render_settings.resolution_x, render_settings.resolution_y = SIZE
        render_settings.resolution_percentage = 100
        render_settings.film_transparent = True
        render_settings.image_settings.file_format = "PNG"
        render_settings.image_settings.color_mode = "RGBA"
        render_settings.filepath = _path(scene)
        temp.view_settings.view_transform = "Standard"
        shading = temp.display.shading
        shading.light = "STUDIO"
        shading.color_type = "SINGLE"
        shading.single_color = (0.8, 0.8, 0.8)
        shading.show_cavity = True
        bpy.ops.render.render(write_still=True, scene=temp.name)
    finally:
        bpy.data.scenes.remove(temp)
        bpy.data.objects.remove(camera)
        bpy.data.cameras.remove(camera_data)
    if _previews is not None and scene.name in _previews:
        _previews[scene.name].reload()
    return _path(scene)


def render_later(scene_name: str) -> None:
    """Draw the picture from a timer, after the import's undo step (a UI extra: a
    failure is printed and the panel keeps its "Draw the picture" button)."""

    def tick() -> None:
        scene = bpy.data.scenes.get(scene_name)
        root = state.get(scene).package_root if scene else None
        if root is not None:
            try:
                render(scene, root)
            except (ValueError, RuntimeError) as error:
                print(f"StarBreaker: no character picture: {error}")
        for window in bpy.context.window_manager.windows:
            for area in window.screen.areas:
                area.tag_redraw()

    bpy.app.timers.register(tick, first_interval=0.1)


def icon_id(scene: bpy.types.Scene) -> int:
    """The preview icon of the scene's picture, or 0 when none is drawn yet."""
    path = _path(scene)
    if _previews is None or not os.path.isfile(path):
        return 0
    if scene.name not in _previews:
        _previews.load(scene.name, path, "IMAGE")
    return _previews[scene.name].icon_id


class STARBREAKER_OT_character_picture(bpy.types.Operator):
    """Draw the picture of the character for the slot map"""

    bl_idname = "starbreaker.character_picture"
    bl_label = "Draw the Picture"
    bl_options = {"INTERNAL"}

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return state.get(context.scene).package_root is not None

    def execute(self, context: bpy.types.Context) -> set[str]:
        try:
            render(context.scene, state.get(context.scene).package_root)
        except (ValueError, RuntimeError) as error:
            self.report({"ERROR"}, str(error))
            return {"CANCELLED"}
        return {"FINISHED"}


def register() -> None:
    global _previews
    _previews = bpy.utils.previews.new()
    bpy.utils.register_class(STARBREAKER_OT_character_picture)


def unregister() -> None:
    global _previews
    bpy.utils.unregister_class(STARBREAKER_OT_character_picture)
    if _previews is not None:
        bpy.utils.previews.remove(_previews)
        _previews = None
