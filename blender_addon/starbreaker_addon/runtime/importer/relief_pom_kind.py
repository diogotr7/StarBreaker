"""Which Illum decals are relief-only: a multiply over the surface below (WOR-2435).

A relief decal has a light-grey relief sheet in TexSlot1 (white faces, dark recesses) and, with
parallax, its height map in TexSlot8. ``IllumDecalPS`` has two paths. The runtime flag ``%_RT_MULTIPLYBLEND``
(``RunTime.ext``, bit 0x80000000) selects ``MaterialAttribs_ForwardMultiplyBlend``: colour
``lerp(1, albedo, opacity)``, alpha 1, a multiply over the surface below, albedo only. With
no flag it is an alpha-over (``Illum_ForwardRender``).

This module takes ``MtlFlags`` bit 0x20000000 as the material's choice of the multiply
(WOR-3166). The name of the bit is not known and no frame capture shows the draw yet
(WOR-2438), but in the materials of the fleet exports (22 Dec 2026):

- the decals that in-game shots show in the paint below them have it (the Constellation
  ``decals_pom``, the Vulture ``ext_decal_pom``);
- of the 2617 Illum materials with parallax that are no decal, 1 has it;
- no printed text, logo, livery or dirt decal has it (engraved text on a relief sheet does:
  the San'tok.yai ``Int_Decal_POM_dashboard_text``);
- POM decals with a coloured sheet (the orange switches of the Herald's ``Buttons``) and
  stitches with a thread colour in ``Diffuse`` do not have it, with two exceptions:
  ``pom_thread`` of ``ORIG_85x_Int`` and ``thread_pom`` of ``orig_100i_interior`` (a coloured
  sheet, a grey ``Diffuse``). They multiply too; in a render of the 85X seat the red thread
  stays.

A stitch with a white ``Diffuse`` can have the bit or not, so do not tell a stitch by it.

Parallax is not part of the choice (WOR-3320): in the final fleet exports (136 packages, 23 Dec
2026) 65 Illum decals have the bit and no parallax. 49 draw a relief sheet, for example the bolts
and strips of the Javelin's manned turrets (``ext_pom_b``), which covered the paint in white. The
other 16 are ``GlowLink_INT`` of the Cutlasses, a glow on a dark sheet: the only ones with an
``Emissive`` colour, so a decal with that colour and no parallax keeps its own surface. With
parallax ``Emissive`` says nothing: the relief decals of the Carrack's hull (``decal_pom_opaque``)
have it too.

``DECAL_OPACITY_MAP`` says only that the sheet has a coverage alpha (WOR-3126).

The multiply decal draws a clone of its host with the decal in it
(``relief_pom_host_binding.py``), as a relief-only MeshDecal POM does (WOR-3529): in-game shots
of the Valkyrie's hull show the relief of these decals in the paint, which a multiply of the
albedo cannot give. A clone is opaque, so it would hide a painted marking between the decal and
its host: the exporter leaves a decal over such paint without a host (WOR-3323, WOR-3528). A
face with no host keeps the multiply overlay (``relief_pom_overlay.py``).

An opaque Illum surface is a host for a relief decal (WOR-3172). One that blends with what is
behind it writes no G-buffer and is none: the exporter's ``SubMaterial::draws_blended``.

- ``illum_pom_payload_is_relief_only(payload)`` -> bool, from the submaterial JSON.
- ``mesh_decal_pom_payload_is_control_only(payload)`` -> the same question for a MeshDecal POM;
  the one rule for the build, the host binding and the reuse check (WOR-3366).
- ``illum_payload_draws_blended(payload)`` -> whether an Illum blends, so is no host (WOR-3174).
"""

from __future__ import annotations

from typing import Any

from ..record_utils import _triplet_from_any

#: ``MtlFlags`` bit of a relief decal (see the module doc).
MTL_FLAG_RELIEF_DECAL = 0x20000000
#: ``MtlFlags`` bit of an additive material (the exporter's ``SubMaterial::is_additive``).
MTL_FLAG_ADDITIVE = 0x4
#: StringGenMask tokens that make an Illum decal's TexSlot1 colour art, not a relief sheet.
_COLOUR_ART_TOKENS = frozenset({"STENCIL_MAP", "BLENDLAYER"})
#: Texture roles that carry colour, coverage or tint of their own.
_COLOUR_ART_ROLES = frozenset(
    {"decal_sheet", "opacity", "stencil", "tint_mask", "tint_palette_decal", "render_to_texture"}
)
_COLOUR_ART_VIRTUAL_INPUTS = frozenset({"$tintpalettedecal", "$rendertotexture"})


