"""A light's specular multiplier in Cycles (WOR-1576).

The engine scales a light's specular term by ``miscParams.specularMultiplier``
(scene.json ``specular_multiplier``) and not its diffuse. The importer keeps the
lamp out of glossy rays and adds a glossy-only copy at ``k`` times the energy.
Field values below are synthetic.
"""
import importlib.util
from pathlib import Path
import unittest

PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime/light_specular.py"
SPEC = importlib.util.spec_from_file_location("light_specular_under_test", PATH)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class _Data(dict):
    def __init__(self, energy):
        super().__init__()
        self.energy = energy

    def copy(self):
        twin = _Data(self.energy)
        twin.update(self)
        return twin


class _Collection:
    def __init__(self):
        self.objects = self
        self.linked = []

    def link(self, obj):
        self.linked.append(obj)


class _Object:
    def __init__(self, data, collection):
        self.data = data
        self.users_collection = [collection]
        self.visible_diffuse = self.visible_glossy = True
        self.visible_transmission = self.visible_volume_scatter = True

    def copy(self):
        twin = _Object(self.data, self.users_collection[0])
        twin.__dict__.update(self.__dict__)
        return twin


def lamp(energy=8.0):
    collection = _Collection()
    obj = _Object(_Data(energy), collection)
    collection.link(obj)
    return obj, collection


class SplitBySpecularTests(unittest.TestCase):
    def test_unauthored_or_unit_multiplier_leaves_the_lamp(self):
        for multiplier in (None, 1.0):
            obj, collection = lamp()
            self.assertEqual(MODULE.split_by_specular(obj, multiplier), [obj])
            self.assertTrue(obj.visible_glossy)
            self.assertEqual(collection.linked, [obj])

    def test_zero_multiplier_hides_glossy_rays_and_adds_no_copy(self):
        obj, collection = lamp()
        self.assertEqual(MODULE.split_by_specular(obj, 0.0), [obj])
        self.assertFalse(obj.visible_glossy)
        self.assertTrue(obj.visible_diffuse)
        self.assertEqual(obj.data.energy, 8.0)
        self.assertEqual(collection.linked, [obj])

    def test_fractional_multiplier_adds_a_glossy_only_copy(self):
        obj, collection = lamp()
        lamps = MODULE.split_by_specular(obj, 0.25)
        self.assertEqual(len(lamps), 2)
        copy = lamps[1]
        self.assertFalse(obj.visible_glossy)
        self.assertEqual(obj.data.energy, 8.0)
        self.assertTrue(copy.visible_glossy)
        self.assertFalse(copy.visible_diffuse or copy.visible_transmission or copy.visible_volume_scatter)
        self.assertIsNot(copy.data, obj.data)
        self.assertEqual(copy.data.energy, 2.0)
        self.assertEqual(copy.data[MODULE.PROP_LIGHT_SPECULAR_MULTIPLIER], 0.25)
        self.assertNotIn(MODULE.PROP_LIGHT_SPECULAR_MULTIPLIER, obj.data)
        self.assertEqual(collection.linked, [obj, copy])


class StateEnergyTests(unittest.TestCase):
    def test_state_energy_keeps_the_copy_scaled(self):
        data = _Data(0.0)
        self.assertEqual(MODULE.state_energy(data, 8.0), 8.0)
        data[MODULE.PROP_LIGHT_SPECULAR_MULTIPLIER] = 0.25
        self.assertEqual(MODULE.state_energy(data, 8.0), 2.0)


if __name__ == "__main__":
    unittest.main()
