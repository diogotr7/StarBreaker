"""WOR-847: interior content lands in the hull's Z-up frame.

Needs the real ``mathutils``, so it runs only inside Blender:

    blender -b --factory-startup --python-expr "import sys, unittest; \\
        sys.path[:0] = ['blender_addon', 'blender_addon/tests']; \\
        unittest.main(module='test_interior_container_axis', argv=['x'], exit=False)"
"""

from __future__ import annotations

import math
import sys
import unittest

try:
    import bpy  # noqa: F401
    from mathutils import Matrix

    HAVE_BPY = hasattr(bpy, "app") and hasattr(Matrix, "Identity")
except ImportError:
    HAVE_BPY = False


@unittest.skipUnless(HAVE_BPY, "requires bpy")
class InteriorContainerAxisTests(unittest.TestCase):
    def test_content_matches_scene_transforms(self) -> None:
        from starbreaker_addon.runtime.constants import SCENE_AXIS_CONVERSION
        from starbreaker_addon.runtime.importer.utils import (
            _scene_container_matrix_to_blender,
            _scene_matrix_to_blender,
        )

        def rows(matrix: Matrix) -> list[list[float]]:
            # scene.json stores the columns as rows.
            return [list(column) for column in matrix.transposed()]

        container = Matrix.Translation((0.5, 5.0, -0.2)) @ Matrix.Rotation(math.radians(30), 4, "Z")
        placement = Matrix.Translation((1.0, 7.0, 0.5)) @ Matrix.Rotation(math.radians(20), 4, "X")
        anchor = _scene_container_matrix_to_blender(rows(container))
        placed = _scene_matrix_to_blender(rows(placement))
        # Placed template meshes carry the axis conversion (vertex = C @ v).
        content = anchor @ placed @ SCENE_AXIS_CONVERSION
        expected = container @ placement
        for got_row, want_row in zip(content, expected):
            for got, want in zip(got_row, want_row):
                self.assertAlmostEqual(got, want, places=5)


if __name__ == "__main__":  # pragma: no cover
    unittest.main(argv=sys.argv[:1])
