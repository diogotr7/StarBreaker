"""``SB To Principled <type>``: the surface values of a translated shader to a Blender shader.

One small hand-made group for each lighting type of the shader graph contract
(``docs/shader-graph-contract.md``, "Surface outputs"). Blender lights the
surface: this group is the add-on's choice of how the game's surface values
go into the Principled BSDF or are added to the picture. Types: ``standard``,
``hair`` (the standard content with the values of the game's hair G-buffer: the roughness
in ``smoothness`` and half the hair lobe weight in ``reflectance``, see ``_hair``), ``skin`` and ``eye`` (the standard content plus
random-walk subsurface; the game lights the eye with its skin lighting model),
``cloth`` (the standard content plus sheen: its weight is the graph's cloth amount),
``clear_coat`` (the standard content), ``glass`` (a lit forward pass: see ``_glass``),
``hair_lobes`` (the opt-in compatibility graph of the old ``Hair`` cap pass, not a
compiled translation: a diffuse lobe and two hair reflection lobes, see ``_hair_lobes``), and
``unlit`` (an Emission shader and a Transparent BSDF, no lighting; the picture is
``emission + (1 - alpha) * behind``, and a discarded pixel adds and hides nothing).
Each type has its builder in ``_BUILDERS``.

Inputs: the surface values, by name (``TO_PRINCIPLED_INPUTS``). A value that a
graph does not give keeps its neutral default: no emission, opaque, drawn, no cloth, no coat.
Each type's emission goes through ``emission_gate`` first: in Game match only camera rays, a
view through glass and the camera's first reflection see it, as the engine's glow casts no light
(WOR-1973) but shows in screen-space reflections (WOR-2041).
The standard content has the coat: its weight is the graph's ``coat`` (0 if none), so
``cloth`` and ``clear_coat`` take a graph whose shader selects cloth or clear coat for each
pixel (contract, "Lighting type").
Each Principled type adds its specular to the diffuse in Game match, as the engine does, and
layers it in Realistic (``_added_specular``, WOR-2092). In Game match that specular has the engine's
environment Fresnel, which stays near F0 at a grazing view (``_env_fresnel``, WOR-2441).
"""

from __future__ import annotations

from typing import Any, Callable

import bpy

from ..constants import (
    ENV_FRESNEL_DIELECTRIC_F0,
    ENV_FRESNEL_GLOSS_DIVISOR_SLOPE,
    ENV_FRESNEL_ROUGH_DIVISOR,
    HAIR_FRESNEL_F0,
    HAIR_REFLECTANCE_DECODE,
    PRINCIPLED_NEUTRAL_SPECULAR_LEVEL,
    SKIN_SUBSURFACE_METHOD,
    SKIN_SUBSURFACE_RADIUS,
    SKIN_SUBSURFACE_SCALE,
    SKIN_SUBSURFACE_WEIGHT,
    SKIN_TRANSMITTANCE_SCALE_GAIN,
    TO_PRINCIPLED_COAT_IOR,
    TO_PRINCIPLED_COAT_ROUGHNESS,
    TO_PRINCIPLED_F0_MAX,
    TO_PRINCIPLED_F0_MIN,
    TO_PRINCIPLED_GLASS_IOR,
)
from ..node_utils import _input_socket
from ..shader_graph import SURFACE_OUTPUTS
from .graph_emit import PROP_EMITTER_VERSION, SOCKET_TYPES, set_interface
from .emission_gate import emission_gate, game_match_flag, view_through_glass
from .graph_layout import arrange

