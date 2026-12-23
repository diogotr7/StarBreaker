"""The shared missing-data group ``SB_MissingData``.

A material whose shader needs data that the game really does not have (a
texture or layer file that is not in the game data, a layer that the material
does not have) has the sidecar field ``missing_data`` from the exporter
(``crates/starbreaker-3d/src/shader_graph/missing_data.rs``) in place of a
graph. Such a material gets one shared, named group with fixed, visibly
synthetic values, never a hand-made family shader and never game values. The
causes are registered in ``docs/retirement/missing-data-register.md``.

Only a family in ``EXCLUDED_FAMILIES`` keeps a hand-made shader (the principled
builder). Any other family whose translation fails for another reason (for
example a later game patch, or a family the game adds) gets this group too,
with the cause ``refused``.

The translation report counts these materials apart (``missing_data``).
"""

from __future__ import annotations

from typing import Any

import bpy

from ...manifest import SubmaterialRecord
from ..shader_graph_plan import SIDECAR_FIELD

MISSING_DATA_FIELD = "missing_data"
# In a `shader_graph` record: the graph is right only for an object that no UI draws into (WOR-2761).
# An object with a UI binding keeps the graph and has this missing data beside it (WOR-3226).
UI_MISSING_DATA_FIELD = "ui_image_missing_data"
MISSING_DATA_GROUP = "SB_MissingData"
MISSING_DATA_SIGNATURE = "missing_data_v2"
# The cause of a material outside EXCLUDED_FAMILIES whose translation failed.
MISSING_DATA_REFUSED = "refused"
# The families the owner excluded from the retirement (WOR-1042 plan, revisions 6-7):
# sky, water, beams, particles, clouds, Ping and the debug/tool shaders; and the
# planet families, whose shaders read planet data an export does not have (WOR-1308).
# They keep the principled builder; "" is a material with no family name.
EXCLUDED_FAMILIES: frozenset[str] = frozenset({
    "Sky", "SkyHDR", "Starfield", "CubemapBackdrop.General",
    "Water", "WaterDecal", "WaterVolume", "Waterfall", "RaindropOccluder",
    "PlanetTerrain", "PlanetTerrainV5", "PlanetOcean", "FrozenOcean",
    "GeometryBeam", "LightBeam.LightBeam", "TemplBeamProc", "Laser_projectile",
    "Particles", "Particleimposter", "VFX_Transparent", "SpaceDust",
    "Common.Cloud", "DistanceClouds", "DistanceNebula", "VolumeObject",
    "Ping", "PingCIG", "MeshDataDebug", "SdfDebugDraw", "ReferenceImage", "UpscaleHalfRes", "",
})
_EXCLUDED_CASEFOLD = frozenset(family.casefold() for family in EXCLUDED_FAMILIES)


def is_excluded_family(family: str) -> bool:
    """The engine names shaders without case; a family with no binding table keeps
    the case of its .mtl in the sidecar (``Particleimposter``)."""
    return family.casefold() in _EXCLUDED_CASEFOLD

def hidden_when_untranslated(submaterial: SubmaterialRecord, translated: bool) -> bool:
    """An inactive material (the exporter's ``activation_state``) that does not translate is
    NoDraw, not missing data (WOR-1395). Only a decal reaches a build inactive
    (``templates.py``): its base colour has no file and comes at run time (a render
    target, the palette's decal texture). Without that source the decal draws nothing."""
    return not translated and submaterial.activation_state != "active"


def has_missing_data(submaterial: SubmaterialRecord) -> bool:
    return MISSING_DATA_FIELD in submaterial.raw


def submaterial_for_ui_object(submaterial: SubmaterialRecord) -> SubmaterialRecord:
    """The record of ``submaterial`` for an object with a UI binding (``UI_MISSING_DATA_FIELD``).

    The screen of such an object needs a glow the game sets at run time. The record keeps its
    graph, so the screen draws as dark glass, and has ``missing_data`` too, so the translation
    report still counts it (WOR-3226). It has its own material identity, so an object with a UI
    and an object without one never share a material."""
    graph = submaterial.raw.get(SIDECAR_FIELD)
    missing = graph.get(UI_MISSING_DATA_FIELD) if isinstance(graph, dict) else None
    if not isinstance(missing, dict):
        return submaterial
    return SubmaterialRecord.from_value({**submaterial.raw, MISSING_DATA_FIELD: missing})


