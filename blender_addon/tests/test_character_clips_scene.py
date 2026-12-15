"""Which Action "Play animation" fills (WOR-2076 review): `clips_scene._clip_action`.

The clip's Action is named after the clip's file stem (`wave`, `idle`), so a
user Action or another armature's clip Action can have the same name. Only
the Action this armature's last clip made may be cleared and filled again.
Blender is stubbed: the names and armatures are synthetic.
"""

from __future__ import annotations

import sys
import types
import unittest
from pathlib import Path
from unittest import mock

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))
import starbreaker_addon.character  # noqa: E402,F401 - before the stub: the package registers UI when bpy imports

sys.modules.setdefault("bpy", types.ModuleType("bpy"))
from starbreaker_addon.character import clips_scene  # noqa: E402


class _Props:
    def __init__(self) -> None:
        self._props: dict[str, object] = {}

    def __getitem__(self, key: str) -> object:
        return self._props[key]

    def __setitem__(self, key: str, value: object) -> None:
        self._props[key] = value

    def __delitem__(self, key: str) -> None:
        del self._props[key]

    def __contains__(self, key: str) -> bool:
        return key in self._props

    def get(self, key: str, default: object = None) -> object:
        return self._props.get(key, default)


class _Curves(list):
    def clear(self) -> None:  # noqa: D401 - bpy collection API
        del self[:]


class _Action(_Props):
    def __init__(self, name: str) -> None:
        super().__init__()
        self.name = name
        self.library = None
        self.users = 0
        self.fcurves = _Curves(["key"])
        bag = types.SimpleNamespace(fcurves=self.fcurves)
        self.layers = [types.SimpleNamespace(strips=[types.SimpleNamespace(channelbags=[bag])])]


class _Actions(dict):
    def new(self, name: str) -> _Action:
        unique, n = name, 0
        while unique in self:
            n += 1
            unique = f"{name}.{n:03d}"
        action = _Action(unique)
        self[unique] = action
        return action


class _Armature(_Props):
    def __init__(self) -> None:
        super().__init__()
        self.animation_data = None

    def assign(self, action: _Action) -> None:
        """What `play` does after `_clip_action`: the armature uses it and records it."""
        if self.animation_data is None:
            self.animation_data = types.SimpleNamespace(action=None)
        self.animation_data.action = action
        action.users += 1
        self[clips_scene.PROP_ACTION] = action.name


class ClipActionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.actions = _Actions()
        fake = types.SimpleNamespace(data=types.SimpleNamespace(actions=self.actions))
        patcher = mock.patch.object(clips_scene, "bpy", fake)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_user_action_of_the_same_name_is_left_alone(self) -> None:
        user = self.actions.new("wave")
        armature = _Armature()
        action = clips_scene._clip_action(armature, "wave")
        self.assertIsNot(action, user)
        self.assertEqual(user.fcurves, ["key"])

    def test_two_armatures_with_the_same_stem_get_their_own_action(self) -> None:
        male, female = _Armature(), _Armature()
        first = clips_scene._clip_action(male, "wave")
        male.assign(first)
        second = clips_scene._clip_action(female, "wave")
        female.assign(second)
        self.assertIsNot(first, second)
        self.assertEqual(first.fcurves, ["key"])
        self.assertIs(male.animation_data.action, first)

    def test_the_armature_reuses_its_own_clip_action(self) -> None:
        armature = _Armature()
        first = clips_scene._clip_action(armature, "wave")
        armature.assign(first)
        again = clips_scene._clip_action(armature, "idle")
        self.assertIs(again, first)
        self.assertEqual(again.fcurves, [])
        self.assertEqual(again.name, "idle")

    def test_a_shared_clip_action_is_not_reused(self) -> None:
        male, female = _Armature(), _Armature()
        first = clips_scene._clip_action(male, "wave")
        male.assign(first)
        female.assign(first)  # the user linked the same Action to a second armature
        again = clips_scene._clip_action(male, "idle")
        self.assertIsNot(again, first)
        self.assertEqual(first.fcurves, ["key"])

    def test_a_user_action_assigned_and_recorded_by_name_is_not_reused(self) -> None:
        armature = _Armature()
        user = self.actions.new("wave")
        armature.assign(user)  # recorded name matches, but the add-on did not make it
        again = clips_scene._clip_action(armature, "wave")
        self.assertIsNot(again, user)
        self.assertEqual(user.fcurves, ["key"])


if __name__ == "__main__":
    unittest.main()
