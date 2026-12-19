"""The live face shape maths (`character/face_shape.py`, bpy-free; WOR-1672).

All data here is synthetic (3 heads, 3 face parts, a quad mesh), not game values."""

from __future__ import annotations

import importlib.util
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_shader_compare_game_tonemap import np  # noqa: E402  (the real numpy, past the stubs)

MODULE = Path(__file__).resolve().parents[1] / "starbreaker_addon" / "character" / "face_shape.py"


def load_module():
    loaded = sys.modules.get("numpy")
    sys.modules["numpy"] = np  # face_shape must bind the real numpy
    try:
        spec = importlib.util.spec_from_file_location("face_shape_under_test", MODULE)
        module = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = module  # dataclasses look the module up by name
        spec.loader.exec_module(module)
    finally:
        sys.modules["numpy"] = loaded if loaded is not None else np
    return module


class Writer:
    """Writes arrays as the exporter does (4-byte aligned, little endian)."""

    def __init__(self) -> None:
        self.data = bytearray()
        self.table: dict = {}

    def put(self, name: str, values, dtype: str) -> str:
        while len(self.data) % 4:
            self.data.append(0)
        array = np.asarray(values)
        if dtype == "<u2/65535":
            raw = np.round(array * 65535.0).astype("<u2")
        else:
            raw = array.astype(dtype)
        self.table[name] = {"offset": len(self.data), "dtype": dtype, "shape": list(array.shape)}
        self.data += raw.tobytes()
        return name

    def by_control(self, name: str, controls: int, entries: list) -> dict:
        entries = sorted(entries, key=lambda e: (e[0], e[1]))
        ptr = np.zeros(controls + 1, dtype=np.uint32)
        for control, _, _ in entries:
            ptr[control + 1] += 1
        return {
            "ptr": self.put(f"{name}_ptr", np.cumsum(ptr), "<u4"),
            "index": self.put(f"{name}_index", [e[1] for e in entries], "<u2"),
            "delta": self.put(f"{name}_delta", np.array([e[2] for e in entries], dtype=np.float32).reshape(-1, 3), "<f4"),
        }


HEADS, PARTS = 3, 3
QUAD = [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]]
TRIS = np.array([[0, 1, 2], [0, 2, 3]])


