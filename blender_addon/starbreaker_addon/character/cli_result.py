"""Read the JSON result of `starbreaker character build --json`.

bpy-free. `parse_result` turns the program's stdout and exit code into a
`BuildResult`; a fault is one plain sentence (`BuildResult.message`), never a
stack trace. The result form is `docs/decomposed-export-contract.md`, section
"Character build" (`schema` `starbreaker.character_build`, `version` 5).
`parse_ship_result` reads the one of `entity export-again` (section "Entity export again").
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import Any

RESULT_SCHEMA = "starbreaker.character_build"
RESULT_VERSION = 5
SHIP_SCHEMA = "starbreaker.entity_export_again"
SHIP_VERSION = 1
# clap's exit code for a usage error (its output is text, not JSON).
USAGE_EXIT_CODE = 2
# What failed, for each error code of the contract; the program's message gives the cause.
ERROR_LEADS = {
    "invalid_input": "StarBreaker refused the request",
    "game_data": "StarBreaker could not read the game data",
    "package_conflict": "The character exists with other options",
    "export_failed": "The export failed",
    "io": "A file could not be read or written",
}


@dataclass
class BuildResult:
    """Outcome of one call. `data` is the program's JSON object (empty on a fault)."""

    ok: bool
    message: str
    data: dict[str, Any] = field(default_factory=dict)
    cancelled: bool = False

    @property
    def scene(self) -> str | None:
        """Export-root-relative path of the package's `scene.json`."""
        return self.data.get("scene")


def cancelled_result() -> BuildResult:
    return BuildResult(ok=False, message="Cancelled.", cancelled=True)


def _first_error_line(stderr: str) -> str:
    for line in stderr.splitlines():
        if line.strip().lower().startswith("error"):
            return line.strip()
    return ""


def parse_ship_result(stdout: str, returncode: int, stderr: str = "") -> BuildResult:
    """The `BuildResult` of a finished `entity export-again` call."""
    return parse_result(stdout, returncode, stderr, SHIP_SCHEMA, SHIP_VERSION)


def parse_result(stdout: str, returncode: int, stderr: str = "", schema: str = RESULT_SCHEMA,
                 expected_version: int = RESULT_VERSION) -> BuildResult:
    """The `BuildResult` of a finished call."""
    try:
        data = json.loads(stdout) if stdout.strip() else None
    except ValueError:
        data = None
    if not isinstance(data, dict) or data.get("schema") != schema:
        if returncode == USAGE_EXIT_CODE:
            detail = _first_error_line(stderr)
            return BuildResult(
                ok=False,
                message="StarBreaker did not accept the request"
                + (f" ({detail.rstrip('.')})." if detail else ".")
                + " The program may be older than the add-on.",
            )
        return BuildResult(
            ok=False,
            message=f"StarBreaker stopped (exit code {returncode}) and gave no result. "
            "Its log is in the system console.",
        )
    version = data.get("version")
    if version != expected_version:
        return BuildResult(
            ok=False,
            message=f"StarBreaker gave a result of version {version}; this add-on reads "
            f"version {expected_version}. Use an add-on and a program of the same release.",
        )
    if data.get("ok") is True and returncode == 0:
        return BuildResult(ok=True, message=_success_message(data), data=data)
    errors = [error_sentence(e) for e in data.get("errors") or [] if isinstance(e, dict)]
    errors = [e for e in errors if e]
    message = " ".join(errors) if errors else f"StarBreaker failed (exit code {returncode})."
    return BuildResult(ok=False, message=message, data=data)


def error_sentence(error: dict[str, Any]) -> str:
    text = str(error.get("message") or "").strip()
    lead = ERROR_LEADS.get(error.get("code"))
    if not text:
        return f"{lead}." if lead else ""
    if not lead:
        return text
    return f"{lead}: {text.rstrip('.')}."


def _success_message(data: dict[str, Any]) -> str:
    written = len((data.get("files") or {}).get("written") or [])
    if data.get("schema") == SHIP_SCHEMA:
        return f"The ship is exported again ({written} files written)."
    name = data.get("package", "")
    if data.get("created"):
        return f"Made the character {name} ({written} files written)."
    return f"The character {name} is already exported ({written} files written)."
