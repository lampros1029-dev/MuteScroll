"""Uncertain words from a second listen.

Groq returns no per-word probability, and its sentence average stays high when a single name is
misheard. So a second speech model hears the same audio, and the words of the transcript that it
heard differently are flagged. The second model never changes the transcript. It can miss a mistake
that both models make.
"""

from __future__ import annotations

import re
import unicodedata
from collections.abc import Sequence
from difflib import SequenceMatcher

from .models import Segment, UncertainSpan, Word

REASON = "models_disagree"
# A longer stretch that the second model has no words for is that model losing the audio, not doubt.
MAX_UNMATCHED_WORDS = 5

_NUMBER_WORDS = {
    word: str(value)
    for value, word in enumerate(
        "zero one two three four five six seven eight nine ten eleven twelve".split()
    )
}


def find_disagreements(
    segments: Sequence[Segment], heard: Sequence[Word], second: Sequence[Word]
) -> list[UncertainSpan]:
    """Spans of the transcript that `second` heard as other words, one span per transcript line."""
    ours = [word for word in heard if _key(word)]
    theirs = [key for word in second if (key := _key(word))]
    if not ours or not theirs:
        return []

    spans: list[UncertainSpan] = []
    matcher = SequenceMatcher(None, [_key(word) for word in ours], theirs, autojunk=False)
    for tag, start, end, other_start, other_end in matcher.get_opcodes():
        if tag not in ("replace", "delete"):
            continue
        if "".join(_key(word) for word in ours[start:end]) == "".join(theirs[other_start:other_end]):
            continue  # the same sounds, split into words differently
        if (end - start) - (other_end - other_start) > MAX_UNMATCHED_WORDS:
            continue
        spans.extend(_spans_per_line(ours[start:end], segments))
    return spans


def _spans_per_line(words: Sequence[Word], segments: Sequence[Segment]) -> list[UncertainSpan]:
    """Split a run where the transcript breaks the line, so each part can be highlighted where it stands."""
    lines: dict[int | None, list[Word]] = {}
    for word in words:
        middle = (word.start + word.end) / 2
        line = next((i for i, s in enumerate(segments) if s.start <= middle < s.end), None)
        lines.setdefault(line, []).append(word)
    return [
        UncertainSpan(
            start=run[0].start,
            end=run[-1].end,
            text=" ".join(word.text.strip() for word in run).strip(" .,;:!?·…\"“”«»()"),
            reason=REASON,
        )
        for run in lines.values()
    ]


def _key(word: Word) -> str:
    """The word as heard: no case, accents, punctuation, or possessive 's."""
    decomposed = unicodedata.normalize("NFD", word.text.casefold().replace("’", "'"))
    plain = "".join(char for char in decomposed if not unicodedata.combining(char))
    plain = re.sub(r"'s\b", "", plain)
    plain = re.sub(r"[^\w]", "", plain)
    return _NUMBER_WORDS.get(plain, plain)
