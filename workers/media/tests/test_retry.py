"""One retry for transient retrieval failures, none for definitive outcomes."""

from __future__ import annotations

from pathlib import Path

import pytest

from mutescroll_media import pipeline
from mutescroll_media.models import Segment, VideoMetadata
from mutescroll_media.sources import CaptionResult, RetrievalError, SourceInfo

URL = "https://example.com/video/sample"


@pytest.fixture(autouse=True)
def no_network(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(pipeline, "assert_url_safe", lambda url, *a, **k: None)
    monkeypatch.setattr(pipeline, "resolve_redirects", lambda url, *a, **k: url)


def captions(text: str = "hello there") -> CaptionResult:
    return CaptionResult(segments=[Segment(0.0, 2.0, text)], language="en", automatic=False)


def transient(reason: str = "network") -> RetrievalError:
    return RetrievalError("retrieval_failed", "failed", reason=reason, transient=True)


class Source:
    """Fails `fetch_info` / `download_audio` with the queued errors, then succeeds."""

    def __init__(self, *, info_errors=(), audio_errors=(), manual=None, auto=None) -> None:
        self.info_errors, self.audio_errors = list(info_errors), list(audio_errors)
        self.manual, self.auto = manual, auto
        self.info_calls = self.audio_calls = 0

    def fetch_info(self, url: str) -> SourceInfo:
        self.info_calls += 1
        if self.info_errors:
            raise self.info_errors.pop(0)
        return SourceInfo(metadata=VideoMetadata(platform="public", title="T", duration_seconds=60.0))

    def fetch_captions(self, info, language, *, automatic: bool):
        return self.auto if automatic else self.manual

    def download_audio(self, url: str, workdir: Path) -> Path:
        self.audio_calls += 1
        if self.audio_errors:
            raise self.audio_errors.pop(0)
        raise AssertionError("audio download is not expected to succeed in these tests")


def test_transient_info_failure_is_retried_once_after_a_short_wait() -> None:
    waits: list[float] = []
    source = Source(info_errors=[transient()], manual=captions())
    result = pipeline.transcribe_url(URL, source=source, asr=None, sleep=waits.append)
    assert result.method == "captions"
    assert source.info_calls == 2
    assert waits == [pipeline.RETRY_BACKOFF_SECONDS]
    assert 0 < pipeline.RETRY_BACKOFF_SECONDS <= 10


def test_second_transient_failure_is_final() -> None:
    waits: list[float] = []
    source = Source(info_errors=[transient(), transient("http_429"), transient()])
    with pytest.raises(RetrievalError) as err:
        pipeline.transcribe_url(URL, source=source, asr=None, sleep=waits.append)
    assert err.value.reason == "http_429"
    assert source.info_calls == 2
    assert len(waits) == 1


@pytest.mark.parametrize(
    "code",
    [
        "private_or_login_required", "unavailable", "drm_protected", "live_stream", "too_long",
        "blocked_bot_check", "worker_misconfigured", "retrieval_failed",
    ],
)  # fmt: skip
def test_definitive_outcomes_are_not_retried(code: str) -> None:
    waits: list[float] = []
    source = Source(info_errors=[RetrievalError(code, "no")])
    with pytest.raises(RetrievalError) as err:
        pipeline.transcribe_url(URL, source=source, asr=None, sleep=waits.append)
    assert err.value.code == code
    assert source.info_calls == 1
    assert waits == []


def test_slow_first_attempt_is_not_repeated(monkeypatch: pytest.MonkeyPatch) -> None:
    ticks = [0.0]
    late = pipeline.RETRY_ONLY_IF_FAILED_WITHIN_SECONDS + 1
    monkeypatch.setattr(pipeline.time, "monotonic", lambda: ticks.pop() if ticks else late)
    waits: list[float] = []
    source = Source(info_errors=[transient()], manual=captions())
    with pytest.raises(RetrievalError):
        pipeline.transcribe_url(URL, source=source, asr=None, sleep=waits.append)
    assert source.info_calls == 1
    assert waits == []


def test_audio_download_is_retried_once_then_falls_back_to_automatic_captions() -> None:
    waits: list[float] = []
    source = Source(audio_errors=[transient(), transient()], auto=captions("auto text"))
    result = pipeline.transcribe_url(URL, source=source, asr=None, sleep=waits.append)
    assert result.method == "captions_auto"
    assert source.audio_calls == 2
    assert len(waits) == 1


def test_blocked_audio_download_goes_straight_to_automatic_captions() -> None:
    waits: list[float] = []
    source = Source(audio_errors=[RetrievalError("blocked_bot_check", "blocked")], auto=captions("auto text"))
    result = pipeline.transcribe_url(URL, source=source, asr=None, sleep=waits.append)
    assert result.method == "captions_auto"
    assert source.audio_calls == 1
    assert waits == []


def test_other_exceptions_are_not_retried() -> None:
    class Boom(Source):
        def fetch_info(self, url: str) -> SourceInfo:
            self.info_calls += 1
            raise PermissionError("host not allowed")

    source = Boom()
    with pytest.raises(PermissionError):
        pipeline.transcribe_url(URL, source=source, asr=None, sleep=lambda _s: None)
    assert source.info_calls == 1
