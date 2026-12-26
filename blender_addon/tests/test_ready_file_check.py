"""The compare side of ``scripts/ready_file_check.py`` (WOR-3212), without Blender.
``test_ready_file_check_blender.py`` runs the whole command on real .blend files."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))
from ready_file_check import Comparison, file_problems, read_snapshot, save_snapshot  # noqa: E402


def snapshot(content, table=None, blend="/x/Packages/Ship/scene.blend"):
    return {"blend": blend, "content": content, "table": table or {}, "problems": [], "features": {"built_slots": 1}}


def rows(a, b):
    return Comparison(a, b).rows


class ReadyFileCheckTests(unittest.TestCase):
    def test_float32_rounding_is_not_a_difference(self) -> None:
        self.assertEqual(rows(snapshot({"v": [0.1]}), snapshot({"v": [0.10000000149]})), [])
        self.assertEqual(len(rows(snapshot({"v": [0.1]}), snapshot({"v": [0.1001]}))), 1)

    def test_true_is_not_one_and_absent_is_not_none(self) -> None:
        self.assertEqual(len(rows(snapshot({"v": True}), snapshot({"v": 1}))), 1)
        self.assertEqual(len(rows(snapshot({"v": None}), snapshot({}))), 1)

    def test_shared_content_is_opened_and_every_user_is_named(self) -> None:
        a = snapshot({"one": "@M:1", "two": "@M:1"}, {"@M:1": {"name": "Paint", "gloss": 0.1}})
        b = snapshot({"one": "@M:2", "two": "@M:2"}, {"@M:2": {"name": "Paint", "gloss": 0.2}})
        self.assertEqual([row["where"] for row in rows(a, b)], ["one<Paint>/gloss", "two"])

    def test_equal_content_with_rounding_only_is_equal_for_every_user(self) -> None:
        a = snapshot({"one": "@M:1", "two": "@M:1"}, {"@M:1": {"name": "Paint", "gloss": 0.1}})
        b = snapshot({"one": "@M:2", "two": "@M:2"}, {"@M:2": {"name": "Paint", "gloss": 0.10000000149}})
        self.assertEqual(rows(a, b), [])

    def test_a_copied_export_tree_compares_by_file_content(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            files = []
            for index, data in enumerate((b"same", b"same", b"diff")):
                path = Path(folder, str(index), "hull.png")
                path.parent.mkdir()
                path.write_bytes(data)
                files.append({"path": str(path), "bytes": 4})
            self.assertEqual(rows(snapshot({"f": files[0]}), snapshot({"f": files[1]})), [])
            self.assertEqual(len(rows(snapshot({"f": files[0]}), snapshot({"f": files[2]}))), 1)
            lost = {"path": files[0]["path"], "bytes": None}
            self.assertEqual(len(rows(snapshot({"f": files[0]}), snapshot({"f": lost}))), 1)

    def test_a_saved_snapshot_needs_no_pictures_and_still_finds_a_changed_one(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            picture, saved = Path(folder, "hull.png"), Path(folder, "old.json.gz")
            picture.write_bytes(b"same")
            state = lambda: snapshot({"m": "@M:1"}, {"@M:1": {"name": "Paint", "gloss": 0.1, "files": [{"path": str(picture), "bytes": 4}]}})
            save_snapshot(state(), saved)
            picture.unlink()
            self.assertEqual(rows(read_snapshot(saved), read_snapshot(saved)), [])
            # The new export has another picture at the same path, with the same size.
            picture.write_bytes(b"diff")
            self.assertEqual([row["where"] for row in rows(read_snapshot(saved), state())], ["m<Paint>/files/0"])
            picture.write_bytes(b"same")
            self.assertEqual(rows(read_snapshot(saved), state()), [])
            other = state()
            other["table"]["@M:1"]["gloss"] = 0.2
            self.assertEqual([row["where"] for row in rows(read_snapshot(saved), other)], ["m<Paint>/gloss"])

    def test_text_that_names_its_own_package_folder_is_equal(self) -> None:
        a = snapshot({"root": "/x/Packages/Ship/scene.json"})
        b = snapshot({"root": "/y/z/Packages/Ship/scene.json"}, blend="/y/z/Packages/Ship/scene.blend")
        self.assertEqual(rows(a, b), [])

    def test_an_empty_or_unbuilt_file_is_not_ready(self) -> None:
        empty = snapshot({}) | {"features": {"unbuilt_slots": 3}}
        self.assertEqual(len(file_problems(empty, ["fog"])), 3)
        self.assertEqual(file_problems(snapshot({}), []), [])


if __name__ == "__main__":
    unittest.main()