def synthetic_shape(fs):
    w = Writer()
    controls = HEADS * PARTS
    # head 1, part 0 moves vertex 2 up; head 2, part 1 moves vertex 0 along x.
    head_moves = [(1 * PARTS + 0, 2, [0, 0, 1]), (2 * PARTS + 1, 0, [0.5, 0, 0])]
    fitted_base = [[0.5, 0.5, 0.1], [2, 2, 2]]
    block = {
        "version": 1,
        "data": "face_shape.bin",
        "heads": ["base", "h1", "h2"],
        "regions": [
            {"name": "LeftThing", "label": "Thing", "visible": True, "symmetry": 1},
            {"name": "RightThing", "label": "Thing", "visible": False, "symmetry": 0},
            {"name": "Middle", "label": "Middle", "visible": True, "symmetry": None},
        ],
        "selectable": [1, 2],
        "file": [[[1, 65535]], [[2, 32768], [1, 32767]], []],
        "meshes": [
            {"entity": "head", "kind": "shaped", "vertices": 4,
             "base": w.put("mesh0_base", np.array(QUAD, dtype=np.float32), "<f4"),
             "normals": w.put("mesh0_normals", np.array([[0, 0, 1]] * 4, dtype=np.float32), "<f4"),
             "weld": w.put("mesh0_weld", [0, 1, 2, 3], "<u4"),
             "moves": w.by_control("mesh0_moves", controls, head_moves)},
            {"entity": "hair", "kind": "fitted", "vertices": 2,
             "base": w.put("mesh1_base", np.array(fitted_base, dtype=np.float32), "<f4"),
             "fit": {"ptr": w.put("mesh1_fit_ptr", [0, 2, 3], "<u4"),
                     "index": w.put("mesh1_fit_index", [2, 0, 1], "<u2"),
                     "weight": w.put("mesh1_fit_weight", [0.75, 0.25, 1.0], "<u2/65535")},
             # vertex 0 skinned 0.5 to the jaw, vertex 1 to no moving joint.
             "skin": {"ptr": w.put("mesh1_skin_ptr", [0, 1, 1], "<u4"),
                      "index": w.put("mesh1_skin_index", [0], "<u2"),
                      "weight": w.put("mesh1_skin_weight", [0.5], "<u2/65535")}},
        ],
        "joints": {"names": ["jaw"], "moves": w.by_control("joints", controls, [(1 * PARTS + 0, 0, [0, 0.25, 0])])},
        "region_weights": w.put("head_region_weights", np.array(
            [[1, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], dtype=np.float32), "<f4"),
        "not_live": [],
    }
    block["arrays"] = w.table
    return fs.FaceShape.from_block(block, bytes(w.data))


@unittest.skipIf(np is None, "needs numpy")
class FaceShapeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fs = load_module()
        self.shape = synthetic_shape(self.fs)

    def test_weight_rule_clamps_normalises_and_keeps_four_heads(self) -> None:
        # Part 0: head 1 listed twice clamps to 1; with head 2 at 1 the part normalises to ½ each.
        # Part 1: six heads, the two smallest dropped, the lower head first on a tie.
        weights = [[(1, 0.7), (1, 0.7), (2, 1.0)],
                   [(0, 0.1), (1, 0.1), (2, 0.2), (3, 0.2), (4, 0.2), (5, 0.2)]]
        m = self.fs.dna_matrix(weights, 6)
        self.assertEqual(m.dtype, np.float32)
        self.assertEqual(m[1, 0], np.float32(0.5))
        self.assertEqual(m[2, 0], np.float32(0.5))
        self.assertEqual(list(np.flatnonzero(m[:, 1])), [2, 3, 4, 5])
        self.assertAlmostEqual(float(m[:, 1].sum()), 1.0, places=6)

    def test_weight_rule_drops_the_lower_head_on_a_tie(self) -> None:
        m = self.fs.dna_matrix([[(h, 0.2) for h in range(5)]], 5)
        self.assertEqual(m[0, 0], 0.0)
        self.assertTrue(all(m[h, 0] == np.float32(0.25) for h in range(1, 5)))

    def test_weight_rule_refuses_an_unknown_head(self) -> None:
        with self.assertRaises(ValueError):
            self.fs.dna_matrix([[(7, 1.0)]], 3)

    def test_arrays_decode_by_dtype(self) -> None:
        weight = self.shape.array("mesh1_fit_weight")
        self.assertEqual(weight.dtype, np.float32)
        np.testing.assert_allclose(weight, [0.75, 0.25, 1.0], atol=1e-4)
        self.assertEqual(self.shape.array("mesh0_base").shape, (4, 3))

    def test_file_weights_are_fractions_of_65535(self) -> None:
        self.assertEqual(self.shape.file_weights()[0], [(1, 1.0)])

    def test_shaped_mesh_moves_by_its_coefficients(self) -> None:
        m = self.fs.dna_matrix([[(1, 0.5)], [(2, 1.0)], []], HEADS)
        coef = self.fs.coefficients(m)
        head = self.shape.mesh("head")
        got = self.fs.shaped_positions(self.shape, head, coef)
        want = np.array(QUAD, dtype=np.float64)
        want[2, 2] += 1.0  # part 0 normalises head 1 to weight 1
        want[0, 0] += 0.5
        np.testing.assert_allclose(got, want, atol=1e-7)

    def test_fitted_mesh_follows_the_weighted_head_move(self) -> None:
        move = np.array([[1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, 0]], dtype=np.float64)
        got = self.fs.fitted_positions(self.shape, self.shape.mesh("hair"), move)
        np.testing.assert_allclose(got[0], [0.5 + 0.25, 0.5, 0.1 + 0.75], atol=1e-4)
        np.testing.assert_allclose(got[1], [2, 3, 2], atol=1e-4)

    def test_fitted_mesh_follows_its_skin_weighted_joint_offsets(self) -> None:
        # WOR-2671: a fitted part is skinned against its own bind, so the identity's joint
        # offsets carry it on top of the head move.
        coef = self.fs.coefficients(self.fs.dna_matrix([[(1, 1.0)], [], []], HEADS))
        head_move = np.zeros((4, 3))
        joint_move = self.fs.joint_moves(self.shape, coef)
        got = self.fs.fitted_positions(self.shape, self.shape.mesh("hair"), head_move, joint_move)
        np.testing.assert_allclose(got[0], [0.5, 0.5 + 0.125, 0.1], atol=1e-4)
        np.testing.assert_allclose(got[1], [2, 2, 2], atol=1e-4)

    def test_joint_offsets(self) -> None:
        coef = self.fs.coefficients(self.fs.dna_matrix([[(1, 1.0)], [], []], HEADS))
        np.testing.assert_allclose(self.fs.joint_offsets(self.shape, coef)["jaw"], [0, 0.25, 0])

    def test_normals_keep_on_unchanged_geometry_and_turn_with_a_tilt(self) -> None:
        base = np.array(QUAD, dtype=np.float64)
        s = 0.5 ** 0.5
        authored = np.array([[s, 0, s]] * 4)
        weld = np.arange(4)
        np.testing.assert_allclose(self.fs.transfer_normals(base, base, TRIS, authored, weld), authored, atol=1e-9)
        tilted = base[:, [0, 2, 1]] * [1, -1, 1]  # 90° about x: +Z facing becomes -Y facing
        got = self.fs.transfer_normals(base, tilted, TRIS, authored, weld)
        np.testing.assert_allclose(got, [[s, -s, 0]] * 4, atol=1e-9)

    def test_anchor_is_the_weighted_centre_of_a_part(self) -> None:
        got = self.fs.anchors(self.shape, np.array(QUAD, dtype=np.float64))
        np.testing.assert_allclose(got, [[0.5, 0, 0], [1, 1, 0], [0, 1, 0]])

    def test_symmetry_hides_the_mirror_of_a_shown_part(self) -> None:
        shown = [r.name for r in self.fs.shown_regions(self.shape.regions, symmetric=True)]
        self.assertEqual(shown, ["LeftThing", "Middle"])
        self.assertEqual(len(self.fs.shown_regions(self.shape.regions, symmetric=False)), 3)

    def test_row_titles_name_the_side_when_labels_collide(self) -> None:
        both = self.fs.row_titles(self.shape.regions)
        self.assertEqual(both, {0: "Thing (LeftThing)", 1: "Thing (RightThing)", 2: "Middle"})
        one = self.fs.row_titles(self.fs.shown_regions(self.shape.regions, symmetric=True))
        self.assertEqual(one, {0: "Thing", 2: "Middle"})

    def test_symmetric_copy_writes_the_mirror(self) -> None:
        got = self.fs.symmetric_copy([[(1, 0.5)], [(2, 1.0)], [(2, 1.0)]], self.shape.regions, 0)
        self.assertEqual(got, [[(1, 0.5)], [(1, 0.5)], [(2, 1.0)]])

    def test_random_face_uses_the_selectable_heads_and_mirrors(self) -> None:
        rng = np.random.default_rng(1)
        for _ in range(20):
            weights = self.fs.random_weights(rng, self.shape.selectable, self.shape.regions, symmetric=True)
            self.assertEqual(weights[0], weights[1])
            for part in weights:
                self.assertTrue(1 <= len(part) <= 2)
                self.assertTrue(all(h in (1, 2) and 0 < v <= 1 for h, v in part))

    def test_load_reads_the_block_and_data_beside_scene_json(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            scene = Path(folder) / "scene.json"
            scene.write_text(json.dumps({"root_entity": {"character": {"face_shape": self.shape.block}}}), encoding="utf-8")
            (Path(folder) / "face_shape.bin").write_bytes(self.shape.data)
            loaded = self.fs.FaceShape.load(scene)
            self.assertEqual([m.entity for m in loaded.meshes], ["head", "hair"])
            scene.write_text(json.dumps({"root_entity": {"character": {}}}), encoding="utf-8")
            self.assertIsNone(self.fs.FaceShape.load(scene))


if __name__ == "__main__":
    unittest.main()
