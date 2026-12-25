from __future__ import annotations

from pathlib import Path
import sys
import types
import unittest


ADDON_ROOT = Path(__file__).resolve().parents[1]
STARBREAKER_ROOT = ADDON_ROOT.parent
REPO_ROOT = STARBREAKER_ROOT.parent

sys.path.insert(0, str(ADDON_ROOT))


if "starbreaker_addon" not in sys.modules:
    package = types.ModuleType("starbreaker_addon")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon")]
    sys.modules["starbreaker_addon"] = package

if "starbreaker_addon.runtime" not in sys.modules:
    runtime_package = types.ModuleType("starbreaker_addon.runtime")
    runtime_package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["starbreaker_addon.runtime"] = runtime_package


if "mathutils" not in sys.modules:
    mathutils = types.ModuleType("mathutils")

    class Matrix(tuple):
        def __new__(cls, rows):
            return tuple.__new__(cls, rows)

        def inverted(self):
            return self

    class Quaternion(tuple):
        def __new__(cls, values):
            return tuple.__new__(cls, values)

    class Euler(tuple):
        def __new__(cls, values, order='XYZ'):
            return tuple.__new__(cls, values)

    mathutils.Matrix = Matrix
    mathutils.Quaternion = Quaternion
    mathutils.Euler = Euler
    sys.modules["mathutils"] = mathutils


if "bpy" not in sys.modules:
    bpy = types.ModuleType("bpy")
    bpy.types = types.SimpleNamespace(Material=object, Node=object, ShaderNodeTree=object)
    bpy.data = types.SimpleNamespace(node_groups=[], images=[])
    sys.modules["bpy"] = bpy

from starbreaker_addon.manifest import PackageBundle, PaletteRecord
from starbreaker_addon.palette import (
    available_livery_ids,
    available_palette_ids,
    default_palette_id,
    livery_applies_to_instance,
    paint_list_canonical_id,
    palette_color,
    palette_finish_glossiness,
    palette_finish_glossiness_factor,
    palette_finish_missing,
    palette_finish_specular,
    palette_for_id,
    palette_id_for_livery_instance,
    palette_signature_for_submaterial,
    resolved_palette_id,
)
from starbreaker_addon.runtime.constants import PROP_PALETTE_ID
from starbreaker_addon.runtime.importer.palette import _palette_output_color
from starbreaker_addon.runtime.importer.orchestration import OrchestrationMixin
from starbreaker_addon.runtime.palette_utils import (_palette_channel_has_iridescence, _palette_has_iridescence)


def _existing_scene(*relative_paths: str) -> Path:
    candidates = [REPO_ROOT / relative_path for relative_path in relative_paths]
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return candidates[0]


ARGO_SCENE = _existing_scene(
    "ships/Packages/ARGO MOLE/scene.json",
    "ships/Packages/ARGO MOLE_LOD0_TEX0/scene.json",
)
VULTURE_SCENE = _existing_scene(
    "ships/Packages/Drake Vulture/scene.json",
    "ships/Packages/DRAK Vulture_LOD0_TEX0/scene.json",
)
AURORA_SCENE = _existing_scene(
    "ships/Packages/RSI Aurora Mk2/scene.json",
    "ships/Packages/RSI Aurora Mk2_LOD0_TEX0/scene.json",
)
PITBULL_SCENE = _existing_scene(
    "ships/Packages/DRAK Pitbull_LOD0_TEX0/scene.json",
    "ships/Packages/ship/DRAK Pitbull_LOD0_TEX0/scene.json",
)


