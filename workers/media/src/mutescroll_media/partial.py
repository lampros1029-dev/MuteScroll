"""The transcript of the first N seconds of a longer recording.

Only whole lines are dropped, never words: a line that starts before the limit is kept as it is.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import replace

from .audio import NoSpeechError
from .models import Segment, TranscriptResult
from .postprocess import render_transcript

# Containers round their length (600.02 for ten minutes). That is not a longer recording.
TOLERANCE_SECONDS = 1.0
# Audio read past the limit, so the last sentence is heard whole. Whisper lines are at most 30 s long.
TAIL_SECONDS = 30.0
# What was heard may go this far past the declared length before the declared length counts as wrong.
WRONG_LENGTH_SECONDS = 30.0


def is_over(seconds: float | None, limit: float) -> bool:
    return seconds is not None and seconds > limit + TOLERANCE_SECONDS


def runs_past(duration: float | None, segments: Sequence[Segment], limit: float) -> bool:
    """True when the recording goes on after the limit, by its length or by what is said in it."""
    return is_over(duration, limit) or any(is_over(s.start, limit) for s in segments)


def true_length(declared: float | None, heard: float, limit: float) -> float | None:
    """The length of a complete recording: the declared one, unless clearly more than that was heard.
    It is what the person is charged for, so it never passes the limit."""
    if declared is not None and heard > declared + WRONG_LENGTH_SECONDS:
        return min(heard, limit)
    return declared


def clip(result: TranscriptResult, limit: float, *, heard: float | None = None) -> TranscriptResult:
    """The lines that start before `limit`. `heard` is the audio there was, when it ended before that."""
    segments = [s for s in result.segments if s.start < limit]
    if not segments:
        raise NoSpeechError("Found no meaningful speech in the part that was processed.")
    reached = limit if heard is None else min(limit, heard)
    total = result.metadata.duration_seconds
    if total is not None and total <= reached:
        total = None  # a recording cannot be shorter than what was heard of it
    # The last line can run on past the limit. What is flagged in it stays flagged.
    running_on = [s for s in segments if s.end > limit]

    def kept(at: float, text: str) -> bool:
        # A flagged text is its words joined with spaces. The line can have none there ("ten-year", Japanese).
        text = "".join(text.split())
        return at < limit or any(s.start <= at <= s.end and text in "".join(s.text.split()) for s in running_on)

    return replace(
        result,
        metadata=replace(result.metadata, duration_seconds=total),
        segments=segments,
        transcript_text=render_transcript(segments, total or segments[-1].end),
        uncertain_spans=[u for u in result.uncertain_spans if kept(u.start, u.text)],
        on_screen_references=[r for r in result.on_screen_references if kept(r.at, r.phrase)],
        transcribed_seconds=reached,
    )


def reuse(stored: TranscriptResult, limit: float) -> TranscriptResult | None:
    """A stored transcript as this limit would give it. None when it does not reach far enough."""
    reached = stored.transcribed_seconds
    if reached is None:
        past = runs_past(stored.metadata.duration_seconds, stored.segments, limit)
        return clip(stored, limit, heard=stored.heard_seconds) if past else stored
    if reached < limit - TOLERANCE_SECONDS:
        return None
    return clip(stored, limit, heard=stored.heard_seconds) if reached > limit else stored
