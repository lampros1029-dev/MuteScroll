"""Going on from a partial transcript: only the audio after it is sent to be heard.

The join is a pause that both sides agree on: a silence in the audio, between two lines of the transcript. No word is
cut in two there, and none is heard twice. Without such a pause the recording is heard again from the start.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

from .models import Segment, TranscriptResult, UncertainSpan

# Whisper's line times are about this exact.
EDGE_SECONDS = 0.3
# The part of a silence that has to lie between the two lines.
MIN_PAUSE_SECONDS = 0.2
# Less audio than this after the pause is not worth a request, and may be refused as too short.
MIN_AUDIO_SECONDS = 0.5
# Two readings of one recording's length can be rounded differently.
SAME_LENGTH_SECONDS = 1.0


@dataclass(frozen=True)
class Resume:
    """What is kept of the earlier transcript, and where in the audio listening starts again."""

    at: float
    segments: list[Segment]
    doubts: list[UncertainSpan]
    language: str | None


def same_recording(previous: TranscriptResult, declared: float | None) -> bool:
    """Whether a link still gives the recording the transcript came from. Another length means that it was edited, or
    that other advertisements are in it, and then the earlier times no longer fit."""
    before = previous.metadata.duration_seconds
    return before is not None and declared is not None and abs(before - declared) <= SAME_LENGTH_SECONDS


def resume_from(previous: TranscriptResult, silences: Sequence[tuple[float, float]], duration: float) -> Resume | None:
    """The last pause to go on from, in audio that is `duration` long. None when there is none."""
    reached = previous.transcribed_seconds
    # Captions are not joined to speech recognition: they are other words with other times.
    if previous.method != "asr" or reached is None or duration <= reached:
        return None
    lines = previous.segments
    for index in range(len(lines) - 1, -1, -1):
        end = max(line.end for line in lines[: index + 1])
        # After the last line it was silent up to where the transcript stops.
        following = lines[index + 1].start if index + 1 < len(lines) else max(end, reached)
        at = _pause_between(end - EDGE_SECONDS, following + EDGE_SECONDS, silences)
        if at is not None and at + MIN_AUDIO_SECONDS <= duration:
            return Resume(
                at=at,
                # Without the recogniser's own scores: what they flagged is in `doubts` already.
                segments=[Segment(s.start, s.end, s.text, s.speaker) for s in lines[: index + 1]],
                doubts=[doubt for doubt in previous.uncertain_spans if doubt.start < at],
                language=previous.language,
            )
    return None


def _pause_between(earliest: float, latest: float, silences: Sequence[tuple[float, float]]) -> float | None:
    """The middle of the last silence between the two times, counting only its part between them."""
    for begin, end in reversed(silences):
        begin, end = max(begin, earliest), min(end, latest)
        if end - begin >= MIN_PAUSE_SECONDS:
            return (begin + end) / 2
    return None


__all__ = ["Resume", "resume_from", "same_recording"]