class MaterialDefaultPaletteTests(unittest.TestCase):
    def test_authored_default_is_available_by_exact_id_only(self) -> None:
        default_id = "palette/test_component_dark"
        record = PaletteRecord.from_value({"id": default_id, "role": "material_default"})
        package = types.SimpleNamespace(
            palettes={default_id: record},
            scene=types.SimpleNamespace(root_entity=types.SimpleNamespace(palette_id=None)),
        )
        self.assertEqual(resolved_palette_id(package, default_id), default_id)
        self.assertIsNone(resolved_palette_id(package, "palette/test_component"))
        self.assertIsNone(resolved_palette_id(package, "paint/test_component_dark"))
        self.assertIsNone(default_palette_id(package))
        self.assertEqual(available_palette_ids(package), [])

    def test_authored_default_is_not_the_fallback(self) -> None:
        regular_id = "palette/test_ship"
        default_id = "palette/default"
        package = types.SimpleNamespace(
            palettes={
                regular_id: PaletteRecord.from_value({"id": regular_id}),
                default_id: PaletteRecord.from_value({"id": default_id, "role": "material_default"}),
            },
            scene=types.SimpleNamespace(root_entity=types.SimpleNamespace(palette_id=None)),
        )
        self.assertIsNone(default_palette_id(package))
        self.assertEqual(available_palette_ids(package), [regular_id])

    def test_missing_palette_takes_the_ship_paint_with_or_without_palette_default(self) -> None:
        """WOR-3277: the interior adds ``palette/default``; ``*_default`` is not its alias."""
        root_id = "palette/test_ship"
        scene = types.SimpleNamespace(root_entity=types.SimpleNamespace(palette_id=root_id))
        for ids in ((root_id,), (root_id, "palette/default")):
            package = types.SimpleNamespace(
                palettes={i: PaletteRecord.from_value({"id": i, "source_name": i.split("/")[1]}) for i in ids},
                scene=scene,
            )
            with self.subTest(palettes=ids):
                self.assertEqual(resolved_palette_id(package, "palette/other_hull_default", root_id), root_id)
        # A part that asks for palette/default itself keeps it.
        self.assertEqual(resolved_palette_id(package, "palette/default", root_id), "palette/default")

    def _package(self, *ids: str, root: str | None, role: str | None = "no_palette_default"):
        """A package with paints ``ids`` and, with ``role``, the exporter's "no palette" record."""
        palettes = {i: PaletteRecord.from_value({"id": i, "source_name": i.split("/")[1]}) for i in ids}
        if role is not None:
            palettes["palette/default"] = PaletteRecord.from_value({"id": "palette/default", "role": role})
        return types.SimpleNamespace(
            palettes=palettes,
            paints={},
            scene=types.SimpleNamespace(root_entity=types.SimpleNamespace(palette_id=root)),
        )

    def test_ship_with_no_palette_takes_the_no_palette_record(self) -> None:
        """WOR-3118: never the first paint by name (the Nova took Badlands tan)."""
        package = self._package("palette/nova_badlands_tan", root=None)
        self.assertEqual(default_palette_id(package), "palette/default")
        self.assertEqual(resolved_palette_id(package, None), "palette/default")
        self.assertEqual(resolved_palette_id(package, "paint/nova_ember_storm"), "palette/default")

    def test_paint_with_no_palette_keeps_the_palette_of_its_ship(self) -> None:
        root_id = "palette/cutlass_black"
        package = self._package("palette/a_gimbal", root_id, root=root_id)
        self.assertEqual(default_palette_id(package), root_id)
        self.assertEqual(resolved_palette_id(package, "paint/cutlass_cypress"), root_id)
        self.assertEqual(resolved_palette_id(package, None), root_id)

    def test_no_palette_record_is_available_by_exact_id_only(self) -> None:
        root_id = "palette/test_ship"
        package = self._package(root_id, root=root_id)
        self.assertEqual(available_palette_ids(package), [root_id])
        self.assertEqual(resolved_palette_id(package, "palette/default", root_id), "palette/default")
        self.assertEqual(resolved_palette_id(package, "palette/other_hull_default", root_id), root_id)

    def test_no_palette_record_is_found_by_role_and_not_by_id(self) -> None:
        package = self._package("palette/a_paint", root=None, role=None)
        package.palettes["palette/z"] = PaletteRecord.from_value({"id": "palette/z", "role": "no_palette_default"})
        self.assertEqual(default_palette_id(package), "palette/z")

    def test_old_package_with_no_such_record_gets_no_guessed_paint(self) -> None:
        package = self._package("palette/nova_badlands_tan", root=None, role=None)
        self.assertIsNone(default_palette_id(package))
        self.assertIsNone(resolved_palette_id(package, "paint/nova_ember_storm"))

    def test_one_word_livery_stays_an_alias(self) -> None:
        ids = ("palette/test_ship", "palette/delta")
        package = types.SimpleNamespace(
            palettes={i: PaletteRecord.from_value({"id": i}) for i in ids},
            scene=types.SimpleNamespace(root_entity=types.SimpleNamespace(palette_id=ids[0])),
        )
        self.assertEqual(resolved_palette_id(package, "palette/ship_delta_ninetails", ids[0]), ids[1])


