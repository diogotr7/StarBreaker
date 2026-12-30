from __future__ import annotations

from dataclasses import dataclass, field
import json
import math
import stat
from pathlib import Path
from typing import Any, Mapping

JsonDict = dict[str, Any]
Color3 = tuple[float, float, float]
Vec3 = tuple[float, float, float]
Vec4 = tuple[float, float, float, float]
Matrix4 = tuple[tuple[float, float, float, float], ...]

#: The ``version`` numbers of ``scene.json`` that this add-on reads ("Version of scene.json" in
#: ``docs/decomposed-export-contract.md``).
SCENE_VERSIONS = (1, 2)

_PACKAGE_BUNDLE_CACHE: dict[str, tuple[tuple[int, int, int], "PackageBundle"]] = {}


class UnknownSceneVersionError(ValueError):
    """A ``scene.json`` of a format that this add-on does not know (a plain message)."""


def _load_json(path: Path) -> JsonDict:
    with path.open("r", encoding="utf-8") as handle:
        data = json.load(handle)
    if not isinstance(data, dict):
        raise ValueError(f"Expected JSON object in {path}")
    return data


def _as_dict(value: Any) -> JsonDict:
    if isinstance(value, Mapping):
        return dict(value)
    return {}


def _as_str(value: Any) -> str | None:
    if value is None:
        return None
    return str(value)


def _as_bool(value: Any, default: bool = False) -> bool:
    if isinstance(value, bool):
        return value
    return default


def _as_float(value: Any, default: float = 0.0) -> float:
    if value is None:
        return default
    try:
        return float(value)
    except (TypeError, ValueError):
        return default


def _optional_float(value: Any) -> float | None:
    return None if value is None else float(value)


def _float_tuple(value: Any, length: int) -> tuple[float, ...]:
    if not isinstance(value, (list, tuple)):
        return tuple(0.0 for _ in range(length))
    items = list(value)[:length]
    while len(items) < length:
        items.append(0.0)
    return tuple(_as_float(item) for item in items)


def _matrix4(value: Any) -> Matrix4:
    rows = []
    if isinstance(value, (list, tuple)):
        rows = list(value)[:4]
    while len(rows) < 4:
        rows.append((0.0, 0.0, 0.0, 0.0))
    return tuple(tuple(float(item) for item in _float_tuple(row, 4)) for row in rows)  # type: ignore[return-value]


def _normalize_relative_path(path: str | None) -> str | None:
    if path is None:
        return None
    return path.replace("\\", "/").lstrip("/")


def _relative_path(path: str | None) -> Path | None:
    normalized = _normalize_relative_path(path)
    if normalized is None:
        return None
    return Path(normalized)


def _candidate_relative_paths(path: str | None) -> list[str]:
    normalized = _normalize_relative_path(path)
    if normalized is None:
        return []
    candidates = [normalized]
    for prefix in ("materials/", "meshes/", "textures/"):
        if normalized.lower().startswith(prefix):
            stripped = normalized[len(prefix):]
            if stripped.lower().startswith("data/"):
                candidates.append(stripped)
    return candidates


@dataclass(frozen=True)
class PaletteChannel:
    index: int
    name: str

    @classmethod
    def from_value(cls, value: Any) -> PaletteChannel | None:
        data = _as_dict(value)
        if not data:
            return None
        return cls(index=int(data.get("index", 0)), name=str(data.get("name", "")))


@dataclass(frozen=True)
class LayerChannelBinding:
    index: int
    channel: PaletteChannel

    @classmethod
    def from_value(cls, value: Any) -> LayerChannelBinding | None:
        data = _as_dict(value)
        channel = PaletteChannel.from_value(data.get("channel"))
        if channel is None:
            return None
        return cls(index=int(data.get("index", 0)), channel=channel)


@dataclass(frozen=True)
class PaletteRouting:
    material_channel: PaletteChannel | None
    layer_channels: list[LayerChannelBinding]

    @classmethod
    def from_value(cls, value: Any) -> PaletteRouting:
        data = _as_dict(value)
        layer_channels = [
            binding
            for binding in (LayerChannelBinding.from_value(item) for item in data.get("layer_channels", []))
            if binding is not None
        ]
        return cls(
            material_channel=PaletteChannel.from_value(data.get("material_channel")),
            layer_channels=layer_channels,
        )


@dataclass(frozen=True)
class FeatureFlags:
    tokens: list[str]
    has_decal: bool
    has_iridescence: bool
    has_parallax_occlusion_mapping: bool
    has_stencil_map: bool
    has_vertex_colors: bool

    @classmethod
    def from_value(cls, value: Any) -> FeatureFlags:
        data = _as_dict(value)
        return cls(
            tokens=[str(token) for token in data.get("tokens", [])],
            has_decal=_as_bool(data.get("has_decal")),
            has_iridescence=_as_bool(data.get("has_iridescence")),
            has_parallax_occlusion_mapping=_as_bool(data.get("has_parallax_occlusion_mapping")),
            has_stencil_map=_as_bool(data.get("has_stencil_map")),
            has_vertex_colors=_as_bool(data.get("has_vertex_colors")),
        )

    def _has_token(self, token: str) -> bool:
        """Phase 9: case-insensitive presence check on the raw token list.

        The decoded boolean fields above are promoted from engine
        feature-flag tokens by the exporter. For flags that the exporter
        does not currently promote (``USE_DAMAGE_MAP``, ``BLENDLAYER``,
        ``STENCIL_AS_STICKER``, ``USE_DETAIL_MAPS``, ``EMISSIVE_MAP``,
        ``SECONDARY_LAYER``, ``WEAR_LAYER``), the runtime falls back to
        scanning ``tokens`` directly.
        """
        upper = token.upper()
        for entry in self.tokens:
            if entry.upper() == upper:
                return True
        return False

    @property
    def has_damage_map(self) -> bool:
        return self._has_token("USE_DAMAGE_MAP")

    @property
    def has_detail_maps(self) -> bool:
        return self._has_token("USE_DETAIL_MAPS")

    @property
    def has_stencil_as_sticker(self) -> bool:
        return self._has_token("STENCIL_AS_STICKER")

    @property
    def has_blend_layer(self) -> bool:
        return self._has_token("BLENDLAYER")

    @property
    def has_emissive_map(self) -> bool:
        return self._has_token("EMISSIVE_MAP")

    @property
    def has_secondary_layer(self) -> bool:
        return self._has_token("SECONDARY_LAYER")

    @property
    def has_wear_layer(self) -> bool:
        return self._has_token("WEAR_LAYER")