def _authored(payload: dict[str, Any], name: str) -> Any:
    """The value of an authored material attribute; None when the record does not have it."""
    for attribute in payload.get("authored_attributes", []) or []:
        if isinstance(attribute, dict) and attribute.get("name") == name:
            return attribute.get("value")
    return None


def _mtl_flags(payload: dict[str, Any]) -> int:
    """The material's authored ``MtlFlags``; 0 when the record does not have it."""
    return int(_authored(payload, "MtlFlags") or 0)


def _tokens(payload: dict[str, Any]) -> set[str]:
    """The StringGenMask tokens, in upper case."""
    flags = payload.get("decoded_feature_flags") or {}
    return {str(t).strip().upper() for t in flags.get("tokens", []) or [] if str(t).strip()}


def illum_payload_draws_blended(payload: dict[str, Any]) -> bool:
    """True for an Illum that blends with what is behind it: a decal, an additive card, or an
    opacity below 1. No authored ``Opacity`` is 0, as in the exporter (WOR-2125)."""
    return (
        "DECAL" in _tokens(payload)
        or bool(_mtl_flags(payload) & MTL_FLAG_ADDITIVE)
        or float(_authored(payload, "Opacity") or 0.0) < 1.0
    )


def illum_pom_payload_is_relief_only(payload: dict[str, Any]) -> bool:
    """True for an Illum decal whose diffuse is a relief multiplier (see the module doc)."""
    if str(payload.get("shader_family", "")).strip() != "Illum":
        return False
    if not _mtl_flags(payload) & MTL_FLAG_RELIEF_DECAL:
        return False
    flags = payload.get("decoded_feature_flags") or {}
    tokens = _tokens(payload)
    if "DECAL" not in tokens:
        return False
    if "PARALLAX_OCCLUSION_MAPPING" not in tokens and any(_triplet_from_any(_authored(payload, "Emissive")) or ()):
        return False  # a glow, not a relief sheet (WOR-3320)
    if bool(flags.get("has_stencil_map")) or tokens & _COLOUR_ART_TOKENS:
        return False
    for texture in payload.get("texture_slots", []) or []:
        if isinstance(texture, dict) and str(texture.get("role", "")).strip().lower() in _COLOUR_ART_ROLES:
            return False
    virtual = {str(v).strip().lower() for v in payload.get("virtual_inputs", []) or [] if str(v).strip()}
    return not virtual & _COLOUR_ART_VIRTUAL_INPUTS


def mesh_decal_pom_payload_is_control_only(payload: dict[str, Any]) -> bool:
    """True for a MeshDecal POM that only darkens and dents its host surface: it has none of the
    decal, stencil or tint signals of a visible decal. A tint mask in TexSlot6 is no such signal
    when ``MtlFlags`` has the relief bit: the gun gimbals' ``Decal_POM`` (WOR-3325).
    ``DISABLE_ALPHA_BLEND`` is one: the game does not blend the decal into the G-buffer of its
    host, it writes the decal's own surface (WOR-1400, WOR-3826)."""
    if str(payload.get("shader_family", "")).strip() != "MeshDecal":
        return False
    flags = payload.get("decoded_feature_flags") or {}
    if not bool(flags.get("has_parallax_occlusion_mapping")):
        return False
    if bool(flags.get("has_decal")) or bool(flags.get("has_stencil_map")):
        return False
    tokens = _tokens(payload)
    if tokens & {"DECAL", "STENCIL_MAP", "DECAL_OPACITY_MAP", "DISABLE_ALPHA_BLEND"}:
        return False
    visible_slots = {"texslot5", "texslot6", "texslot7", "texslot8"}
    if _mtl_flags(payload) & MTL_FLAG_RELIEF_DECAL:
        visible_slots.remove("texslot6")
    for texture in payload.get("texture_slots", []) or []:
        if not isinstance(texture, dict):
            continue
        if str(texture.get("role", "")).strip().lower() in _COLOUR_ART_ROLES:
            return False
        if str(texture.get("slot", "")).strip().lower() in visible_slots:
            return False
    virtual = {str(v).strip().lower() for v in payload.get("virtual_inputs", []) or [] if str(v).strip()}
    return not virtual & _COLOUR_ART_VIRTUAL_INPUTS
