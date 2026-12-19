"""Projected decal math (``runtime/projected_decal_utils.py``), bpy-free (WOR-1065).

The engine rules are in ``docs/retirement/projector-composition.md``. All
material values here are synthetic (visibly arbitrary), not game data.
"""

from __future__ import annotations

import dataclasses
import importlib
import math
import sys
import types
import unittest
from unittest.mock import patch
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))


def _load_runtime_modules():
    """The bpy-free runtime modules, under a stand-in package (``runtime/__init__`` imports bpy)."""
    package = types.ModuleType("sb_pdu_runtime")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["sb_pdu_runtime"] = package
    return importlib.import_module("sb_pdu_runtime.projected_decal_utils"), importlib.import_module("sb_pdu_runtime.detail_utils")


pdu, detail_utils = _load_runtime_modules()

from starbreaker_addon.manifest import ProjectorRecord  # noqa: E402

IDENTITY_ROWS = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
QUARTER_TURN_Z = (0.0, 0.0, math.sin(math.pi / 4), math.cos(math.pi / 4))


def projector(position=(0.0, 0.0, 0.0), rotation=(0.0, 0.0, 0.0, 1.0), half=1.0, transform=IDENTITY_ROWS,
              sidecar="Data/Materials/synthetic_TEX0.materials.json", box=True) -> ProjectorRecord:
    return ProjectorRecord.from_value({
        "authored": {"position": list(position), "rotation_xyzw": list(rotation), "source_size": half,
                     "record_offset": 136, "material_path": "materials/synthetic"},
        "source_soc": "synthetic.soc", "source_chunk_id": 1,
        "source_to_container_transform": transform,
        "projection_box": {"half_extent": half, "evidence": "direct"} if box else None,
        "material_sidecar": sidecar,
        "refusals": [],
    })


def submaterial(gen_mask="%NORMAL_MAP", drop_param=None, drop_attribute=None, **params) -> dict:
    """A synthetic Decal submaterial in the sidecar's shape (values are arbitrary)."""
    public = {"AlphaFalloff": "3", "AngleFadeThreshold": "0.25", "ColorBlendFactor": "0.7",
              "NormalBlendFactor": "0.6", "GlossySpecularBlendFactor": "0.9", "AlbedoBlendMode": "0",
              "NormalBlendMode": "0", "SpecGlossBlendMode": "0", "ObjectTypeCullMask": "0", "IndoorCull": "0"}
    public.update({key: str(value) for key, value in params.items()})
    public.pop(drop_param, None)
    attributes = {"Shader": "Decal", "StringGenMask": gen_mask, "Diffuse": "0.3,0.6,0.9",
                  "Specular": "0.11,0.22,0.33", "Opacity": "0.45", "Shininess": "102"}
    attributes.pop(drop_attribute, None)
    return {
        "shader": "Decal",
        "authored_attributes": [{"name": k, "value": v} for k, v in attributes.items()],
        "authored_public_params": [{"name": k, "value": v} for k, v in public.items()],
        "public_params": {},
        "texture_slots": [
            {"role": "base_color", "slot": "TexSlot1", "export_path": "Data/Textures/synthetic_diff.png"},
            {"role": "normal_gloss", "slot": "TexSlot2", "export_path": "Data/Textures/synthetic_ddna.png",
             "alpha_semantic": "smoothness"},
        ],
    }


def close(test: unittest.TestCase, got, want, places: int = 6) -> None:
    for g, w in zip(got, want):
        test.assertAlmostEqual(g, w, places=places)


