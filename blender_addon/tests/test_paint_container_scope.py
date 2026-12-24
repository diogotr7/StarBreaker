"""A paint switch leaves what an object container placed alone (WOR-2032).

In the game a paint item tints the vehicle entity and its loadout. The brushes of
an object container (``interiors[]``) keep the material and palette their .mtl
authors, also when they use the exterior material file: the Clipper's headlight
brushes stay in ``drak_clipper_default`` colours under the Apis paint.
"""
from contextlib import nullcontext
import sys
import types
import unittest
from unittest.mock import patch

from test_package_ops import FakeObject, _load_package_ops


def _scene():
    root = FakeObject('synthetic root', starbreaker_palette_id='synthetic/base')
    hull = FakeObject('synthetic hull', starbreaker_material_sidecar='base.materials.json')
    hull.type = 'MESH'
    anchor = FakeObject('interior_Synthetic.Parent_synthetic_container_000')
    brush_anchor = FakeObject('synthetic brush_anchor')
    brush = FakeObject('synthetic brush', starbreaker_material_sidecar='base.materials.json')
    brush.type = 'MESH'
    root.children += [hull, anchor]
    anchor.children.append(brush_anchor)
    brush_anchor.children.append(brush)
    interiors = [types.SimpleNamespace(name='synthetic_container', parent_entity_name='Synthetic.Parent')]
    return root, hull, brush, interiors


class ContainerMembersTests(unittest.TestCase):
    def test_members_are_the_objects_below_a_container_anchor(self):
        _load_package_ops()
        from sb_pkg_test_runtime import container_scope

        root, hull, brush, interiors = _scene()
        names = container_scope.container_member_names(root, interiors)
        self.assertIn(brush.name, names)
        self.assertNotIn(hull.name, names)

    def test_an_anchor_marked_with_its_interior_index_counts_too(self):
        _load_package_ops()
        from sb_pkg_test_runtime import container_scope

        root, hull, brush, interiors = _scene()
        anchor = root.children[1]
        anchor.name = 'renamed anchor'
        anchor[container_scope.PROP_INTERIOR_INDEX] = 0
        self.assertIn(brush.name, container_scope.container_member_names(root, interiors))


    def test_a_material_only_container_brushes_use_is_container_only(self):
        _load_package_ops()
        from sb_pkg_test_runtime import container_scope
        from test_package_ops import FakeMaterial, FakeSlot

        root, hull, brush, interiors = _scene()
        shared, hull_only, brush_only = (FakeMaterial(n) for n in ('shared', 'hull only', 'brush only'))
        hull.material_slots = [FakeSlot(shared), FakeSlot(hull_only), FakeSlot(None)]
        brush.material_slots = [FakeSlot(shared), FakeSlot(brush_only)]
        self.assertEqual(container_scope.container_only_material_names(root, interiors), {'brush only'})


class PaintContainerScopeTests(unittest.TestCase):
    def test_a_paint_with_its_own_sidecar_does_not_rebuild_container_brushes(self):
        ops, _ = _load_package_ops()
        root, hull, brush, interiors = _scene()
        package = types.SimpleNamespace(
            paints={'synthetic/paint': types.SimpleNamespace(exterior_material_sidecar='paint.materials.json')},
            liveries={'default': types.SimpleNamespace(material_sidecars=['base.materials.json'])},
            scene=types.SimpleNamespace(interiors=interiors, root_entity=types.SimpleNamespace(
                material_sidecar='base.materials.json', palette_id='synthetic/base')))
        rebuilt = []

        class Importer:
            def __init__(self, *args, **kwargs):
                pass

            def rebuild_object_materials(self, obj, palette_id):
                rebuilt.append((obj.name, palette_id))
                return 1

            def publish_translation_report(self):
                return {}

            def drawn_host_slots(self, package_root) -> dict:
                return {}

            def repaint_decal_copies(self, package_root, slots_before) -> None:
                pass

        with (
            patch.object(sys.modules['sb_pkg_test_runtime.importer'], 'PackageImporter', Importer),
            patch.object(ops, '_load_package_from_root', return_value=package),
            patch.object(ops, '_scene_instance_from_object', return_value=None),
            patch.object(ops, '_suspend_heavy_viewports', side_effect=lambda _: nullcontext()),
            patch.object(ops, '_temporary_object_mode', side_effect=lambda _: nullcontext()),
        ):
            ops.apply_paint_to_package_root(types.SimpleNamespace(), root, 'synthetic/paint')
        self.assertEqual(rebuilt, [(hull.name, 'synthetic/paint')])
        self.assertEqual(brush[ops.PROP_MATERIAL_SIDECAR], 'base.materials.json')


if __name__ == '__main__':
    unittest.main()