@dataclass(frozen=True)
class TextureReference:
    role: str
    source_path: str | None
    export_path: str | None
    export_kind: str
    slot: str | None = None
    is_virtual: bool = False
    texture_identity: str | None = None
    alpha_semantic: str | None = None
    alpha_channel: str | None = None
    derived_from_texture_identity: str | None = None
    derived_from_semantic: str | None = None
    derived_from_channel: str | None = None
    value_channel: str | None = None
    value_transform: str | None = None
    packed_texture_format: str | None = None
    packed_channel_semantics: JsonDict | None = None
    constant_channel_values: JsonDict | None = None
    texture_transform: JsonDict | None = None

    @classmethod
    def from_value(cls, value: Any) -> TextureReference:
        data = _as_dict(value)
        return cls(
            role=str(data.get("role", "")),
            source_path=_normalize_relative_path(_as_str(data.get("source_path"))),
            export_path=_normalize_relative_path(_as_str(data.get("export_path"))),
            export_kind=str(data.get("export_kind", "source")),
            slot=_as_str(data.get("slot")),
            is_virtual=_as_bool(data.get("is_virtual")),
            texture_identity=_as_str(data.get("texture_identity")),
            alpha_semantic=_as_str(data.get("alpha_semantic")),
            alpha_channel=_as_str(data.get("alpha_channel")),
            derived_from_texture_identity=_as_str(data.get("derived_from_texture_identity")),
            derived_from_semantic=_as_str(data.get("derived_from_semantic")),
            derived_from_channel=_as_str(data.get("derived_from_channel")),
            value_channel=_as_str(data.get("value_channel")),
            value_transform=_as_str(data.get("value_transform")),
            packed_texture_format=_as_str(data.get("packed_texture_format")),
            packed_channel_semantics=_as_dict(data.get("packed_channel_semantics")) or None,
            constant_channel_values=_as_dict(data.get("constant_channel_values")) or None,
            texture_transform=_as_dict(data.get("texture_transform")) or None,
        )


@dataclass(frozen=True)
class LayerManifestEntry:
    index: int
    name: str | None
    source_material_path: str | None
    diffuse_export_path: str | None
    normal_export_path: str | None
    roughness_export_path: str | None
    roughness_texture: TextureReference | None
    texture_slots: list[TextureReference]
    palette_channel: PaletteChannel | None
    tint_color: Color3 | None
    wear_tint: Color3 | None
    uv_tiling: float | None
    gloss_mult: float | None
    wear_gloss: float | None
    layer_snapshot: JsonDict
    resolved_material: JsonDict
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> LayerManifestEntry:
        data = _as_dict(value)
        tint = data.get("tint_color")
        tint_color = None
        if isinstance(tint, (list, tuple)):
            tint_color = _float_tuple(tint, 3)  # type: ignore[assignment]
        wear_tint_value = data.get("wear_tint")
        wear_tint = None
        if isinstance(wear_tint_value, (list, tuple)):
            wear_tint = _float_tuple(wear_tint_value, 3)  # type: ignore[assignment]
        uv_tiling = data.get("uv_tiling")
        return cls(
            index=int(data.get("index", 0)),
            name=_as_str(data.get("name")),
            source_material_path=_normalize_relative_path(_as_str(data.get("source_material_path"))),
            diffuse_export_path=_normalize_relative_path(_as_str(data.get("diffuse_export_path"))),
            normal_export_path=_normalize_relative_path(_as_str(data.get("normal_export_path"))),
            roughness_export_path=_normalize_relative_path(_as_str(data.get("roughness_export_path"))),
            roughness_texture=TextureReference.from_value(data["roughness_texture"])
            if isinstance(data.get("roughness_texture"), dict)
            else None,
            texture_slots=[TextureReference.from_value(item) for item in data.get("texture_slots", [])],
            palette_channel=PaletteChannel.from_value(data.get("palette_channel")),
            tint_color=tint_color,
            wear_tint=wear_tint,
            uv_tiling=float(uv_tiling) if uv_tiling is not None else None,
            gloss_mult=float(data.get("gloss_mult")) if data.get("gloss_mult") is not None else None,
            wear_gloss=float(data.get("wear_gloss")) if data.get("wear_gloss") is not None else None,
            layer_snapshot=_as_dict(data.get("layer_snapshot")),
            resolved_material=_as_dict(data.get("resolved_material")),
            raw=data,
        )


