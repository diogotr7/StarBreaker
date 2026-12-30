"""Test helper: a small stand-in for Blender's node API.

``install()`` puts a fake ``bpy`` module in ``sys.modules`` (only when Blender
is not there) and returns it. Node trees, nodes, sockets, links and the group
interface have the attributes that the add-on reads from the materials of the
exporter. The socket lists of each node type are those of Blender 5.x.
``emission_gate(nodes, links)`` puts the gate of the exporter in a tree.
"""

from __future__ import annotations

import sys
import types
from pathlib import Path
from dataclasses import dataclass, field, replace
from typing import Any

F, V, C, S = "VALUE", "VECTOR", "RGBA", "SHADER"
#: Node type -> (inputs, outputs), each a list of (name, socket type).
_SPECS: dict[str, tuple[list[tuple[str, str]], list[tuple[str, str]]]] = {
    "ShaderNodeMath": ([("Value", F)] * 3, [("Value", F)]),
    "ShaderNodeVectorMath": ([("Vector", V)] * 3 + [("Scale", F)], [("Vector", V), ("Value", F)]),
    "ShaderNodeClamp": ([("Value", F), ("Min", F), ("Max", F)], [("Result", F)]),
    "ShaderNodeMix": ([("Factor", F), ("Factor", V), ("A", F), ("B", F), ("A", V), ("B", V)], [("Result", F), ("Result", V)]),
    "ShaderNodeMapRange": ([("Value", F), ("From Min", F), ("From Max", F), ("To Min", F), ("To Max", F)], [("Result", F)]),
    "ShaderNodeCombineXYZ": ([("X", F), ("Y", F), ("Z", F)], [("Vector", V)]),
    "ShaderNodeSeparateXYZ": ([("Vector", V)], [("X", F), ("Y", F), ("Z", F)]),
    "ShaderNodeSeparateColor": ([("Color", C)], [("Red", F), ("Green", F), ("Blue", F)]),
    "ShaderNodeTexImage": ([("Vector", V)], [("Color", C), ("Alpha", F)]),
    "ShaderNodeUVMap": ([], [("UV", V)]),
    "ShaderNodeTangent": ([], [("Tangent", V)]),
    "ShaderNodeNewGeometry": ([], [("Position", V), ("Normal", V), ("Tangent", V), ("True Normal", V), ("Incoming", V), ("Parametric", V), ("Backfacing", F)]),
    "ShaderNodeTexWhiteNoise": ([("Vector", V)], [("Value", F), ("Color", C)]),
    "ShaderNodeCameraData": ([], [("View Vector", V), ("View Z Depth", F), ("View Distance", F)]),
    "ShaderNodeVectorTransform": ([("Vector", V)], [("Vector", V)]),
    "ShaderNodeVertexColor": ([], [("Color", C), ("Alpha", F)]),
    "ShaderNodeNormalMap": ([("Strength", F), ("Color", C)], [("Normal", V)]),
    "ShaderNodeValue": ([], [("Value", F)]),
    "ShaderNodeRGB": ([], [("Color", C)]),
    "ShaderNodeAttribute": ([], [("Color", C), ("Vector", V), ("Fac", F), ("Alpha", F)]),
    "ShaderNodeBsdfPrincipled": (
        [("Base Color", C), ("Metallic", F), ("Roughness", F), ("IOR", F), ("Alpha", F), ("Normal", V),
         ("Specular IOR Level", F), ("Specular Tint", C), ("Emission Color", C), ("Emission Strength", F),
         ("Subsurface Weight", F), ("Subsurface Radius", V), ("Subsurface Scale", F),
         ("Sheen Weight", F), ("Sheen Roughness", F), ("Sheen Tint", C),
         ("Coat Weight", F), ("Coat Roughness", F), ("Coat IOR", F), ("Coat Normal", V)],
        [("BSDF", S)],
    ),
    "ShaderNodeTexCoord": ([], [("Generated", V), ("Normal", V), ("UV", V), ("Object", V), ("Camera", V), ("Window", V), ("Reflection", V)]),
    "ShaderNodeEmission": ([("Color", C), ("Strength", F)], [("Emission", S)]),
    "ShaderNodeBsdfDiffuse": ([("Color", C), ("Roughness", F), ("Normal", V)], [("BSDF", S)]),
    "ShaderNodeBsdfAnisotropic": (
        [("Color", C), ("Roughness", F), ("Anisotropy", F), ("Rotation", F), ("Normal", V), ("Tangent", V)], [("BSDF", S)],
    ),
    "ShaderNodeBsdfRefraction": ([("Color", C), ("Roughness", F), ("IOR", F), ("Normal", V)], [("BSDF", S)]),
    "ShaderNodeBsdfHair": ([("Color", C), ("Offset", F), ("RoughnessU", F), ("RoughnessV", F), ("Tangent", V)], [("BSDF", S)]),
    "ShaderNodeLightPath": ([], [("Is Camera Ray", F), ("Is Shadow Ray", F), ("Is Transmission Ray", F), ("Is Glossy Ray", F), ("Ray Length", F),
                                 ("Ray Depth", F), ("Diffuse Depth", F), ("Glossy Depth", F)]),
    "ShaderNodeRaycast": ([("Position", V), ("Direction", V), ("Length", F)],
                          [("Is Hit", F), ("Self Hit", F), ("Hit Distance", F), ("Hit Position", V), ("Hit Normal", V)]),
    "ShaderNodeMixShader": ([("Fac", F), ("Shader", S), ("Shader", S)], [("Shader", S)]),
    "ShaderNodeBsdfTransparent": ([("Color", C)], [("BSDF", S)]),
    "ShaderNodeAddShader": ([("Shader", S), ("Shader", S)], [("Shader", S)]),
    "ShaderNodeOutputMaterial": ([("Surface", S), ("Volume", S), ("Displacement", V)], []),
    "ShaderNodeOutputLight": ([("Surface", S)], []),
    "ShaderNodeGroup": ([], []),
    "NodeGroupInput": ([], []),
    "NodeGroupOutput": ([], []),
}
_SOCKET_TYPES = {"NodeSocketFloat": F, "NodeSocketVector": V, "NodeSocketColor": C, "NodeSocketShader": S}
_DEFAULTS: dict[str, Any] = {F: 0.0, V: (0.0, 0.0, 0.0), C: (0.0, 0.0, 0.0, 1.0), S: None}


