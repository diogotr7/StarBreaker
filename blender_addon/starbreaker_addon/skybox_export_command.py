"""The `starbreaker skybox export` call of the Lighting settings (WOR-2494), bpy-free.

`skybox_export_arguments` builds the argument list (never a shell string);
`parse_progress` reads the program's stderr progress line
(`skybox: <done>/<count> baking the <system> sky`, `cli/src/skybox.rs`) into a
fraction and a text; `parse_skybox_export` turns stdout (the index JSON, format:
`docs/decomposed-export-contract.md`, "System skybox index") and the exit code
into a `BuildResult` for `character.cli_job.CliJob`. The operator is
`skybox_export.py`.
"""

from __future__ import annotations

import json
import re

from .character.cli_command import InvalidRequest
from .character.cli_result import BuildResult

_PROGRESS = re.compile(r"^skybox:\s+(?:(\d+)/(\d+)\s+)?(.+)$")


def skybox_export_arguments(program: str, export_root: str, data_p4k: str = "") -> list[str]:
    if not export_root:
        raise InvalidRequest("The package has no export folder.")
    args = [program, "skybox", "export"]
    if data_p4k:
        args.append(f"--p4k={data_p4k}")
    return args + ["--", export_root]


def parse_progress(line: str) -> tuple[float | None, str] | None:
    """(fraction or None, text) of a progress line; None for any other line."""
    match = _PROGRESS.match(line.strip())
    if match is None:
        return None
    done, count, text = match.groups()
    if count is None or int(count) == 0:
        return None, text
    return int(done) / int(count), text


def parse_skybox_export(stdout: str, returncode: int, stderr: str = "") -> BuildResult:
    """The result of a finished `skybox export`: the systems baked, and the refused ones."""
    try:
        data = json.loads(stdout) if stdout.strip() else None
    except ValueError:
        data = None
    if returncode != 0 or not isinstance(data, dict) or not isinstance(data.get("skyboxes"), list):
        detail = next((line.strip() for line in stderr.splitlines() if line.strip().lower().startswith("error")), "")
        return BuildResult(
            ok=False,
            message=f"The system sky export failed (exit code {returncode})"
            + (f": {detail}" if detail else ". Its log is in the system console."),
        )
    entries = [entry for entry in data["skyboxes"] if isinstance(entry, dict)]
    baked = [str(entry.get("system")) for entry in entries if "world" in entry]
    refused = [str(entry.get("system")) for entry in entries if "world" not in entry]
    message = f"Exported {len(baked)} system skies: {', '.join(baked)}."
    if refused:
        message += f" Not baked: {', '.join(refused)} (see the system console)."
    return BuildResult(ok=True, message=message, data=data)