@dataclass(frozen=True)
class SubmaterialRecord:
    index: int
    submaterial_name: str
    blender_material_name: str | None
    shader: str
    shader_family: str
    activation_state: str
    activation_reason: str
    decoded_feature_flags: FeatureFlags
    direct_textures: list[TextureReference]
    derived_textures: list[TextureReference]
    texture_slots: list[TextureReference]
    layer_manifest: list[LayerManifestEntry]
    palette_routing: PaletteRouting
    public_params: JsonDict
    variant_membership: JsonDict
    virtual_inputs: list[str]
    raw: JsonDict
    screen_effects: JsonDict = field(default_factory=dict)

    @classmethod
    def from_value(cls, value: Any) -> SubmaterialRecord:
        data = _as_dict(value)
        activation = _as_dict(data.get("activation_state"))
        return cls(
            index=int(data.get("index", 0)),
            submaterial_name=str(data.get("submaterial_name", "")),
            blender_material_name=_as_str(data.get("blender_material_name")),
            shader=str(data.get("shader", "")),
            shader_family=str(data.get("shader_family", "")),
            activation_state=str(activation.get("state", "active")),
            activation_reason=str(activation.get("reason", "visible")),
            decoded_feature_flags=FeatureFlags.from_value(data.get("decoded_feature_flags")),
            direct_textures=[TextureReference.from_value(item) for item in data.get("direct_textures", [])],
            derived_textures=[TextureReference.from_value(item) for item in data.get("derived_textures", [])],
            texture_slots=[TextureReference.from_value(item) for item in data.get("texture_slots", [])],
            layer_manifest=[LayerManifestEntry.from_value(item) for item in data.get("layer_manifest", [])],
            palette_routing=PaletteRouting.from_value(data.get("palette_routing")),
            public_params=_as_dict(data.get("public_params")),
            screen_effects=_as_dict(data.get("screen_effects")),
            variant_membership=_as_dict(data.get("variant_membership")),
            virtual_inputs=[str(item) for item in data.get("virtual_inputs", [])],
            raw=data,
        )


@dataclass(frozen=True)
class MaterialSidecar:
    geometry_path: str | None
    normalized_export_relative_path: str | None
    source_material_path: str | None
    palette_contract: JsonDict
    submaterials: list[SubmaterialRecord]
    raw: JsonDict

    @classmethod
    def from_file(cls, path: Path) -> MaterialSidecar:
        return cls.from_value(_load_json(path))

    @classmethod
    def from_value(cls, value: Any) -> MaterialSidecar:
        data = _as_dict(value)
        return cls(
            geometry_path=_normalize_relative_path(_as_str(data.get("geometry_path"))),
            normalized_export_relative_path=_normalize_relative_path(_as_str(data.get("normalized_export_relative_path"))),
            source_material_path=_normalize_relative_path(_as_str(data.get("source_material_path"))),
            palette_contract=_as_dict(data.get("palette_contract")),
            submaterials=[SubmaterialRecord.from_value(item) for item in data.get("submaterials", [])],
            raw=data,
        )


@dataclass(frozen=True)
class PaletteRecord:
    id: str
    source_name: str | None
    display_name: str | None
    primary: Color3
    secondary: Color3
    tertiary: Color3
    glass: Color3
    decal_red: Color3 | None
    decal_green: Color3 | None
    decal_blue: Color3 | None
    decal_texture: str | None
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> PaletteRecord:
        data = _as_dict(value)
        decal = _as_dict(data.get("decal"))
        decal_red = decal.get("red")
        decal_green = decal.get("green")
        decal_blue = decal.get("blue")
        return cls(
            id=str(data.get("id", "")),
            source_name=_as_str(data.get("source_name")),
            display_name=_as_str(data.get("display_name")),
            primary=_float_tuple(data.get("primary"), 3),  # type: ignore[arg-type]
            secondary=_float_tuple(data.get("secondary"), 3),  # type: ignore[arg-type]
            tertiary=_float_tuple(data.get("tertiary"), 3),  # type: ignore[arg-type]
            glass=_float_tuple(data.get("glass"), 3),  # type: ignore[arg-type]
            decal_red=_float_tuple(decal_red, 3) if isinstance(decal_red, (list, tuple)) else None,  # type: ignore[arg-type]
            decal_green=_float_tuple(decal_green, 3) if isinstance(decal_green, (list, tuple)) else None,  # type: ignore[arg-type]
            decal_blue=_float_tuple(decal_blue, 3) if isinstance(decal_blue, (list, tuple)) else None,  # type: ignore[arg-type]
            decal_texture=_normalize_relative_path(_as_str(decal.get("export_path") or decal.get("source_path"))),
            raw=data,
        )


@dataclass(frozen=True)
class LiveryRecord:
    id: str
    palette_id: str | None
    palette_source_name: str | None
    entity_names: list[str]
    material_sidecars: list[str]
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> LiveryRecord:
        data = _as_dict(value)
        return cls(
            id=str(data.get("id", "")),
            palette_id=_as_str(data.get("palette_id")),
            palette_source_name=_as_str(data.get("palette_source_name")),
            entity_names=[str(item) for item in data.get("entity_names", [])],
            material_sidecars=[
                normalized
                for normalized in (_normalize_relative_path(_as_str(item)) for item in data.get("material_sidecars", []))
                if normalized is not None
            ],
            raw=data,
        )


@dataclass(frozen=True)
class LightState:
    """A single CryEngine `<defaultState|auxiliaryState|...>` snapshot.

    See ``docs/star-citizen-lighting-research.md``. Values are copied verbatim
    from the exporter's ``states`` map and are used both to populate the
    light datablock at import time and to switch between states at runtime.
    """
    intensity_raw: float | None
    intensity_unit: str | None
    intensity_cd: float | None
    intensity_candela_proxy: float | None
    temperature: float | None
    use_temperature: bool | None
    color: Color3 | None
    light_style: int | None
    preset_tag: str | None

    @classmethod
    def from_value(cls, value: Any) -> LightState:
        data = _as_dict(value)
        return cls(
            intensity_raw=_optional_float(data.get("intensity_raw")),
            intensity_unit=_as_str(data.get("intensity_unit")),
            intensity_cd=_optional_float(data.get("intensity_cd")),
            intensity_candela_proxy=_optional_float(data.get("intensity_candela_proxy", data.get("intensity_cd"))),
            temperature=_optional_float(data.get("temperature")),
            use_temperature=bool(data["use_temperature"]) if data.get("use_temperature") is not None else None,
            color=_float_tuple(data["color"], 3) if data.get("color") is not None else None,  # type: ignore[arg-type]
            light_style=int(data["light_style"]) if data.get("light_style") is not None else None,
            preset_tag=_as_str(data.get("preset_tag")),
        )


