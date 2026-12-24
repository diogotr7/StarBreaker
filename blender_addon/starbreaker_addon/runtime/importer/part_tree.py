"""Where a scene child hangs when its parent part has no node of the authored name.

A port may attach to the part itself and not to a helper (DataCore: empty helper
name, ``useEntityAttachment``). ``scene.json`` then still gives the port name as
``parent_node_name``, and its transform is relative to the parent part.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any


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
            node = part.nodes.get(node_name)
            if node is not None:
                return node, False
            part = part.parent
        return self.frame, self.frame is not None
