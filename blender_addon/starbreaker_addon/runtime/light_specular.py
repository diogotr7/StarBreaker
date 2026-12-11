"""A light's specular multiplier in Cycles (bpy-free, WOR-1576).

The engine scales a light's specular term by its authored
``miscParams.specularMultiplier`` (scene.json ``specular_multiplier``) and
leaves its diffuse term alone (``TiledShadingFragLib``
``frag_default_light_callback``: ``specularScalar *= attenuation * light.color.a``).
Cycles ignores ``Light.specular_factor`` (EEVEE only) but can keep a lamp out
of glossy rays. So a light with multiplier ``k`` other than 1 keeps its lamp
with glossy rays hidden and, when ``k > 0``, gets a glossy-only copy at ``k``
times the energy. The copy's light data records ``k``, so the state switcher
scales it too (``state_energy``). The exporter does the same for scene.blend
(``blend_assembly/light_specular.rs``).
"""

PROP_LIGHT_SPECULAR_MULTIPLIER = "starbreaker_light_specular_multiplier"


def split_by_specular(light_object, multiplier):
    """Lamps that render ``light_object`` with the specular ``multiplier``
    (None: not authored, the lamp is left as it is). The copy is linked to the
    lamp's collections."""
    if multiplier is None or float(multiplier) == 1.0:
        return [light_object]
    k = float(multiplier)
    light_object.visible_glossy = False
    if k <= 0.0:
        return [light_object]
    glossy = light_object.copy()
    glossy.data = light_object.data.copy()
    glossy.data.energy = light_object.data.energy * k
    glossy.data[PROP_LIGHT_SPECULAR_MULTIPLIER] = k
    glossy.visible_glossy = True
    glossy.visible_diffuse = False
    glossy.visible_transmission = False
    glossy.visible_volume_scatter = False
    for collection in light_object.users_collection:
        collection.objects.link(glossy)
    return [light_object, glossy]


def state_energy(light_data, energy):
    """The energy a light state gives this lamp: scaled by ``k`` on a glossy copy."""
    return energy * float(light_data.get(PROP_LIGHT_SPECULAR_MULTIPLIER, 1.0))
