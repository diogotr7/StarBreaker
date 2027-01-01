# /// script
# dependencies = ["pefile", "capstone", "numpy"]
# ///
"""bpy-free: read the default of engine console variables from ``StarCitizen.exe`` (WOR-1525).

The exposure pass's CPU constants (``SExposureParams``, ``SHistogramParams``) are not in
the P4k; they are the defaults of the ``r_Exposure*`` CVars, compiled into the game. A CVar
is registered by code that loads the address of its global into ``r8`` and its name into
``rdx`` and then calls the console's ``Register`` method (vtable ``+0x40`` int, ``+0x48``
float). The default is the global's initial value in the executable.

``--check`` compares the exposure defaults of ``auto_exposure.py`` with the executable and
exits 1 on a difference: run it after a game update.

    uv run blender_addon/scripts/shader_compare/exe_cvar_defaults.py <StarCitizen.exe> \
        [--check] [r_ExposureCompensationEV0 ...]
"""

from __future__ import annotations

import argparse
import re
import struct
import sys
from pathlib import Path

import capstone
import numpy as np
import pefile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "starbreaker_addon" / "runtime"))
import auto_exposure  # noqa: E402

EXPOSURE_CVARS = [
    "r_exposureMeterMode", "r_exposureIncidentBlendAmt", "r_exposureIncidentMode",
    "r_exposureIncidentNumVectors", "r_exposureIncidentNumScenePos", "r_exposureIncidentSmoothingTime",
    "r_ExposureDiscardRatioDark", "r_ExposureDiscardRatioBright", "r_ExposureThresholdRange",
    "r_ExposureCompensationEV0", "r_ExposureCompensationEV4", "r_ExposureCompensationEV8",
    "r_ExposureCompensationEV12", "r_ExposureCompensationEV16",
    "r_ExposureMultiplierMin", "r_ExposureMultiplierMax",
]
RIP = re.compile(r"(\w+), \[rip ([+-]) (0x[0-9a-f]+)\]")


class Exe:
    def __init__(self, path: Path) -> None:
        self.pe = pefile.PE(str(path), fast_load=True)
        self.base = self.pe.OPTIONAL_HEADER.ImageBase
        self.data = path.read_bytes()
        text = next(s for s in self.pe.sections if s.Name.startswith(b".text"))
        self.text_va = self.base + text.VirtualAddress
        self.text = np.frombuffer(self.data, np.uint8, text.SizeOfRawData, text.PointerToRawData)
        self.md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)

    def offset(self, va: int) -> int:
        for s in self.pe.sections:
            if s.VirtualAddress <= va - self.base < s.VirtualAddress + s.SizeOfRawData:
                return s.PointerToRawData + va - self.base - s.VirtualAddress
        raise ValueError(hex(va))

    def va(self, offset: int) -> int:
        s = next(s for s in self.pe.sections if s.PointerToRawData <= offset < s.PointerToRawData + s.SizeOfRawData)
        return self.base + s.VirtualAddress + offset - s.PointerToRawData

    def lea_rdx_to(self, target: int) -> list[int]:
        """Addresses of the ``lea rdx, [rip + disp]`` (48 8D 15) that load ``target``."""
        t = self.text
        hits = np.nonzero((t[:-7] == 0x48) & (t[1:-6] == 0x8D) & (t[2:-5] == 0x15))[0]
        disp = t[hits + 3].astype(np.int64) | t[hits + 4].astype(np.int64) << 8 | t[hits + 5].astype(np.int64) << 16 | t[hits + 6].astype(np.int64) << 24
        disp = np.where(disp >= 2**31, disp - 2**32, disp)
        return [self.text_va + int(h) for h in hits[self.text_va + hits + 7 + disp == target]]

    def default(self, name: str) -> float | int:
        """The registered default; a name reference that is not a registration is skipped."""
        string = self.va(self.data.index(b"\0" + name.encode() + b"\0") + 1)
        for at in self.lea_rdx_to(string):
            try:
                return self._registered(at)
            except LookupError:
                continue
        raise LookupError(f"{name}: no registration found")

    def _registered(self, at: int) -> float | int:
        for start in range(at - 0x40, at):  # find an instruction boundary that reaches `at`
            code = self.data[self.offset(start) : self.offset(at) + 0x40]
            insns = list(self.md.disasm(code, start))
            if any(i.address == at for i in insns):
                break
        else:
            raise LookupError("no decode")
        glob = None
        for i in insns:
            m = RIP.match(i.op_str)
            if m and m.group(1) == "r8" and i.mnemonic == "lea":
                glob = i.address + i.size + int(m.group(3), 16) * (1 if m.group(2) == "+" else -1)
            if i.address > at and i.mnemonic == "call":
                if glob is None or not re.fullmatch(r"qword ptr \[rax \+ 0x4[08]\]", i.op_str):
                    break
                fmt = "<i" if i.op_str.endswith("0x40]") else "<f"
                return struct.unpack_from(fmt, self.data, self.offset(glob))[0]
        raise LookupError("no register call")


def check(values: dict) -> list[str]:
    params = auto_exposure.ExposureParams()
    want = {f"r_ExposureCompensationEV{int(ev)}": comp for ev, comp in auto_exposure.EV_COMPENSATION_POINTS}
    want |= {"r_ExposureDiscardRatioDark": params.discard_dark, "r_ExposureDiscardRatioBright": params.discard_bright,
             "r_ExposureThresholdRange": params.dynamic_range, "r_exposureIncidentBlendAmt": auto_exposure.INCIDENT_BLEND,
             "r_exposureMeterMode": 3,  # the mode whose limit is ``incident_stops``
             "r_ExposureMultiplierMin": params.min_exposure, "r_ExposureMultiplierMax": params.max_exposure}
    return [f"{k}: exe {values[k]:g}, auto_exposure {v:g}" for k, v in want.items() if abs(values[k] - v) > 1e-6]


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("exe", type=Path)
    ap.add_argument("names", nargs="*", help="CVar names (default: the exposure CVars)")
    ap.add_argument("--check", action="store_true", help="compare with auto_exposure.py; exit 1 on a difference")
    args = ap.parse_args()
    exe = Exe(args.exe)
    values = {n: exe.default(n) for n in args.names or EXPOSURE_CVARS}
    for n, v in values.items():
        print(f"{n:34} {v:g}")
    if args.check:
        diffs = check(values)
        print("\n".join(diffs) or "auto_exposure.py matches the executable")
        sys.exit(1 if diffs else 0)


if __name__ == "__main__":
    main()
