"""The clip browser of section 6 "Pose and animation" (WOR-2275, in place of the WOR-2076 search pop-up).

`draw_browser` draws it: the breadcrumb of the shown folder (an Up button and
one button per folder, `STARBREAKER_OT_character_clip_folder`), a search
field, a scroll list (`STARBREAKER_UL_character_clips`) of the folder's
subfolders and clips (or of the search's finds below the folder), and a box
with the chosen clip: its full name over as many lines as it needs, pose or
animation, length, and a button that shows its folder. The folders are the
clip ids' folders (`clip_tree.ClipTree`), not a list of names.

The rows live on the window manager (`StarBreakerClipBrowser`, not saved in
the `.blend`); `refresh` writes them when the folder, the search or the
catalogue changes (a draw cannot write them: a stale draw asks a timer). A
click on a clip row sets the character's `pose_clip`.
"""

from __future__ import annotations

import bpy
from bpy.props import CollectionProperty, IntProperty, PointerProperty, StringProperty

from . import clip_tree, clips, state

WM_PROP = "starbreaker_clip_browser"
LIST_ROWS = 12  # rows the list shows before it scrolls (the user can drag it longer)
KIND_ICONS = {clip_tree.POSE: "POSE_HLT", clip_tree.ANIMATION: "ACTION"}

_tree: tuple[int, clip_tree.ClipTree] | None = None  # (id of the catalogue, its tree)
_rows_key: tuple = ()  # (catalogue id, folder, search) the rows were written for
_syncing = False  # True while `refresh` sets the list index


def tree_of(catalogue: clips.Catalogue) -> clip_tree.ClipTree:
    global _tree
    if _tree is None or _tree[0] != id(catalogue):
        _tree = (id(catalogue), clip_tree.ClipTree(catalogue.playable()))
    return _tree[1]


def browser(context: bpy.types.Context):
    return getattr(context.window_manager, WM_PROP)


def refresh(context: bpy.types.Context, catalogue: clips.Catalogue, chosen: str) -> None:
    """Write the rows of the browser's folder (or search) and select the chosen clip's row."""
    global _rows_key, _syncing
    tree = tree_of(catalogue)
    view = browser(context)
    if not tree.has(view.folder):
        view.folder = tree.start()
    rows = tree.search(view.folder, view.search) if view.search.strip() else tree.rows(view.folder)
    view.shared, rows = clip_tree.trim(rows)
    view.rows.clear()
    index = -1
    for n, row in enumerate(rows):
        item = view.rows.add()
        item.kind, item.key, item.name, item.count = row.kind, row.key, row.label, row.count
        if row.key == chosen:
            index = n
    _syncing = True
    try:
        view.index = index
    finally:
        _syncing = False
    _rows_key = (id(catalogue), view.folder, view.search)


def _refresh_now() -> None:
    """Timer: write the rows a draw found stale."""
    from .clips_ops import catalogue_of  # clips_ops draws this module

    context = bpy.context
    try:
        catalogue = catalogue_of(state.get(context.scene))
    except (clips.ClipError, ValueError):
        catalogue = None
    if catalogue is not None:
        refresh(context, catalogue, state.get(context.scene).pose_clip)
        for window in getattr(context.window_manager, "windows", []):
            for area in window.screen.areas:
                area.tag_redraw()
    return None


def _search_changed(self, context: bpy.types.Context) -> None:
    _refresh_now()


def _index_changed(self, context: bpy.types.Context) -> None:
    if _syncing or not 0 <= self.index < len(self.rows):
        return
    row = self.rows[self.index]
    character = state.get(context.scene)
    if row.kind == clip_tree.CLIP and character.pose_clip != row.key:
        character.pose_clip = row.key
        character.pose_frame = 0


class StarBreakerClipRow(bpy.types.PropertyGroup):
    # `name` (the shown label) comes from PropertyGroup.
    kind: StringProperty()  # type: ignore[assignment]
    key: StringProperty()  # type: ignore[assignment]
    count: IntProperty()  # type: ignore[assignment]


class StarBreakerClipBrowser(bpy.types.PropertyGroup):
    rows: CollectionProperty(type=StarBreakerClipRow)  # type: ignore[assignment]
    index: IntProperty(default=-1, update=_index_changed)  # type: ignore[assignment]
    folder: StringProperty(name="Folder")  # type: ignore[assignment]
    shared: StringProperty()  # type: ignore[assignment]  # the name start the clip rows leave out
    search: StringProperty(  # type: ignore[assignment]
        name="Search", update=_search_changed, options={"SKIP_SAVE"},
        description="Find clips in and below the shown folder: every word must be in the clip's folder or name",
    )


