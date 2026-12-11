"""The `starbreaker character build` request: find the program, build the argument list.

bpy-free. `find_program` resolves the program from the add-on preference (or
`PATH`) and raises `ProgramNotFound` with a plain message. `build_arguments`
returns the argument list for `subprocess` (never a shell string); its form is
`docs/decomposed-export-contract.md`, section "Character build".
"""

from __future__ import annotations

import os
import re
import shutil

PROGRAM_NAME = "starbreaker"
GENDERS = ("male", "female")
# The package names that `character build` accepts (contract, "Character build").
_PACKAGE_NAME = re.compile(r"[A-Za-z0-9_-]+\Z")


class ProgramNotFound(Exception):
    """The `starbreaker` program is not at the configured path, or not on `PATH`."""


class InvalidRequest(ValueError):
    """The add-on would send a request that the CLI refuses (a plain message)."""


def find_program(configured: str, which=shutil.which) -> str:
    """Return the path of the `starbreaker` program.

    `configured` is the add-on preference: when set it must name an existing
    file (the user chose it, so no search replaces it). When empty, `PATH` is
    searched.
    """
    configured = (configured or "").strip()
    if configured:
        if not os.path.isfile(configured):
            raise ProgramNotFound(
                f"The StarBreaker program was not found at {configured}. "
                "Set its path in Preferences > Add-ons > StarBreaker."
            )
        return configured
    found = which(PROGRAM_NAME)
    if not found:
        raise ProgramNotFound(
            "The StarBreaker program was not found. "
            "Set its path in Preferences > Add-ons > StarBreaker."
        )
    return found


def build_arguments(
    program: str,
    export_root: str,
    package: str,
    *,
    chf: str = "",
    gender: str = "",
    texture_mip: int = 0,
    data_p4k: str = "",
    wear: list[str] | None = None,
    outfit: bool = False,
    attach: list[str] | None = None,
) -> list[str]:
    """Argument list of one `character build --json` call.

    `wear`: catalogue class names; `outfit`: they are the whole outfit (also
    when empty), so the result has its `outfit` block. `attach`: `<port>=<class>`
    items for the carry ports.
    """
    if not export_root:
        raise InvalidRequest("Choose an export folder first.")
    if not _PACKAGE_NAME.match(package or ""):
        raise InvalidRequest(
            f"The name {package!r} cannot be used: use letters, digits, '_' and '-' only."
        )
    if bool(chf) == bool(gender):
        raise InvalidRequest("Choose a .chf file or a gender (not both).")
    if gender and gender not in GENDERS:
        raise InvalidRequest(f"Unknown gender {gender!r}.")
    if texture_mip < 0:
        raise InvalidRequest("The texture size step cannot be negative.")
    # `--name=value` and `--` before the folder: a value that starts with "-"
    # is never read as an option.
    args = [program, "character", "build", f"--package={package}"]
    args.append(f"--chf={chf}" if chf else f"--gender={gender}")
    args.append(f"--texture-mip={texture_mip}")
    if data_p4k:
        args.append(f"--p4k={data_p4k}")
    args += [f"--wear={piece}" for piece in wear or []]
    for item in attach or []:
        if "=" not in item:
            raise InvalidRequest(f"The item request {item!r} has no port.")
        args.append(f"--attach={item}")
    if outfit:
        args.append("--outfit")
    args += ["--json", "--", export_root]
    return args