@dataclass(frozen=True)
class LightStyle:
    """One engine light-style curve (scene.json ``light_styles``, WOR-2150).

    ``keyframes`` are the style's ``KeyFrameParams`` from ``Light.cfxb``
    ``technique LightStyles``; each keyframe is an intensity multiplier
    (a few styles write three numbers in a single keyframe).
    """
    speed: float | None
    keyframes: tuple[tuple[float, ...], ...]

    @property
    def blinks(self) -> bool:
        """The lamp goes dark for part of the cycle: the curve reaches 0 (contract)."""
        return len(self.keyframes) > 1 and any(all(v == 0.0 for v in frame) for frame in self.keyframes)

    @classmethod
    def from_value(cls, value: Any) -> LightStyle:
        data = _as_dict(value)
        return cls(
            speed=_optional_float(data.get("speed")),
            keyframes=tuple(tuple(float(v) for v in frame) for frame in data.get("keyframes", [])),
        )


@dataclass(frozen=True)
class LightRecord:
    name: str
    color: Color3 | None
    light_type: str | None
    semantic_light_kind: str | None
    intensity: float | None
    intensity_raw: float | None
    intensity_unit: str | None
    intensity_candela_proxy: float | None
    radius: float | None
    radius_m: float | None
    position: Vec3
    transform_basis: str | None
    rotation: Vec4
    direction_sc: Vec3 | None
    inner_angle: float
    outer_angle: float
    projector_texture: str | None
    active_state: str | None
    states: dict[str, LightState]
    raw: JsonDict
    parent_node_name: str | None = None
    parent_local_position: Vec3 | None = None
    parent_local_rotation: Vec4 | None = None

    @classmethod
    def from_value(cls, value: Any) -> LightRecord:
        data = _as_dict(value)
        states_raw = _as_dict(data.get("states")) or {}
        states = {
            str(name): LightState.from_value(payload)
            for name, payload in states_raw.items()
        }
        return cls(
            name=str(data.get("name", "")),
            color=_float_tuple(data["color"], 3) if data.get("color") is not None else None,  # type: ignore[arg-type]
            light_type=_as_str(data.get("light_type")),
            semantic_light_kind=_as_str(data.get("semantic_light_kind")),
            intensity=_optional_float(data.get("intensity")),
            intensity_raw=_optional_float(data.get("intensity_raw")),
            intensity_unit=_as_str(data.get("intensity_unit")),
            intensity_candela_proxy=_optional_float(data.get("intensity_candela_proxy", data.get("intensity"))),
            radius=_optional_float(data.get("radius")),
            radius_m=_optional_float(data.get("radius_m", data.get("radius"))),
            position=_float_tuple(data.get("position"), 3),  # type: ignore[arg-type]
            transform_basis=_as_str(data.get("transform_basis")),
            rotation=_float_tuple(data.get("rotation"), 4),  # type: ignore[arg-type]
            direction_sc=_float_tuple(data.get("direction_sc"), 3) if data.get("direction_sc") is not None else None,  # type: ignore[arg-type]
            inner_angle=_as_float(data.get("inner_angle")),
            outer_angle=_as_float(data.get("outer_angle")),
            projector_texture=_as_str(data.get("projector_texture")),
            active_state=_as_str(data.get("active_state")),
            states=states,
            raw=data,
            parent_node_name=_as_str(data.get("parent_node_name")),
            parent_local_position=_float_tuple(data["parent_local_position"], 3)
            if data.get("parent_local_position") is not None else None,
            parent_local_rotation=_float_tuple(data["parent_local_rotation"], 4)
            if data.get("parent_local_rotation") is not None else None,
        )


@dataclass(frozen=True)
class InteriorPlacementRecord:
    cgf_path: str | None
    material_path: str | None
    mesh_asset: str | None
    material_sidecar: str | None
    entity_class_guid: str | None
    transform: Matrix4
    raw: JsonDict
    ui_bindings: list[JsonDict] = field(default_factory=list)

    @classmethod
    def from_value(cls, value: Any) -> InteriorPlacementRecord:
        data = _as_dict(value)
        return cls(
            cgf_path=_normalize_relative_path(_as_str(data.get("cgf_path"))),
            material_path=_normalize_relative_path(_as_str(data.get("material_path"))),
            mesh_asset=_normalize_relative_path(_as_str(data.get("mesh_asset"))),
            material_sidecar=_normalize_relative_path(_as_str(data.get("material_sidecar"))),
            entity_class_guid=_as_str(data.get("entity_class_guid")),
            ui_bindings=[_as_dict(item) for item in data.get("ui_bindings", []) if _as_dict(item)],
            transform=_matrix4(data.get("transform")),
            raw=data,
        )


@dataclass(frozen=True)
class ProjectionBox:
    """The proved projection cube of a projector: ``[-half_extent, +half_extent]`` on each local axis."""

    half_extent: float
    evidence: str

    @classmethod
    def from_value(cls, value: Any) -> ProjectionBox | None:
        data = _as_dict(value)
        if data.get("half_extent") is None:
            return None
        return cls(half_extent=float(data["half_extent"]), evidence=str(data.get("evidence", "")))


