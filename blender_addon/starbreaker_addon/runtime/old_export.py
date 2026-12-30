"""A package of an old export: the add-on leaves its materials alone (WOR-3922). It exports a character
or a ship again by itself (``character/export_again.py``, WOR-4574, WOR-4575) and warns for each other package.

The exporter writes the version of its materials on the package root: ``material_version`` in
``starbreaker_ready`` (``material_handoff.py``). A package is old when it has no such number, or a
lower one than ``MATERIAL_WRITER_VERSION``. The number does not say that each step is finished: a
step that is open in a new file is a fault of the exporter (``fault_message``).

``ui.py`` shows the messages and turns the paint buttons off, ``character/`` the item buttons.
No bpy at import.
"""

from __future__ import annotations

from typing import Any, Iterable

from .constants import PROP_PACKAGE_NAME, PROP_PACKAGE_ROOT
from .material_handoff import MATERIAL_WRITER_VERSION, material_version, open_exporter_steps


def is_old_export(package_root: Any) -> bool:
    version = material_version(package_root)
    return version is None or version < MATERIAL_WRITER_VERSION


def package_name(package_root: Any) -> str:
    return str(package_root.get(PROP_PACKAGE_NAME) or package_root.name)


def old_export_message(package_root: Any) -> str:
    return f"This file is from an old export. Export {package_name(package_root)} again to fix the materials."


def fault_message(package_root: Any) -> str | None:
    """The text for a new export with a step that the exporter did not finish, else ``None``."""
    steps = open_exporter_steps(package_root)
    if not steps:
        return None
    return (f"The exporter did not finish the materials of {package_name(package_root)} ({', '.join(steps)}). "
            "This is a fault of the exporter: please report it.")


def messages(package_roots: Iterable[Any]) -> list[str]:
    """One line for each package that is old or not finished, each text once."""
    lines = (old_export_message(root) if is_old_export(root) else fault_message(root) for root in package_roots)
    return list(dict.fromkeys(line for line in lines if line))


def refusal(package_root: Any) -> str | None:
    """Why a paint or item button is off for this package, or ``None``."""
    return old_export_message(package_root) if package_root is not None and is_old_export(package_root) else None


def materials_of_old_exports(objects: Iterable[Any]) -> set[Any]:
    """The materials in the slots of the old packages among ``objects``."""
    return {
        slot.material
        for root in objects if root.get(PROP_PACKAGE_ROOT) and is_old_export(root)
        for obj in root.children_recursive for slot in obj.material_slots if slot.material is not None
    }
