"""Which node a scene child hangs on, and where it hangs when its parent part has no such node.

A port may attach to the part itself and not to a helper (DataCore: empty helper
name, ``useEntityAttachment``). ``scene.json`` then still gives the port name as
``parent_node_name``, and its transform is relative to the parent part.

A missile is the exception (``missile_without_offset``): its rack is not a place for it,
only a node or an offset is. Without both the game data do not say where it goes, so it
stays in the scene, hidden. ``scene.blend`` has the same rules (``part_tree.rs``).
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any


def find_node(nodes: dict[str, Any], name: str) -> Any | None:
    """The node called ``name``: the exact name, else the only one that differs in letter case.

    ``scene.json`` and the hull can write one name in two ways (``hardpoint_engine_S5``,
    ``hardpoint_engine_s5``). A part can also hold two nodes that differ only in case
    (``Rudder_Left``, ``rudder_left``): those need the exact name.
    """
    if name in nodes:
        return nodes[name]
    folded = name.casefold()
    matches = [node for key, node in nodes.items() if key.casefold() == folded]
    return matches[0] if len(matches) == 1 else None


def missile_without_offset(record: Any) -> bool:
    """Whether a scene child is a missile (DataCore ``AttachDef.Type``) whose port has no offset."""
    return record.raw.get("item_type") == "Missile" and not any((*record.offset_position, *record.offset_rotation))


@dataclass
class PlacedPart:
    """One placed entity: its nodes by source name, and the part it hangs on."""

    nodes: dict[str, Any]
    #: The object whose children are the part's own nodes. ``None`` for the ship itself:
    #: a child of the ship with an unknown node keeps the ship root as its parent.
    frame: Any | None
    parent: PlacedPart | None = None

    def fallback_parent(self, node_name: str) -> tuple[Any | None, bool]:
        """``(parent object, whether it is this part itself)`` for a child whose node is not here.

        The closest part further up that has the node wins: a wheel of a tread can name
        a node of the hull. Else the child hangs on this part.
        """
        part = self.parent
        while part is not None:
            node = find_node(part.nodes, node_name)
            if node is not None:
                return node, False
            part = part.parent
        return self.frame, self.frame is not None
