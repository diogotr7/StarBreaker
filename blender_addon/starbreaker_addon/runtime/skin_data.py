"""Extracted CalculateSkinBlemishes constants for the retained hand port.

The resource has a provenance note and a live shader-cache validation test.
Missing data raises an error; there is no separate copy of its values here.
"""

import json
from pathlib import Path

_DATA = json.loads((Path(__file__).resolve().parents[1] / "resources/skin_blemish_v1.json").read_text())
_CONSTANTS = _DATA["constants"]
PALE_MELANIN = tuple(_CONSTANTS["vPaleMelanin"])
DARK_MELANIN = tuple(_CONSTANTS["vDarkMelanin"])
BLEMISH_MIN_LUMINANCE, = _CONSTANTS["fMinLuminance"]
BLEMISH_MAX_LUMINANCE, = _CONSTANTS["fMaxLuminance"]
