bl_info = {
    "name": "StarBreaker Decomposed Import",
    "author": "GitHub Copilot",
    "version": (0, 2, 2),
    "blender": (5, 1, 0),
    "location": "View3D > Sidebar > StarBreaker",
    "description": "Paints, lighting modes, light states, animations and characters of StarBreaker exports",
    "category": "Import-Export",
}

# Installer-facing semantic version string.
VERSION = "0.2.2+addon.6"

try:
    from . import character, ui
    from .runtime import viewport_pixel

    def register() -> None:
        viewport_pixel.register()
        ui.register()
        character.register()

    def unregister() -> None:
        character.unregister()
        ui.unregister()
        viewport_pixel.unregister()

except ModuleNotFoundError as exc:
    if exc.name != "bpy":
        raise

    def register() -> None:
        raise RuntimeError("The StarBreaker Blender add-on can only be registered inside Blender")

    def unregister() -> None:
        return None


__all__ = ["bl_info", "VERSION", "register", "unregister"]
