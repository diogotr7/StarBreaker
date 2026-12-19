"""A light's ``affects_fog`` flag in Cycles (bpy-free, WOR-2468).

The engine lights fog volumes from its tiled light grid and leaves out a light
whose component ``affectsFog`` is false (scene.json ``affects_fog``). In Cycles
that is the lamp object kept out of volume-scatter rays. Null (not authored)
keeps Blender's default.
"""


def apply_affects_fog(lamps, affects_fog):
    """Keep every object in ``lamps`` out of volume scatter when ``affects_fog`` is False."""
    if affects_fog is False:
        for lamp in lamps:
            lamp.visible_volume_scatter = False
