"""Which Illum POM decals are relief-only: a multiply over the surface below (WOR-2435).

An Illum ``%DECAL %PARALLAX_OCCLUSION_MAPPING`` material with no ``DECAL_OPACITY_MAP`` has a
light-grey relief sheet in TexSlot1 (white faces, dark recesses) and its height map in
TexSlot8. ``IllumDecalPS`` has two paths. The runtime flag ``%_RT_MULTIPLYBLEND``
(``RunTime.ext``, bit 0x80000000) selects ``MaterialAttribs_ForwardMultiplyBlend``: colour
``lerp(1, albedo, opacity)``, alpha 1, a multiply over the surface below, albedo only. With
no flag it is an alpha-over (``Illum_ForwardRender``). The flag is not in the material: in
the shader cache every gen mask of ``IllumDecalPS`` that has multiply permutations also has
plain ones, and no ``MtlFlags`` bit tells the two apart, so the renderer sets it per draw.

This module takes the multiply for every decal of this kind. That is proven for the Vulture
(``drak_vulture_alt_c.mtl`` ``ext_decal_pom``) by elimination: its sheet is white with grey
detail and its opacity is binary (``DecalFalloff`` 0.0044), so an alpha-over would paint
white patches over the paint, but in game the patches keep the paint colour and its metal.
For other materials of the same signature (Carrack ``decal_pom_opaque`` and
``decal_pom_blended``: same ``MtlFlags``, same gen mask) it is not proven. Open item:
``docs/shader-graph-contract.md``.

The multiply decal uses the multiply overlay (``relief_pom_overlay.py``) and the host
clones (``relief_pom_host_binding.py``) of a relief-only MeshDecal POM
(``BuildersMixin._mesh_decal_pom_is_control_only``), but its clone keeps the host's normal.

An opacity map, a stencil, a blend layer or a tint/render-to-texture input makes TexSlot1
colour art that blends by its own alpha (for example leather stitches): such a decal keeps
its own surface.

- ``illum_pom_payload_is_relief_only(payload)`` -> bool, from the submaterial JSON.
"""

from __future__ import annotations

from typing import Any

#: StringGenMask tokens that make an Illum decal's TexSlot1 colour art, not a relief sheet.
_COLOUR_ART_TOKENS = frozenset({"DECAL_OPACITY_MAP", "STENCIL_MAP", "BLENDLAYER"})
#: Texture roles that carry colour, coverage or tint of their own.
_COLOUR_ART_ROLES = frozenset(
    {"decal_sheet", "opacity", "stencil", "tint_mask", "tint_palette_decal", "render_to_texture"}
)
_COLOUR_ART_VIRTUAL_INPUTS = frozenset({"$tintpalettedecal", "$rendertotexture"})


def illum_pom_payload_is_relief_only(payload: dict[str, Any]) -> bool:
    """True for an Illum POM decal whose diffuse is a relief multiplier (see the module doc)."""
    if str(payload.get("shader_family", "")).strip() != "Illum":
        return False
    flags = payload.get("decoded_feature_flags") or {}
    tokens = {str(t).strip().upper() for t in flags.get("tokens", []) or [] if str(t).strip()}
    if "DECAL" not in tokens or "PARALLAX_OCCLUSION_MAPPING" not in tokens:
        return False
    if bool(flags.get("has_stencil_map")) or tokens & _COLOUR_ART_TOKENS:
        return False
    for texture in payload.get("texture_slots", []) or []:
        if isinstance(texture, dict) and str(texture.get("role", "")).strip().lower() in _COLOUR_ART_ROLES:
            return False
    virtual = {str(v).strip().lower() for v in payload.get("virtual_inputs", []) or [] if str(v).strip()}
    return not virtual & _COLOUR_ART_VIRTUAL_INPUTS
