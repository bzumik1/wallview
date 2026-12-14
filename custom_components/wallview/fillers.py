"""Filler word texts, one universal list per language."""

from typing import Final

LANGUAGES: Final[dict[str, tuple[str, ...]]] = {
    "cs": (
        "Moment.",
        "Momentík.",
        "Chvilku.",
        "Chviličku.",
        "Chvilinku.",
        "Vteřinku.",
        "Sekundu.",
        "Počkej.",
        "Okamžik.",
        "Malý moment.",
        "Hned.",
        "Podívám se na to.",
    ),
    "en": (
        "One moment.",
        "Just a moment.",
        "One second.",
        "Just a sec.",
        "Hold on.",
        "Hang on.",
        "Give me a second.",
        "A moment, please.",
        "Right away.",
        "On it.",
    ),
}


def primary_subtag(language: str | None) -> str:
    """Return the primary subtag of a language code, in lowercase."""
    return (language or "").replace("_", "-").split("-")[0].lower()
