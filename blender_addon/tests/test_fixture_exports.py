"""Exercise fixture command construction without importing auto-exporting suites."""

import ast
from pathlib import Path
import types
import unittest
from unittest.mock import Mock, patch


class FixtureExportTests(unittest.TestCase):
    def test_fixture_helpers_use_the_datacore_name(self):
        for name in ("test_manifest.py", "test_templates.py"):
            with self.subTest(helper=name):
                path = Path(__file__).with_name(name)
                tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
                function = next(n for n in tree.body if isinstance(n, ast.FunctionDef)
                                and n.name == "_ensure_argo_mole_exported")
                run = Mock()
                binary = Path("synthetic-cli")
                namespace = {"REPO_ROOT": Path("synthetic-workspace"),
                             "_STARBREAKER_BIN": binary,
                             "subprocess": types.SimpleNamespace(run=run)}
                namespace.update({key: Path(key) for key in
                                  ("ARGO_EXTERIOR", "ARGO_INTERIOR", "COMPONENT_MASTER")})
                exec(compile(ast.Module(body=[function], type_ignores=[]), str(path), "exec"), namespace)
                with patch.object(Path, "is_file", lambda p: p == binary):
                    namespace[function.name]()
                run.assert_called_once()
                command = run.call_args.args[0]
                self.assertEqual(command[1:4], ["entity", "export", "ARGO_MOLE"])
                self.assertEqual(command[4], str(Path("synthetic-workspace") / "ships"))


if __name__ == "__main__":
    unittest.main()
