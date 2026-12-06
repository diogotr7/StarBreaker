"""Hold retained legacy material/light constants to their tracked inventory.

This scoped guard is not a proof of the constants or a repository-wide audit.
The register was extracted from production source at the WOR-1049 base.
"""

import ast
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]


class InputProvenanceTests(unittest.TestCase):
    def test_retained_fallback_values_match_the_provenance_register(self):
        register = json.loads((ROOT / "docs/retirement/retained-input-provenance.json").read_text())
        path = ROOT / "blender_addon/starbreaker_addon/runtime/importer/builders.py"
        tree = ast.parse(path.read_text())
        function = next(n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef)
                        and n.name == register["addon_function"])
        writes = []
        for node in ast.walk(function):
            if not isinstance(node, ast.Assign):
                continue
            socket_value = (any(isinstance(t, ast.Attribute) and t.attr == "default_value"
                                for t in node.targets) and isinstance(node.value, ast.Constant))
            roughness = any(isinstance(t, ast.Name) and t.id == "roughness_default" for t in node.targets)
            if socket_value or roughness:
                writes.append(ast.unparse(node))
        self.assertEqual(sorted(writes), register["addon_assignments"],
                         "Resolve source provenance before adding legacy fallback values")

    def test_retained_light_proxy_constants_match_the_provenance_register(self):
        register = json.loads((ROOT / "docs/retirement/retained-input-provenance.json").read_text())
        source = (ROOT / "crates/starbreaker-3d/src/socpak.rs").read_text()
        constants = dict(re.findall(r"const (\w*(?:INTENSITY|PROXY)\w*): f32 = ([^;]+);", source))
        self.assertEqual(constants, register["rust_constants"],
                         "Resolve source units before adding intensity/proxy factors")
