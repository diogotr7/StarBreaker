"""Guard extracted skin data against literal copies in the hand port."""

import ast
from pathlib import Path
import unittest

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"


class SkinDataTests(unittest.TestCase):
    def test_skin_builder_has_no_module_level_numeric_data(self):
        tree = ast.parse((ADDON / "runtime/importer/skin.py").read_text())
        for node in tree.body:
            if isinstance(node, (ast.Assign, ast.AnnAssign)):
                numbers = [n.value for n in ast.walk(node.value)
                           if isinstance(n, ast.Constant) and isinstance(n.value, (int, float))]
                self.assertEqual(numbers, [], "shader data belongs in the extracted resource")
