from __future__ import annotations

from dataclasses import replace
from pathlib import Path
import os
import subprocess
import sys
import unittest


ADDON_ROOT = Path(__file__).resolve().parents[1]
STARBREAKER_ROOT = ADDON_ROOT.parent
REPO_ROOT = Path(os.environ.get("STARBREAKER_TEST_WORKSPACE", STARBREAKER_ROOT.parent))

sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.manifest import InteriorContainerRecord, LightRecord, LightState, MaterialSidecar, PackageBundle, SceneInstanceRecord, SceneManifest, TextureReference, UnknownSceneVersionError, infer_export_root


_STARBREAKER_BIN = STARBREAKER_ROOT / "target/debug/starbreaker"


def _existing_path(*candidates: str) -> "Path":
    for c in candidates:
        p = REPO_ROOT / c
        if p.is_file():
            return p
    return REPO_ROOT / candidates[-1]


def _ensure_argo_mole_exported() -> None:
    key = REPO_ROOT / "ships/Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_interior_TEX0.materials.json"
    if key.is_file():
        return
    if not _STARBREAKER_BIN.is_file():
        return
    subprocess.run(
        [str(_STARBREAKER_BIN), "entity", "export", "ARGO_MOLE", str(REPO_ROOT / "ships"), "--kind", "decomposed", "--lod", "0"],
        check=False,
        capture_output=True,
    )


_ensure_argo_mole_exported()

ARGO_SCENE = _existing_path(
    "ships/Packages/ARGO MOLE_LOD0_TEX0/scene.json",
    "ships/Packages/ARGO MOLE/scene.json",
)
VULTURE_SCENE = _existing_path(
    "ships/Packages/DRAK Vulture_LOD0_TEX0/scene.json",
    "ships/Packages/Drake Vulture/scene.json",
)
ARGO_INTERIOR = REPO_ROOT / "ships/Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_interior_TEX0.materials.json"
ARGO_CORAMOR = REPO_ROOT / "ships/Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_coramor_TEX0.materials.json"
COMPONENT_MASTER = REPO_ROOT / "ships/Data/Materials/vehicles/components/component_master_01_TEX0.materials.json"


_requires_argo_fixture = unittest.skipUnless(
    ARGO_SCENE.is_file() and ARGO_CORAMOR.is_file() and COMPONENT_MASTER.is_file(),
    "ARGO MOLE fixtures not present; skipping manifest test",
)