class STARBREAKER_UL_character_clips(bpy.types.UIList):
    """The subfolders and clips of the shown folder"""

    bl_idname = "STARBREAKER_UL_character_clips"

    def draw_item(self, context, layout, data, item, icon, active_data, active_property, index=0, flt_flag=0):
        if item.kind == clip_tree.FOLDER:
            row = layout.row(align=True)
            op = row.operator(STARBREAKER_OT_character_clip_folder.bl_idname, text=item.name,
                              icon="FILE_FOLDER", emboss=False)
            op.folder = item.key
            count = row.row()
            count.alignment = "RIGHT"
            count.enabled = False
            count.label(text=f"{item.count}")
            return
        # The name gets the whole width; the box below the list shows the chosen clip's frames.
        layout.label(text=item.name, icon=KIND_ICONS[clip_tree.POSE if item.count <= 1 else clip_tree.ANIMATION])

    def draw_filter(self, context, layout):
        # The browser's own search field finds clips in subfolders too.
        pass


class STARBREAKER_OT_character_clip_folder(bpy.types.Operator):
    """Show this folder's subfolders and clips"""

    bl_idname = "starbreaker.character_clip_folder"
    bl_label = "Show Folder"
    bl_options = {"INTERNAL"}

    folder: StringProperty()  # type: ignore[assignment]

    def execute(self, context: bpy.types.Context) -> set[str]:
        view = browser(context)
        view.folder = self.folder
        view["search"] = ""  # no update: one refresh below
        _refresh_now()
        return {"FINISHED"}


def _fits(context: bpy.types.Context, width: float):
    """A test that a label of `width` pixels holds a text (Blender's widget font and size)."""
    import blf

    style = context.preferences.ui_styles[0].widget
    blf.size(0, style.points * context.preferences.system.ui_scale)
    return lambda text: blf.dimensions(0, text)[0] <= width


def _draw_trail(layout: bpy.types.UILayout, tree: clip_tree.ClipTree, folder: str) -> None:
    trail = tree.trail(folder)
    row = layout.row(align=True)
    up = row.row(align=True)
    up.enabled = len(trail) > 1
    up.operator(STARBREAKER_OT_character_clip_folder.bl_idname, text="", icon="FILE_PARENT").folder = tree.up(folder)
    for n, (path, label) in enumerate(trail):
        crumb = row.operator(STARBREAKER_OT_character_clip_folder.bl_idname, text=label,
                             icon="HOME" if n == 0 else "NONE", depress=n == len(trail) - 1)
        crumb.folder = path


def draw_chosen(layout: bpy.types.UILayout, context: bpy.types.Context, clip: clips.Clip | None) -> None:
    """The chosen clip: full name, kind and length, and the button that shows its folder."""
    box = layout.box()
    if clip is None:
        box.label(text="Choose a clip in the list", icon="INFO")
        return
    unit = 20 * context.preferences.system.ui_scale  # Blender's widget unit (U.widget_unit)
    region = context.region.width if context.region else 0
    fits = _fits(context, region - 4 * unit) if region else (lambda text: True)
    kind = clip_tree.kind_of(clip)
    name = box.column(align=True)
    for n, line in enumerate(clip_tree.wrap(clip.name, fits)):
        name.label(text=line, icon=KIND_ICONS[kind] if n == 0 else "BLANK1")
    info = box.row()
    facts = info.row()
    facts.enabled = False
    if kind == clip_tree.POSE:
        facts.label(text="Pose, 1 frame")
    else:
        facts.label(text=f"{clip.frames / clip.fps:.1f} s, {clip.frames} frames, {clip.fps:g} fps")
    info.operator(STARBREAKER_OT_character_clip_folder.bl_idname, text="",
                  icon="FILE_FOLDER").folder = clip_tree.folder_of(clip)


def draw_browser(layout: bpy.types.UILayout, context: bpy.types.Context, character, catalogue: clips.Catalogue) -> None:
    tree = tree_of(catalogue)
    view = browser(context)
    if _rows_key != (id(catalogue), view.folder, view.search) and not bpy.app.timers.is_registered(_refresh_now):
        bpy.app.timers.register(_refresh_now, first_interval=0.0)
    folder = view.folder if tree.has(view.folder) else tree.start()
    column = layout.column(align=True)
    _draw_trail(column, tree, folder)
    column.prop(view, "search", text="", icon="VIEWZOOM")
    if view.search.strip():
        found = column.row()
        found.enabled = False
        found.label(text=f"{len(view.rows)} found in {folder.rpartition('/')[2] or folder}")
    if view.shared:
        shared = column.row()
        shared.enabled = False
        shared.label(text=f"All start {view.shared}")
    column.template_list(STARBREAKER_UL_character_clips.bl_idname, "", view, "rows", view, "index", rows=LIST_ROWS)
    draw_chosen(layout, context, catalogue.clip(character.pose_clip))


CLASSES = (
    StarBreakerClipRow,
    StarBreakerClipBrowser,
    STARBREAKER_UL_character_clips,
    STARBREAKER_OT_character_clip_folder,
)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    setattr(bpy.types.WindowManager, WM_PROP, PointerProperty(type=StarBreakerClipBrowser))


def unregister() -> None:
    global _tree, _rows_key
    if bpy.app.timers.is_registered(_refresh_now):
        bpy.app.timers.unregister(_refresh_now)
    if hasattr(bpy.types.WindowManager, WM_PROP):
        delattr(bpy.types.WindowManager, WM_PROP)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
    _tree, _rows_key = None, ()