@unittest.skipUnless(
    ARGO_SCENE.is_file(),
    f"ARGO MOLE fixture not present at {ARGO_SCENE}; skipping palette tests",
)
class PaletteTests(unittest.TestCase):
    def test_palette_output_color_preserves_glass_values(self) -> None:
        self.assertEqual(
            _palette_output_color("glass", (0.5, 0.5, 0.5)),
            (0.5, 0.5, 0.5),
        )

    def test_available_ids_are_loaded_from_fixture_manifests(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        self.assertIn("palette/argo_mole", available_palette_ids(package))
        self.assertIn("palette/default", available_livery_ids(package))

    def test_default_palette_is_the_root_palette(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        self.assertEqual(default_palette_id(package), "palette/argo_mole")

    def test_livery_matching_uses_entity_and_sidecar_identity(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        livery = package.liveries["palette/argo_mole"]
        child = package.scene.children[0]
        self.assertTrue(livery_applies_to_instance(livery, child, child.material_sidecar))

    def test_livery_can_override_instance_palette(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        child = package.scene.children[0]
        palette_id = palette_id_for_livery_instance(package, "palette/default", child, child.material_sidecar)
        self.assertEqual(palette_id, child.palette_id)

        palette_id = palette_id_for_livery_instance(package, "palette/argo_mole", child, child.material_sidecar)
        self.assertEqual(palette_id, "palette/argo_mole")

    def test_resolved_palette_id_maps_mole_paint_variant_alias(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)

        self.assertEqual(
            resolved_palette_id(package, "palette/mole_bronze_black_brown"),
              "palette/mole_bronze_black_brown",
        )

    def test_palette_color_returns_named_channels(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        palette = palette_for_id(package, "palette/argo_mole")
        self.assertIsNotNone(palette)
        self.assertEqual(palette_color(palette, "glass"), palette.glass)

    def test_palette_finish_preserves_specular_data(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        palette = palette_for_id(package, "palette/argo_mole")

        self.assertEqual(
            palette_finish_specular(palette, "primary"),
            (0.04373502731323242, 0.04373502731323242, 0.04373502731323242),
        )
        self.assertIsNone(palette_finish_glossiness(palette, "primary"))

    def _finish_palette(self, finish: dict) -> PaletteRecord:
        white = [1.0, 1.0, 1.0]
        return PaletteRecord.from_value(
            {"id": "palette/test", "primary": white, "secondary": white, "tertiary": white, "glass": white, "finish": finish}
        )

    def test_palette_finish_glossiness_factor_is_the_fraction_that_the_exporter_writes(self) -> None:
        palette = self._finish_palette(
            {"primary": {"glossiness": 0.53}, "secondary": {"glossiness": 1.0}, "tertiary": {"glossiness": 0.0}}
        )
        self.assertEqual(palette_finish_glossiness_factor(palette, "primary"), 0.53)
        self.assertEqual(palette_finish_glossiness_factor(palette, "secondary"), 1.0)
        self.assertEqual(palette_finish_glossiness_factor(palette, "tertiary"), 0.0)

    def test_palette_finish_glossiness_factor_does_not_guess_a_byte(self) -> None:
        # A package from an older exporter has the DataCore byte, or null. Neither is a fraction.
        palette = self._finish_palette({"primary": {"glossiness": 136.0}, "secondary": {"glossiness": None}})
        self.assertIsNone(palette_finish_glossiness_factor(palette, "primary"))
        self.assertIsNone(palette_finish_glossiness_factor(palette, "secondary"))

    def test_palette_finish_missing_names_the_parts_that_a_material_reads_and_the_package_lacks(self) -> None:
        palette = self._finish_palette(
            {
                "primary": {"glossiness": None, "specular": [0.1, 0.1, 0.1]},
                "secondary": {"glossiness": 0.4, "specular": None},
                "tertiary": {"glossiness": 171.0, "specular": [0.1, 0.1, 0.1]},
            }
        )
        read = ["Primary", "Primary Glossiness", "Primary SpecColor", "Secondary Glossiness", "Tertiary Glossiness", "Decal Color"]
        self.assertEqual(palette_finish_missing(palette, read), ["primary gloss", "tertiary gloss"])
        self.assertEqual(palette_finish_missing(palette, ["Secondary SpecColor", "Glass Glossiness"]), ["glass gloss", "secondary specular"])
        self.assertEqual(palette_finish_missing(palette, ["Secondary Glossiness", "Primary SpecColor"]), [])

    def test_null_child_palette_inherits_package_root_palette(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        child = next(scene_child for scene_child in package.scene.children if scene_child.palette_id is None)
        self.assertIsNone(child.palette_id)
        self.assertEqual(
            resolved_palette_id(package, child.palette_id, package.scene.root_entity.palette_id),
            "palette/argo_mole",
        )

        inherited_palette = palette_for_id(package, child.palette_id, package.scene.root_entity.palette_id)
        self.assertIsNotNone(inherited_palette)
        self.assertEqual(inherited_palette.id, "palette/argo_mole")

    def test_palette_signature_reuses_same_glass_color_across_palettes(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        sidecar = package.load_material_sidecar("Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_coramor_TEX0.materials.json")
        self.assertIsNotNone(sidecar)

        glass = next(submaterial for submaterial in sidecar.submaterials if submaterial.submaterial_name == "int_glass_cockpit")
        default_palette = palette_for_id(package, "palette/default")
        argo_palette = palette_for_id(package, "palette/argo_mole")

        self.assertEqual(
            palette_signature_for_submaterial(glass, default_palette),
            palette_signature_for_submaterial(glass, argo_palette),
        )

    def test_palette_signature_keeps_distinct_primary_colors_split(self) -> None:
        package = PackageBundle.load(ARGO_SCENE)
        sidecar = package.load_material_sidecar("Data/Objects/Spaceships/Ships/ARGO/MOLE/argo_mole_exterior_TEX0.materials.json")
        self.assertIsNotNone(sidecar)

        paint = next(
            submaterial
            for submaterial in sidecar.submaterials
            if submaterial.palette_routing.material_channel is not None
            and submaterial.palette_routing.material_channel.name == "primary"
        )
        default_palette = palette_for_id(package, "palette/default")
        argo_palette = palette_for_id(package, "palette/argo_mole")

        self.assertNotEqual(
            palette_signature_for_submaterial(paint, default_palette),
            palette_signature_for_submaterial(paint, argo_palette),
        )


@unittest.skipUnless(
    VULTURE_SCENE.is_file(),
    f"Drake Vulture fixture not present at {VULTURE_SCENE}; skipping Vulture palette tests",
)
class VulturePaletteTests(unittest.TestCase):
    def test_resolved_palette_id_preserves_existing_vulture_paint_variant(self) -> None:
        package = PackageBundle.load(VULTURE_SCENE)

        self.assertEqual(
            resolved_palette_id(package, "palette/vulture_carnival_pink_black"),
            "palette/vulture_carnival_pink_black",
        )

    def test_iridescence_detects_tertiary_specular_highlight(self) -> None:
        package = PackageBundle.load(VULTURE_SCENE)
        palette = palette_for_id(package, "palette/drak_vulture_carnival_pink_black")

        self.assertIsNotNone(palette)
        self.assertTrue(_palette_has_iridescence(palette))

    def test_iridescence_ignores_grayscale_tertiary_specular(self) -> None:
        package = PackageBundle.load(VULTURE_SCENE)
        palette = palette_for_id(package, "palette/drak_vulture_assembly_red_white")

        self.assertIsNotNone(palette)
        self.assertFalse(_palette_has_iridescence(palette))

    def test_iridescence_detects_primary_specular_highlight(self) -> None:
        package = PackageBundle.load(VULTURE_SCENE)
        palette = palette_for_id(package, "palette/vulture_ghoulish_green")

        self.assertIsNotNone(palette)
        self.assertTrue(_palette_channel_has_iridescence(palette, "primary"))

    def test_paint_list_keeps_unresolved_hidden_paint_distinct(self) -> None:
        package = PackageBundle.load(VULTURE_SCENE)

        self.assertEqual(
            paint_list_canonical_id(package, "palette/vulture_ghoulish_green"),
            "palette/vulture_ghoulish_green",
        )

    def test_paint_list_prefers_vulture_paint_id_over_duplicate_palette_aliases(self) -> None:
        package = PackageBundle.load(VULTURE_SCENE)

        self.assertEqual(
            paint_list_canonical_id(package, "palette/drak_vulture_carnival_pink_black"),
            "palette/vulture_carnival_pink_black",
        )
        self.assertEqual(
            paint_list_canonical_id(package, "palette/drak_vulture_assembly_red_white"),
            "palette/vulture_assembly_red_white",
        )


@unittest.skipUnless(
    AURORA_SCENE.is_file(),
    f"RSI Aurora Mk2 fixture not present at {AURORA_SCENE}; skipping Aurora palette tests",
)
@unittest.skipUnless(
    PITBULL_SCENE.is_file(),
    f"DRAK Pitbull fixture not present at {PITBULL_SCENE}; skipping Pitbull palette tests",
)
class PitbullPaletteTests(unittest.TestCase):
    def test_root_palette_preserves_real_glass_color(self) -> None:
        package = PackageBundle.load(PITBULL_SCENE)
        palette = palette_for_id(package, "palette/drak_pitbull")
        self.assertIsNotNone(palette)
        assert palette is not None
        self.assertAlmostEqual(palette.glass[0], 1.0, places=6)
        self.assertAlmostEqual(palette.glass[1], 0.11443537, places=6)
        self.assertAlmostEqual(palette.glass[2], 0.00560539, places=6)


class PaletteOverrideImporterUnderTest(OrchestrationMixin):
    def __init__(self, package: PackageBundle, *, package_root=None, import_palette_override: str | None = None):
        self.package = package
        self.package_root = package_root
        self.import_palette_override = import_palette_override


@unittest.skipUnless(
    VULTURE_SCENE.is_file(),
    f"Drake Vulture fixture not present at {VULTURE_SCENE}; skipping palette override tests",
)
class PaletteOverrideRoutingTests(unittest.TestCase):
    def test_exterior_override_replaces_root_default_palette(self) -> None:
        package = PackageBundle.load(VULTURE_SCENE)
        importer = PaletteOverrideImporterUnderTest(
            package,
            package_root={PROP_PALETTE_ID: "palette/drak_vulture_carnival_pink_black"},
            import_palette_override="palette/drak_vulture_carnival_pink_black",
        )

        self.assertEqual(
            importer._effective_palette_id(package.scene.root_entity.palette_id),
            "palette/drak_vulture_carnival_pink_black",
        )


if __name__ == "__main__":
    unittest.main()
