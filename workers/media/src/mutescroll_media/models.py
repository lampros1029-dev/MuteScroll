"""Plain data types shared across the media worker (PRD section 8.1 response shape)."""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import Any, Literal

Method = Literal["captions", "captions_auto", "captions_vendor", "asr"]


@dataclass(frozen=True)
class Word:
    start: float
    end: float
    text: str
    probability: float | None = None


@dataclass(frozen=True)
class Segment:
    start: float
    end: float
    text: str
    speaker: str | None = None
    # 0..1; exp(avg_logprob) for Whisper-style providers. None when the source has no signal
    # (human-written captions).
    confidence: float | None = None
    words: tuple[Word, ...] = ()


@dataclass(frozen=True)
class UncertainSpan:
    start: float
    end: float
    text: str
    reason: str


@dataclass(frozen=True)
class OnScreenReference:
    at: float
    phrase: str


@dataclass(frozen=True)
class VideoMetadata:
    platform: str
    title: str | None = None
    author: str | None = None
    duration_seconds: float | None = None
    content_type: str | None = None  # "video" or "audio"


@dataclass(frozen=True)
class AsrOutput:
    language: str | None
    duration_seconds: float
    segments: tuple[Segment, ...]
    # Every word heard. A segment can miss a word that crosses its edge.
    words: tuple[Word, ...] = ()


@dataclass
class TranscriptResult:
    metadata: VideoMetadata
    language: str | None
    method: Method
    segments: list[Segment]
    transcript_text: str
    uncertain_spans: list[UncertainSpan] = field(default_factory=list)
    on_screen_references: list[OnScreenReference] = field(default_factory=list)
    # How far from the start a partial transcript goes. None: the whole recording.
    transcribed_seconds: float | None = None
    # The measured audio behind a speech-recognition result. For the cache only, not in the output.
    heard_seconds: float | None = None

    def to_dict(self) -> dict[str, Any]:
        """JSON-ready dict matching the `transcribe_video` completed response (PRD 8.1)."""
        return {
            "status": "completed",
            "source": {
                "platform": self.metadata.platform,
                "content_type": self.metadata.content_type,
                "title": self.metadata.title,
                "author": self.metadata.author,
                "duration_seconds": self.metadata.duration_seconds,
            },
            "language": self.language,
            "method": self.method,
            "transcribed_seconds": self.transcribed_seconds,
            "transcript_text": self.transcript_text,
            "segments": [
                {
                    "start": s.start,
                    "end": s.end,
                    "speaker": s.speaker,
                    "text": s.text,
                }
                for s in self.segments
            ],
            "uncertain_spans": [asdict(u) for u in self.uncertain_spans],
            "on_screen_references": [asdict(r) for r in self.on_screen_references],
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> TranscriptResult:
        """The result behind `to_dict`. Extra keys, such as the ones the API adds, are ignored."""
        source, reached = data["source"], data.get("transcribed_seconds")
        return cls(
            metadata=VideoMetadata(
                platform=source["platform"],
                title=source.get("title"),
                author=source.get("author"),
                duration_seconds=source.get("duration_seconds"),
                content_type=source.get("content_type"),
            ),
            language=data.get("language"),
            method=data["method"],
            segments=[Segment(float(s["start"]), float(s["end"]), s["text"], s.get("speaker")) for s in data["segments"]],
            transcript_text=data["transcript_text"],
            uncertain_spans=[UncertainSpan(u["start"], u["end"], u["text"], u["reason"]) for u in data["uncertain_spans"]],
            on_screen_references=[OnScreenReference(r["at"], r["phrase"]) for r in data["on_screen_references"]],
            transcribed_seconds=None if reached is None else float(reached),
        )
