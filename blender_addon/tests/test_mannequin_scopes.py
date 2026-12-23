"""WOR-1407: a Mannequin fragment plays one option in each of its scopes.

A ship whose landing gear has a body-side clip per gear (an option tagged for that
gear's ``_Body`` scope) kept those gears folded: the landed pose played one option of
the fragment. Mannequin picks, for each scope, the option whose tags match the scope's
``ScopeDefs`` tags, and stacks the scopes by layer (WOR-1409 exports ``scope_defs``).

All names here are synthetic.
"""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

# The module is bpy-free; load the file alone (the runtime package imports mathutils).
_PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon" / "runtime" / "mannequin_scopes.py"
_SPEC = importlib.util.spec_from_file_location("sb_mannequin_scopes", _PATH)
_MODULE = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_MODULE)
fragment_scope_options = _MODULE.fragment_scope_options

SCOPE_DEFS = [
    {"name": "Gear", "context": "Ship", "layer": 1, "tags": []},
    {"name": "LegA", "context": "LegA", "layer": 0, "tags": ["Leg"]},
    {"name": "LegB", "context": "LegB", "layer": 0, "tags": ["Leg"]},
    {"name": "LegA_Body", "context": "Ship", "layer": 3, "tags": ["Gear_A"]},
    {"name": "LegB_Body", "context": "Ship", "layer": 2, "tags": ["Gear_B"]},
]


def _fragment(tags, frag_tags=("Deploy",), scope_defs=SCOPE_DEFS, weight=1.0):
    record = {"fragment": "Gear", "tags": list(tags), "frag_tags": list(frag_tags),
              "option_weight": weight, "scopes": [d["name"] for d in SCOPE_DEFS]}
    if scope_defs is not None:
        record["scope_defs"] = scope_defs
    return record


def _clip(name, *fragments):
    return {"name": name, "fragments": list(fragments)}


class FragmentScopeOptionsTests(unittest.TestCase):
    def test_each_scope_plays_the_option_of_its_tags_in_layer_order(self) -> None:
        clips = [
            _clip("gear_open", _fragment([]), _fragment([], frag_tags=["Compress"])),
            _clip("leg_open", _fragment(["Leg"])),
            _clip("body_a_open", _fragment(["Gear_A"])),
            _clip("body_b_open", _fragment(["Gear_B"])),
            _clip("body_a_close", _fragment(["Gear_A"], frag_tags=["Retract"])),
        ]
        self.assertEqual(
            fragment_scope_options(clips, "Gear", "Deploy"),
            [("leg_open", 0), ("gear_open", 0), ("body_b_open", 0), ("body_a_open", 0)],
        )

    def test_a_scope_takes_the_most_specific_matching_option(self) -> None:
        # The untagged option matches every scope; a tagged one wins where its tag is set.
        clips = [_clip("gear_open", _fragment([])), _clip("leg_open", _fragment(["Leg"]))]
        options = fragment_scope_options(clips, "Gear", "Deploy")
        self.assertEqual(options, [("leg_open", 0), ("gear_open", 0)])

    def test_one_clip_in_two_options_plays_once(self) -> None:
        # One clip authored as both the untagged and the tagged option.
        clips = [_clip("gear_open", _fragment(["Leg"]), _fragment([]))]
        self.assertEqual(fragment_scope_options(clips, "Gear", "Deploy"), [("gear_open", 0)])

    def test_tie_takes_the_heaviest_option(self) -> None:
        clips = [_clip("light", _fragment(["Gear_A"], weight=0.5)),
                 _clip("heavy", _fragment(["Gear_A"], weight=2.0))]
        self.assertIn(("heavy", 0), fragment_scope_options(clips, "Gear", "Deploy"))
        self.assertNotIn(("light", 0), fragment_scope_options(clips, "Gear", "Deploy"))

    def test_names_match_without_case(self) -> None:
        clips = [_clip("body_a_open", _fragment(["gear_a"], frag_tags=["deploy"]))]
        self.assertEqual(fragment_scope_options(clips, "gear", "DEPLOY"), [("body_a_open", 0)])

    def test_a_fragment_with_no_option_is_refused(self) -> None:
        with self.assertRaisesRegex(ValueError, "no option"):
            fragment_scope_options([_clip("gear_open", _fragment([]))], "Gear", "Retract")

    def test_each_owner_plays_its_own_option(self) -> None:
        # WOR-1856: each item has its own Mannequin controller, so a fragment several
        # items carry (a seat and an arm, both "SeatState") plays in each of them.
        seat = {**_clip("seat_retract", _fragment([], frag_tags=["Retract"])), "owner_entity": "Seat"}
        arm = {**_clip("arm_retract", _fragment([], frag_tags=["Retract"])), "owner_entity": "Arm"}
        options = fragment_scope_options([arm, seat], "Gear", "Retract")
        self.assertEqual(sorted(options), [("arm_retract", 0), ("seat_retract", 0)])

    def test_an_owner_without_option_does_not_refuse_the_others(self) -> None:
        seat = {**_clip("seat_retract", _fragment([], frag_tags=["Retract"])), "owner_entity": "Seat"}
        arm = {**_clip("arm_deploy", _fragment([], frag_tags=["Deploy"])), "owner_entity": "Arm"}
        self.assertEqual(fragment_scope_options([arm, seat], "Gear", "Retract"), [("seat_retract", 0)])

    def test_a_missing_option_weight_counts_as_one(self) -> None:
        # Older exports wrote null when the ADB had no OptionWeight (WOR-1856).
        clips = [_clip("light", _fragment(["Gear_A"], weight=0.5)),
                 _clip("plain", _fragment(["Gear_A"], weight=None))]
        self.assertIn(("plain", 0), fragment_scope_options(clips, "Gear", "Deploy"))

    def test_an_export_without_scope_defs_is_refused(self) -> None:
        clips = [_clip("gear_open", _fragment([], scope_defs=None))]
        with self.assertRaisesRegex(ValueError, "scope_defs"):
            fragment_scope_options(clips, "Gear", "Deploy")


if __name__ == "__main__":
    unittest.main()


class RigScopeOptionsTests(unittest.TestCase):
    def test_shared_option_uses_the_rig_clip_in_either_order(self):
        for guid in ("", "authored-guid"):
            option = {**_fragment(["Leg"]), "guid": guid}
            hull = {**_clip("hull", option), "sources": [{"skeleton_path": "Rig/Hull.chr"}]}
            leg = {**_clip("leg", dict(option)), "sources": [{"skeleton_path": "Rig\\Leg.chr"}]}
            other = {**leg, "name": "docked", "owner_entity": "docked ship"}
            for clips in ([hull, leg, other], [leg, hull, other]):
                self.assertEqual(
                    _MODULE.rig_scope_options(clips, "Gear", "Deploy", SCOPE_DEFS[1], "rig/leg.chr"),
                    [(leg, leg["fragments"][0])],
                )

    def test_does_not_reselect_a_lower_ranked_option_for_a_missing_rig(self):
        hull = {**_clip("hull", _fragment(["Leg"])), "sources": [{"skeleton_path": "rig/hull.chr"}]}
        leg = {**_clip("leg", _fragment([])), "sources": [{"skeleton_path": "rig/leg.chr"}]}
        self.assertEqual(
            _MODULE.rig_scope_options([leg, hull], "Gear", "Deploy", SCOPE_DEFS[1], "rig/leg.chr"),
            [],
        )
