"""What the user sees of an old export (WOR-3922): one message on open and import, and a box that stays.

``announce`` gives the lines of ``runtime/old_export.py`` to ``show_lines``: one pop-up, or a print when
Blender has no window. ``ui.py`` also uses ``show_lines`` for a package that it could not finish.
``draw_old_exports`` is the box in the StarBreaker panel: one text for each old package of the file, also
when another package is selected. ``blend_import_post`` covers File > Append and the Character Builder;
``ui.py`` calls ``announce_loaded`` when a file opens.
"""

from __future__ import annotations

from textwrap import wrap

import bpy
from bpy.app.handlers import persistent

from .runtime.constants import PROP_PACKAGE_ROOT
from .runtime.old_export import is_old_export, messages, old_export_message

TITLE = "StarBreaker"
#: Wide enough for one sentence in the pop-up.
_POPUP_CHARACTERS = 90
#: ``(object count, names of the old package roots)``. The panel draws often, and a big ship has many
#: objects. ``forget`` empties it: a new file can have the same count.
_old_roots: tuple[int, list[str]] | None = None


def _package_roots(objects) -> list[bpy.types.Object]:
    return [obj for obj in objects if obj.get(PROP_PACKAGE_ROOT)]


def forget() -> None:
    global _old_roots
    _old_roots = None


def show_lines(lines: list[str]) -> None:
    """One pop-up with these lines, or a print when Blender has no window."""
    windows = bpy.context.window_manager.windows
    if bpy.app.background or not windows:
        for line in lines:
            print(f"{TITLE}: {line}")
        return

    def draw(popup, _context) -> None:
        for line in lines:
            for text in wrap(line, _POPUP_CHARACTERS):
                popup.layout.label(text=text)

    with bpy.context.temp_override(window=windows[0]):
        bpy.context.window_manager.popup_menu(draw, title=TITLE, icon="ERROR")


def announce(package_roots) -> list[str]:
    """Show one message for these packages. Returns its lines, also none."""
    lines = messages(package_roots)
    if lines:
        show_lines(lines)
    return lines


def _announce_later(find_roots) -> None:
    """A pop-up needs the end of the operator that loads. Timers do not run in background mode."""
    forget()

    def say() -> None:  # a timer must return None or a number
        announce(find_roots())

    if bpy.app.background:
        say()
    else:
        bpy.app.timers.register(say, first_interval=0.1)


def announce_loaded() -> None:
    """The message of the file that just opened."""
    _announce_later(lambda: _package_roots(bpy.data.objects))


@persistent
def _import_post(import_context) -> None:
    names = [item.id.name for item in import_context.import_items if item.id_type == "OBJECT" and item.id is not None]
    _announce_later(lambda: _package_roots(filter(None, map(bpy.data.objects.get, names))))


def draw_message(layout, context, message: str) -> None:
    """``message`` in a red box, in lines that fit the region."""
    box = layout.box()
    box.alert = True
    # The icon, the borders and the tabs take 80 pixels, a character takes 7.
    characters = int((context.region.width / context.preferences.system.ui_scale - 80) / 7)
    for index, text in enumerate(wrap(message, max(characters, 1))):
        box.label(text=text, icon="ERROR" if index == 0 else "BLANK1")


def draw_old_exports(layout, context) -> None:
    global _old_roots
    count = len(bpy.data.objects)
    if _old_roots is None or _old_roots[0] != count:
        _old_roots = (count, [root.name for root in _package_roots(bpy.data.objects) if is_old_export(root)])
    roots = filter(None, map(bpy.data.objects.get, _old_roots[1]))
    for message in dict.fromkeys(old_export_message(root) for root in roots):
        draw_message(layout, context, message)


def register() -> None:
    unregister()
    bpy.app.handlers.blend_import_post.append(_import_post)


def unregister() -> None:
    handlers = bpy.app.handlers.blend_import_post
    for handler in [h for h in handlers if getattr(h, "__module__", "") == __name__]:
        handlers.remove(handler)