class Socket:
    def __init__(self, node: "Node", name: str, socket_type: str, is_output: bool) -> None:
        self.node, self.name, self.type, self.is_output = node, name, socket_type, is_output
        self.default_value = _DEFAULTS[socket_type]
        self.links: list[Link] = []
        self.enabled, self.hide = True, False

    @property
    def default_value(self) -> Any:
        return self._default_value

    @default_value.setter
    def default_value(self, value: Any) -> None:
        """As Blender: a colour takes 4 numbers and a vector takes 3."""
        wanted = {V: 3, C: 4}.get(self.type)
        if wanted is not None and len(value) != wanted:
            raise ValueError(f"{self.node.bl_idname} {self.name}: sequences of dimension 0 should contain {wanted} items, not {len(value)}")
        self._default_value = value

    @property
    def is_linked(self) -> bool:
        return bool(self.links)

    def driver_add(self, data_path: str) -> "FCurve":
        """As ``bpy_struct.driver_add``: the F-curve goes into the drivers of the tree."""
        tree = self.node.tree
        if tree.animation_data is None:
            tree.animation_data = AnimData()
        fcurve = FCurve(self, data_path)
        tree.animation_data.drivers.append(fcurve)
        return fcurve


@dataclass
class DriverTarget:
    id_type: str = "OBJECT"
    id: Any = None
    data_path: str = ""
    context_property: str = "ACTIVE_SCENE"


@dataclass
class DriverVariable:
    name: str = "var"
    type: str = "SINGLE_PROP"
    targets: list = field(default_factory=lambda: [DriverTarget()])


class DriverVariables(list):
    def new(self) -> DriverVariable:
        self.append(DriverVariable())
        return self[-1]