class ManifestTests(unittest.TestCase):
    def test_export_root_inference_matches_fixture_layout(self) -> None:
        export_root = infer_export_root(ARGO_SCENE, "Packages/ARGO MOLE")
        self.assertEqual(export_root, REPO_ROOT / "ships")

    def test_export_root_inference_tolerates_mismatched_package_basename(self) -> None:
        export_root = infer_export_root(VULTURE_SCENE, "Packages/DRAK Vulture_LOD0_TEX0")
        self.assertEqual(export_root, REPO_ROOT / "ships")

    @_requires_argo_fixture
    def test_package_bundle_loads_real_fixture_manifests(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        self.assertIn("ARGO MOLE", package.package_name)  # folder: ARGO MOLE_LOD0_TEX0
        self.assertEqual(package.scene.root_entity.entity_name, "EntityClassDefinition.ARGO_MOLE")
        self.assertGreater(len(package.scene.children), 10)
        self.assertIn("palette/argo_mole", package.palettes)
        self.assertIn("palette/default", package.liveries)

    @_requires_argo_fixture
    def test_package_bundle_resolves_and_caches_material_sidecars(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        sidecar = package.load_material_sidecar("Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_interior_TEX0.materials.json")
        self.assertIsNotNone(sidecar)
        second = package.load_material_sidecar("Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_interior_TEX0.materials.json")
        self.assertIs(sidecar, second)

        cargo_pod = package.resolve_path("Data/Objects/Spaceships/Ships/misc/Prospector/MISC_Prospector_Cargo_Pod_Collapsed_LOD0.glb")
        self.assertIsNotNone(cargo_pod)
        self.assertTrue(cargo_pod.is_file())

    @_requires_argo_fixture
    def test_material_sidecar_preserves_layer_and_virtual_input_contract(self) -> None:
        interior = MaterialSidecar.from_file(ARGO_CORAMOR)
        self.assertIsNotNone(interior.source_material_path)
        self.assertTrue(interior.submaterials)
        ui_plane = next(submaterial for submaterial in interior.submaterials if submaterial.shader_family == "UIPlane")
        self.assertEqual(ui_plane.submaterial_name, "int_rtt_hud")
        self.assertIn("$RenderToTexture", ui_plane.virtual_inputs)

        component = MaterialSidecar.from_file(COMPONENT_MASTER)
        layered = next(
            submaterial
            for submaterial in component.submaterials
            if submaterial.shader_family == "LayerBlend_V2"
            and any(layer.palette_channel is not None for layer in submaterial.layer_manifest)
        )
        self.assertTrue(layered.layer_manifest)
        palette_layer = next(layer for layer in layered.layer_manifest if layer.palette_channel is not None)
        self.assertEqual(palette_layer.palette_channel.name, "primary")

    def test_material_sidecar_parses_screen_effects_contract(self) -> None:
        sidecar = MaterialSidecar.from_value(
            {
                "submaterials": [
                    {
                        "index": 0,
                        "shader_family": "UIPlane",
                        "screen_effects": {
                            "apply_crt": True,
                            "source": "screen_pixel_layout",
                            "pixel_layout_slot": "TexSlot17",
                            "pixel_grid_tiling": {"x": 300.0, "y": 120.0},
                        },
                    }
                ]
            }
        )

        self.assertTrue(sidecar.submaterials[0].screen_effects["apply_crt"])
        self.assertEqual(sidecar.submaterials[0].screen_effects["pixel_layout_slot"], "TexSlot17")
        self.assertEqual(sidecar.submaterials[0].screen_effects["pixel_grid_tiling"]["x"], 300.0)

    def test_material_sidecar_loads_with_and_without_a_record_key(self) -> None:
        old = {"index": 3, "submaterial_name": "paint", "shader_family": "Illum", "public_params": {"Glow": 0.5}}
        new = {**old, "record_key": "00112233445566778899aabbccddeeff"}
        without, with_key = (
            MaterialSidecar.from_value({"version": 2, "submaterials": [record]}).submaterials[0]
            for record in (old, new)
        )

        self.assertEqual(replace(with_key, raw=old), without)

    def test_light_record_preserves_type_for_decomposed_runtime(self) -> None:
        light = LightRecord.from_value(
            {
                "name": "Light-1",
                "color": [1.0, 0.5, 0.25],
                "light_type": "Projector",
                "intensity": 123.0,
                "radius": 7.5,
                "position": [1.0, 2.0, 3.0],
                "rotation": [1.0, 0.0, 0.0, 0.0],
                "inner_angle": 18.0,
                "outer_angle": 24.0,
            }
        )
        self.assertEqual(light.light_type, "Projector")
        self.assertEqual(light.outer_angle, 24.0)

    def test_light_record_parses_projector_texture(self) -> None:
        light = LightRecord.from_value(
            {
                "name": "Light-Gobo",
                "color": [1.0, 1.0, 1.0],
                "light_type": "Spot",
                "intensity": 10.0,
                "projector_texture": "Data/Textures/lights/generic/spot_075.dds",
            }
        )
        self.assertEqual(light.projector_texture, "Data/Textures/lights/generic/spot_075.dds")

        light_none = LightRecord.from_value(
            {
                "name": "Light-Plain",
                "color": [1.0, 1.0, 1.0],
                "light_type": "Point",
                "intensity": 10.0,
            }
        )
        self.assertIsNone(light_none.projector_texture)

    def test_light_record_parses_additive_semantic_fields(self) -> None:
        light = LightRecord.from_value(
            {
                "name": "Light-Semantic",
                "color": [1.0, 1.0, 1.0],
                "light_type": "Projector",
                "semantic_light_kind": "spot",
                "intensity": 200.0,
                "intensity_raw": 1.0,
                "intensity_unit": "cryengine_authored_intensity",
                "intensity_candela_proxy": 200.0,
                "radius": 1000.0,
                "radius_m": 1000.0,
                "position": [0.0, 0.0, 0.0],
                "transform_basis": "cryengine_z_up",
                "rotation": [1.0, 0.0, 0.0, 0.0],
                "direction_sc": [1.0, 0.0, 0.0],
            }
        )

        self.assertEqual(light.semantic_light_kind, "spot")
        self.assertEqual(light.intensity_raw, 1.0)
        self.assertEqual(light.intensity_unit, "cryengine_authored_intensity")
        self.assertEqual(light.intensity_candela_proxy, 200.0)
        self.assertEqual(light.radius_m, 1000.0)
        self.assertEqual(light.transform_basis, "cryengine_z_up")
        self.assertEqual(light.direction_sc, (1.0, 0.0, 0.0))

    def test_scene_instance_record_parses_additive_transform_fields(self) -> None:
        instance = SceneInstanceRecord.from_value(
            {
                "entity_name": "Child-A",
                "mesh_asset": "Data/Objects/Ships/Test/child.glb",
                "source_transform_basis": "cryengine_z_up",
                "local_transform_sc": [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [1.0, 2.0, 3.0, 1.0],
                ],
                "resolved_no_rotation": True,
                "offset_position": [1.0, 2.0, 3.0],
                "offset_rotation": [0.0, 90.0, 0.0],
            }
        )

        self.assertEqual(instance.source_transform_basis, "cryengine_z_up")
        self.assertIsNotNone(instance.local_transform_sc)
        self.assertEqual(instance.local_transform_sc[3], (1.0, 2.0, 3.0, 1.0))
        self.assertTrue(instance.resolved_no_rotation)

    def test_interior_container_accepts_source_projectors_without_meshes(self) -> None:
        # Synthetic source metadata is intentionally ignored by the renderer.
        container = InteriorContainerRecord.from_value({
            "name": "synthetic", "placements": [], "lights": [],
            "projectors": [{
                "source_soc": "synthetic.soc", "source_chunk_id": 71,
                "authored": {"position": [3.25, -7.5, 2.125], "source_size": 2.5},
                "refusals": ["projector_unknown_fields", "projector_receiver_composition_unavailable"],
            }],
            "projector_refusals": [{
                "source_soc": "synthetic.soc", "source_chunk_id": 71,
                "refusal": {"record_offset": 77, "reason": "synthetic_refusal"},
            }],
        })
        self.assertEqual(container.name, "synthetic")
        self.assertEqual(container.placements, [])
        self.assertEqual(container.lights, [])

    def test_interior_container_parses_child_parent_fields(self) -> None:
        interior = InteriorContainerRecord.from_value(
            {
                "name": "command_module_interior",
                "parent_entity_name": "DRAK_Command_Module",
                "parent_node_name": "drak_command_module",
                "container_transform": [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ],
                "placements": [],
                "lights": [],
            }
        )

        self.assertEqual(interior.parent_entity_name, "DRAK_Command_Module")
        self.assertEqual(interior.parent_node_name, "drak_command_module")

    def test_scene_manifest_parses_engine_glow_controls(self) -> None:
        manifest = SceneManifest.from_value(
            {
                "version": 1,
                "root_entity": {"entity_name": "Root"},
                "package_rule": {"package_dir": "Packages/Test", "shared_asset_root": "Data"},
                "children": [],
                "interiors": [],
                "controls": {
                    "engine_glow": {
                        "label": "Engine Glow",
                        "units": "emission_strength",
                        "min_strength": 0,
                        "max_strength": 200,
                        "default_strength": 3,
                        "targets": [
                            {
                                "entity_name": "Test_Thruster",
                                "geometry_path": "Data/Objects/Ships/Test/thruster.cga",
                                "mesh_asset": "Data/Objects/Ships/Test/thruster_LOD0.blend",
                                "material_sidecar": "Data/Objects/Ships/Test/root.materials.json",
                                "source_material_index": 4,
                                "submaterial_name": "Glow_Thrusters",
                            }
                        ],
                    }
                },
            }
        )
        self.assertIsNotNone(manifest.engine_glow_control)
        assert manifest.engine_glow_control is not None
        self.assertEqual(manifest.engine_glow_control.default_strength, 3.0)
        self.assertEqual(
            manifest.engine_glow_control.targets[0].geometry_path,
            "Data/Objects/Ships/Test/thruster.cga",
        )
        self.assertEqual(
            manifest.engine_glow_control.targets[0].mesh_asset,
            "Data/Objects/Ships/Test/thruster_LOD0.blend",
        )
        self.assertEqual(manifest.engine_glow_control.targets[0].source_material_index, 4)

    def test_light_state_preserves_unknown_source_values(self) -> None:
        light = LightRecord.from_value({"color": None, "radius": None, "intensity": None,
                                       "intensity_raw": None, "affect_gi": None,
                                       "affect_gi_mode": "FutureMode"})
        self.assertIsNone(light.color)
        self.assertIsNone(light.radius)
        self.assertIsNone(light.intensity)
        self.assertIsNone(light.intensity_raw)
        self.assertIsNone(light.raw["affect_gi"])
        self.assertEqual(light.raw["affect_gi_mode"], "FutureMode")
        state = LightState.from_value({"intensity_raw": None, "temperature": None,
                                       "intensity_cd": None, "intensity_candela_proxy": None})
        self.assertIsNone(state.intensity_raw)
        self.assertIsNone(state.intensity_cd)
        self.assertIsNone(state.intensity_candela_proxy)
        self.assertIsNone(state.temperature)
        self.assertIsNone(state.use_temperature)
        self.assertIsNone(state.light_style)
        self.assertIsNone(state.color)

    def test_light_styles_blink_when_the_curve_reaches_zero(self) -> None:
        # WOR-2149: synthetic curves (contract: `light_styles`, WOR-2150).
        scene = SceneManifest.from_value(
            {
                "root_entity": {},
                "light_styles": {
                    "1": {"speed": None, "keyframes": [[1.0]]},
                    "2": {"speed": 10.0, "keyframes": [[0.25], [0.0], [0.0]]},
                    "3": {"speed": 10.0, "keyframes": [[0.25], [1.0], [0.5]]},
                    "4": {"speed": None, "keyframes": [[0.0, 0.5, 1.0]]},
                },
            }
        )
        self.assertEqual(scene.light_styles[2].speed, 10.0)
        self.assertEqual(scene.light_styles[2].keyframes, ((0.25,), (0.0,), (0.0,)))
        self.assertEqual(
            {style_id: style.blinks for style_id, style in scene.light_styles.items()},
            {1: False, 2: True, 3: False, 4: False},
        )
        self.assertEqual(SceneManifest.from_value({"root_entity": {}}).light_styles, {})

    def test_light_styles_skipped_reads_the_exporter_reason(self) -> None:
        # WOR-2568: the exporter could not read the game's style table.
        skipped = SceneManifest.from_value(
            {"root_entity": {}, "light_styles": {}, "light_styles_skipped": "cache version 0x1"}
        )
        self.assertEqual(skipped.light_styles_skipped, "cache version 0x1")
        self.assertIsNone(SceneManifest.from_value({"root_entity": {}}).light_styles_skipped)

    def test_light_state_parses_explicit_intensity_semantics(self) -> None:
        state = LightState.from_value(
            {
                "intensity_raw": 0.5,
                "intensity_unit": "cryengine_authored_intensity",
                "intensity_cd": 100.0,
                "intensity_candela_proxy": 100.0,
                "temperature": 6500.0,
                "use_temperature": False,
                "color": [1.0, 1.0, 1.0],
            }
        )

        self.assertEqual(state.intensity_raw, 0.5)
        self.assertEqual(state.intensity_unit, "cryengine_authored_intensity")
        self.assertEqual(state.intensity_cd, 100.0)
        self.assertEqual(state.intensity_candela_proxy, 100.0)

    def test_texture_reference_preserves_ddna_smoothness_markers(self) -> None:
        texture = TextureReference.from_value(
            {
                "role": "normal_gloss",
                "source_path": "Data/Objects/Ships/Test/hull_ddna.dds",
                "export_path": "Data/Objects/Ships/Test/hull_ddna.png",
                "export_kind": "source",
                "texture_identity": "ddna_normal",
                "alpha_semantic": "smoothness",
                "alpha_channel": "a",
            }
        )

        self.assertEqual(texture.texture_identity, "ddna_normal")
        self.assertEqual(texture.alpha_semantic, "smoothness")
        self.assertEqual(texture.alpha_channel, "a")

    @_requires_argo_fixture
    def test_layer_manifest_preserves_texture_slots(self) -> None:
        component = MaterialSidecar.from_file(COMPONENT_MASTER)
        layered = next(
            submaterial
            for submaterial in component.submaterials
            if submaterial.shader_family == "LayerBlend_V2"
            and any(layer.texture_slots for layer in submaterial.layer_manifest)
        )
        layer = next(layer for layer in layered.layer_manifest if layer.texture_slots)
        smoothness_texture = next(texture for texture in layer.texture_slots if texture.alpha_semantic == "smoothness")
        self.assertEqual(smoothness_texture.texture_identity, "ddna_normal")

    def test_layer_manifest_preserves_structured_roughness_texture(self) -> None:
        sidecar = MaterialSidecar.from_value(
            {
                "submaterials": [
                    {
                        "index": 0,
                        "submaterial_name": "paint",
                        "shader": "LayerBlend_V2",
                        "shader_family": "LayerBlend_V2",
                        "activation_state": {"state": "active", "reason": "visible"},
                        "layer_manifest": [
                            {
                                "index": 0,
                                "roughness_export_path": "Data/Textures/layers/metal_ddna_roughness_TEX0.png",
                                "roughness_texture": {
                                    "role": "roughness",
                                    "source_path": "Data/Textures/layers/metal_ddna.tif",
                                    "export_path": "Data/Textures/layers/metal_ddna_roughness_TEX0.png",
                                    "export_kind": "derived_ddna_alpha",
                                    "derived_from_texture_identity": "ddna_normal",
                                    "derived_from_semantic": "smoothness",
                                    "derived_from_channel": "a",
                                    "value_channel": "r",
                                    "value_transform": "sqrt_one_minus",
                                    "packed_texture_format": "roughness_grayscale",
                                    "packed_channel_semantics": {
                                        "r": "roughness",
                                        "g": "roughness",
                                        "b": "roughness",
                                        "a": "unused",
                                    },
                                    "constant_channel_values": {
                                        "a": "1.0",
                                    },
                                },
                            }
                        ],
                    }
                ]
            }
        )

        roughness = sidecar.submaterials[0].layer_manifest[0].roughness_texture
        self.assertIsNotNone(roughness)
        assert roughness is not None
        self.assertEqual(roughness.role, "roughness")
        self.assertEqual(roughness.export_kind, "derived_ddna_alpha")
        self.assertEqual(roughness.derived_from_texture_identity, "ddna_normal")
        self.assertEqual(roughness.derived_from_semantic, "smoothness")
        self.assertEqual(roughness.derived_from_channel, "a")
        self.assertEqual(roughness.value_channel, "r")
        self.assertEqual(roughness.value_transform, "sqrt_one_minus")
        self.assertEqual(roughness.packed_texture_format, "roughness_grayscale")
        self.assertEqual(roughness.packed_channel_semantics["r"], "roughness")
        self.assertEqual(roughness.packed_channel_semantics["g"], "roughness")
        self.assertEqual(roughness.packed_channel_semantics["b"], "roughness")
        self.assertEqual(roughness.constant_channel_values["a"], "1.0")

    def test_layer_manifest_preserves_resolved_layer_details(self) -> None:
        exterior_path = REPO_ROOT / "ships/Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_exterior_TEX0.materials.json"
        if not exterior_path.is_file():
            self.skipTest(f"ARGO MOLE exterior fixture not present at {exterior_path}")
        exterior = MaterialSidecar.from_file(exterior_path)
        layered = next(
            submaterial
            for submaterial in exterior.submaterials
            if submaterial.submaterial_name == "paint_primary_orange_low"
        )
        primary = layered.layer_manifest[0]

        self.assertEqual(primary.name, "Primary")
        self.assertAlmostEqual(primary.gloss_mult or 0.0, 0.7699999809265137)
        self.assertEqual(primary.palette_channel.name, "primary")
        self.assertEqual(primary.layer_snapshot["shader"], "Layer")
        self.assertTrue(primary.resolved_material["authored_public_params"])

    def test_texture_reference_preserves_structured_texture_transform(self) -> None:
        texture = TextureReference.from_value(
            {
                "role": "normal_gloss",
                "source_path": "Data/libs/materials/metal/test_layer_ddna.dds",
                "export_path": "Data/libs/materials/metal/test_layer.normal.png",
                "export_kind": "normal_from_ddna",
                "texture_transform": {
                    "attributes": {
                        "TileU": 2,
                        "TileV": 3,
                    },
                    "scale": [2.0, 3.0],
                },
            }
        )

        self.assertEqual(texture.texture_transform["scale"], [2.0, 3.0])
        self.assertEqual(texture.texture_transform["attributes"]["TileU"], 2)

    def test_direct_hit_does_not_build_path_index(self) -> None:
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Data" / "Objects").mkdir(parents=True)
            target = root / "Data" / "Objects" / "thing_LOD0.glb"
            target.write_bytes(b"glb")
            bundle = PackageBundle(
                export_root=root,
                scene_path=root / "Packages" / "X" / "scene.json",
                scene=None,
                palettes={},
                liveries={},
                paints={},
            )
            resolved = bundle.resolve_path("Data/Objects/thing_LOD0.glb")
            self.assertEqual(resolved, target)
            self.assertIsNone(bundle._path_index)

    def test_repeated_misses_are_memoised(self) -> None:
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundle = PackageBundle(
                export_root=root,
                scene_path=root / "Packages" / "X" / "scene.json",
                scene=None,
                palettes={},
                liveries={},
                paints={},
            )
            self.assertIsNone(bundle.resolve_path("Data/Objects/missing.glb"))
            self.assertIsNotNone(bundle._path_index)
            # A repeat miss must answer from the memo without rebuilding the
            # index (the rebuild is guarded by ``_path_index`` being None).
            bundle._path_index = None
            self.assertIsNone(bundle.resolve_path("Data/Objects/missing.glb"))
            self.assertIsNone(bundle._path_index)





class SidecarFileCheckTests(unittest.TestCase):
    """A refresh loads the sidecar of each object: thousands of calls for about a hundred
    files. On a network or FUSE disk each ``stat`` costs about 1 ms."""

    def setUp(self) -> None:
        import tempfile

        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        package = self.root / "Packages" / "Test"
        package.mkdir(parents=True)
        for name in ("scene.json", "palettes.json", "liveries.json"):
            (package / name).write_text("{}", encoding="utf-8")
        self.scene_path = package / "scene.json"
        self.sidecar = self.root / "Data" / "test.materials.json"
        self.sidecar.parent.mkdir(parents=True)
        self.write_sidecar("first")

    def write_sidecar(self, name: str) -> None:
        self.sidecar.write_text('{"submaterials": [{"index": 0, "submaterial_name": "%s"}]}' % name, encoding="utf-8")

    def test_one_refresh_checks_a_sidecar_file_one_time(self) -> None:
        import os
        from unittest import mock

        package = PackageBundle.load(self.scene_path)
        first = package.load_material_sidecar("Data/test.materials.json")
        with mock.patch.object(os, "stat", wraps=os.stat) as stat:
            for _ in range(5):
                self.assertIs(package.load_material_sidecar("Data/test.materials.json"), first)
        self.assertEqual(stat.call_count, 0)

    def test_the_next_refresh_reads_a_changed_sidecar(self) -> None:
        package = PackageBundle.load(self.scene_path)
        self.assertEqual(package.load_material_sidecar("Data/test.materials.json").submaterials[0].submaterial_name, "first")
        self.write_sidecar("second")
        os_stat = self.sidecar.stat()
        import os

        os.utime(self.sidecar, ns=(os_stat.st_atime_ns, os_stat.st_mtime_ns + 1_000_000))
        self.assertIs(PackageBundle.load(self.scene_path), package)  # a refresh loads the package
        self.assertEqual(package.load_material_sidecar("Data/test.materials.json").submaterials[0].submaterial_name, "second")


class SceneVersionTests(unittest.TestCase):
    """The add-on refuses a ``scene.json`` of a format that it does not know (WOR-3950)."""

    def load(self, scene: str) -> PackageBundle:
        import tempfile

        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        package = Path(directory.name) / "Packages" / "Test"
        package.mkdir(parents=True)
        for name, text in (("scene.json", scene), ("palettes.json", "{}"), ("liveries.json", "{}")):
            (package / name).write_text(text, encoding="utf-8")
        return PackageBundle.load(package / "scene.json")

    def test_a_known_version_loads_and_none_is_version_1(self) -> None:
        for scene, version in (('{"version": 1}', 1), ('{"version": 2}', 2), ("{}", 1)):
            with self.subTest(scene):
                self.assertEqual(self.load(scene).scene.version, version)

    def test_an_unknown_version_says_what_to_do(self) -> None:
        for version in ("3", "0", '"2"', "null"):
            with self.subTest(version), self.assertRaises(UnknownSceneVersionError) as caught:
                self.load('{"version": %s}' % version)
            message = str(caught.exception)
            self.assertIn("this add-on reads versions 1 and 2", message)
            self.assertIn("Update the add-on", message)
            self.assertIn("export again", message)


class EntityLightsTests(unittest.TestCase):
    def test_root_and_child_light_arrays_and_legacy_absence(self):
        scene = SceneManifest.from_value({"root_entity": {"lights": [{"name": "root"}]},
            "children": [{"lights": [{"name": "child"}]}], "interiors": [{"lights": [{"name": "interior"}]}]})
        self.assertEqual([x.name for x in scene.root_entity.lights], ["root"])
        self.assertEqual([x.name for x in scene.children[0].lights], ["child"])
        self.assertEqual([x.name for x in scene.interiors[0].lights], ["interior"])
        self.assertEqual(SceneInstanceRecord.from_value({}).lights, [])

    def test_helper_local_light_frame_is_retained(self):
        light = LightRecord.from_value({"parent_node_name": "joint", "parent_local_position": [1,2,3],
                                       "parent_local_rotation": [1,0,0,0]})
        self.assertEqual(light.parent_node_name, "joint")
        self.assertEqual(light.parent_local_position, (1,2,3))
        self.assertEqual(light.parent_local_rotation, (1,0,0,0))


if __name__ == "__main__":
    unittest.main()
