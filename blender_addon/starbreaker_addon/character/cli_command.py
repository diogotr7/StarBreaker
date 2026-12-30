"""The `starbreaker character build` request: find the program, build the argument list.

bpy-free. `find_program` resolves the program from the add-on preference (or
`PATH`) to a full path, or raises `ProgramNotFound` with a plain message. `build_arguments`
returns the argument list for `subprocess` (never a shell string); its form is
`docs/decomposed-export-contract.md`, section "Character build".
`choices_arguments` is the `character choices` request (the count and size of
the face choices of a set, WOR-1671); `style_list` reads the comma-separated
option ids of the "Selected styles" field. `clips_arguments` is the
`character clips` request (the pose and animation catalogue of a gender and
the clip assets of `--clip` ids, WOR-2076). `ship_again_arguments` is the
`entity export-again` request (a ship of an old export, WOR-4575).
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import PurePosixPath, PureWindowsPath

PROGRAM_NAME = "starbreaker"
GENDERS = ("male", "female")
CHOICE_SETS = ("file", "selected", "all")  # `--choices` (contract, "Character build")
# The package names that `character build` accepts (contract, "Character build").
_PACKAGE_NAME = re.compile(r"[A-Za-z0-9_-]+\Z")


class ProgramNotFound(Exception):
    """The `starbreaker` program is not at the configured path, or not on `PATH`."""


class InvalidRequest(ValueError):
    """The add-on would send a request that the CLI refuses (a plain message)."""


def _is_program(path: str) -> bool:
    return os.path.isfile(path) and os.access(path, os.X_OK)


def find_program(
    configured: str, search_path: str | None = None, *, windows: bool = sys.platform == "win32", is_program=_is_program
) -> str:
    """Return the full path of the `starbreaker` program.

    `configured` is the add-on preference as it is stored (not through
    `bpy.path.abspath`): when set it must be the full path of an existing file
    (the user chose it, so no search replaces it). When empty, the folders of
    `search_path` (default: `PATH`) are searched, but only the full paths.
    """
    path_type = PureWindowsPath if windows else PurePosixPath
    configured = (configured or "").strip()
    if configured:
        # "//": a relative path of Blender.
        if configured.startswith("//") or not path_type(configured).is_absolute():
            raise ProgramNotFound(
                f"The path of the StarBreaker program is not a full path: {configured}. "
                "Set the full path in Preferences > Add-ons > StarBreaker."
            )
        if not os.path.isfile(configured):
            raise ProgramNotFound(
                f"The StarBreaker program was not found at {configured}. "
                "Set its path in Preferences > Add-ons > StarBreaker."
            )
        return configured
    if search_path is None:
        search_path = os.environ.get("PATH", "")
    for folder in search_path.split(";" if windows else ":"):
        program = path_type(folder) / (f"{PROGRAM_NAME}.exe" if windows else PROGRAM_NAME)
        if program.is_absolute() and is_program(str(program)):
            return str(program)
    raise ProgramNotFound(
        "The StarBreaker program was not found. "
        "Set its path in Preferences > Add-ons > StarBreaker."
    )


def _checked(args: list[str]) -> list[str]:
    """`args`, or `InvalidRequest` for a text that the system cannot give to a program."""
    for arg in args:
        try:
            valid = b"\0" not in os.fsencode(arg)
        except UnicodeEncodeError:
            valid = False
        if not valid:
            raise InvalidRequest(f"The request has a character that is not allowed: {arg!r}.")
    return args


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
    return _checked(args + ["--json", "--", export_root])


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


def ship_again_arguments(program: str, export_root: str, scene: str, *, data_p4k: str = "") -> list[str]:
    """Argument list of one `entity export-again` call. `scene`: the package's `scene.json`, relative to the root."""
    args = [program, "entity", "export-again"]
    if data_p4k:
        args.append(f"--p4k={data_p4k}")
    return _checked(args + ["--", export_root, scene])


def style_list(text: str) -> list[str]:
    """The option ids of a comma-separated field, once each, in their order."""
    found: list[str] = []
    for part in (text or "").split(","):
        part = part.strip()
        if part and part not in found:
            found.append(part)
    return found