@dataclass
class Driver:
    type: str = "SCRIPTED"
    expression: str = ""
    variables: DriverVariables = field(default_factory=DriverVariables)


class FCurve:
    def __init__(self, socket: Socket, data_path: str) -> None:
        self.socket, self.data_path, self.driver = socket, data_path, Driver()


class AnimData:
    def __init__(self) -> None:
        self.drivers: list[FCurve] = []


class Sockets(list):
    def __getitem__(self, key: Any) -> Any:
        if isinstance(key, str):
            return next(socket for socket in self if socket.name == key)
        return super().__getitem__(key)

    def get(self, name: str) -> Any:
        return next((socket for socket in self if socket.name == name), None)


@dataclass
class Link:
    from_socket: Socket
    to_socket: Socket

    @property
    def from_node(self) -> "Node":
        return self.from_socket.node

    @property
    def to_node(self) -> "Node":
        return self.to_socket.node


class _Location(tuple):
    """A node location: a pair with the ``x`` and ``y`` of Blender's vector."""

    x = property(lambda self: self[0])
    y = property(lambda self: self[1])


class Node:
    def __init__(self, tree: "Tree", bl_idname: str, name: str) -> None:
        self.tree, self.bl_idname, self.name = tree, bl_idname, name
        self.label, self.location, self.width = "", _Location((0.0, 0.0)), 140.0
        self.image = None
        if bl_idname == "ShaderNodeClamp":
            self.clamp_type = "MINMAX"  # Blender's default
        self._node_tree: Tree | None = None
        inputs, outputs = _SPECS[bl_idname]
        self.inputs = Sockets(Socket(self, n, t, False) for n, t in inputs)
        # The defaults of Blender 5.3, which are not those of 5.1 (``node_utils.new_node``).
        if bl_idname == "ShaderNodeMix":
            self.inputs[0].default_value = 1.0
        if bl_idname == "ShaderNodeBsdfPrincipled":
            self.inputs["Subsurface Scale"].default_value = 0.005
            self.subsurface_method = "RANDOM_WALK"
            methods = dict.fromkeys(("BURLEY", "RANDOM_WALK", "RANDOM_WALK_LEGACY", "RANDOM_WALK_SKIN"))
            self.bl_rna = types.SimpleNamespace(properties={"subsurface_method": types.SimpleNamespace(enum_items=methods)})
        self.outputs = Sockets(Socket(self, n, t, True) for n, t in outputs)
        if bl_idname == "NodeGroupInput":
            self.outputs = Sockets(Socket(self, i.name, _SOCKET_TYPES[i.socket_type], True) for i in tree.interface.items("INPUT"))
        if bl_idname == "NodeGroupOutput":
            self.inputs = Sockets(Socket(self, i.name, _SOCKET_TYPES[i.socket_type], False) for i in tree.interface.items("OUTPUT"))

    @property
    def node_tree(self) -> Any:
        return self._node_tree

    @node_tree.setter
    def node_tree(self, tree: "Tree") -> None:
        self._node_tree = tree
        tree.users += 1
        self.inputs = Sockets()
        for item in tree.interface.items("INPUT"):
            socket = Socket(self, item.name, _SOCKET_TYPES[item.socket_type], False)
            if item.default_value is not None:
                socket.default_value = item.default_value
            self.inputs.append(socket)
        self.outputs = Sockets(Socket(self, i.name, _SOCKET_TYPES[i.socket_type], True) for i in tree.interface.items("OUTPUT"))


