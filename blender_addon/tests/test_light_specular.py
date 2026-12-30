"""A light's specular multiplier in Cycles (WOR-1576).

The engine scales a light's specular term by ``miscParams.specularMultiplier``
(scene.json ``specular_multiplier``) and not its diffuse. The exporter keeps the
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


class StateEnergyTests(unittest.TestCase):
    def test_state_energy_keeps_the_copy_scaled(self):
        data = _Data(0.0)
        self.assertEqual(MODULE.state_energy(data, 8.0), 8.0)
        data[MODULE.PROP_LIGHT_SPECULAR_MULTIPLIER] = 0.25
        self.assertEqual(MODULE.state_energy(data, 8.0), 2.0)


if __name__ == "__main__":
    unittest.main()
