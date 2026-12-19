from array import array


DECAL_COORDINATES = "starbreaker_decal_coordinates"


def decode_decal_coordinates(rgba):
    r, g, b = (int(value * 255 + 0.5) for value in rgba[:3])
    packed = (r << 16) | (g << 8) | b
    return (((packed >> 12) & 4095) / 4095 * 4 - 0.5,
            (packed & 4095) / 4095 * 4 - 0.5, 0.0)


def diffuse_decal_texture(submaterial):
    if submaterial.shader_family != "LayerBlend_V2":
        return None
    tokens = {t.upper() for t in submaterial.decoded_feature_flags.tokens}
    if "DECALS" not in tokens or "WEAR_DIRT_AO_VERTEX" in tokens:
        return None
    return next((t for t in submaterial.texture_slots if t.slot == "TexSlot9" and t.export_path), None)


def prepare_decal_coordinates(obj, sidecar):
    if not any(diffuse_decal_texture(s) is not None for s in sidecar.submaterials):
        return False
    mesh = obj.data
    colors = mesh.color_attributes.get("Color")
    if colors is None:
        return False
    if mesh.library is not None:
        mesh = mesh.copy()
        obj.data = mesh
        colors = mesh.color_attributes["Color"]
    values = array("f", [0]) * (len(colors.data) * 4)
    colors.data.foreach_get("color_srgb", values)
    coords = array("f")
    for i in range(0, len(values), 4):
        coords.extend(decode_decal_coordinates(values[i:i + 4]))
    attribute = mesh.attributes.get(DECAL_COORDINATES)
    if attribute is None:
        attribute = mesh.attributes.new(DECAL_COORDINATES, "FLOAT_VECTOR", colors.domain)
    attribute.data.foreach_set("vector", coords)
    return True