@dataclass(frozen=True)
class ProjectorRecord:
    """One authored type-16 projector of an interior (``interiors[].projectors[]``).

    ``position``/``rotation_xyzw`` are in the SOC's CryEngine basis; the
    ``source_to_container_transform`` follows them (``None`` when absent: never a
    zero matrix). ``projection_box`` and ``material_sidecar`` are ``None`` when the
    exporter refused them or wrote an older scene (WOR-1064).
    """

    source_soc: str
    source_chunk_id: int
    record_offset: int
    position: Vec3
    rotation_xyzw: Vec4
    source_size: float
    material_path: str | None
    source_to_container_transform: Matrix4 | None
    projection_box: ProjectionBox | None
    material_sidecar: str | None
    refusals: tuple[str, ...]
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> ProjectorRecord:
        data = _as_dict(value)
        authored = _as_dict(data.get("authored"))
        transform = data.get("source_to_container_transform")
        return cls(
            source_soc=str(data.get("source_soc", "")),
            source_chunk_id=int(data.get("source_chunk_id", 0)),
            record_offset=int(authored.get("record_offset", 0)),
            position=_float_tuple(authored.get("position"), 3),  # type: ignore[arg-type]
            rotation_xyzw=_float_tuple(authored.get("rotation_xyzw"), 4),  # type: ignore[arg-type]
            source_size=_as_float(authored.get("source_size")),
            material_path=_as_str(authored.get("material_path")),
            source_to_container_transform=_matrix4(transform) if transform is not None else None,
            projection_box=ProjectionBox.from_value(data.get("projection_box")),
            material_sidecar=_normalize_relative_path(_as_str(data.get("material_sidecar"))),
            refusals=tuple(str(item) for item in data.get("refusals", []) or []),
            raw=data,
        )


@dataclass(frozen=True)
class EnvironmentProbeRecord:
    """One ``interiors[].environment_probes[]`` entry (contract: "Environment probes (WOR-1823)").

    ``position`` / ``rotation`` (``[w, x, y, z]``) are container-local in the frame of
    ``lights[]``; ``box_size_m`` is the box's full edge lengths in the probe frame. The cube
    paths are export-root relative ``.exr`` files in ``cube_layout``."""

    name: str
    position: Vec3
    rotation: Vec4
    box_size_m: Vec3
    attenuation_falloff_max: float
    active: bool
    runtime: bool
    active_state: str
    intensity: float
    color: Color3
    specular_multiplier: float
    sort_priority: int
    is_global: bool
    cubemap_source: str | None
    specular_cube: str | None
    diffuse_cube: str | None
    cube_layout: str | None
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> EnvironmentProbeRecord:
        data = _as_dict(value)
        color = data.get("color")
        return cls(
            name=str(data.get("name", "")),
            position=_float_tuple(data.get("position"), 3),  # type: ignore[arg-type]
            rotation=_float_tuple(data.get("rotation"), 4),  # type: ignore[arg-type]
            box_size_m=_float_tuple(data.get("box_size_m"), 3),  # type: ignore[arg-type]
            attenuation_falloff_max=_as_float(data.get("attenuation_falloff_max")),
            active=_as_bool(data.get("active")),
            runtime=_as_bool(data.get("runtime")),
            active_state=str(data.get("active_state") or ""),
            intensity=_as_float(data.get("intensity")),
            color=_float_tuple(color, 3) if color is not None else (1.0, 1.0, 1.0),  # type: ignore[arg-type]
            specular_multiplier=_as_float(data.get("specular_multiplier"), 1.0),
            sort_priority=int(_as_float(data.get("sort_priority"))),
            is_global=_as_bool(data.get("global")),
            cubemap_source=_as_str(data.get("cubemap_source")),
            specular_cube=_normalize_relative_path(_as_str(data.get("specular_cube"))),
            diffuse_cube=_normalize_relative_path(_as_str(data.get("diffuse_cube"))),
            cube_layout=_as_str(data.get("cube_layout")),
            raw=data,
        )


@dataclass(frozen=True)
class FogVolumeRecord:
    """One ``interiors[].fog_volumes[]`` entry (contract: "Fog volumes (WOR-1965)").

    ``position`` / ``rotation`` (``[w, x, y, z]``) / ``scale`` are container-local in the
    frame of ``lights[]``. ``params`` is the resolved ``FogVolumeComponentParams`` (DataCore
    field names, record defaults applied by the exporter); ``fog_volume_utils`` reads it."""

    name: str
    position: Vec3
    rotation: Vec4
    scale: Vec3
    params: JsonDict
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> FogVolumeRecord:
        data = _as_dict(value)
        scale = data.get("scale")
        return cls(
            name=str(data.get("name", "")),
            position=_float_tuple(data.get("position"), 3),  # type: ignore[arg-type]
            rotation=_float_tuple(data.get("rotation"), 4),  # type: ignore[arg-type]
            scale=_float_tuple(scale, 3) if scale is not None else (1.0, 1.0, 1.0),  # type: ignore[arg-type]
            params=_as_dict(data.get("params")),
            raw=data,
        )


