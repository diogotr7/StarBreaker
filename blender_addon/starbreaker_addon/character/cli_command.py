"""The `starbreaker character build` request: find the program, build the argument list.

bpy-free. `find_program` resolves the program from the add-on preference (or
`PATH`) and raises `ProgramNotFound` with a plain message. `build_arguments`
returns the argument list for `subprocess` (never a shell string); its form is
`docs/decomposed-export-contract.md`, section "Character build".
`choices_arguments` is the `character choices` request (the count and size of
the face choices of a set, WOR-1671); `style_list` reads the comma-separated
option ids of the "Selected styles" field. `clips_arguments` is the
`character clips` request (the pose and animation catalogue of a gender and
the clip assets of `--clip` ids, WOR-2076).
"""

from __future__ import annotations

import os
import re
import shutil

PROGRAM_NAME = "starbreaker"
GENDERS = ("male", "female")
CHOICE_SETS = ("file", "selected", "all")  # `--choices` (contract, "Character build")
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
    choices: str = "",
    styles: list[str] | None = None,
) -> list[str]:
    """Argument list of one `character build --json` call.

    `wear`: catalogue class names; `outfit`: they are the whole outfit (also
    when empty), so the result has its `outfit` block. `attach`: `<port>=<class>`
    items for the carry ports. `choices`: the face choice set (`""`: the
    program's default) and `styles` its option ids.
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
    args += _choice_arguments(choices, styles)
    if outfit:
        args.append("--outfit")
    args += ["--json", "--", export_root]
    return args


def _choice_arguments(choices: str, styles: list[str] | None) -> list[str]:
    if choices and choices not in CHOICE_SETS:
        raise InvalidRequest(f"Unknown face choice set {choices!r}.")
    args = [f"--choices={choices}"] if choices else []
    return args + [f"--style={style}" for style in styles or []]


def choices_arguments(
    program: str,
    *,
    chf: str = "",
    gender: str = "",
    data_p4k: str = "",
    choices: str = "",
    styles: list[str] | None = None,
) -> list[str]:
    """Argument list of one `character choices` call (prints JSON)."""
    if bool(chf) == bool(gender):
        raise InvalidRequest("Choose a .chf file or a gender (not both).")
    if gender and gender not in GENDERS:
        raise InvalidRequest(f"Unknown gender {gender!r}.")
    args = [program, "character", "choices", f"--chf={chf}" if chf else f"--gender={gender}"]
    if data_p4k:
        args.append(f"--p4k={data_p4k}")
    return args + _choice_arguments(choices, styles)


def clips_arguments(
    program: str,
    export_root: str,
    gender: str,
    *,
    data_p4k: str = "",
    clips: list[str] | None = None,
) -> list[str]:
    """Argument list of one `character clips --json` call (the catalogue, and the assets of `clips`)."""
    if not export_root:
        raise InvalidRequest("Choose an export folder first.")
    if gender not in GENDERS:
        raise InvalidRequest(f"Unknown gender {gender!r}.")
    args = [program, "character", "clips", f"--root={export_root}", f"--gender={gender}"]
    if data_p4k:
        args.append(f"--p4k={data_p4k}")
    args += [f"--clip={clip}" for clip in clips or []]
    return args + ["--json"]


def style_list(text: str) -> list[str]:
    """The option ids of a comma-separated field, once each, in their order."""
    found: list[str] = []
    for part in (text or "").split(","):
        part = part.strip()
        if part and part not in found:
            found.append(part)
    return found
