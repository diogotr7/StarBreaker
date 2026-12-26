"""A paint change on a ship whose hull has no palette leaves the cockpit alone (WOR-3854).

``liveries.json`` groups the material files by palette, so no group has the file of such a hull.
"""
from contextlib import nullcontext
import sys
import types
import unittest
from unittest.mock import patch

from test_package_ops import FakeObject, _load_package_ops

HULL, COCKPIT, PAINT = 'hull.materials.json', 'cockpit.materials.json', 'paint.materials.json'


def _package(liveries, paints):
    return types.SimpleNamespace(
        paints={name: types.SimpleNamespace(exterior_material_sidecar=file) for name, file in paints.items()},
        palettes={name: types.SimpleNamespace(id=name) for name in ('palette/cockpit', *paints)}, liveries=liveries,
        scene=types.SimpleNamespace(interiors=[], root_entity=types.SimpleNamespace(material_sidecar=HULL, palette_id=None)))


def _livery(palette, *files):
    return types.SimpleNamespace(palette_id=palette, material_sidecars=list(files))


COCKPIT_GROUP = {'palette/cockpit': _livery('palette/cockpit', COCKPIT)}


class HullWithoutPaletteTests(unittest.TestCase):
    def setUp(self):
        self.ops, _ = _load_package_ops()

    def test_the_exterior_is_the_file_of_the_hull(self):
        for liveries in (COCKPIT_GROUP, {}):
            with self.subTest(liveries=len(liveries)):
                self.assertEqual(self.ops._exterior_material_sidecars(_package(liveries, {})), {HULL})

    def test_a_hull_in_a_group_keeps_the_whole_group(self):
        liveries = {**COCKPIT_GROUP, 'palette/hull': _livery('palette/hull', HULL, 'gear.materials.json')}
        self.assertEqual(self.ops._exterior_material_sidecars(_package(liveries, {})), {HULL, 'gear.materials.json'})

    def test_the_paint_list_keeps_every_palette(self):
        """The hull has no palette of its own, so one of the list is the only way back to its own file."""
        package = _package(COCKPIT_GROUP, {'palette/red': PAINT})
        with patch.object(self.ops, 'available_palette_ids', return_value=['palette/cockpit']):
            self.assertEqual(self.ops.exterior_palette_ids(package), ['palette/cockpit', 'palette/red'])

    def _change(self, paints, *order, worn=None):
        """The objects that each paint change of ``order`` builds, on one ship.

        ``worn``: a paint that an older add-on put on the cockpit too, before the first change."""
        ops = self.ops
        root = FakeObject('synthetic root')
        files = {}
        for name, file in (('hull', HULL), ('cockpit', COCKPIT)):
            obj = FakeObject(name, starbreaker_material_sidecar=file)
            obj.type = 'MESH'
            root.children.append(obj)
            files[name] = types.SimpleNamespace(material_sidecar=file, palette_id='palette/cockpit' if name == 'cockpit' else None)
            if worn is not None:
                obj[ops.PROP_MATERIAL_SIDECAR] = paints[worn] or file
                obj[ops.PROP_PALETTE_ID] = worn
        if worn is not None:
            root[ops.PROP_PALETTE_ID] = worn
            if paints[worn]:
                root[ops.PROP_PAINT_VARIANT_SIDECAR] = paints[worn]
        rebuilt = []

        class Importer:
            def __init__(self, *args, **kwargs):
                pass

            def rebuild_object_materials(self, obj, palette_id):
                rebuilt.append(obj.name)
                obj[ops.PROP_PALETTE_ID] = palette_id
                return 1

            def apply_palette_to_package_root(self, package_root, palette_id):
                rebuilt.append('palette only')
                return 0

            def publish_translation_report(self):
                return {}

            def drawn_host_slots(self, package_root) -> dict:
                return {}

            def repaint_decal_copies(self, package_root, slots_before) -> None:
                pass

        seen = []
        with (
            patch.object(sys.modules['sb_pkg_test_runtime.importer'], 'PackageImporter', Importer),
            patch.object(ops, '_load_package_from_root', return_value=_package(COCKPIT_GROUP, paints)),
            patch.object(ops, '_scene_instance_from_object', side_effect=lambda obj: files.get(obj.name)),
            patch.object(ops, 'resolved_palette_id', side_effect=lambda _, palette, inherited=None: palette or inherited),
            patch.object(ops, '_suspend_heavy_viewports', side_effect=lambda _: nullcontext()),
            patch.object(ops, '_temporary_object_mode', side_effect=lambda _: nullcontext()),
        ):
            for paint in order:
                rebuilt.clear()
                ops.apply_paint_to_package_root(types.SimpleNamespace(), root, paint)
                seen.append(list(rebuilt))
        self.assertEqual(root.children[1][ops.PROP_MATERIAL_SIDECAR], COCKPIT)
        if worn is not None:
            self.assertEqual(root.children[1][ops.PROP_PALETTE_ID], 'palette/cockpit')
        return seen

    def test_a_paint_builds_the_hull_only(self):
        self.assertEqual(self._change({'palette/red': PAINT}, 'palette/red'), [['hull']])

    def test_a_paint_with_the_file_of_the_cockpit_leaves_the_cockpit_alone_afterwards(self):
        paints = {'palette/tan': COCKPIT, 'palette/red': PAINT}
        self.assertEqual(self._change(paints, 'palette/tan', 'palette/red', 'palette/tan'), [['hull']] * 3)

    def test_a_cockpit_that_an_older_add_on_painted_gets_its_own_look_back_once(self):
        paints = {'palette/red': PAINT, 'palette/blue': 'blue.materials.json', 'palette/tan': COCKPIT, 'palette/grey': None}
        for name, worn, order, last in (
            ('back to no paint', 'palette/red', ('palette/cockpit', 'palette/red'), ['hull']),
            ('another paint', 'palette/red', ('palette/blue', 'palette/red'), ['hull']),
            ('the same paint again', 'palette/red', ('palette/red', 'palette/blue'), ['hull']),
            ('a paint with the file of the cockpit', 'palette/tan', ('palette/red', 'palette/tan'), ['hull']),
            ('a paint with no file, then another', 'palette/grey', ('palette/grey', 'palette/grey'), ['palette only']),
        ):
            with self.subTest(name):
                self.assertEqual(self._change(paints, *order, worn=worn), [['cockpit', 'hull'], last])


if __name__ == '__main__':
    unittest.main()