@dataclass(frozen=True)
class InteriorContainerRecord:
    name: str
    parent_entity_name: str | None
    parent_node_name: str | None
    palette_id: str | None
    container_transform: Matrix4
    placements: list[InteriorPlacementRecord]
    lights: list[LightRecord]
    raw: JsonDict
    projectors: list[ProjectorRecord] = field(default_factory=list)
    environment_probes: list[EnvironmentProbeRecord] = field(default_factory=list)
    fog_volumes: list[FogVolumeRecord] = field(default_factory=list)

    @classmethod
    def from_value(cls, value: Any) -> InteriorContainerRecord:
        data = _as_dict(value)
        return cls(
            name=str(data.get("name", "")),
            parent_entity_name=_as_str(data.get("parent_entity_name")),
            parent_node_name=_as_str(data.get("parent_node_name")),
            palette_id=_as_str(data.get("palette_id")),
            container_transform=_matrix4(data.get("container_transform")),
            placements=[InteriorPlacementRecord.from_value(item) for item in data.get("placements", [])],
            lights=[LightRecord.from_value(item) for item in data.get("lights", [])],
            projectors=[ProjectorRecord.from_value(item) for item in data.get("projectors", []) or []],
            environment_probes=[
                EnvironmentProbeRecord.from_value(item) for item in data.get("environment_probes", []) or []
            ],
            fog_volumes=[FogVolumeRecord.from_value(item) for item in data.get("fog_volumes", []) or []],
            raw=data,
        )


@dataclass(frozen=True)
class SceneInstanceRecord:
    entity_name: str
    geometry_path: str | None
    material_path: str | None
    material_sidecar: str | None
    mesh_asset: str | None
    palette_id: str | None
    lights: list[LightRecord] = field(default_factory=list)
    ui_bindings: list[JsonDict] = field(default_factory=list)
    parent_entity_name: str | None = None
    parent_node_name: str | None = None
    source_transform_basis: str | None = None
    local_transform_sc: Matrix4 | None = None
    resolved_no_rotation: bool = False
    no_rotation: bool = False
    offset_position: Vec3 = (0.0, 0.0, 0.0)
    offset_rotation: Vec3 = (0.0, 0.0, 0.0)
    detach_direction: Vec3 = (0.0, 0.0, 0.0)
    port_flags: str = ""
    raw: JsonDict = field(default_factory=dict, repr=False)

    @classmethod
    def from_value(cls, value: Any) -> SceneInstanceRecord:
        data = _as_dict(value)
        return cls(
            entity_name=str(data.get("entity_name", "")),
            geometry_path=_normalize_relative_path(_as_str(data.get("geometry_path"))),
            material_path=_normalize_relative_path(_as_str(data.get("material_path"))),
            material_sidecar=_normalize_relative_path(_as_str(data.get("material_sidecar"))),
            mesh_asset=_normalize_relative_path(_as_str(data.get("mesh_asset"))),
            palette_id=_as_str(data.get("palette_id")),
            lights=[LightRecord.from_value(item) for item in data.get("lights", [])],
            ui_bindings=[_as_dict(item) for item in data.get("ui_bindings", []) if _as_dict(item)],
            parent_entity_name=_as_str(data.get("parent_entity_name")),
            parent_node_name=_as_str(data.get("parent_node_name")),
            source_transform_basis=_as_str(data.get("source_transform_basis")),
            local_transform_sc=_matrix4(data.get("local_transform_sc")) if data.get("local_transform_sc") is not None else None,
            resolved_no_rotation=_as_bool(data.get("resolved_no_rotation")),
            no_rotation=_as_bool(data.get("no_rotation")),
            offset_position=_float_tuple(data.get("offset_position"), 3),  # type: ignore[arg-type]
            offset_rotation=_float_tuple(data.get("offset_rotation"), 3),  # type: ignore[arg-type]
            detach_direction=_float_tuple(data.get("detach_direction"), 3),  # type: ignore[arg-type]
            port_flags=_as_str(data.get("port_flags")) or "",
            raw=data,
        )


@dataclass(frozen=True)
class PackageRule:
    package_dir: str
    shared_asset_root: str
    normalized_p4k_relative_paths: bool
    paths_are_relative_to_export_root: bool
    root: str
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> PackageRule:
        data = _as_dict(value)
        return cls(
            package_dir=str(data.get("package_dir", "Packages")),
            shared_asset_root=str(data.get("shared_asset_root", "Data")),
            normalized_p4k_relative_paths=_as_bool(data.get("normalized_p4k_relative_paths")),
            paths_are_relative_to_export_root=_as_bool(data.get("paths_are_relative_to_export_root"), True),
            root=str(data.get("root", "caller_selected_export_root")),
            raw=data,
        )


@dataclass(frozen=True)
class EngineGlowControlTarget:
    entity_name: str | None
    geometry_path: str | None
    mesh_asset: str | None
    material_sidecar: str | None
    source_material_index: int
    submaterial_name: str | None
    blender_material_name: str | None

    @classmethod
    def from_value(cls, value: Any) -> EngineGlowControlTarget | None:
        data = _as_dict(value)
        sidecar = _normalize_relative_path(_as_str(data.get("material_sidecar")))
        if sidecar is None:
            return None
        return cls(
            entity_name=_as_str(data.get("entity_name")),
            geometry_path=_normalize_relative_path(_as_str(data.get("geometry_path"))),
            mesh_asset=_normalize_relative_path(_as_str(data.get("mesh_asset"))),
            material_sidecar=sidecar,
            source_material_index=int(data.get("source_material_index", 0)),
            submaterial_name=_as_str(data.get("submaterial_name")),
            blender_material_name=_as_str(data.get("blender_material_name")),
        )


