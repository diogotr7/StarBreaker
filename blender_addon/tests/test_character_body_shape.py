"""Body sliders: the bone groups, scales and animation safety (bpy-free, WOR-1673).

A synthetic skeleton: no game names or values. Chains run along +X of each
rest frame, as in the game's player skeleton; a collar bone sits off the
spine's axis and the legs sit to the side of the pelvis, so those sliders
move joints.
"""

import itertools
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.character import body_shape as bs  # noqa: E402

# name: (parent, local head, body part, region) ; body part None = unmapped
BONES = {
    "root": (None, (0.0, 0.0, 0.0), None, None),
    "pelvis": ("root", (0.0, 1.0, 0.0), "T", "LowerBody"),
    "spineA": ("pelvis", (0.1, 0.0, 0.0), "T", "LowerBody"),
    "spineB": ("spineA", (0.1, 0.0, 0.0), "T", "UpperBody"),
    "collarL": ("spineB", (0.1, 0.0, 0.03), "T", "UpperBody"),
    "armL1": ("collarL", (0.15, 0.0, 0.0), "AL", "UpperBody"),
    "armL2": ("armL1", (0.3, 0.0, 0.0), "AL", "UpperBody"),
    "handL": ("armL2", (0.3, 0.0, 0.0), "AL", "UpperBody"),
    "fingerL": ("handL", (0.05, 0.0, 0.0), None, None),
    "bicepL": ("armL1", (0.15, -0.05, 0.0), None, None),
    "neck": ("spineB", (0.2, 0.0, 0.0), "H", "Head"),
    "head": ("neck", (0.1, 0.0, 0.0), "H", "Head"),
    "jaw": ("head", (0.02, 0.05, 0.0), None, None),
    "legL1": ("pelvis", (-0.05, 0.0, 0.1), "LL", "LowerBody"),
    "legL2": ("legL1", (0.45, 0.0, 0.0), "LL", "LowerBody"),
    "footL": ("legL2", (0.45, 0.0, 0.0), "LL", "LowerBody"),
}


def make(bones=BONES):
    skeleton = bs.Skeleton(parents={n: b[0] for n, b in bones.items()}, local_heads={n: b[1] for n, b in bones.items()})
    joints = [bs.Joint(n, b[2], b[3], "") for n, b in bones.items() if b[2]]
    return bs.BodyRig(joints, skeleton)


def descendants(rig, names):
    found = set(names)
    for name, parent in rig.skeleton.parents.items():  # parents first
        if parent in found:
            found.add(name)
    return found


class GroupTests(unittest.TestCase):
    def test_groups_follow_the_mapping_and_the_tree(self):
        rig = make()
        self.assertEqual(rig.root, "pelvis")
        self.assertEqual(rig.groups, {
            "height": ["root"],
            "head": ["head"],
            "shoulders": ["collarL"],
            "chest": ["spineB"],
            "waist": ["spineA"],
            "hips": ["pelvis"],
            "arms": ["armL1", "armL2"],
            "legs": ["legL1", "legL2"],
        })

    def test_length_axis_points_to_the_mapped_children(self):
        rig = make()
        self.assertEqual(rig.axes["pelvis"], 0)  # to the spine (own part), not the legs (sideways)
        self.assertEqual(rig.axes["handL"], 0)  # an end joint takes its parent's
        turned = dict(BONES, collarL=("spineB", (0.0, 0.1, 0.0), "T", "UpperBody"),
                      armL1=("collarL", (0.0, 0.15, 0.0), "AL", "UpperBody"))
        self.assertEqual(make(turned).axes["collarL"], 1)

    def test_an_absent_joint_or_two_roots_is_an_error(self):
        skeleton = bs.Skeleton(parents={"a": None}, local_heads={"a": (0, 0, 0)})
        with self.assertRaises(bs.BodyShapeError):
            bs.BodyRig([bs.Joint("b", "T", "LowerBody", "")], skeleton)
        two = dict(BONES, other=("root", (0, 0, 0), "T", "LowerBody"))
        with self.assertRaises(bs.BodyShapeError):
            make(two)


class ScaleTests(unittest.TestCase):
    def test_each_slider_changes_only_its_group(self):
        rig = make()
        for slider in bs.SLIDERS:
            wanted, _ = rig.effective({slider.key: slider.maximum})
            changed = {n for n, w in wanted.items() if max(abs(x - 1.0) for x in w) > 1e-9}
            group = set(rig.groups[slider.key])
            if slider.kind == "uniform":
                expect = descendants(rig, group)
            else:  # the group and its unmapped bones below (a corrective bone follows its limb)
                expect = set(group)
                for name, parent in rig.skeleton.parents.items():
                    if parent in expect and name not in rig.joints:
                        expect.add(name)
            self.assertEqual(changed, expect, slider.key)

    def test_aligned_inheritance_of_the_pose_scales_gives_the_wanted_scales(self):
        rig = make()
        values = {s.key: v for s, v in zip(bs.SLIDERS, itertools.cycle((1.1, 0.9, 1.25)))}
        scales = bs.pose_scales(rig, values)
        wanted, _ = rig.effective(values)
        result: dict[str, tuple] = {}
        for name, parent in rig.skeleton.parents.items():  # ALIGNED: parent scale times own, axis by axis
            up = result[parent] if parent else bs.ONE
            result[name] = bs._mul(up, scales[name])
            for a, b in zip(result[name], wanted[name]):
                self.assertAlmostEqual(a, b, places=9, msg=name)

    def test_a_thickness_keeps_the_length_axis(self):
        rig = make()
        wanted, _ = rig.effective({"arms": 1.4})
        self.assertEqual(wanted["armL1"], (1.0, 1.4, 1.4))
        self.assertEqual(wanted["handL"], bs.ONE)
        self.assertEqual(wanted["bicepL"], (1.0, 1.4, 1.4))
        wanted, _ = rig.effective({"shoulders": 1.2})
        self.assertEqual(wanted["collarL"], (1.2, 1.0, 1.0))
        self.assertEqual(wanted["armL1"], bs.ONE)

    def test_uniform_sliders_carry_to_every_bone_below(self):
        rig = make()
        wanted, _ = rig.effective({"height": 1.1, "arms": 1.2})
        self.assertAlmostEqual(wanted["jaw"][0], 1.1)
        self.assertAlmostEqual(wanted["armL1"][1], 1.1 * 1.2)
        self.assertAlmostEqual(wanted["armL1"][0], 1.1)


class AnimationTests(unittest.TestCase):
    def test_safe_sliders_move_no_joint(self):
        rig = make()
        safe = {s.key: bs.animation_safe(rig, s.key) for s in bs.SLIDERS}
        self.assertEqual(safe, {
            "height": True, "head": True, "arms": True, "legs": True, "waist": True,
            "shoulders": False, "hips": False, "chest": False,
        })
        self.assertEqual(bs.moved_joints(rig, {"shoulders": 1.2}), ["armL1"])

    def test_bind_noise_off_the_axis_is_not_a_move(self):
        noisy = dict(BONES, armL2=("armL1", (0.3, 0.000003, -0.000002), "AL", "UpperBody"))
        self.assertTrue(bs.animation_safe(make(noisy), "arms"))
        bent = dict(BONES, armL2=("armL1", (0.3, 0.01, 0.0), "AL", "UpperBody"))
        self.assertFalse(bs.animation_safe(make(bent), "arms"))


if __name__ == "__main__":
    unittest.main()
