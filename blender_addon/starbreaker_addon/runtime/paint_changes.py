"""The changes of a paint swap, so that a swap that fails can put everything back (``paint_table.py``)."""

from __future__ import annotations

from typing import Any


class Changes:
    """Sets values and remembers the old ones. ``shared_meshes``: another package shows them too."""

    def __init__(self, shared_meshes: frozenset[Any] = frozenset()) -> None:
        self._undo: list[Any] = []
        self._shared_meshes = shared_meshes

    def on_undo(self, undo: Any) -> None:
        self._undo.append(undo)

    def set_attribute(self, owner: Any, name: str, value: Any) -> bool:
        old = getattr(owner, name)
        if old == value:
            return False
        # A mesh with fewer slots makes Blender forget the slots of the object after them.
        own = [(i, slot.material) for i, slot in enumerate(owner.material_slots) if slot.link == "OBJECT"] if name == "data" else ()

        def undo() -> None:
            setattr(owner, name, old)
            for index, material in own:
                owner.material_slots[index].link = "OBJECT"
                owner.material_slots[index].material = material

        self._undo.append(undo)
        setattr(owner, name, value)
        return True

    def set_slot(self, obj: Any, index: int, material: Any) -> bool:
        if obj.material_slots[index].material == material:
            return False
        slot = obj.material_slots[index]
        if slot.link == "DATA" and obj.data in self._shared_meshes:
            self._undo.append(lambda: setattr(obj.material_slots[index], "link", "DATA"))
            slot.link = "OBJECT"  # the slot of the mesh would change the other package
        self.remember_slot(obj, index)
        slot.material = material
        return True

    def set_mesh_slot(self, obj: Any, index: int, material: Any, sheet: Any) -> bool:
        """Set a slot that belongs to the mesh. ``sheet``: the object draws this copy in its place, and the mesh keeps
        ``material`` (a raised sheet of the exporter); ``None`` for no copy."""
        slot = obj.material_slots[index]
        shown = slot.material
        if obj.data in self._shared_meshes:
            self.set_slot(obj, index, sheet or material)
        else:
            if slot.link == "OBJECT":
                self._undo.append(lambda: self._link_to_object(obj, index, shown))
                slot.material = None
                slot.link = "DATA"
            self.set_slot(obj, index, material)
            if sheet is not None:
                self._undo.append(lambda: self._link_to_mesh(obj, index))
                self._link_to_object(obj, index, sheet)
        return obj.material_slots[index].material != shown

    @staticmethod
    def _link_to_object(obj: Any, index: int, material: Any) -> None:
        obj.material_slots[index].link = "OBJECT"
        obj.material_slots[index].material = material

    @staticmethod
    def _link_to_mesh(obj: Any, index: int) -> None:
        obj.material_slots[index].material = None
        obj.material_slots[index].link = "DATA"

    def remember_slot(self, obj: Any, index: int) -> None:
        """Something else sets the slot. By index: a new slot moves the others in memory."""
        old = obj.material_slots[index].material
        self._undo.append(lambda: setattr(obj.material_slots[index], "material", old))

    def set_property(self, owner: Any, name: str, value: Any) -> None:
        """``None`` removes the property."""
        if self._value(owner, name) == value:
            return
        self.remember_property(owner, name)
        self._write(owner, name, value)

    def remember_property(self, owner: Any, name: str) -> None:
        """Something else sets the property."""
        old = self._value(owner, name)
        self._undo.append(lambda: self._write(owner, name, old))

    @staticmethod
    def _value(owner: Any, name: str) -> Any:
        value = owner.get(name)
        return list(value) if hasattr(value, "__len__") and not isinstance(value, str) else value

    @staticmethod
    def _write(owner: Any, name: str, value: Any) -> None:
        if value is None:
            owner.pop(name, None)
        else:
            owner[name] = value

    def put_back(self) -> None:
        for undo in reversed(self._undo):
            undo()