@dataclass(frozen=True)
class EngineGlowControl:
    label: str
    units: str
    min_strength: float
    max_strength: float
    default_strength: float
    targets: list[EngineGlowControlTarget]
    raw: JsonDict

    @classmethod
    def from_value(cls, value: Any) -> EngineGlowControl | None:
        data = _as_dict(value)
        if not data:
            return None
        targets = [
            target
            for target in (EngineGlowControlTarget.from_value(item) for item in data.get("targets", []))
            if target is not None
        ]
        if not targets:
            return None
        return cls(
            label=str(data.get("label", "Engine Glow")),
            units=str(data.get("units", "emission_strength")),
            min_strength=float(data.get("min_strength", data.get("min_percent", 0.0))),
            max_strength=float(data.get("max_strength", data.get("max_percent", 200.0))),
            default_strength=float(data.get("default_strength", data.get("default_percent", 3.0))),
            targets=targets,
            raw=data,
        )


@dataclass(frozen=True)
class SkyboxWorldRecord:
    """A package's linear-radiance environment in the scene frame."""

    environment: str
    strength: float

    @classmethod
    def from_value(cls, value: Any) -> SkyboxWorldRecord | None:
        data = _as_dict(value)
        if data.get("kind") != "skybox" or data.get("projection") != "equirectangular":
            return None
        environment = _normalize_relative_path(_as_str(data.get("environment")))
        strength = data.get("strength")
        if not environment or not environment.lower().startswith("data/") or ".." in environment.split("/"):
            raise ValueError("Skybox world needs an export-root-relative path under Data/")
        if not isinstance(strength, (int, float)) or isinstance(strength, bool):
            raise ValueError("Skybox world needs a numeric strength")
        if not math.isfinite(strength) or strength < 0:
            raise ValueError("Skybox world strength must be finite and nonnegative")
        return cls(environment=environment, strength=float(strength))


@dataclass(frozen=True)
class SceneManifest:
    children: list[SceneInstanceRecord]
    interiors: list[InteriorContainerRecord]
    package_rule: PackageRule
    root_entity: SceneInstanceRecord
    engine_glow_control: EngineGlowControl | None
    version: int
    raw: JsonDict
    world: SkyboxWorldRecord | None = None
    light_styles: dict[int, LightStyle] = field(default_factory=dict)
    # Why the exporter wrote no styles (WOR-2568), e.g. an unknown shader
    # cache version; None when the table is complete.
    light_styles_skipped: str | None = None

    @classmethod
    def from_file(cls, path: Path) -> SceneManifest:
        data = _load_json(path)
        version = data.get("version", 1)  # a file with no number is from before the check
        if type(version) is not int or version not in SCENE_VERSIONS:
            raise UnknownSceneVersionError(
                f"{path} has version {version!r}; this add-on reads versions {' and '.join(map(str, SCENE_VERSIONS))}. "
                "Update the add-on, or export again with the StarBreaker program of the same release as the add-on"
            )
        return cls.from_value(data)

    @classmethod
    def from_value(cls, value: Any) -> SceneManifest:
        data = _as_dict(value)
        controls = _as_dict(data.get("controls"))
        return cls(
            children=[SceneInstanceRecord.from_value(item) for item in data.get("children", [])],
            interiors=[InteriorContainerRecord.from_value(item) for item in data.get("interiors", [])],
            package_rule=PackageRule.from_value(data.get("package_rule")),
            root_entity=SceneInstanceRecord.from_value(data.get("root_entity")),
            engine_glow_control=EngineGlowControl.from_value(controls.get("engine_glow")),
            version=int(data.get("version", 1)),
            raw=data,
            world=SkyboxWorldRecord.from_value(data.get("world")),
            light_styles={
                int(style_id): LightStyle.from_value(style)
                for style_id, style in _as_dict(data.get("light_styles")).items()
            },
            light_styles_skipped=data.get("light_styles_skipped"),
        )


def infer_export_root(scene_path: Path, package_dir: str) -> Path:
    package_parts = Path(package_dir).parts
    if package_parts:
        package_root_name = package_parts[0].casefold()
        for ancestor in scene_path.resolve().parent.parents:
            if ancestor.name.casefold() == package_root_name:
                return ancestor.parent

    export_root = scene_path.resolve().parent
    if package_parts and export_root.name.casefold() != package_parts[-1].casefold():
        export_root = export_root.parent
    for _ in package_parts:
        export_root = export_root.parent
    return export_root


@dataclass(frozen=True)
class PaintPartRecord:
    """The attached parts of the ship that share one file and one palette in a paint."""
    #: Indices in ``children`` of scene.json.
    children: tuple[int, ...]
    #: ``None``: the parts keep their file from scene.json.
    material_sidecar: str | None
    #: ``None``: the parts draw with the ``DefaultPalette`` of their file.
    palette_id: str | None

    @classmethod
    def from_value(cls, value: Any) -> PaintPartRecord:
        data = _as_dict(value)
        return cls(
            children=tuple(child for child in data.get("children") or () if type(child) is int),
            material_sidecar=_normalize_relative_path(_as_str(data.get("material_sidecar"))),
            palette_id=_as_str(data.get("palette_id")) or None,
        )


@dataclass(frozen=True)
class PaintVariantRecord:
    """One paint cosmetic variant exported from a SubGeometry entry."""
    palette_id: str
    exterior_material_sidecar: str | None
    subgeometry_tag: str | None = None
    display_name: str | None = None
    parts: tuple[PaintPartRecord, ...] = ()

    @classmethod
    def from_value(cls, value: Any) -> PaintVariantRecord | None:
        data = _as_dict(value)
        palette_id = _as_str(data.get("palette_id"))
        if not palette_id:
            return None
        return cls(
            palette_id=palette_id,
            exterior_material_sidecar=_normalize_relative_path(_as_str(data.get("exterior_material_sidecar"))),
            subgeometry_tag=_as_str(data.get("subgeometry_tag")),
            display_name=_as_str(data.get("display_name")),
            parts=tuple(PaintPartRecord.from_value(part) for part in data.get("parts") or ()),
        )


