"""Read the JSON of `starbreaker character choices` (bpy-free; WOR-1671).

The command counts the face choices that `character build --choices <set>
[--style <id>...]` would write and the bytes of their source files, with no
export: `{"schema": "starbreaker.character_choices", "version": 1, "ok": true,
"estimate": {"written": N, "bytes": B, "slots": [...]}, "errors": []}`.
`parse_estimate` gives a `cli_result.BuildResult` whose message is the line
of section 1 (`estimate_line`): the bytes are those of the source images
(DDS), so the size is "about".
"""

from __future__ import annotations

import json

from .cli_result import USAGE_EXIT_CODE, BuildResult, error_sentence

ESTIMATE_SCHEMA = "starbreaker.character_choices"
ESTIMATE_VERSION = 1


def _size(count: int) -> str:
    if count >= 1_000_000_000:
        return f"{count / 1_000_000_000:.1f} GB"
    return f"{count / 1_000_000:.1f} MB"


def estimate_line(written: int, size: int) -> str:
    if written <= 0:
        return "No extra options"
    noun = "option" if written == 1 else "options"
    return f"{written} extra {noun}, about {_size(size)}"


def parse_estimate(stdout: str, returncode: int, stderr: str = "") -> BuildResult:
    """The estimate of a finished `character choices` call."""
    try:
        data = json.loads(stdout) if stdout.strip() else None
    except ValueError:
        data = None
    if not isinstance(data, dict) or data.get("schema") != ESTIMATE_SCHEMA:
        if returncode == USAGE_EXIT_CODE:
            return BuildResult(ok=False, message="StarBreaker did not accept the size request. "
                               "The program may be older than the add-on.")
        return BuildResult(ok=False, message=f"StarBreaker stopped (exit code {returncode}) and gave no size.")
    if data.get("version") != ESTIMATE_VERSION:
        return BuildResult(ok=False, message=f"StarBreaker gave a size of version {data.get('version')}; "
                           f"this add-on reads version {ESTIMATE_VERSION}.")
    found = data.get("estimate")
    if data.get("ok") is True and isinstance(found, dict):
        line = estimate_line(int(found.get("written") or 0), int(found.get("bytes") or 0))
        return BuildResult(ok=True, message=line, data=data)
    errors = [error_sentence(e) for e in data.get("errors") or [] if isinstance(e, dict)]
    message = " ".join(e for e in errors if e) or f"StarBreaker failed (exit code {returncode})."
    return BuildResult(ok=False, message=message, data=data)
