"""Continuing a partial transcript: what was heard before is kept, and only the audio after it is sent."""

import io
import json
import shutil
import subprocess
from dataclasses import replace
from pathlib import Path

import pytest

from mutescroll_media import cli, pipeline
from mutescroll_media.audio import extract_audio, probe_duration, split_audio
from mutescroll_media.cache import TranscriptCache
from mutescroll_media.models import AsrOutput, Segment, TranscriptResult, UncertainSpan, VideoMetadata
from mutescroll_media.resume import resume_from
from mutescroll_media.sources import CaptionResult, SourceInfo

pytestmark = pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="ffmpeg not installed")

URL = "https://example.com/video/sample"
LENGTH = 100.0
# Sound everywhere but here. The limit of the first run is 20 s.
PAUSES = ((8.0, 9.0), (18.0, 19.0), (60.0, 61.0))
LINES = (
    Segment(0.0, 8.0, "Ένα"),
    Segment(9.0, 18.0, "Κοστίζει 1.250,50 €"),
    Segment(19.0, 40.0, "Δύο"),
    Segment(40.0, 60.0, "Τρία"),
    Segment(61.0, 99.0, "Τέσσερα"),
)


@pytest.fixture(autouse=True)
def no_network(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(pipeline, "assert_url_safe", lambda url, *a, **k: None)
    monkeypatch.setattr(pipeline, "resolve_redirects", lambda url, *a, **k: url)


def make_audio(path: Path, pauses: tuple[tuple[float, float], ...] = PAUSES, seconds: float = LENGTH) -> Path:
    quiet = "+".join(f"between(t,{a},{b})" for a, b in pauses) or "0"
    source = f"aevalsrc='0.3*sin(2*PI*300*t)*not({quiet})':s=8000:d={seconds}"
    subprocess.run(["ffmpeg", "-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", source, str(path)], check=True)
    return path


class Listener:
    """Hears the lines inside the audio it is given, which always ends where the decoded part ends."""

    name = "listener"

    def __init__(self, until: float) -> None:
        self.until = until
        self.heard: list[float] = []
        self.languages: list[str | None] = []

    def transcribe(self, audio_path: Path, language: str | None) -> AsrOutput:
        seconds = probe_duration(audio_path)
        offset = max(0.0, self.until - seconds)
        self.heard.append(seconds)
        self.languages.append(language)
        lines = [s for s in LINES if s.start >= offset - 0.1 and s.start < self.until]
        return AsrOutput("el", seconds, tuple(replace(s, start=s.start - offset, end=s.end - offset) for s in lines))


class Source:
    def __init__(self, audio: Path, duration: float | None = LENGTH, manual: CaptionResult | None = None) -> None:
        self.audio, self.duration, self.manual = audio, duration, manual

    def fetch_info(self, url: str) -> SourceInfo:
        return SourceInfo(metadata=VideoMetadata("public", "T", duration_seconds=self.duration))

    def fetch_captions(self, info, language, *, automatic: bool):
        return None if automatic else self.manual

    def download_audio(self, url: str, workdir: Path, *, first_seconds: float | None = None) -> Path:
        return self.audio


@pytest.fixture(scope="module")
def audio(tmp_path_factory: pytest.TempPathFactory) -> Path:
    return make_audio(tmp_path_factory.mktemp("audio") / "in.wav")


def partial(audio: Path) -> TranscriptResult:
    """The first run, as the API stores it and sends it back."""
    result = pipeline.transcribe_url(URL, source=Source(audio), asr=Listener(50), max_seconds=20)
    assert [s.start for s in result.segments] == [0.0, 9.0, 19.0]
    result.uncertain_spans = [UncertainSpan(10.0, 11.0, "1.250,50", "heard_differently")]
    stored = {**result.to_dict(), "limited_by": "length", "limit_seconds": 20}
    return TranscriptResult.from_dict(json.loads(json.dumps(stored)))


def test_only_the_new_part_is_heard_and_the_earlier_lines_stay_as_they_were(audio: Path) -> None:
    previous = partial(audio)
    asr, second = Listener(LENGTH), Listener(LENGTH)
    result = pipeline.transcribe_url(URL, source=Source(audio), asr=asr, second_listen=second, max_seconds=600, previous=previous)
    # The last line of the partial ends at 40 s without a pause, so it is heard again from the pause before it.
    for heard in (asr.heard, second.heard):
        assert heard == [pytest.approx(LENGTH - 18.5, abs=0.5)]
    assert asr.languages == ["el"]
    assert [s.text for s in result.segments] == [s.text for s in LINES]
    assert [s.start for s in result.segments] == [pytest.approx(s.start, abs=0.3) for s in LINES]
    assert result.uncertain_spans == previous.uncertain_spans
    assert result.transcribed_seconds is None
    assert result.metadata.duration_seconds == LENGTH


def test_a_continued_partial_can_be_partial_again(audio: Path) -> None:
    asr = Listener(80)
    result = pipeline.transcribe_url(URL, source=Source(audio), asr=asr, max_seconds=50, previous=partial(audio))
    assert asr.heard == [pytest.approx(80 - 18.5, abs=0.5)]
    assert result.transcribed_seconds == 50
    assert [s.text for s in result.segments] == ["Ένα", "Κοστίζει 1.250,50 €", "Δύο", "Τρία"]


def test_a_file_goes_on_too(audio: Path) -> None:
    asr = Listener(LENGTH)
    result = pipeline.transcribe_file(audio, asr=asr, max_seconds=600, previous=partial(audio))
    assert asr.heard == [pytest.approx(LENGTH - 18.5, abs=0.5)]
    assert len(result.segments) == len(LINES)


def test_a_partial_in_the_worker_cache_is_used_as_well(audio: Path, tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path / "cache")
    first = pipeline.transcribe_url(URL, source=Source(audio), asr=Listener(50), max_seconds=20, cache=cache)
    assert first.transcribed_seconds == 20
    asr = Listener(LENGTH)
    pipeline.transcribe_url(URL, source=Source(audio), asr=asr, max_seconds=600, cache=cache)
    assert asr.heard == [pytest.approx(LENGTH - 18.5, abs=0.5)]


@pytest.mark.parametrize("duration", [LENGTH + 5, None])
def test_a_link_with_another_or_no_length_is_heard_from_the_start(audio: Path, duration: float | None) -> None:
    asr = Listener(LENGTH)
    pipeline.transcribe_url(URL, source=Source(audio, duration), asr=asr, max_seconds=600, previous=partial(audio))
    assert asr.heard == [pytest.approx(LENGTH, abs=0.1)]


def test_sound_without_a_pause_is_heard_from_the_start(audio: Path, tmp_path: Path) -> None:
    asr = Listener(LENGTH)
    source = Source(make_audio(tmp_path / "music.wav", pauses=()))
    pipeline.transcribe_url(URL, source=source, asr=asr, max_seconds=600, previous=partial(audio))
    assert asr.heard == [pytest.approx(LENGTH, abs=0.1)]


def make_partial(*lines: Segment, reached: float = 20.0, method: str = "asr") -> TranscriptResult:
    return TranscriptResult(VideoMetadata("public"), "en", method, list(lines), "", transcribed_seconds=reached)  # type: ignore[arg-type]


def test_where_it_goes_on() -> None:
    one, two = Segment(0.0, 8.0, "one"), Segment(9.0, 15.0, "two")
    # Silent after the last line: from the middle of that silence, but never after the point that was reached.
    resume = resume_from(make_partial(one, two), [(8.0, 9.0), (15.0, 40.0)], 100.0)
    assert resume is not None and resume.at == pytest.approx((15.0 + 20.3) / 2) and len(resume.segments) == 2
    # A pause inside a line is no place to go on.
    resume = resume_from(make_partial(one, two), [(8.0, 9.0), (12.0, 12.5)], 100.0)
    assert resume is not None and resume.at == pytest.approx(8.5) and [s.text for s in resume.segments] == ["one"]
    assert resume_from(make_partial(one, two), [(12.0, 12.5)], 100.0) is None
    # Captions have other words and times. Audio that ends before the partial does is another file.
    assert resume_from(make_partial(one, two, method="captions_auto"), [(8.0, 9.0)], 100.0) is None
    assert resume_from(make_partial(one, two), [(8.0, 9.0)], 19.0) is None
    # Next to nothing after the pause is not worth a request.
    late = Segment(9.0, 24.8, "late")
    resume = resume_from(make_partial(one, late), [(8.0, 9.0), (24.7, 25.1)], 25.2)
    assert resume is not None and resume.at == pytest.approx(8.5)


def test_chunks_after_a_start_cover_the_rest(audio: Path, tmp_path: Path) -> None:
    chunks = split_audio(extract_audio(audio, tmp_path / "audio.ogg"), tmp_path, LENGTH, 30, start_seconds=18.5)
    # 18.5, then 48.5 moved to the pause at 60.5, then 78.5, which has no pause near it.
    assert [c.offset_seconds for c in chunks] == [18.5, pytest.approx(60.5, abs=0.1), pytest.approx(78.5)]
    assert sum(probe_duration(c.path) for c in chunks) == pytest.approx(LENGTH - 18.5, abs=0.3)


def test_the_command_line_reads_the_partial_from_stdin(
    audio: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    asr = Listener(LENGTH)
    monkeypatch.setenv("GROQ_API_KEY", "test")
    monkeypatch.setattr(cli, "GroqProvider", lambda _key: asr)
    monkeypatch.setattr(cli, "second_listener", lambda _key: None)
    for sent, seconds in ((json.dumps(partial(audio).to_dict()), LENGTH - 18.5), ("not json", LENGTH), ("[]", LENGTH), ("", LENGTH)):
        monkeypatch.setattr("sys.stdin", io.TextIOWrapper(io.BytesIO(sent.encode())))
        assert cli.main([str(audio), "--json", "--max-seconds", "600", "--continue-stdin"]) == 0
        assert asr.heard.pop() == pytest.approx(seconds, abs=0.5)
        assert len(json.loads(capsys.readouterr().out)["segments"]) == len(LINES)