#: Bumped when the content of a group that exists changes. Adding a type needs no bump (it has no
#: tree yet). Version 2: the ``Cloth`` input of each group (contract version 4). Version 3: the
#: ``Specular Weight`` and ``Transmission`` inputs of each group (contract version 5). Version 4: the
#: ``Transmittance`` input of each group, which widens the skin and eye subsurface (contract version 6).
#: Version 5: the ``Coat`` input of each group, the coat of the standard content (contract version 7).
#: Version 6 (each type): the emission goes through the emission gate (``emission_gate``, WOR-1973).
#: Glass version 5: the refraction has roughness 0, not ``1 - smoothness`` (WOR-2046).
#: Version 7 (each type; glass 6, hair lobes 3): the ``Refraction`` input of each group (contract
#: version 11). The glass group draws ``transmission`` straight through and bends only ``refraction``.
#: Version 8 (each type; glass 7, hair lobes 4): the gate also lets the camera's first reflection
#: through (WOR-2041).
#: Hair version 9: the hair G-buffer values (roughness in ``smoothness``, half the lobe weight in
#: ``reflectance``), not a standard surface (WOR-2101).
#: Version 9 (each Principled type; hair 10): in Game match the specular and the coat are added to the diffuse, not
#: layered over it (``_added_specular``, WOR-2092).
#: Skin and eye version 10: the subsurface uses Random Walk (Skin), so thin eyelids keep their
#: red and do not render green (WOR-2363).
#: Glass version 8: a view through glass (a ray refracted by a glass in front) sees the glass too, so
#: glass behind refracting glass keeps its tint (WOR-2420).
#: Version 10 (each Principled type; skin, eye and hair 11): in Game match the added specular is a
#: Glossy BSDF with the engine's environment Fresnel, and the coat lobe has no specular (WOR-2441).
TO_PRINCIPLED_VERSION = 10
TO_PRINCIPLED_SUBSURFACE_VERSION = 11
TO_PRINCIPLED_HAIR_VERSION = 11
TO_PRINCIPLED_UNLIT_VERSION = 8
TO_PRINCIPLED_GLASS_VERSION = 8
TO_PRINCIPLED_HAIR_LOBES_VERSION = 4
_VERSIONS = {
    "standard": TO_PRINCIPLED_VERSION,
    "hair": TO_PRINCIPLED_HAIR_VERSION,
    "skin": TO_PRINCIPLED_SUBSURFACE_VERSION,
    "eye": TO_PRINCIPLED_SUBSURFACE_VERSION,
    "cloth": TO_PRINCIPLED_VERSION,
    "clear_coat": TO_PRINCIPLED_VERSION,
    "glass": TO_PRINCIPLED_GLASS_VERSION,
    "unlit": TO_PRINCIPLED_UNLIT_VERSION,
    "hair_lobes": TO_PRINCIPLED_HAIR_LOBES_VERSION,
}
#: Surface output -> input socket of the group, in socket order.
TO_PRINCIPLED_INPUTS = {name: name.replace("_", " ").title() for name in SURFACE_OUTPUTS}
_NEUTRAL = {"alpha": 1.0, "discard": 0.0, "cloth": 0.0, "transmittance": 0.0, "coat": 0.0, "refraction": (0.0, 0.0, 0.0)}


