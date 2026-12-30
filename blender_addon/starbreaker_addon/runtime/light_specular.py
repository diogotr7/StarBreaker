"""A light's specular multiplier in Cycles (bpy-free, WOR-1576).

The engine scales a light's specular term by its authored
``miscParams.specularMultiplier`` (scene.json ``specular_multiplier``) and
leaves its diffuse term alone (``TiledShadingFragLib``
``frag_default_light_callback``: ``specularScalar *= attenuation * light.color.a``).
Cycles ignores ``Light.specular_factor`` (EEVEE only) but can keep a lamp out
of glossy rays. So a light with multiplier ``k`` other than 1 keeps its lamp
with glossy rays hidden and, when ``k > 0``, gets a glossy-only copy at ``k``
times the energy. The copy's light data records ``k``, so the state switcher
scales it too (``state_energy``). The exporter makes the copies
(``blend_assembly/light_specular.rs``).
"""

PROP_LIGHT_SPECULAR_MULTIPLIER = "starbreaker_light_specular_multiplier"


def state_energy(light_data, energy):
    """The energy a light state gives this lamp: scaled by ``k`` on a glossy copy."""
    return energy * float(light_data.get(PROP_LIGHT_SPECULAR_MULTIPLIER, 1.0))
