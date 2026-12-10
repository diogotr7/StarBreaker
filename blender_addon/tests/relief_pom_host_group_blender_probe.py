"""Headless Blender probe for ``test_relief_pom_host_material_blender.py`` (WOR-1388 review).

A graph group copy that reads the decal layers (``... (decal layers)``) must follow its source
when ``graph_emit`` rebuilds the source in place (same name, new variant key or emitter
version). The probe makes an outer group that holds a nested group; both read ``UVMap`` and
carry a variant stamp. It takes the decal-layer copy of the outer group, then rebuilds each
source in turn (new node value, new stamp) and takes the copy again. It writes, to the JSON file
named after ``--``, the value each copy holds after each step and whether the material that
uses the copy still points at the current one. All values are synthetic.
"""

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.importer.graph_emit import (  # noqa: E402
    EMITTER_VERSION,
    PROP_EMITTER_VERSION,
    PROP_VARIANT_KEY,
)
from starbreaker_addon.runtime.importer.relief_pom_host_material import (  # noqa: E402
    DECAL_LAYER_GROUP_SUFFIX,
    _decal_layer_group,
)

result_path = Path(sys.argv[sys.argv.index("--") + 1])


def stamped_group(name, value, nested=None):
    tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
    tree.interface.new_socket(name="Out", in_out="OUTPUT", socket_type="NodeSocketFloat")
    uv = tree.nodes.new("ShaderNodeUVMap")
    uv.uv_map = "UVMap"
    marker = tree.nodes.new("ShaderNodeValue")
    marker.name = "marker"
    marker.outputs[0].default_value = value
    if nested is not None:
        group = tree.nodes.new("ShaderNodeGroup")
        group.name = "nested"
        group.node_tree = nested
    stamp(tree, "v1", EMITTER_VERSION)
    return tree


def stamp(tree, key, version):
    tree[PROP_VARIANT_KEY] = key
    tree[PROP_EMITTER_VERSION] = version


def rebuild(tree, value, key, version):
    """What ``graph_emit.ensure_graph_groups`` does to an old group: same name, new content."""
    tree.nodes["marker"].outputs[0].default_value = value
    stamp(tree, key, version)


inner = stamped_group("SB Inner", 1.0)
outer = stamped_group("SB Outer", 10.0, nested=inner)
material = bpy.data.materials.new("user")
material.use_nodes = True
user = material.node_tree.nodes.new("ShaderNodeGroup")
user.node_tree = _decal_layer_group(outer)


def state():
    copy = bpy.data.node_groups[outer.name + DECAL_LAYER_GROUP_SUFFIX]
    nested = copy.nodes["nested"].node_tree
    return {
        "outer": copy.nodes["marker"].outputs[0].default_value,
        "inner": nested.nodes["marker"].outputs[0].default_value,
        "inner_is_copy": nested.name == inner.name + DECAL_LAYER_GROUP_SUFFIX,
        "uv_map": copy.nodes["UV Map"].uv_map,
        "material_follows": user.node_tree == copy,
        "copies": sorted(g.name for g in bpy.data.node_groups if DECAL_LAYER_GROUP_SUFFIX in g.name),
    }


report = {"first": state()}
_decal_layer_group(outer)
report["unchanged"] = state()
rebuild(outer, 20.0, "v1", EMITTER_VERSION + 1)  # an add-on update bumps the emitter
_decal_layer_group(outer)
report["outer_rebuilt"] = state()
rebuild(inner, 2.0, "v2", EMITTER_VERSION + 1)  # only the nested source is rebuilt
_decal_layer_group(outer)
report["inner_rebuilt"] = state()
result_path.write_text(json.dumps(report, indent=1), encoding="utf-8")