def _standard(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    return _added_specular(nodes, links, _principled(nodes, links, value, math), value, math)


def _added_specular(nodes: Any, links: Any, shader: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    """In Game match, the specular and coat of ``shader`` (a Principled BSDF output) are added to its diffuse, not layered (WOR-2092).

    The engine's diffuse is ``DiffuseLambert(NdotL) = NdotL`` and its lighting adds ``diffuse *
    Albedo + specular``: no Fresnel term takes light from the diffuse. The Principled BSDF dims
    its diffuse by the albedo of its dielectric specular layer, most at glancing views (400i
    white paint: diffuse colour 0.68 face-on, 0.50 at the rim; the game's albedo is 0.672).
    The coat does not dim it either: the engine adds the coat's reflection (``ShadeLib``
    ``SpecularGGX``: ``+ clearCoat * ccD * ccG * ccF``) and lerps only the specular to the coat's
    probe reflection (``MergedTiledShading``). The Principled coat dims all beneath it.
    In Game match the main BSDF has no dielectric specular (Specular IOR Level 0) and no coat. A
    Glossy BSDF gives the specular (same roughness and normal) and a second Principled BSDF with a
    black base and no specular gives the coat; both are added with the opacity as their weight.
    This is less physically real (the sum is not energy conserving), so Realistic keeps the layers:
    there the flag gives the added lobes weight 0 and the main BSDF its neutral specular and its coat.

    The Glossy colour is the engine's environment Fresnel (``_env_fresnel``, WOR-2441): it stays near
    F0 at a grazing view, where the Principled Fresnel goes to white. Shimmerscale (green F0 over a
    purple diffuse) keeps a green reflection, not a white rim.
    """
    main = shader.node
    flag = game_match_flag(nodes)
    realistic = math("SUBTRACT", 1.0, flag, label="Realistic")
    level = math("MULTIPLY", PRINCIPLED_NEUTRAL_SPECULAR_LEVEL, realistic, label="Layered Specular")
    links.new(level, _input_socket(main, "Specular IOR Level"))
    coat = _input_socket(main, "Coat Weight").links[0].from_socket
    links.new(math("MULTIPLY", coat, realistic, label="Layered Coat"), _input_socket(main, "Coat Weight"))
    lobe = nodes.new("ShaderNodeBsdfPrincipled")
    lobe.label = "Added Coat"
    _input_socket(lobe, "Base Color").default_value = (0.0, 0.0, 0.0, 1.0)
    _input_socket(lobe, "Specular IOR Level").default_value = 0.0
    _input_socket(lobe, "Coat Roughness").default_value = TO_PRINCIPLED_COAT_ROUGHNESS
    _input_socket(lobe, "Coat IOR").default_value = TO_PRINCIPLED_COAT_IOR
    links.new(coat, _input_socket(lobe, "Coat Weight"))
    for socket_name in ("Normal", "Coat Normal"):
        links.new(_input_socket(main, socket_name).links[0].from_socket, _input_socket(lobe, socket_name))
    glossy = nodes.new("ShaderNodeBsdfAnisotropic")  # the Glossy BSDF
    glossy.label, glossy.distribution = "Added Specular", "MULTI_GGX"
    links.new(_env_fresnel(nodes, links, value, coat, math), glossy.inputs["Color"])
    for socket_name in ("Roughness", "Normal"):
        links.new(_input_socket(main, socket_name).links[0].from_socket, glossy.inputs[socket_name])
    added = nodes.new("ShaderNodeAddShader")
    links.new(lobe.outputs[0], added.inputs[0])
    links.new(glossy.outputs[0], added.inputs[1])
    opacity = _input_socket(main, "Alpha").links[0].from_socket
    weight = nodes.new("ShaderNodeMixShader")  # an unlinked first shader: no closure
    links.new(math("MULTIPLY", flag, opacity, label="Added Specular Weight"), weight.inputs[0])
    links.new(added.outputs[0], weight.inputs[2])
    both = nodes.new("ShaderNodeAddShader")
    links.new(shader, both.inputs[0])
    links.new(weight.outputs[0], both.inputs[1])
    return both.outputs[0]


def _env_fresnel(nodes: Any, links: Any, value: dict[str, Any], coat: Any, math: Callable[..., Any]) -> Any:
    """The engine's specular colour (WOR-2441): ``EnvProbeGGXApprox`` (``ShadeLib``) as
    ``MergedTiledShading`` uses it, ``specular *= envFresnel.rgb`` then ``lerp(specular, coat
    reflection, envFresnel.a * coat)``. With ``F = saturate(1 - N.V)^5``: ``rgb = lerp(F0,
    saturate(mean(F0) / 0.02), F / (40 - 39 * smoothness))``, ``a = lerp(0.02, 1, F)``. The colour is
    ``rgb * (1 - coat * a)``; the coat lobe adds the coat reflection."""
    geometry = nodes.new("ShaderNodeNewGeometry")
    facing = nodes.new("ShaderNodeVectorMath")
    facing.operation, facing.label = "DOT_PRODUCT", "N.V"
    links.new(value["normal"], facing.inputs[0])
    links.new(geometry.outputs["Incoming"], facing.inputs[1])
    away = math("SUBTRACT", 1.0, facing.outputs["Value"], label="Saturate 1 - N.V")
    away.node.use_clamp = True
    grazing = math("POWER", away, 5.0, label="Fresnel Weight")
    gloss_divisor = math("SUBTRACT", ENV_FRESNEL_ROUGH_DIVISOR,
                         math("MULTIPLY", ENV_FRESNEL_GLOSS_DIVISOR_SLOPE, value["smoothness"]))
    mean = nodes.new("ShaderNodeVectorMath")
    mean.operation, mean.label = "DOT_PRODUCT", "Mean F0"
    links.new(value["reflectance"], mean.inputs[0])
    mean.inputs[1].default_value = (1.0 / 3.0,) * 3
    f90 = math("DIVIDE", mean.outputs["Value"], ENV_FRESNEL_DIELECTRIC_F0, label="F90")
    f90.node.use_clamp = True
    fresnel = nodes.new("ShaderNodeMix")
    fresnel.data_type, fresnel.factor_mode, fresnel.clamp_factor, fresnel.label = "VECTOR", "NON_UNIFORM", False, "Env Fresnel"
    links.new(math("DIVIDE", grazing, gloss_divisor, label="Env Fresnel Weight"), fresnel.inputs[1])
    links.new(value["reflectance"], fresnel.inputs[4])
    links.new(f90, fresnel.inputs[5])
    share = math("MULTIPLY_ADD", grazing, 1.0 - ENV_FRESNEL_DIELECTRIC_F0, ENV_FRESNEL_DIELECTRIC_F0, label="Coat Share")
    keep = math("SUBTRACT", 1.0, math("MULTIPLY", coat, share), label="Specular Under Coat")
    colour = nodes.new("ShaderNodeVectorMath")
    colour.operation, colour.label = "SCALE", "Specular Colour"
    links.new(fresnel.outputs[1], colour.inputs[0])
    links.new(keep, colour.inputs[3])
    return colour.outputs[0]


def _principled(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    # The engine's GGX alpha is (1 - smoothness)^2. Cycles squares its roughness input also.
    roughness = math("SUBTRACT", 1.0, value["smoothness"], label="Roughness")
    # Reflectance colour (F0): index of refraction from the largest channel, tint from the ratio.
    separate = nodes.new("ShaderNodeSeparateXYZ")
    links.new(value["reflectance"], separate.inputs[0])
    largest = math("MAXIMUM", math("MAXIMUM", separate.outputs[0], separate.outputs[1]), separate.outputs[2])
    clamp = nodes.new("ShaderNodeClamp")
    links.new(largest, clamp.inputs[0])
    clamp.inputs[1].default_value, clamp.inputs[2].default_value = TO_PRINCIPLED_F0_MIN, TO_PRINCIPLED_F0_MAX
    root = math("SQRT", clamp.outputs[0])
    ior = math("DIVIDE", math("ADD", 1.0, root), math("SUBTRACT", 1.0, root), label="IOR")
    tint = nodes.new("ShaderNodeVectorMath")
    tint.operation, tint.label = "DIVIDE", "Specular Tint"
    links.new(value["reflectance"], tint.inputs[0])
    links.new(clamp.outputs[0], tint.inputs[1])
    opacity = math("MULTIPLY", value["alpha"], math("SUBTRACT", 1.0, value["discard"]), label="Opacity")

    principled = nodes.new("ShaderNodeBsdfPrincipled")
    for socket_name, source in (
        ("Base Color", value["albedo"]),
        ("Roughness", roughness),
        ("IOR", ior),
        ("Specular Tint", tint.outputs[0]),
        ("Normal", value["normal"]),
        ("Emission Color", value["emission"]),
        ("Alpha", opacity),
        # The game's clear coat: a mirror reflection of the same normal (``TO_PRINCIPLED_COAT_IOR``).
        ("Coat Weight", value["coat"]),
        ("Coat Normal", value["normal"]),
    ):
        links.new(source, _input_socket(principled, socket_name))
    _input_socket(principled, "Emission Strength").default_value = 1.0
    _input_socket(principled, "Coat Roughness").default_value = TO_PRINCIPLED_COAT_ROUGHNESS
    _input_socket(principled, "Coat IOR").default_value = TO_PRINCIPLED_COAT_IOR
    return principled.outputs[0]


def _hair(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    """Hair: the standard content with the values of the game's hair G-buffer (WOR-2101).

    For the lighting model ``LIGHTINGMODEL_HAIR`` the G-buffer pass (``HairPBR`` ``ZPassPS``)
    stores the hair's roughness in the smoothness and half the weight of the hair reflection
    lobe in the reflectance; ``DeferredShadingHairCS`` reads them back so. The lobe's Fresnel
    has F0 ``HAIR_FRESNEL_F0`` (``Hair_F``) and no tint. Read as a standard surface, the hair was
    a near mirror and rendered white.
    """
    smoothness = math("SUBTRACT", 1.0, value["smoothness"], label="Hair Roughness To Smoothness")
    f0 = nodes.new("ShaderNodeVectorMath")
    f0.operation, f0.label = "SCALE", "Hair Lobe F0"
    links.new(value["reflectance"], f0.inputs[0])
    f0.inputs[3].default_value = HAIR_REFLECTANCE_DECODE * HAIR_FRESNEL_F0
    return _standard(nodes, links, {**value, "smoothness": smoothness, "reflectance": f0.outputs[0]}, math)


def _unlit(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    keep = math("SUBTRACT", 1.0, value["discard"], label="Keep")
    emission = nodes.new("ShaderNodeVectorMath")
    emission.operation, emission.label = "SCALE", "Emission Kept"
    links.new(value["emission"], emission.inputs[0])
    links.new(keep, emission.inputs[3])
    adds = nodes.new("ShaderNodeEmission")
    links.new(emission.outputs[0], adds.inputs[0])
    adds.inputs[1].default_value = 1.0
    # Transparent BSDF: the colour is the share of what is behind that stays, 1 - alpha.
    behind = nodes.new("ShaderNodeBsdfTransparent")
    links.new(math("SUBTRACT", 1.0, math("MULTIPLY", value["alpha"], keep)), behind.inputs[0])
    both = nodes.new("ShaderNodeAddShader")
    links.new(adds.outputs[0], both.inputs[0])
    links.new(behind.outputs[0], both.inputs[1])
    return both.outputs[0]


def _subsurface(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    """Skin and eye: the standard content plus random-walk (skin) subsurface, with the
    ``SKIN_SUBSURFACE_*`` settings. The transmittance widens the subsurface distance:
    ``scale * (1 + transmittance * gain)``."""
    shader = _principled(nodes, links, value, math)
    principled = shader.node
    _input_socket(principled, "Subsurface Weight", "Subsurface").default_value = SKIN_SUBSURFACE_WEIGHT
    principled.subsurface_method = SKIN_SUBSURFACE_METHOD
    _input_socket(principled, "Subsurface Radius").default_value = SKIN_SUBSURFACE_RADIUS
    widen = math("ADD", 1.0, math("MULTIPLY", value["transmittance"], SKIN_TRANSMITTANCE_SCALE_GAIN))
    links.new(math("MULTIPLY", widen, SKIN_SUBSURFACE_SCALE, label="Subsurface Scale"), _input_socket(principled, "Subsurface Scale"))
    return _added_specular(nodes, links, shader, value, math)


def _sheen(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    """Cloth: the standard content plus sheen with the cloth amount as its weight.

    The game's cloth lighting model has its own specular term (an inverted Gaussian
    distribution of the fibres, ``SpecularCloth`` in the shader include ``clothLib``).
    Blender's sheen is the nearest closure. Its tint and roughness keep Blender's defaults.
    """
    shader = _principled(nodes, links, value, math)
    links.new(value["cloth"], _input_socket(shader.node, "Sheen Weight"))
    return _added_specular(nodes, links, shader, value, math)


def _glass(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    """Glass: the picture of the game's lit forward pass, ``albedo * diffuse light +
    specular_weight * specular light + emission + transmission * behind + refraction *
    bent behind``.

    The specular light has the Fresnel of the reflectance (Schlick: the game's lighting has
    it, and the graph leaves out the probe's own Fresnel). ``transmission`` is the blend share
    of the picture behind (``1 - opacity``): the engine's blend passes it straight through, so a
    Transparent BSDF draws it. ``refraction`` is the light of the shader's reads of the picture
    behind (the screen-space refraction read of ``GlassPBR``): a Refraction BSDF draws it, with
    ``TO_PRINCIPLED_GLASS_IOR``. Both already hold the share that the front reflects away and
    the opacity, so neither has a Fresnel. A graph with no ``refraction`` refracts nothing.
    Only a camera ray and a view through glass (``view_through_glass``: a ray refracted by a
    glass in front, with no diffuse or glossy bounce) see this; a shadow or a bounce passes
    through clear. The engine draws the glass behind first (sorted forward pass), so a refraction
    read already holds its tint: the liquid in a vial keeps its colour behind the refracting tube
    (WOR-2420). A view through the blend share stays a camera ray (Transparent BSDF), so it sees
    the next pane: blend shares compound, as the engine's blends do.
    Emission is on every ray that the emission gate lets through (``emission_gate``).
    """
    roughness = math("SUBTRACT", 1.0, value["smoothness"], label="Roughness")
    diffuse = nodes.new("ShaderNodeBsdfDiffuse")
    links.new(value["albedo"], diffuse.inputs["Color"])
    links.new(value["normal"], diffuse.inputs["Normal"])

    geometry = nodes.new("ShaderNodeNewGeometry")
    facing = nodes.new("ShaderNodeVectorMath")
    facing.operation, facing.label = "DOT_PRODUCT", "N.V"
    links.new(value["normal"], facing.inputs[0])
    links.new(geometry.outputs["Incoming"], facing.inputs[1])
    # |N.V|: a pane is seen from both sides.
    cosine = math("MINIMUM", math("ABSOLUTE", facing.outputs["Value"]), 1.0)
    grazing = math("POWER", math("SUBTRACT", 1.0, cosine), 5.0, label="Fresnel Weight")
    fresnel = nodes.new("ShaderNodeMix")
    fresnel.data_type, fresnel.factor_mode, fresnel.clamp_factor, fresnel.label = "VECTOR", "NON_UNIFORM", False, "Fresnel"
    links.new(grazing, fresnel.inputs[1])
    links.new(value["reflectance"], fresnel.inputs[4])
    fresnel.inputs[5].default_value = (1.0, 1.0, 1.0)
    weight = nodes.new("ShaderNodeVectorMath")
    weight.operation, weight.label = "MULTIPLY", "Specular Colour"
    links.new(fresnel.outputs[1], weight.inputs[0])
    links.new(value["specular_weight"], weight.inputs[1])
    glossy = nodes.new("ShaderNodeBsdfAnisotropic")  # the Glossy BSDF
    links.new(weight.outputs[0], glossy.inputs["Color"])
    links.new(roughness, glossy.inputs["Roughness"])
    links.new(value["normal"], glossy.inputs["Normal"])

    through = nodes.new("ShaderNodeBsdfTransparent")
    through.label = "Blend Share"
    links.new(value["transmission"], through.inputs["Color"])
    # The picture behind is a sharp read at a small offset (``TO_PRINCIPLED_GLASS_IOR``), not a lobe of
    # the smoothness: the engine reads the back buffer (GlassPBR blurs it by its scattering, which the
    # graph does not carry), and a blended cap (HairPBR ``%HAIR_CAP``, smoothness 0) has no blur at all.
    # A rough refraction there sends the view out to the sky as flat bright patches (WOR-2046).
    refraction = nodes.new("ShaderNodeBsdfRefraction")
    links.new(value["refraction"], refraction.inputs["Color"])
    refraction.inputs["Roughness"].default_value = 0.0
    refraction.inputs["IOR"].default_value = TO_PRINCIPLED_GLASS_IOR
    links.new(value["normal"], refraction.inputs["Normal"])

    emission = nodes.new("ShaderNodeEmission")
    links.new(value["emission"], emission.inputs[0])
    emission.inputs[1].default_value = 1.0

    def add(first: Any, second: Any) -> Any:
        node = nodes.new("ShaderNodeAddShader")
        links.new(first, node.inputs[0])
        links.new(second, node.inputs[1])
        return node.outputs[0]

    seen = add(add(add(diffuse.outputs[0], glossy.outputs[0]), through.outputs[0]), refraction.outputs[0])
    clear = nodes.new("ShaderNodeBsdfTransparent")
    clear.inputs[0].default_value = (1.0, 1.0, 1.0, 1.0)
    clear.label = "Unseen Passthrough"
    light_path = nodes.new("ShaderNodeLightPath")
    camera = nodes.new("ShaderNodeMixShader")
    seen_by = math("MAXIMUM", light_path.outputs["Is Camera Ray"], view_through_glass(light_path, math),
                   label="Camera Or View Through Glass")
    links.new(seen_by, camera.inputs[0])
    links.new(clear.outputs[0], camera.inputs[1])
    links.new(seen, camera.inputs[2])
    return add(camera.outputs[0], emission.outputs[0])


def _hair_lobes(nodes: Any, links: Any, value: dict[str, Any], math: Callable[..., Any]) -> Any:
    """Old ``Hair`` cap, compatibility graph: ``diffuse(albedo) + hair lobe 1 + hair lobe 2 +
    emission + transmission * behind``.

    The approved recipe, not the game's lighting. A Diffuse BSDF stands for the game's wrapped
    diffuse. Each lobe is a Hair BSDF, component Reflection, offset 0, azimuthal roughness 1, with
    longitudinal roughness ``sqrt(2 / (exponent + 2))`` for the game's Kajiya-Kay exponent. Its
    tangent is the graph's, in the space of the normal (linked as the glass group links the normal).
    The exporter already multiplied the albedo, the lobe colours and the emission by the alpha;
    ``transmission`` (``1 - alpha``) colours a Transparent BSDF. A discarded pixel adds and hides nothing.
    """

    def add(first: Any, second: Any) -> Any:
        node = nodes.new("ShaderNodeAddShader")
        links.new(first, node.inputs[0])
        links.new(second, node.inputs[1])
        return node.outputs[0]

    diffuse = nodes.new("ShaderNodeBsdfDiffuse")
    links.new(value["albedo"], diffuse.inputs["Color"])
    links.new(value["normal"], diffuse.inputs["Normal"])
    picture = diffuse.outputs[0]
    for suffix in ("", "_secondary"):
        lobe = nodes.new("ShaderNodeBsdfHair")
        lobe.component, lobe.label = "Reflection", "Hair Lobe" + suffix.replace("_", " ").title()
        links.new(value["hair_colour" + suffix], lobe.inputs["Color"])
        lobe.inputs["Offset"].default_value = 0.0
        exponent = math("ADD", value["hair_exponent" + suffix], 2.0)
        links.new(math("SQRT", math("DIVIDE", 2.0, exponent), label="Longitudinal Roughness"), lobe.inputs["RoughnessU"])
        lobe.inputs["RoughnessV"].default_value = 1.0
        links.new(value["hair_tangent" + suffix], lobe.inputs["Tangent"])
        picture = add(picture, lobe.outputs[0])
    emission = nodes.new("ShaderNodeEmission")
    links.new(value["emission"], emission.inputs[0])
    emission.inputs[1].default_value = 1.0
    behind = nodes.new("ShaderNodeBsdfTransparent")
    links.new(value["transmission"], behind.inputs[0])
    picture = add(add(picture, emission.outputs[0]), behind.outputs[0])
    clear = nodes.new("ShaderNodeBsdfTransparent")
    clear.inputs[0].default_value = (1.0, 1.0, 1.0, 1.0)
    clear.label = "Discarded"
    kept = nodes.new("ShaderNodeMixShader")
    links.new(value["discard"], kept.inputs[0])
    links.new(picture, kept.inputs[1])
    links.new(clear.outputs[0], kept.inputs[2])
    return kept.outputs[0]


#: Lighting type -> the builder of its group content; it returns the shader output.
_BUILDERS = {
    "standard": _standard, "hair": _hair, "skin": _subsurface, "eye": _subsurface, "cloth": _sheen,
    "clear_coat": _standard, "glass": _glass, "unlit": _unlit, "hair_lobes": _hair_lobes,
}


#: The name of each ``SB To Principled`` group starts with this.
TO_PRINCIPLED_PREFIX = "SB To Principled "


def to_principled_name(lighting_type: str) -> str:
    return f"{TO_PRINCIPLED_PREFIX}{lighting_type.title()}"


def ensure_to_principled_group(lighting_type: str) -> Any:
    if lighting_type not in _BUILDERS:
        raise KeyError(f"lighting type {lighting_type!r} has no SB To Principled group")
    name = to_principled_name(lighting_type)
    tree = bpy.data.node_groups.get(name)
    version = _VERSIONS[lighting_type]
    if tree is not None and tree.get(PROP_EMITTER_VERSION) == version:
        return tree
    if tree is None:
        tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
    else:  # stale: same name and users, new content; an unchanged interface keeps their links
        tree.nodes.clear()
    set_interface(tree, (
        *(("INPUT", socket_name, SOCKET_TYPES[SURFACE_OUTPUTS[output]]) for output, socket_name in TO_PRINCIPLED_INPUTS.items()),
        ("OUTPUT", "Shader", "NodeSocketShader"),
    ))
    items = {item.name: item for item in tree.interface.items_tree if getattr(item, "in_out", "") == "INPUT"}
    # A kept input keeps its old default unless it is listed in _NEUTRAL.
    for output, neutral in _NEUTRAL.items():
        items[TO_PRINCIPLED_INPUTS[output]].default_value = neutral
    nodes, links = tree.nodes, tree.links
    group_input, group_output = nodes.new("NodeGroupInput"), nodes.new("NodeGroupOutput")
    value = {output: group_input.outputs[index] for index, output in enumerate(TO_PRINCIPLED_INPUTS)}
    # In Game match the glow is seen by camera rays and their first reflection only: it casts no light (WOR-1973, WOR-2041).
    gated = nodes.new("ShaderNodeVectorMath")
    gated.operation, gated.label = "SCALE", "Emission Gated"
    links.new(value["emission"], gated.inputs[0])
    links.new(emission_gate(nodes, links), gated.inputs[3])
    value["emission"] = gated.outputs[0]

    def math(operation: str, *operands: Any, label: str = "") -> Any:
        node = nodes.new("ShaderNodeMath")
        node.operation, node.use_clamp, node.label = operation, False, label
        for index, operand in enumerate(operands):
            if isinstance(operand, float):
                node.inputs[index].default_value = operand
            else:
                links.new(operand, node.inputs[index])
        return node.outputs[0]

    links.new(_BUILDERS[lighting_type](nodes, links, value, math), group_output.inputs[0])
    arrange(tree)
    tree[PROP_EMITTER_VERSION] = version
    return tree

