"""Opt-in proof that no hand-made family shader builder executes.

Set STARBREAKER_STRICT_TRANSLATED=1 before import, refresh or paint rebuild.
The guard also covers direct calls. NoDraw is shared visibility handling,
not a family shader. No material/planet exceptions are silently allowed.
"""

from functools import wraps
import os


def strict_translated() -> bool:
    return os.environ.get("STARBREAKER_STRICT_TRANSLATED") == "1"


class LegacyBuilderError(RuntimeError):
    """A retirement check reached a hand-made shader builder."""


def legacy_builder(method):
    """Stop before mutation, including calls outside the central dispatcher."""
    @wraps(method)
    def guarded(self, material, *args, **kwargs):
        if strict_translated():
            name = getattr(material, "name", "<unnamed>")
            state = getattr(self, "_translated_state_store", {})
            entry = state.get("report", {}).get(name, {})
            reason = entry.get("reason") or "hand-made builder requested"
            raise LegacyBuilderError(
                f"strict translated: {method.__name__} for {name}: {reason}"
            )
        return method(self, material, *args, **kwargs)
    return guarded