@dataclass
class PackageBundle:
    export_root: Path
    scene_path: Path
    scene: SceneManifest
    palettes: dict[str, PaletteRecord]
    liveries: dict[str, LiveryRecord]
    paints: dict[str, PaintVariantRecord]
    #: Sidecar path -> (file mtime, sidecar, check round of the last mtime check).
    _material_cache: dict[str, tuple[int, MaterialSidecar, int]] = field(default_factory=dict, repr=False)
    #: ``load`` starts a new round: each round checks a sidecar file one time.
    _check_round: int = field(default=0, repr=False)
    _path_index: dict[str, Path] | None = field(default=None, repr=False)
    _resolve_cache: dict[str, Path | None] = field(default_factory=dict, repr=False)

    @classmethod
    def load(cls, scene_path: str | Path) -> PackageBundle:
        scene_path = Path(scene_path).resolve()
        cache_key = str(scene_path)
        manifest_signature = _package_bundle_manifest_signature(scene_path)
        cached = _PACKAGE_BUNDLE_CACHE.get(cache_key)
        if cached is not None and cached[0] == manifest_signature:
            cached[1]._check_round += 1
            return cached[1]
        if not scene_path.is_file():
            raise FileNotFoundError(f"Scene manifest not found: {scene_path}")
        scene = SceneManifest.from_file(scene_path)
        export_root = infer_export_root(scene_path, scene.package_rule.package_dir)

        palettes_path = scene_path.with_name("palettes.json")
        liveries_path = scene_path.with_name("liveries.json")
        paints_path = scene_path.with_name("paints.json")
        if not palettes_path.is_file():
            raise FileNotFoundError(f"Required palettes manifest not found: {palettes_path}")
        if not liveries_path.is_file():
            raise FileNotFoundError(f"Required liveries manifest not found: {liveries_path}")

        palettes_data = _load_json(palettes_path)
        liveries_data = _load_json(liveries_path)

        palettes = {
            palette.id: palette
            for palette in (PaletteRecord.from_value(item) for item in palettes_data.get("palettes", []))
        }
        liveries = {
            livery.id: livery
            for livery in (LiveryRecord.from_value(item) for item in liveries_data.get("liveries", []))
        }
        # paints.json is optional — older exports won't have it.
        paints: dict[str, PaintVariantRecord] = {}
        if paints_path.is_file():
            paints_data = _load_json(paints_path)
            for item in paints_data.get("paint_variants", []):
                record = PaintVariantRecord.from_value(item)
                if record is not None:
                    paints[record.palette_id] = record
        bundle = cls(
            export_root=export_root,
            scene_path=scene_path,
            scene=scene,
            palettes=palettes,
            liveries=liveries,
            paints=paints,
        )
        _PACKAGE_BUNDLE_CACHE[cache_key] = (manifest_signature, bundle)
        return bundle

    @property
    def package_name(self) -> str:
        return self.scene_path.parent.name

    def resolve_path(self, relative_path: str | None) -> Path | None:
        # Memoised per candidate string: an import resolves the same handful of
        # relative paths thousands of times and each miss costs a stat() plus a
        # dict lookup. A file that appears mid-import is not picked up — the
        # export tree is static while the addon reads it.
        path_index = None
        for candidate in _candidate_relative_paths(relative_path):
            if candidate in self._resolve_cache:
                cached = self._resolve_cache[candidate]
                if cached is not None:
                    return cached
                continue
            direct = self.export_root / Path(candidate)
            if direct.exists():
                self._resolve_cache[candidate] = direct
                return direct
            if path_index is None:
                path_index = self._build_path_index()
            resolved = path_index.get(candidate.lower())
            self._resolve_cache[candidate] = resolved
            if resolved is not None:
                return resolved
        return None

    def load_material_sidecar(self, relative_path: str | None) -> MaterialSidecar | None:
        normalized = _normalize_relative_path(relative_path)
        if normalized is None:
            return None
        # The glow and decal controls ask for the sidecar of each object: thousands of calls for about a
        # hundred files. Each file is checked one time in a round (``load``), because a
        # ``stat`` costs about 1 ms on a network or FUSE disk.
        cached = self._material_cache.get(normalized)
        if cached is not None and cached[2] == self._check_round:
            return cached[1]
        resolved = self.resolve_path(normalized)
        try:
            status = resolved.stat() if resolved is not None else None
        except OSError:
            status = None
        if status is None or not stat.S_ISREG(status.st_mode):
            self._material_cache.pop(normalized, None)
            return None
        if cached is not None and cached[0] == status.st_mtime_ns:
            self._material_cache[normalized] = (cached[0], cached[1], self._check_round)
            return cached[1]
        sidecar = MaterialSidecar.from_file(resolved)
        self._material_cache[normalized] = (status.st_mtime_ns, sidecar, self._check_round)
        return sidecar

    def _build_path_index(self) -> dict[str, Path]:
        if self._path_index is not None:
            return self._path_index
        self._path_index = {}
        for candidate in self.export_root.rglob("*"):
            if not candidate.is_file():
                continue
            relative = candidate.relative_to(self.export_root).as_posix().lower()
            self._path_index.setdefault(relative, candidate)
        return self._path_index


def _package_bundle_manifest_signature(scene_path: Path) -> tuple[int, int, int, int]:
    manifest_paths = (
        scene_path,
        scene_path.with_name("palettes.json"),
        scene_path.with_name("liveries.json"),
        scene_path.with_name("paints.json"),
    )
    signature: list[int] = []
    for path in manifest_paths:
        try:
            signature.append(path.stat().st_mtime_ns)
        except FileNotFoundError:
            signature.append(-1)
    return tuple(signature)
