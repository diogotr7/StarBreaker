"""Game-only lamp terms switched by the lighting mode (WOR-1994).

Realistic mutes the links out of the radius fade and clip box nodes (the fed input reads 1),
hides the glossy-only copies of the specular split and shows every other lamp to glossy rays.
Game match restores exactly what Realistic changed. Values are synthetic.
"""
import importlib.util
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

RUNTIME = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime"


def _load(name, path, package=None):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    if package:
        module.__package__ = package
    spec.loader.exec_module(module)
    return module


def _load_terms():
    package = ModuleType("sb_terms_runtime")
    package.__path__ = [str(RUNTIME)]
    with patch.dict(sys.modules, {package.__name__: package}):
        return _load(package.__name__ + ".lamp_game_terms", RUNTIME / "lamp_game_terms.py", package.__name__)


TERMS = _load_terms()
LIGHT_TREES = Path(__file__).resolve().parents[2] / "crates/starbreaker-blend/src"


class _Lamp(dict):
    __hash__ = object.__hash__

    def __init__(self, data=None, tree=None, visible_glossy=True):
        super().__init__()
        self.data = SimpleNamespace(node_tree=tree, **{}) if data is None else data
        self.visible_glossy, self.hide_render = visible_glossy, False


class _Data(dict):
    def __init__(self, tree=None):
        super().__init__()
        self.node_tree = tree


def _link(from_name):
    return SimpleNamespace(from_node=SimpleNamespace(name=from_name), to_socket=SimpleNamespace(default_value=0.0),
                           is_muted=False)


class LampGameTermTests(unittest.TestCase):
    def test_node_names_match_the_exporter(self):
        for file, name in (("light_tree.rs", "FADE_NODE"), ("light_tree_clip.rs", "CLIP_BOX_NODE")):
            source = (LIGHT_TREES / file).read_text(encoding="utf-8")
            self.assertIn(f'const {name}: &str = "{getattr(TERMS, name)}";', source)

    def test_camera_fade_is_a_game_term(self):
        """WOR-1966: Realistic mutes the camera-distance fade like the radius fade."""
        lamp = _Lamp(data=_Data(SimpleNamespace(links=[_link("camera fade")])))
        TERMS.apply_lamp_game_terms([lamp], game_match=False)
        link = lamp.data.node_tree.links[0]
        self.assertEqual((link.is_muted, link.to_socket.default_value), (True, 1.0))

    def test_realistic_mutes_fade_and_box_and_keeps_the_falloff(self):
        fade, box, gain = _link("fade window"), _link("box squared"), _link("phys gain")
        lamp = _Lamp(_Data(SimpleNamespace(links=[fade, box, gain])))
        counts = TERMS.apply_lamp_game_terms([lamp], game_match=False)
        self.assertEqual((fade.is_muted, box.is_muted, gain.is_muted), (True, True, False))
        self.assertEqual((fade.to_socket.default_value, box.to_socket.default_value), (1.0, 1.0))
        self.assertEqual(gain.to_socket.default_value, 0.0)
        self.assertEqual(counts["game_term_links_muted"], 2)
        TERMS.apply_lamp_game_terms([lamp], game_match=True)
        self.assertFalse(fade.is_muted or box.is_muted)

    def test_realistic_drops_the_specular_split_and_game_match_restores_it(self):
        lamp = _Lamp(_Data(), visible_glossy=False)  # the split lamp, hidden from glossy rays
        copy_data = _Data()
        copy_data[TERMS.PROP_LIGHT_SPECULAR_MULTIPLIER] = 0.25
        copy = _Lamp(copy_data)
        plain = _Lamp(_Data())
        counts = TERMS.apply_lamp_game_terms([lamp, copy, plain], game_match=False)
        self.assertTrue(lamp.visible_glossy and plain.visible_glossy)
        self.assertTrue(copy.hide_render)
        self.assertEqual((counts["lamps_glossy_shown"], counts["glossy_copies_hidden"]), (1, 1))
        self.assertEqual(TERMS.apply_lamp_game_terms([lamp, copy, plain], game_match=False), counts, "a second run")
        TERMS.apply_lamp_game_terms([lamp, copy, plain], game_match=True)
        self.assertFalse(lamp.visible_glossy)
        self.assertTrue(plain.visible_glossy)
        self.assertFalse(copy.hide_render)
        self.assertNotIn(TERMS.PROP_REALISTIC_CHANGED, lamp)

    def test_game_match_leaves_lamps_it_did_not_change(self):
        hidden = _Lamp(_Data(), visible_glossy=False)
        TERMS.apply_lamp_game_terms([hidden], game_match=True)
        self.assertFalse(hidden.visible_glossy)


if __name__ == "__main__":
    unittest.main()