# The values of the group: visibly synthetic on purpose, not game data.
MISSING_DATA_COLOR = (1.0, 0.0, 1.0, 1.0)  # magenta: marks the material as missing data
MISSING_DATA_STRENGTH = 1.0  # unlit, so the colour shows under any light


class MissingDataMixin:
    """Route materials with missing data to ``SB_MissingData``."""

    def _missing_data_cause(self, submaterial: SubmaterialRecord, translated: bool) -> str | None:
        """The cause if the material gets the shared group, else ``None``."""
        if translated or hidden_when_untranslated(submaterial, translated):
            return None
        record = submaterial.raw.get(MISSING_DATA_FIELD)
        if isinstance(record, dict) and isinstance(record.get("cause"), str):
            cause = record["cause"]
        elif not is_excluded_family(submaterial.shader_family):
            cause = MISSING_DATA_REFUSED
        else:
            return None
        return cause

    def _build_missing_data_material(self, material: bpy.types.Material, submaterial: SubmaterialRecord, cause: str) -> None:
        nodes, links = material.node_tree.nodes, material.node_tree.links
        nodes.clear()
        group = nodes.new("ShaderNodeGroup")
        group.node_tree = _ensure_missing_data_group()
        group.label = f"{MISSING_DATA_GROUP} ({cause})"
        output = nodes.new("ShaderNodeOutputMaterial")
        output.location = (250, 0)
        links.new(group.outputs[0], output.inputs[0])
        self._configure_material(material, blend_method="OPAQUE", shadow_method="OPAQUE")
        entry = self._translated_state()["report"].setdefault(material.name, {
            "material": material.name,
            "submaterial": submaterial.submaterial_name,
            "family": submaterial.shader_family,
        })
        record_missing_data(entry, cause)


def record_missing_data(entry: dict[str, Any], cause: str) -> None:
    """Mark a report entry as missing data. A refused translation keeps why it was
    refused as ``detail`` (WOR-1915: the cause alone does not say which file is wrong)."""
    if cause == MISSING_DATA_REFUSED and entry.get("reason") and entry.get("source") != MISSING_DATA_FIELD:
        entry["detail"] = entry["reason"]
    entry.update(source=MISSING_DATA_FIELD, reason=cause)


def _ensure_missing_data_group() -> Any:
    tree = bpy.data.node_groups.get(MISSING_DATA_GROUP)
    if tree is not None and tree.get("starbreaker_runtime_built_signature") == MISSING_DATA_SIGNATURE:
        return tree
    if tree is None:
        tree = bpy.data.node_groups.new(MISSING_DATA_GROUP, "ShaderNodeTree")
        tree.interface.new_socket(name="Shader", in_out="OUTPUT", socket_type="NodeSocketShader")
    tree.nodes.clear()
    # Only a camera ray sees the colour. Any other ray gets no closure (black,
    # opaque): an emission seen by diffuse rays lights the scene in Cycles, and a
    # missing screen turned a whole interior magenta (WOR-1415).
    light_path = tree.nodes.new("ShaderNodeLightPath")
    light_path.location = (-250, 150)
    emission = tree.nodes.new("ShaderNodeEmission")
    emission.inputs["Color"].default_value = MISSING_DATA_COLOR
    emission.inputs["Strength"].default_value = MISSING_DATA_STRENGTH
    mix = tree.nodes.new("ShaderNodeMixShader")
    mix.location = (0, 0)
    tree.links.new(light_path.outputs["Is Camera Ray"], mix.inputs[0])
    tree.links.new(emission.outputs[0], mix.inputs[2])
    output = tree.nodes.new("NodeGroupOutput")
    output.location = (250, 0)
    tree.links.new(mix.outputs[0], output.inputs[0])
    tree["starbreaker_runtime_built_signature"] = MISSING_DATA_SIGNATURE
    return tree