class Nodes(list):
    def __init__(self, tree: "Tree") -> None:
        super().__init__()
        self.tree = tree

    def new(self, bl_idname: str) -> Node:
        self.tree.created += 1
        node = Node(self.tree, bl_idname, f"{bl_idname}.{self.tree.created:03d}")
        self.append(node)
        return node

    def get(self, name: str) -> Node | None:
        """As ``bpy_prop_collection.get``: the node of that name."""
        return next((node for node in self if node.name == name), None)

    def remove(self, node: Node) -> None:
        """As ``Nodes.remove``: the links of the node go too."""
        super().remove(node)
        for link in [link for link in self.tree.links if node in (link.from_node, link.to_node)]:
            self.tree.links.remove(link)

    def clear(self) -> None:
        del self[:]
        del self.tree.links[:]

    # As ``bpy_prop_collection``: one call for a property of all nodes.
    def foreach_get(self, name: str, values: list) -> None:
        assert name == "location" and len(values) == 2 * len(self)
        for index, node in enumerate(self):
            values[2 * index], values[2 * index + 1] = node.location

    def foreach_set(self, name: str, values: list) -> None:
        assert name == "location" and len(values) == 2 * len(self)
        self.tree.location_writes = getattr(self.tree, "location_writes", 0) + 1
        for index, node in enumerate(self):
            node.location = (values[2 * index], values[2 * index + 1])

    @property
    def id_data(self) -> "Tree":
        return self.tree


class Links(list):
    def remove(self, link: Link) -> None:
        """As ``NodeLinks.remove``: the link also leaves the sockets."""
        super().remove(link)
        if link in link.from_socket.links:
            link.from_socket.links.remove(link)
        if link in link.to_socket.links:
            link.to_socket.links.remove(link)

    def new(self, from_socket: Socket, to_socket: Socket) -> Link:
        assert from_socket.is_output and not to_socket.is_output, "a link goes from an output to an input"
        for old in list(to_socket.links):
            self.remove(old)
        link = Link(from_socket, to_socket)
        to_socket.links = [link]
        from_socket.links.append(link)
        self.append(link)
        return link


@dataclass
class InterfaceItem:
    name: str
    in_out: str
    socket_type: str
    item_type: str = "SOCKET"
    default_value: Any = None


class Interface:
    #: Calls of ``new_socket`` in all trees. In Blender each one updates the users of the
    #: group in the whole file: a test can count them.
    new_socket_calls = 0

    def __init__(self, tree: "Tree | None" = None) -> None:
        self.items_tree: list[InterfaceItem] = []
        self.tree = tree

    def new_socket(self, name: str, in_out: str, socket_type: str) -> InterfaceItem:
        Interface.new_socket_calls += 1
        item = InterfaceItem(name, in_out, socket_type)
        self.items_tree.append(item)
        # As in Blender, a Group Output (Input) node already in the tree gets the new socket.
        kind = "NodeGroupOutput" if in_out == "OUTPUT" else "NodeGroupInput"
        for node in self.tree.nodes if self.tree is not None else ():
            if node.bl_idname == kind:
                sockets = node.inputs if in_out == "OUTPUT" else node.outputs
                sockets.append(Socket(node, name, _SOCKET_TYPES[socket_type], in_out != "OUTPUT"))
        return item

    def items(self, in_out: str) -> list[InterfaceItem]:
        return [item for item in self.items_tree if item.in_out == in_out]

    def clear(self) -> None:
        del self.items_tree[:]


class Tree(dict):
    """A node tree. The dict part is the custom properties."""

    def __init__(self, name: str) -> None:
        super().__init__()
        self.name, self.users, self.created = name, 0, 0
        self.animation_data: AnimData | None = None
        self.interface = Interface(self)
        self.links = Links()
        self.nodes = Nodes(self)

    __hash__ = object.__hash__
    __eq__ = object.__eq__

    def __setattr__(self, key: str, value: Any) -> None:
        """A new name of a tree in ``bpy.data.node_groups`` is also its key there."""
        groups = self.__dict__.get("groups")
        if key == "name" and groups is not None and groups.trees.get(self.name) is self:
            groups.rename(self, value)
        else:
            super().__setattr__(key, value)

    def copy(self) -> "Tree":
        """As ``ID.copy``: a new tree with the interface, the nodes (unlinked here) and the custom properties."""
        groups: NodeGroups = self.groups
        name = next(f"{self.name}.{n:03d}" for n in range(1, 1000) if f"{self.name}.{n:03d}" not in groups.trees)
        tree = groups.new(name, "ShaderNodeTree")
        tree.update(self)
        tree.interface.items_tree = [replace(item) for item in self.interface.items_tree]
        for node in self.nodes:
            tree.nodes.new(node.bl_idname)
        return tree


