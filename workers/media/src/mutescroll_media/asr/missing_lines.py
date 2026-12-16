"""Put back lines that Groq returns empty or cut.

For some long sentences (seen in Greek) Groq returns a segment whose text is empty or only a number,
while its word list has every word that was said. Those lines are rebuilt from the words. The words
are Groq's own: nothing is guessed, and a response whose lines and words agree is left as it is.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import replace
from difflib import SequenceMatcher

from ..models import Segment, Word

# Word times drift a little at the edge of a line, so one or two extra words prove nothing.
MIN_MISSING_WORDS = 3
_SENTENCE_END = (".", "!", "?", ";", "·", "…")
_SOFT_BREAK_AFTER_WORDS = 10


def restore_missing_lines(segments: Sequence[Segment], words: Sequence[Word]) -> list[Segment]:
    said = [word.text.strip() for word in words]
    written = [(token, index) for index, segment in enumerate(segments) for token in segment.text.split()]
    if len(said) - len(written) < MIN_MISSING_WORDS:
        return list(segments)

    line_of: list[int | None] = [None] * len(said)
    matcher = SequenceMatcher(None, said, [token for token, _ in written], autojunk=False)
    for block in matcher.get_matching_blocks():
        for step in range(block.size):
            line_of[block.a + step] = written[block.b + step][1]

    restored: list[Segment] = []
    for index, segment in enumerate(segments):
        missing = _missing_words(index, segment, words, line_of)
        restored.extend(_lines(segment, missing) if missing else [segment])
    return restored


def _missing_words(
    index: int, segment: Segment, words: Sequence[Word], line_of: Sequence[int | None]
) -> list[Word]:
    """The words of a broken line, or nothing when the line is whole."""
    inside = [
        position
        for position, word in enumerate(words)
        if segment.start <= (word.start + word.end) / 2 < segment.end and line_of[position] in (None, index)
    ]
    if len(inside) - len(segment.text.split()) < MIN_MISSING_WORDS:
        return []
    first, last = inside[0], inside[-1]
    while first > 0 and line_of[first - 1] is None:
        first -= 1
    while last + 1 < len(words) and line_of[last + 1] is None:
        last += 1
    return [words[position] for position in range(first, last + 1) if line_of[position] in (None, index)]


def _lines(segment: Segment, words: Sequence[Word]) -> list[Segment]:
    """One line per sentence, cut at a comma when a sentence runs long, with the times of its words."""
    lines: list[list[Word]] = [[]]
    for word in words:
        lines[-1].append(word)
        text = word.text.strip()
        if text.endswith(_SENTENCE_END) or (text.endswith(",") and len(lines[-1]) >= _SOFT_BREAK_AFTER_WORDS):
            lines.append([])
    return [
        replace(
            segment,
            start=line[0].start,
            end=line[-1].end,
            text=" ".join(word.text.strip() for word in line),
            words=tuple(line),
        )
        for line in lines
        if line
    ]