class FrameTests(unittest.TestCase):
    def test_unrotated_frame_scales_the_unit_cube(self) -> None:
        m = pdu.projector_container_matrix(projector(position=(1.0, 2.0, 3.0), half=0.5))
        close(self, pdu.transform_point(m, (1.0, -1.0, 1.0)), (1.5, 1.5, 3.5))

    def test_rotated_frame_rotates_before_placing(self) -> None:
        m = pdu.projector_container_matrix(projector(position=(1.0, 2.0, 3.0), rotation=QUARTER_TURN_Z, half=2.0))
        # Local +X turns to +Y under a quarter turn about Z.
        close(self, pdu.transform_point(m, (1.0, 0.0, 0.0)), (1.0, 4.0, 3.0))
        close(self, pdu.transform_point(m, (0.0, 0.0, 1.0)), (1.0, 2.0, 5.0))

    def test_source_to_container_applies_after_the_local_placement(self) -> None:
        # scene.json stores the columns as rows: a quarter turn about Z, then a move by (10, 0, 0).
        transform = [[0.0, 1.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [10.0, 0.0, 0.0, 1.0]]
        m = pdu.projector_container_matrix(projector(position=(1.0, 0.0, 0.0), half=1.0, transform=transform))
        close(self, pdu.transform_point(m, (0.0, 0.0, 0.0)), (10.0, 1.0, 0.0))
        close(self, pdu.transform_point(m, (1.0, 0.0, 0.0)), (10.0, 2.0, 0.0))

    def test_scene_rows_round_trip(self) -> None:
        m = pdu.projector_container_matrix(projector(position=(1.0, 2.0, 3.0), rotation=QUARTER_TURN_Z, half=2.0))
        self.assertEqual(pdu.scene_rows_to_matrix(pdu.matrix_to_scene_rows(m)), m)

    def test_no_box_or_no_transform_has_no_frame(self) -> None:
        self.assertIsNone(pdu.projector_container_matrix(projector(box=False)))
        self.assertIsNone(pdu.projector_container_matrix(projector(transform=None)))


class ClipTests(unittest.TestCase):
    def test_clip_coordinates_of_the_box_corners(self) -> None:
        close(self, pdu.clip_coordinates((-1.0, 1.0, 1.0)), (0.0, 0.0, 0.0))
        close(self, pdu.clip_coordinates((1.0, -1.0, -1.0)), (1.0, 1.0, 1.0))
        close(self, pdu.clip_coordinates((0.0, 0.0, 0.0)), (0.5, 0.5, 0.5))

    def test_inside_only_within_the_cube(self) -> None:
        self.assertTrue(pdu.inside_box((1.0, -1.0, 0.999)))
        self.assertFalse(pdu.inside_box((1.0001, 0.0, 0.0)))
        self.assertFalse(pdu.inside_box((0.0, 0.0, -1.2)))

    def test_attenuation_depth_and_angle(self) -> None:
        z = (0.0, 0.0, 1.0)
        self.assertAlmostEqual(pdu.attenuation(0.5, z, z, 2.0, 0.25), 1.0)
        # w = 0.25 -> |2w - 1| = 0.5 -> 1 - 0.5^2.
        self.assertAlmostEqual(pdu.attenuation(0.25, z, z, 2.0, 0.25), 0.75)
        tilted = (math.sqrt(1 - 0.25 ** 2), 0.0, 0.25)  # dot(N, Z) = threshold
        self.assertAlmostEqual(pdu.attenuation(0.5, tilted, z, 2.0, 0.25), 0.0)
        self.assertAlmostEqual(pdu.attenuation(0.5, (0.0, 0.0, -1.0), z, 2.0, 0.25), 0.0)
        halfway = (math.sqrt(1 - 0.625 ** 2), 0.0, 0.625)  # half way from 0.25 to 1
        self.assertAlmostEqual(pdu.attenuation(0.5, halfway, z, 2.0, 0.25), 0.5)

    def test_points_on_a_curved_receiver(self) -> None:
        """A sphere of radius 2 under a box that sits on its top, turned and moved."""
        centre, radius = (4.0, -1.0, 0.5), 2.0
        top = (centre[0], centre[1], centre[2] + radius)
        m = pdu.projector_container_matrix(projector(position=top, rotation=QUARTER_TURN_Z, half=0.8))
        inverse = pdu.invert_affine(m)
        z_axis = pdu.normalized(pdu.transform_vector(m, (0.0, 0.0, 1.0)))
        x_axis = pdu.normalized(pdu.transform_vector(m, (1.0, 0.0, 0.0)))
        y_axis = pdu.normalized(pdu.transform_vector(m, (0.0, 1.0, 0.0)))
        inside_count = outside_count = 0
        for i in range(24):
            for j in range(1, 24):
                theta, phi = 2 * math.pi * i / 24, math.pi * j / 24
                normal = (math.sin(phi) * math.cos(theta), math.sin(phi) * math.sin(theta), math.cos(phi))
                point = tuple(c + radius * n for c, n in zip(centre, normal))
                local = pdu.transform_point(inverse, point)
                # Independent check: distance from the box centre along each world axis of the box.
                offset = tuple(p - t for p, t in zip(point, top))
                want_inside = all(abs(pdu.dot(offset, axis)) <= 0.8 + 1e-9 for axis in (x_axis, y_axis, z_axis))
                self.assertEqual(pdu.inside_box(local), want_inside, (i, j))
                inside_count += want_inside
                outside_count += not want_inside
                if want_inside:
                    _, _, w = pdu.clip_coordinates(local)
                    depth = abs(pdu.dot(offset, z_axis)) / 0.8
                    cosine = max(0.25, min(1.0, pdu.dot(normal, z_axis)))
                    t = (cosine - 0.25) / 0.75
                    want = (1.0 - depth ** 3) * t * t * (3 - 2 * t)
                    self.assertAlmostEqual(pdu.attenuation(w, normal, z_axis, 3.0, 0.25), want, places=9)
        self.assertGreater(inside_count, 0)
        self.assertGreater(outside_count, inside_count)


class CandidateTests(unittest.TestCase):
    def setUp(self) -> None:
        self.box = pdu.projector_container_matrix(projector(position=(0.0, 0.0, 0.0), rotation=(0.0, 0.0, math.sin(math.pi / 8), math.cos(math.pi / 8)), half=1.0))

    def test_far_receiver_is_not_a_candidate(self) -> None:
        self.assertFalse(pdu.obb_intersects_aabb(self.box, (10.0, 10.0, -1.0), (12.0, 12.0, 1.0)))

    def test_overlapping_receiver_is_a_candidate(self) -> None:
        self.assertTrue(pdu.obb_intersects_aabb(self.box, (0.5, 0.5, -0.1), (3.0, 3.0, 0.1)))
        self.assertTrue(pdu.obb_intersects_aabb(self.box, (-5.0, -5.0, -0.5), (5.0, 5.0, 0.5)))

    def test_receiver_in_the_corner_of_the_boxs_aabb_is_not_a_candidate(self) -> None:
        # The box turned 45 degrees reaches sqrt(2) on the diagonal axes, only 1 at the corners
        # of its own AABB (|x| = |y| = sqrt(2) is outside it).
        self.assertFalse(pdu.obb_intersects_aabb(self.box, (1.25, 1.25, -0.1), (1.4, 1.4, 0.1)))

    def test_world_aabb_of_a_moved_object(self) -> None:
        matrix = pdu.mat_mul(pdu.translation((1.0, 2.0, 3.0)), pdu.rotation_from_xyzw(QUARTER_TURN_Z))
        lo, hi = pdu.world_aabb(matrix, [(x, y, z) for x in (0.0, 2.0) for y in (0.0, 1.0) for z in (0.0, 1.0)])
        close(self, lo, (0.0, 2.0, 3.0))
        close(self, hi, (1.0, 4.0, 4.0))

    def test_overlapping_projectors_get_the_draw_order_assumption(self) -> None:
        frames = [
            pdu.projector_container_matrix(projector(position=(0.0, 0.0, 0.0))),
            pdu.projector_container_matrix(projector(position=(1.5, 0.0, 0.0))),
            pdu.projector_container_matrix(projector(position=(9.0, 0.0, 0.0))),
            None,
        ]
        self.assertEqual(pdu.overlapping_projectors(frames), {0, 1})


class CompatibilityRuleTests(unittest.TestCase):
    """The owner's compatibility rule (WOR-1078 Option A, WOR-1100): projected decals compose
    by default under two named assumptions, counted apart from proved routes."""

    def test_projected_decals_are_on_by_default(self) -> None:
        class _Matrix(tuple):
            def inverted(self):
                return self

        stub = types.ModuleType("mathutils")  # constants.py builds its axis matrices with mathutils
        stub.Matrix = stub.Quaternion = _Matrix
        # patch.dict puts sys.modules back: the stub must not leak into later test modules.
        with patch.dict(sys.modules, {} if "mathutils" in sys.modules else {"mathutils": stub}):
            constants = importlib.import_module("sb_pdu_runtime.constants")
        self.assertIs(constants.SCENE_PROJECTED_DECALS_DEFAULT, True)

    def test_the_constants_check_leaves_no_mathutils_stub(self) -> None:
        had = "mathutils" in sys.modules
        self.test_projected_decals_are_on_by_default()
        self.assertEqual("mathutils" in sys.modules, had)

    def test_every_composed_decal_assumes_instance_opacity_and_only_overlaps_assume_order(self) -> None:
        frames = [
            pdu.projector_container_matrix(projector(position=(0.0, 0.0, 0.0))),
            pdu.projector_container_matrix(projector(position=(1.5, 0.0, 0.0))),
            pdu.projector_container_matrix(projector(position=(9.0, 0.0, 0.0))),  # alone: no order assumption
            None,  # not composed (refused, or the setting is off): no assumption at all
        ]
        self.assertEqual(pdu.projector_assumptions(frames), [
            [pdu.INSTANCE_OPACITY_ASSUMED, pdu.DRAW_ORDER_ASSUMED],
            [pdu.INSTANCE_OPACITY_ASSUMED, pdu.DRAW_ORDER_ASSUMED],
            [pdu.INSTANCE_OPACITY_ASSUMED],
            [],
        ])

    def test_a_refused_box_does_not_make_its_neighbour_assume_order(self) -> None:
        frames = [pdu.projector_container_matrix(projector(position=(0.0, 0.0, 0.0))), None]
        self.assertEqual(pdu.projector_assumptions(frames), [[pdu.INSTANCE_OPACITY_ASSUMED], []])

    def test_report_counts_compatibility_rule_decals_apart_from_proved_routes(self) -> None:
        rows = [
            {"composed": True, "refusals": [], "channel_refusals": [pdu.GLOSS_SLOT_EMPTY],
             "assumptions": [pdu.INSTANCE_OPACITY_ASSUMED, pdu.DRAW_ORDER_ASSUMED]},
            {"composed": True, "refusals": [], "channel_refusals": [], "assumptions": [pdu.INSTANCE_OPACITY_ASSUMED],
             "meshes": 3, "notes": [{"reason": "projector_receiver_hand_port", "material": "a"},
                                    {"reason": "projector_receiver_hand_port", "material": "b"}]},
            {"composed": False, "refusals": ["projector_box_unproved"], "channel_refusals": [], "assumptions": []},
            {"composed": False, "refusals": ["projector_box_unproved"], "channel_refusals": [], "assumptions": []},
        ]
        self.assertEqual(pdu.projector_report(rows, enabled=True), {
            "enabled": True,
            "projectors": 4,
            "proved": 0,
            "compatibility_rule": 2,
            "decal_meshes": 3,
            "assumed": {pdu.INSTANCE_OPACITY_ASSUMED: 2, pdu.DRAW_ORDER_ASSUMED: 1},
            "refused": 2,
            "refusals": {"projector_box_unproved": 2},
            # A composed decal with a target at weight 0 (WOR-1100 review).
            "channel_refused": 1,
            "channel_refusals": {pdu.GLOSS_SLOT_EMPTY: 1},
            # Projectors with receivers left alone, once per reason (WOR-1623).
            "receiver_notes": {"projector_receiver_hand_port": 1},
        })

    def test_report_with_the_setting_off_composes_nothing(self) -> None:
        rows = [{"composed": False, "refusals": [], "channel_refusals": [], "assumptions": []}]
        report = pdu.projector_report(rows, enabled=False)
        self.assertEqual((report["enabled"], report["compatibility_rule"], report["refused"]), (False, 0, 0))


class MaterialTests(unittest.TestCase):
    def test_parameters_resolve_from_authored_values(self) -> None:
        material, refusals = pdu.decal_material(submaterial())
        self.assertEqual(refusals, [])
        self.assertEqual(material.alpha_falloff, 3.0)
        self.assertEqual(material.angle_fade_threshold, 0.25)
        self.assertEqual(material.color_blend_factor, 0.7)
        self.assertEqual(material.normal_blend_factor, 0.6)
        self.assertEqual(material.glossy_specular_blend_factor, 0.9)
        self.assertEqual((material.albedo_blend_mode, material.normal_blend_mode, material.spec_gloss_blend_mode), (0, 0, 0))
        self.assertEqual(material.diffuse, (0.3, 0.6, 0.9))
        self.assertEqual(material.specular, (0.11, 0.22, 0.33))
        self.assertEqual(material.opacity, 0.45)
        self.assertAlmostEqual(material.gloss, 102 / 255)
        self.assertEqual(material.base_color, "Data/Textures/synthetic_diff.png")
        self.assertEqual(material.normal_gloss, "Data/Textures/synthetic_ddna.png")

    def test_a_resolved_public_param_from_the_sidecar_fills_an_absent_authored_one(self) -> None:
        raw = submaterial(drop_param="AlphaFalloff")
        raw["public_params"] = {"AlphaFalloff": 5}
        material, refusals = pdu.decal_material(raw)
        self.assertEqual(refusals, [])
        self.assertEqual(material.alpha_falloff, 5.0)

    def test_unauthored_parameter_takes_the_shader_declared_default(self) -> None:
        # Synthetic value; the exporter writes the shader's declared defaults (WOR-1065).
        raw = submaterial(drop_param="AlbedoBlendMode")
        raw["declared_param_defaults"] = {"AlbedoBlendMode": [2.0]}
        material, refusals = pdu.decal_material(raw)
        self.assertEqual(refusals, [])
        self.assertEqual(material.albedo_blend_mode, 2)

    def test_terrain_only_decal_has_no_static_receivers(self) -> None:
        # ObjectTypeCullMask: a set bit excludes that receiver type (1 terrain, 2 static
        # objects). Every exported receiver is a static object.
        _, refusals = pdu.decal_material(submaterial(ObjectTypeCullMask=2))
        self.assertEqual(refusals, ["projector_static_receivers_excluded"])
        material, refusals = pdu.decal_material(submaterial(ObjectTypeCullMask=1))
        self.assertEqual(refusals, [])

    def test_outdoor_only_decal_needs_vis_area_data(self) -> None:
        _, refusals = pdu.decal_material(submaterial(IndoorCull=1))
        self.assertEqual(refusals, ["projector_indoor_cull_unavailable"])

    def test_missing_parameter_is_refused_by_name(self) -> None:
        material, refusals = pdu.decal_material(submaterial(drop_param="AngleFadeThreshold"))
        self.assertIsNone(material)
        self.assertEqual(refusals, ["projector_param_missing:AngleFadeThreshold"])

    def test_missing_attribute_is_refused_by_name(self) -> None:
        for name in ("Diffuse", "Specular", "Opacity", "Shininess", "StringGenMask"):
            _, refusals = pdu.decal_material(submaterial(drop_attribute=name))
            self.assertEqual(refusals, [f"projector_param_missing:{name}"])

    def test_without_normal_map_flag_the_normal_weight_is_zero(self) -> None:
        material, _ = pdu.decal_material(submaterial(gen_mask=""))
        self.assertEqual(material.normal_blend_factor, 0.0)

    def test_without_a_smoothness_texture_the_gloss_channel_is_refused_not_invented(self) -> None:
        # The pass samples the empty $Smoothness slot (an engine default texture): no
        # exported value exists, so the gloss/specular target (smoothness and reflectance
        # share its weight) is refused and its weight is 0. Colour still composes.
        raw = submaterial(gen_mask="")
        raw["texture_slots"] = raw["texture_slots"][:1]
        material, refusals = pdu.decal_material(raw)
        self.assertEqual(refusals, [])
        self.assertIsNone(material.normal_gloss)
        self.assertEqual(material.glossy_specular_blend_factor, 0.0)
        self.assertEqual(material.channel_refusals, ("projector_gloss_slot_empty",))
        self.assertEqual(material.assumptions, ())

    def test_normal_map_flag_without_normal_texture_is_refused(self) -> None:
        raw = submaterial()
        raw["texture_slots"] = raw["texture_slots"][:1]
        _, refusals = pdu.decal_material(raw)
        self.assertEqual(refusals, ["projector_texture_missing:normal_gloss"])

    def test_unknown_blend_mode_is_refused(self) -> None:
        _, refusals = pdu.decal_material(submaterial(AlbedoBlendMode=4))
        self.assertEqual(refusals, ["projector_blend_mode_unknown:AlbedoBlendMode=4"])

    def test_unsupported_permutations_are_refused(self) -> None:
        for flag in ("BIPLANAR_PROJECTION", "SPRITE_ANIMATION", "PARALLAX_OCCLUSION_MAPPING", "PLANET_DRIVEN_SHADING"):
            _, refusals = pdu.decal_material(submaterial(gen_mask=f"%NORMAL_MAP%{flag}"))
            self.assertEqual(refusals, [f"projector_permutation_unsupported:{flag}"])


class RefusalTests(unittest.TestCase):
    def test_composable_projector_has_no_refusal(self) -> None:
        self.assertEqual(pdu.projector_refusals(projector(), [submaterial()]), [])

    def test_null_box_is_refused(self) -> None:
        self.assertEqual(pdu.projector_refusals(projector(box=False), [submaterial()]), ["projector_box_unproved"])

    def test_null_sidecar_is_refused(self) -> None:
        self.assertEqual(pdu.projector_refusals(projector(sidecar=None), None), ["projector_material_sidecar_missing"])

    def test_unreadable_sidecar_is_refused(self) -> None:
        self.assertEqual(pdu.projector_refusals(projector(), None), ["projector_material_sidecar_unreadable"])

    def test_missing_transform_is_refused(self) -> None:
        self.assertEqual(pdu.projector_refusals(projector(transform=None), [submaterial()]), ["projector_transform_missing"])

    def test_gen_mask_refusal_comes_through(self) -> None:
        refusals = pdu.projector_refusals(projector(), [submaterial(gen_mask="%SPRITE_ANIMATION")])
        self.assertEqual(refusals, ["projector_permutation_unsupported:SPRITE_ANIMATION"])

    def test_several_submaterials_are_refused(self) -> None:
        self.assertEqual(pdu.projector_refusals(projector(), [submaterial(), submaterial()]), ["projector_submaterial_ambiguous"])

    def test_non_decal_shader_is_refused(self) -> None:
        raw = submaterial()
        raw["shader"] = "Illum"
        self.assertEqual(pdu.projector_refusals(projector(), [raw]), ["projector_shader_unsupported:Illum"])


class BlendTests(unittest.TestCase):
    def test_overlay_with_mid_grey_keeps_the_base(self) -> None:
        grey = pdu.srgb_to_linear(0.5)
        for a in (0.0, 0.05, 0.2, 0.5, 0.9, 1.0):
            self.assertAlmostEqual(pdu.overlay_blend_approx(a, grey), a, places=9)
            self.assertAlmostEqual(pdu.overlay_blend(a, 0.5), a, places=9)

    def test_overlay_values(self) -> None:
        x = math.sqrt(pdu.srgb_to_linear(0.5))
        a, b = 0.1, 0.6  # sqrt(0.1) < x
        self.assertAlmostEqual(pdu.overlay_blend_approx(a, b), (math.sqrt(a) * math.sqrt(b) / x) ** 2)
        a = 0.5  # sqrt(0.5) >= x
        z = 1.0 / (1.0 - x)
        sa, sb = math.sqrt(a), math.sqrt(b)
        self.assertAlmostEqual(pdu.overlay_blend_approx(a, b), (z * sa + z * sb - z * sa * sb - (z - 1.0)) ** 2)
        self.assertAlmostEqual(pdu.overlay_blend(0.25, 0.6), 0.3)
        self.assertAlmostEqual(pdu.overlay_blend(0.75, 0.6), 1.5 + 1.2 - 0.9 - 1.0)

    def test_add_detail_normals_matches_the_tangent_space_reference(self) -> None:
        base = pdu.normalized((0.2, -0.3, 0.9))
        detail = pdu.normalized((-0.4, 0.1, 0.8))
        close(self, pdu.add_detail_normals(base, detail, (0.0, 0.0, 1.0)), detail_utils.add_detail_normals(base, detail))

    def test_add_detail_with_a_flat_detail_keeps_the_base(self) -> None:
        up = pdu.normalized((0.3, 0.4, 0.5))
        base = pdu.normalized((0.1, 0.9, 0.2))
        close(self, pdu.add_detail_normals(base, up, up), base)

    def test_normal_blend_end_points(self) -> None:
        nr, nd = pdu.normalized((0.1, 0.2, 0.9)), pdu.normalized((0.6, -0.2, 0.7))
        close(self, pdu.blend_normals(nr, nd, 0.0), nr)
        close(self, pdu.blend_normals(nr, nd, 1.0), nd)
        half = pdu.blend_normals(nr, nd, 0.5)
        scaled = [0.5 * a / max(map(abs, nr)) + 0.5 * b / max(map(abs, nd)) for a, b in zip(nr, nd)]
        close(self, half, pdu.normalized(scaled))

    def test_decal_world_normal_of_the_projector_frame(self) -> None:
        x, y, z = (0.0, 1.0, 0.0), (-1.0, 0.0, 0.0), (0.0, 0.0, 1.0)  # a quarter turn about Z
        close(self, pdu.decal_world_normal((0.5, 0.5, 1.0), x, y, z), z)
        # Image green -> shader x (along +X); image red -> shader y, which is flipped (along -Y).
        tilted_x = pdu.decal_world_normal((0.5, 0.8, 1.0), x, y, z)
        self.assertGreater(pdu.dot(tilted_x, x), 0.5)
        tilted_y = pdu.decal_world_normal((0.8, 0.5, 1.0), x, y, z)
        self.assertLess(pdu.dot(tilted_y, y), -0.5)
        close(self, pdu.decal_world_normal((0.8, 0.5, 1.0), (1, 0, 0), (0, 1, 0), (0, 0, 1)),
              detail_utils.shader_normal_to_blender(detail_utils.unpack_normal_map(0.8, 0.5)))


class ComposeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.material, _ = pdu.decal_material(submaterial())
        self.receiver = {"albedo": (0.2, 0.4, 0.6), "normal": (0.0, 0.0, 1.0), "smoothness": 0.3,
                         "reflectance": (0.04, 0.05, 0.06)}
        self.decal = {"albedo": (0.9, 0.1, 0.5), "alpha": 0.8, "normal": pdu.normalized((0.3, 0.0, 0.9)),
                      "smoothness": 0.7, "reflectance": 0.12}

    def test_outside_the_box_nothing_changes(self) -> None:
        out = pdu.compose(self.receiver, self.decal, self.material, local=(0.0, 0.0, 1.5), z_axis=(0.0, 0.0, 1.0))
        close(self, out["albedo"], self.receiver["albedo"])
        close(self, out["normal"], self.receiver["normal"])
        self.assertAlmostEqual(out["smoothness"], self.receiver["smoothness"])
        close(self, out["reflectance"], self.receiver["reflectance"])

    def test_over_mode_weights(self) -> None:
        local = (0.1, -0.2, 0.5)
        out = pdu.compose(self.receiver, self.decal, self.material, local=local, z_axis=(0.0, 0.0, 1.0))
        opacity = 0.45 * 1.0 * (1.0 - 0.5 ** 3) * 0.8
        wc, wn, wg = opacity * 0.7, opacity * 0.6, opacity * 0.9
        close(self, out["albedo"], [r + (d - r) * wc for r, d in zip(self.receiver["albedo"], self.decal["albedo"])])
        self.assertAlmostEqual(out["smoothness"], 0.3 + (0.7 - 0.3) * wg)
        close(self, out["reflectance"], [r + (0.12 - r) * wg for r in self.receiver["reflectance"]])
        close(self, out["normal"], pdu.blend_normals(self.receiver["normal"], self.decal["normal"], wn))

    def test_weights_saturate_like_a_unorm_blend_factor(self) -> None:
        material, _ = pdu.decal_material(submaterial(ColorBlendFactor=1.9))
        decal = dict(self.decal, alpha=1.0)
        material = dataclasses.replace(material, opacity=1.0)
        out = pdu.compose(self.receiver, decal, material, local=(0.0, 0.0, 0.0), z_axis=(0.0, 0.0, 1.0))
        close(self, out["albedo"], self.decal["albedo"])

    def test_albedo_modes(self) -> None:
        r, d = self.receiver["albedo"], self.decal["albedo"]
        modes = {
            1: [pdu.overlay_blend_approx(a, b) for a, b in zip(r, d)],
            2: [a * b for a, b in zip(r, d)],
            3: [pdu.overlay_blend_approx(b, a) for a, b in zip(r, d)],
        }
        for mode, blended in modes.items():
            material, _ = pdu.decal_material(submaterial(AlbedoBlendMode=mode))
            out = pdu.compose(self.receiver, self.decal, material, local=(0.0, 0.0, 0.0), z_axis=(0.0, 0.0, 1.0))
            wc = 0.45 * 0.8 * 0.7
            close(self, out["albedo"], [a + (b - a) * wc for a, b in zip(r, blended)])

    def test_add_detail_and_overlay_gloss_modes(self) -> None:
        material, _ = pdu.decal_material(submaterial(NormalBlendMode=1, SpecGlossBlendMode=1))
        z = (0.0, 0.0, 1.0)
        out = pdu.compose(self.receiver, self.decal, material, local=(0.0, 0.0, 0.0), z_axis=z)
        opacity = 0.45 * 0.8
        detail = pdu.add_detail_normals(self.receiver["normal"], self.decal["normal"], z)
        close(self, out["normal"], pdu.blend_normals(self.receiver["normal"], detail, opacity * 0.6))
        wg = opacity * 0.9
        y = pdu.luminance(self.receiver["reflectance"])
        grey = pdu.overlay_blend_approx(y, 0.12)
        close(self, out["reflectance"], [a + (grey - a) * wg for a in self.receiver["reflectance"]])
        self.assertAlmostEqual(out["smoothness"], 0.3 + (pdu.overlay_blend(0.3, 0.7) - 0.3) * wg)


if __name__ == "__main__":
    unittest.main()