class NodeGroups:
    def __init__(self) -> None:
        self.trees: dict[str, Tree] = {}

    def get(self, name: str) -> Tree | None:
        return self.trees.get(name)

    def new(self, name: str, _tree_type: str) -> Tree:
        assert name not in self.trees
        self.trees[name] = Tree(name)
        self.trees[name].groups = self
        return self.trees[name]

    def remove(self, tree: Tree) -> None:
        del self.trees[tree.name]

    def rename(self, tree: Tree, name: str) -> None:
        assert name not in self.trees
        del self.trees[tree.name]
        tree.__dict__["name"] = name
        self.trees[name] = tree

    def __iter__(self) -> Any:
        return iter(list(self.trees.values()))

    def __len__(self) -> int:
        return len(self.trees)


class Material(dict):
    __hash__, __eq__ = object.__hash__, object.__eq__  # by identity, as a Blender ID

    def __init__(self, name: str) -> None:
        super().__init__()
        self.name, self.use_nodes, self.node_tree = name, True, Tree(name)
        # What `_configure_material` sets. The values are those of a new Blender material.
        self.blend_method, self.shadow_method, self.surface_render_method = "OPAQUE", "OPAQUE", "DITHERED"
        self.use_backface_culling = True
        self.use_backface_culling_shadow = False
        self.use_transparent_shadow = True


def emission_gate(nodes: Any, links: Any) -> Any:
    """The output that a gated glow is multiplied by. The add-on knows the gate by its label."""
    gate = nodes.new("ShaderNodeMath")
    gate.label = "Emission Gate"
    return gate.outputs[0]


#: The scene that ``bpy.context.scene`` gives.
SCENE = types.SimpleNamespace(name="Scene")


def install(test: Any = None) -> Any:
    """The ``bpy`` of the stub suite (made here when no other test made one), with the
    package stubs that let a test import one importer module and not the whole add-on.

    With ``test``: ``bpy.data.node_groups`` is a fresh ``NodeGroups`` for that test, and
    ``bpy.data.materials`` is an empty list when no other test made one."""
    root = Path(__file__).resolve().parents[1] / "starbreaker_addon"
    for name, path in (
        ("starbreaker_addon", root),
        ("starbreaker_addon.runtime", root / "runtime"),
        ("starbreaker_addon.runtime.importer", root / "runtime" / "importer"),
    ):
        if name not in sys.modules:
            sys.modules[name] = types.ModuleType(name)
            sys.modules[name].__path__ = [str(path)]
    if "mathutils" not in sys.modules:
        mathutils = types.ModuleType("mathutils")
        mathutils.Matrix = type("Matrix", (tuple,), {"__new__": lambda cls, rows: tuple.__new__(cls, rows), "inverted": lambda self: self})
        mathutils.Quaternion = type("Quaternion", (tuple,), {"__new__": lambda cls, values: tuple.__new__(cls, values)})
        sys.modules["mathutils"] = mathutils
    bpy = sys.modules.get("bpy")
    if bpy is None:
        bpy = types.ModuleType("bpy")
        bpy.types = types.SimpleNamespace(Material=object, Object=object, Node=object, Nodes=object, NodeLinks=object)
        sys.modules["bpy"] = bpy
    if not hasattr(bpy, "data"):
        bpy.data = types.SimpleNamespace()
    if not hasattr(bpy, "context"):
        bpy.context = types.SimpleNamespace(scene=SCENE)
    if test is not None:
        missing = object()
        before = getattr(bpy.data, "node_groups", missing)
        bpy.data.node_groups = NodeGroups()
        test.addCleanup(lambda: delattr(bpy.data, "node_groups") if before is missing else setattr(bpy.data, "node_groups", before))
        if getattr(bpy.data, "materials", None) is None:
            bpy.data.materials = []
            test.addCleanup(setattr, bpy.data, "materials", None)
    return bpy
