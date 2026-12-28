"""The compare side of ``scripts/ready_file_check.py`` (WOR-3212), without Blender.
``test_ready_file_check_blender.py`` runs the whole command on real .blend files."""

from __future__ import annotations

import contextlib
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))
import ready_file_check  # noqa: E402
from ready_file_check import Comparison, file_problems, read_snapshot, save_snapshot  # noqa: E402


def snapshot(content, table=None, blend="/x/Packages/Ship/scene.blend"):
    return {"blend": blend, "content": content, "table": table or {}, "problems": [], "features": {"built_slots": 1}}


def rows(a, b):
    return Comparison(a, b).rows


class ReadyFileCheckTests(unittest.TestCase):
    def test_float32_rounding_is_not_a_difference(self) -> None:
        self.assertEqual(rows(snapshot({"v": [0.1]}), snapshot({"v": [0.10000000149]})), [])
        self.assertEqual(len(rows(snapshot({"v": [0.1]}), snapshot({"v": [0.1001]}))), 1)

    def test_the_rounding_of_a_matrix_is_measured_against_the_length_of_its_axis(self) -> None:
        # A fog box of the 890 Jump, turned a quarter: the error of a cell near 0 comes from the 8.5 in its column.
        old = [[1.8874477802910405e-07, 8.500000953674316, -1.092784742695585e-07, -10.4], [0.0, -3.715468324116955e-07, -2.5, -1.5],
               [-2.500000238418579, 6.417322424567828e-07, -8.250294876801807e-15, -12.4], [0.0, 0.0, 0.0, 1.0]]
        new = [[-1.092784742695585e-07, 8.5, -1.092784742695585e-07, -10.4], [-0.0, -3.715468039899861e-07, -2.5, -1.5],
               [-2.5, -3.715468039899861e-07, 4.776714404065591e-15, -12.4], [0.0, 0.0, 0.0, 1.0]]
        self.assertEqual(rows(snapshot({"matrix_basis": old}), snapshot({"matrix_basis": new})), [])
        self.assertEqual(len(rows(snapshot({"colours": old}), snapshot({"colours": new}))), 2, "only a matrix has axes")
        small = [[cell / 100 for cell in row] for row in old]
        turned = [[*row] for row in small]
        turned[2][1] += 1e-6  # the same error on an axis of 0.085 is more than rounding
        self.assertEqual([row["where"] for row in rows(snapshot({"matrix_basis": small}), snapshot({"matrix_basis": turned}))], ["matrix_basis/2/1"])
        moved = [[*row] for row in old]
        moved[0][3] += 1e-4
        self.assertEqual([row["where"] for row in rows(snapshot({"matrix_basis": old}), snapshot({"matrix_basis": moved}))], ["matrix_basis/0/3"])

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

    def test_only_a_compare_that_asks_for_it_ignores_the_case_of_a_picture_name(self) -> None:
        def picture(path: str, digest: str = "1", size: int | None = 4) -> dict:
            return snapshot({"f": {"path": path, "bytes": size, "sha256": digest}})

        def found(other: dict, **rule: bool) -> int:
            return len(Comparison(picture("/a/genericGrime.png"), other, **rule).rows)
        self.assertEqual(found(picture("/b/genericgrime.png"), any_case=True), 0)
        self.assertEqual(found(picture("/b/genericgrime.png")), 1, "strict unless asked")
        self.assertEqual(found(picture("/b/genericgrime.png", digest="2"), any_case=True), 1, "other content")
        self.assertEqual(found(picture("/b/genericgrime.png", size=5), any_case=True), 1, "other size")
        self.assertEqual(found(picture("/b/genericgrime.png", size=None), any_case=True), 1, "missing")
        self.assertEqual(found(picture("/b/generic_grime.png"), any_case=True), 1, "another name")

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

    def _run(self, folder: Path, *arguments) -> tuple[int, list[str]]:
        """The exit code, and the files that Blender opened. The text of a .blend is what it holds."""
        opened = []

        def take(_blender, blend, _folder, _label):
            opened.append(blend.name)
            picture = folder / "hull.png"
            return snapshot({"objects": {}, "text": blend.read_text(), "f": {"path": str(picture), "bytes": os.path.getsize(picture)}},
                            blend=str(blend)) | {"libraries": [str(folder / "lib.blend")], "saved_by": "", "blender": ""}
        with mock.patch.object(ready_file_check, "take_snapshot", take), contextlib.redirect_stdout(io.StringIO()):
            code = ready_file_check.main([*map(str, arguments), "--blender", "/bin/true", "--cache", str(folder / "cache")])
        return code, opened

    def test_the_cache_opens_each_file_once_until_something_behind_it_changes(self) -> None:
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name)
            a, b, c = (folder / f"{label}.blend" for label in "abc")
            for path, text in ((a, "same"), (b, "same"), (c, "diff"), (folder / "hull.png", "x"), (folder / "lib.blend", "1")):
                path.write_text(text)
            later = ready_file_check.time.time_ns() + 10**10  # the files are older than the read
            with mock.patch.object(ready_file_check.time, "time_ns", return_value=later):
                self.assertEqual(self._run(folder, a, b), (0, ["a.blend", "b.blend"]))
                self.assertEqual(self._run(folder, a, b), (0, []))
                self.assertEqual(self._run(folder, a, c), (1, ["c.blend"]))
                self.assertEqual(self._run(folder, a, b, a, c), (1, []))
                # Another library at the same path, with the same size and the same time.
                library, other = folder / "lib.blend", folder / "other"
                other.write_text("2")
                os.utime(other, ns=(library.stat().st_atime_ns, library.stat().st_mtime_ns))
                other.replace(library)
                self.assertEqual(self._run(folder, a, b), (0, ["a.blend", "b.blend"]))
                a.write_text("diff")
                self.assertEqual(self._run(folder, a, b), (1, ["a.blend"]))

    def test_the_cache_keeps_nothing_that_changed_during_the_read(self) -> None:
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name)
            for file in ("a.blend", "hull.png", "lib.blend"):
                (folder / file).write_text("x")
            with mock.patch.object(ready_file_check.time, "time_ns", return_value=0):  # the pictures are newer than the start
                for _ in range(2):
                    self.assertEqual(self._run(folder, folder / "a.blend", "--read"), (0, ["a.blend"]))

    def test_an_empty_or_unbuilt_file_is_not_ready(self) -> None:
        empty = snapshot({}) | {"features": {"unbuilt_slots": 3}}
        self.assertEqual(len(file_problems(empty, ["fog"])), 3)
        self.assertEqual(file_problems(snapshot({}), []), [])


if __name__ == "__main__":
    unittest.main()
