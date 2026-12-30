"""A recording longer than the limit gives the transcript of its first N seconds, marked as partial."""

import json
import shutil
import subprocess
import tracemalloc
from dataclasses import replace
from pathlib import Path

import pytest

from mutescroll_media import cli, pipeline
from mutescroll_media.agreement import find_disagreements
from mutescroll_media.audio import CHUNK_SECONDS, MediaError, NoSpeechError, audio_end, extract_audio, plan_chunks, probe_duration
from mutescroll_media.cache import TranscriptCache
from mutescroll_media.models import AsrOutput, OnScreenReference, Segment, TranscriptResult, UncertainSpan, VideoMetadata, Word
from mutescroll_media.partial import TAIL_SECONDS, clip
from mutescroll_media.sources import SMALL_AUDIO_FORMAT, CaptionResult, RetrievalError, SourceInfo, YtDlpSource

pytestmark = pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="ffmpeg not installed")

URL = "https://example.com/video/sample"
# ffprobe counts the few milliseconds an Opus encoder adds.
CODEC_PADDING = 0.1


@pytest.fixture(autouse=True)
def no_network(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(pipeline, "assert_url_safe", lambda url, *a, **k: None)
    monkeypatch.setattr(pipeline, "resolve_redirects", lambda url, *a, **k: url)


def make_audio(path: Path, seconds: float, *args: str) -> Path:
    source = f"anoisesrc=r=8000:a=0.1:d={seconds}"
    subprocess.run(["ffmpeg", "-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", source, *args, str(path)], check=True)
    return path


def make_audio_without_a_length(path: Path, seconds: float) -> Path:
    """WebM written to a pipe, like a browser recording: the header has no duration."""
    make = ["ffmpeg", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", f"anoisesrc=r=8000:a=0.1:d={seconds}"]
    path.write_bytes(subprocess.run([*make, "-c:a", "libopus", "-f", "webm", "pipe:1"], check=True, capture_output=True).stdout)
    return path


def line(start: float, end: float, text: str, **kwargs: object) -> Segment:
    return Segment(start, end, text, confidence=0.9, **kwargs)  # type: ignore[arg-type]


class LinesAsr:
    """Hears the lines that start inside the audio it was given, and notes how long that audio was."""

    name = "lines"

    def __init__(self, *lines: Segment, language: str = "en") -> None:
        self.lines, self.language = lines, language
        self.heard: list[float] = []

    def transcribe(self, audio_path: Path, language: str | None) -> AsrOutput:
        seconds = probe_duration(audio_path)
        self.heard.append(seconds)
        segments = tuple(s for s in self.lines if s.start < seconds)
        return AsrOutput(self.language, seconds, segments, tuple(w for s in segments for w in s.words))


class FakeSource:
    def __init__(self, *, duration: float | None, audio: Path | None = None, manual=None, auto=None) -> None:
        self.duration, self.audio, self.manual, self.auto = duration, audio, manual, auto
        self.calls = 0
        self.first_seconds: list[float | None] = []

    def fetch_info(self, url: str) -> SourceInfo:
        self.calls += 1
        return SourceInfo(metadata=VideoMetadata("public", "T", duration_seconds=self.duration))

    def fetch_captions(self, info, language, *, automatic: bool):
        return self.auto if automatic else self.manual

    def download_audio(self, url: str, workdir: Path, *, first_seconds: float | None = None) -> Path:
        self.first_seconds.append(first_seconds)
        if self.audio is None:
            raise RetrievalError("blocked_bot_check", "blocked")
        return self.audio


def captions(*segments: Segment, automatic: bool = False) -> CaptionResult:
    return CaptionResult(list(segments), "el", automatic)


GREEK = (
    Segment(0.0, 4.0, "Καλημέρα σε όλους;"),
    Segment(598.0, 605.0, "Στοιχίζει 1.250,50 €, δες το link in bio"),
    Segment(600.0, 603.0, "Αυτό δεν χωράει"),
    Segment(8000.0, 8043.0, "Τέλος"),
)


# --- captions -----------------------------------------------------------------------------------------


@pytest.mark.parametrize("automatic", [False, True])
def test_captions_stop_at_the_limit_and_keep_the_full_length(automatic: bool) -> None:
    track = captions(*GREEK, automatic=automatic)
    source = FakeSource(duration=8043.0, **({"auto": track} if automatic else {"manual": track}))
    result = pipeline.transcribe_url(URL, source=source, asr=None, max_seconds=600)
    assert result.method == ("captions_auto" if automatic else "captions")
    assert result.transcribed_seconds == 600
    assert result.metadata.duration_seconds == 8043.0
    # The line that straddles the limit is whole, and the label style follows the full length.
    assert result.transcript_text == (
        "[00:00:00] Καλημέρα σε όλους;\n[00:09:58] Στοιχίζει 1.250,50 €, δες το link in bio"
    )
    assert [s.start for s in result.segments] == [0.0, 598.0]
    assert [r.phrase for r in result.on_screen_references] == ["link in bio"]  # said in a line that is kept


def test_a_length_within_the_tolerance_is_a_complete_transcript() -> None:
    track = captions(Segment(0.0, 2.0, "hello"), Segment(600.01, 600.02, "bye"))
    result = pipeline.transcribe_url(URL, source=FakeSource(duration=600.02, manual=track), asr=None, max_seconds=600)
    assert result.transcribed_seconds is None
    assert [s.text for s in result.segments] == ["Hello", "Bye"]
    assert result.metadata.duration_seconds == 600.02


def test_captions_that_run_past_the_limit_are_cut_when_the_length_is_unknown() -> None:
    result = pipeline.transcribe_url(URL, source=FakeSource(duration=None, manual=captions(*GREEK)), asr=None, max_seconds=600)
    assert result.transcribed_seconds == 600
    assert result.metadata.duration_seconds is None
    assert result.transcript_text.startswith("[00:00] ")


def test_captions_that_start_after_the_limit_are_no_speech() -> None:
    track = captions(Segment(700.0, 702.0, "late"))
    with pytest.raises(NoSpeechError) as err:
        pipeline.transcribe_url(URL, source=FakeSource(duration=8043.0, manual=track), asr=None, max_seconds=600)
    assert err.value.code == "no_speech"


# --- speech recognition -------------------------------------------------------------------------------


def test_asr_hears_the_limit_plus_the_tail_and_nothing_after(tmp_path: Path) -> None:
    asr = LinesAsr(
        line(0.0, 5.0, "Ένα δύο"),
        line(18.0, 24.0, "η τελευταία πρόταση κοστίζει 10,5 €"),
        line(20.0, 23.0, "κόβεται"),
        line(45.0, 48.0, "κόβεται κι αυτό"),
        language="el",
    )
    source = FakeSource(duration=120.0, audio=make_audio(tmp_path / "in.wav", 120))
    result = pipeline.transcribe_url(URL, source=source, asr=asr, second_listen=(second := LinesAsr()), max_seconds=20)
    for heard in (asr.heard, second.heard):
        assert len(heard) == 1
        assert heard[0] == pytest.approx(20 + TAIL_SECONDS, abs=CODEC_PADDING)
    assert result.transcript_text == "[00:00] Ένα δύο\n[00:18] Η τελευταία πρόταση κοστίζει 10,5 €"
    assert result.segments[-1].end == 24.0
    assert result.transcribed_seconds == 20
    assert result.metadata.duration_seconds == 120.0
    assert source.first_seconds == [20 + TAIL_SECONDS]


def test_a_complete_recording_is_heard_whole_and_keeps_its_format(tmp_path: Path) -> None:
    source = FakeSource(duration=20.4, audio=make_audio(tmp_path / "in.wav", 20.4))
    asr = LinesAsr(line(0.0, 5.0, "one"), line(20.1, 20.4, "last"))
    result = pipeline.transcribe_url(URL, source=source, asr=asr, max_seconds=20)
    assert result.transcribed_seconds is None
    assert result.transcript_text == "[00:00] One\n[00:20] Last"
    assert result.metadata.duration_seconds == 20.4
    assert source.first_seconds == [None]


def test_measured_audio_over_the_limit_is_partial_even_when_the_declared_length_is_not(tmp_path: Path) -> None:
    audio = make_audio(tmp_path / "in.wav", 60)
    asr = LinesAsr(line(0.0, 5.0, "one"), line(12.0, 14.0, "two"))
    for declared in (None, 8.0):
        result = pipeline.transcribe_url(URL, source=FakeSource(duration=declared, audio=audio), asr=asr, max_seconds=10)
        assert result.transcribed_seconds == 10
        assert [s.text for s in result.segments] == ["One"]
        # A declared length shorter than what was heard is wrong. The downloaded file knows better.
        assert result.metadata.duration_seconds == pytest.approx(60, abs=0.2)


def test_less_audio_than_the_limit_counts_only_what_was_heard(tmp_path: Path) -> None:
    source = FakeSource(duration=3000.0, audio=make_audio(tmp_path / "in.wav", 12))
    result = pipeline.transcribe_url(URL, source=source, asr=LinesAsr(line(0.0, 5.0, "one")), max_seconds=600)
    assert result.transcribed_seconds == pytest.approx(12, abs=CODEC_PADDING)
    assert result.metadata.duration_seconds == 3000.0


def test_an_upload_over_the_limit_keeps_its_own_length(tmp_path: Path) -> None:
    upload = make_audio(tmp_path / "memo.mp3", 90, "-c:a", "libmp3lame", "-ar", "16000")
    result = pipeline.transcribe_file(upload, asr=LinesAsr(line(0.0, 5.0, "one"), line(11.0, 12.0, "two")), max_seconds=10)
    assert result.transcribed_seconds == 10
    assert result.metadata.duration_seconds == pytest.approx(90, abs=0.5)
    assert result.metadata.content_type == "audio"
    assert result.transcript_text == "[00:00] One"


def test_an_upload_that_does_not_say_its_length(tmp_path: Path) -> None:
    asr = LinesAsr(line(0.0, 5.0, "one"))
    unknown = pipeline.transcribe_file(make_audio_without_a_length(tmp_path / "long.webm", 70), asr=asr, max_seconds=10)
    assert unknown.transcribed_seconds == 10
    assert unknown.metadata.duration_seconds is None
    # The audio ended inside the tail, so its whole length was measured.
    ended = pipeline.transcribe_file(make_audio_without_a_length(tmp_path / "short.webm", 25), asr=asr, max_seconds=10)
    assert ended.transcribed_seconds == 10
    assert ended.metadata.duration_seconds == pytest.approx(25, abs=CODEC_PADDING)


def test_an_implausible_probe_is_not_reported_as_the_length(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    upload = make_audio(tmp_path / "in.wav", 70)
    monkeypatch.setattr(pipeline, "probe_duration", lambda path: 9.0 if path == upload else probe_duration(path))
    result = pipeline.transcribe_file(upload, asr=LinesAsr(line(0.0, 5.0, "one")), max_seconds=10)
    assert result.transcribed_seconds == 10
    assert result.metadata.duration_seconds is None


def test_speech_only_after_the_limit_is_no_speech(tmp_path: Path) -> None:
    with pytest.raises(NoSpeechError) as err:
        pipeline.transcribe_file(make_audio(tmp_path / "in.wav", 60), asr=LinesAsr(line(15.0, 17.0, "late")), max_seconds=10)
    assert err.value.code == "no_speech"


def test_uncertain_words_after_the_limit_go_with_their_lines(tmp_path: Path) -> None:
    def said(first: str, second: str) -> LinesAsr:
        return LinesAsr(
            line(0.0, 2.0, f"then {first}", words=(Word(0.0, 0.9, "then"), Word(1.0, 1.9, first))),
            line(15.0, 17.0, f"and {second}", words=(Word(15.0, 15.9, "and"), Word(16.0, 16.9, second))),
        )

    upload = make_audio(tmp_path / "in.wav", 60)
    result = pipeline.transcribe_file(upload, asr=said("Alder", "Colins"), second_listen=said("Aldrin", "Collins"), max_seconds=10)
    assert [(s.text, s.start) for s in result.uncertain_spans] == [("Alder", 1.0)]


def test_what_is_flagged_in_a_last_line_that_runs_on_stays_flagged() -> None:
    lines = [Segment(0.0, 4.0, "Hello."), Segment(8.0, 14.0, "Look at this chart from Alder."), Segment(12.5, 16.0, "The next line, Colins.")]
    spans = [UncertainSpan(12.0, 13.0, "Alder", "low_confidence"), UncertainSpan(13.5, 14.0, "Colins", "low_confidence")]
    refs = [OnScreenReference(11.0, "this chart"), OnScreenReference(14.25, "next line")]
    whole = TranscriptResult(
        metadata=VideoMetadata(platform="upload", duration_seconds=16.0),
        language="en",
        method="asr",
        segments=lines,
        transcript_text="",
        uncertain_spans=spans,
        on_screen_references=refs,
    )
    cut = clip(whole, 10)
    assert [s.text for s in cut.segments] == ["Hello.", "Look at this chart from Alder."]
    assert cut.uncertain_spans == spans[:1]
    assert cut.on_screen_references == refs[:1]


@pytest.mark.parametrize(
    ("words", "text"), [(("ten", "-year"), "It is a ten-year plan"), (("十五", "円"), "これは十五円です")]
)
def test_flags_stay_when_the_words_are_not_separated_by_spaces(words: tuple[str, str], text: str) -> None:
    last = Segment(598.0, 604.0, text)
    ours = [Word(600.5, 601.0, words[0]), Word(601.0, 601.5, words[1])]
    span = find_disagreements([last], ours, [Word(600.5, 601.5, "other")])
    assert [s.text for s in span] == [" ".join(words)]
    whole = TranscriptResult(VideoMetadata("upload", duration_seconds=900.0), "en", "asr", [last], "", uncertain_spans=span)
    assert clip(whole, 600).uncertain_spans == span


# --- audio with a gap ---------------------------------------------------------------------------------


def make_gap(path: Path, first: float, again: float, end: float, *args: str) -> Path:
    """Sound until `first` and from `again` to `end`, with no packets in between, like a muted track."""
    select = f"aselect='lt(t,{first})+gte(t,{again})'"
    return make_audio(path, end, "-af", select, *args)


GAP_LINES = (line(0.0, 5.0, "one"), line(260.0, 262.0, "two"))


@pytest.mark.parametrize(("name", "codec"), [("gap.webm", "libopus"), ("gap.m4a", "aac"), ("gap.mka", "libopus")])
def test_an_upload_with_a_gap_around_the_limit_is_partial(tmp_path: Path, name: str, codec: str) -> None:
    upload = make_gap(tmp_path / name, 50, 250, 300, "-c:a", codec)
    result = pipeline.transcribe_file(upload, asr=LinesAsr(*GAP_LINES), max_seconds=60)
    assert result.transcribed_seconds == 60
    assert result.metadata.duration_seconds == pytest.approx(300, abs=0.5)
    assert result.transcript_text == "[00:00] One"
    whole = pipeline.transcribe_file(upload, asr=LinesAsr(*GAP_LINES), max_seconds=600)
    assert whole.transcribed_seconds is None
    assert whole.transcript_text == "[00:00] One\n[04:20] Two"


def test_a_link_with_a_gap_around_the_limit_reaches_the_limit(tmp_path: Path) -> None:
    source = FakeSource(duration=300.0, audio=make_gap(tmp_path / "gap.webm", 50, 250, 300, "-c:a", "libopus"))
    result = pipeline.transcribe_url(URL, source=source, asr=LinesAsr(*GAP_LINES), max_seconds=60)
    assert result.transcribed_seconds == 60
    assert result.metadata.duration_seconds == 300.0


def test_a_gap_in_a_recording_that_does_not_say_its_length(tmp_path: Path) -> None:
    named = make_gap(tmp_path / "gap.webm", 50, 250, 300, "-c:a", "libopus")
    unnamed = tmp_path / "live.webm"
    copy = ["ffmpeg", "-nostdin", "-loglevel", "error", "-i", str(named), "-c", "copy", "-f", "webm", "pipe:1"]
    unnamed.write_bytes(subprocess.run(copy, check=True, capture_output=True).stdout)
    result = pipeline.transcribe_file(unnamed, asr=LinesAsr(*GAP_LINES), max_seconds=60)
    assert result.transcribed_seconds == 60
    assert result.metadata.duration_seconds == pytest.approx(300, abs=0.5)


def test_looking_for_the_end_does_not_keep_the_packet_list_in_memory(tmp_path: Path) -> None:
    media = make_audio(tmp_path / "long.webm", 900, "-c:a", "libopus")  # 45,000 packets, about 1 MB as text
    tracemalloc.start()
    try:
        assert audio_end(media) == pytest.approx(900, abs=0.5)
        assert tracemalloc.get_traced_memory()[1] < 300_000
    finally:
        tracemalloc.stop()


def test_looking_for_the_end_gives_up_in_time(tmp_path: Path) -> None:
    media = make_audio(tmp_path / "long.webm", 900, "-c:a", "libopus")
    with pytest.raises(MediaError, match="timed out"):
        audio_end(media, timeout=0.001)


@pytest.mark.parametrize("name", ["screen.mp4", "screen.ts"])
def test_video_that_outlasts_its_audio_is_complete(tmp_path: Path, name: str) -> None:
    upload = tmp_path / name
    make = ["ffmpeg", "-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=s=64x64:r=5:d=200"]
    make += ["-f", "lavfi", "-i", "anoisesrc=r=16000:a=0.1:d=50", "-c:v", "libx264", "-c:a", "aac", "-output_ts_offset", "900"]
    subprocess.run([*make, str(upload)], check=True)
    result = pipeline.transcribe_file(upload, asr=LinesAsr(line(0.0, 5.0, "one")), max_seconds=60)
    assert result.transcribed_seconds is None


def test_a_jump_in_a_transport_stream_is_not_more_sound(tmp_path: Path) -> None:
    parts = [make_audio(tmp_path / f"{at}.ts", 40, "-c:a", "aac", "-output_ts_offset", str(at)) for at in (0, 5000)]
    joined = tmp_path / "joined.ts"
    joined.write_bytes(b"".join(part.read_bytes() for part in parts))
    result = pipeline.transcribe_file(joined, asr=LinesAsr(line(0.0, 5.0, "one")), max_seconds=600)
    assert result.transcribed_seconds is None
    assert result.metadata.duration_seconds == pytest.approx(80, abs=1)


# --- a declared length that is too short ----------------------------------------------------------------


def test_a_complete_transcript_reports_what_was_heard_past_a_wrong_length(tmp_path: Path) -> None:
    audio = make_audio(tmp_path / "in.wav", 100)
    asr = LinesAsr(line(0.0, 5.0, "one"))
    for declared, reported in ((50.0, pytest.approx(100, abs=CODEC_PADDING)), (71.0, 71.0), (110.0, 110.0)):
        result = pipeline.transcribe_url(URL, source=FakeSource(duration=declared, audio=audio), asr=asr, max_seconds=600)
        assert result.transcribed_seconds is None
        assert result.metadata.duration_seconds == reported


def test_rounding_does_not_change_the_length_or_pass_the_limit(tmp_path: Path) -> None:
    audio = make_audio(tmp_path / "in.wav", 60.8)
    asr = LinesAsr(line(0.0, 5.0, "one"))
    for declared, reported in ((60.0, 60.0), (20.0, 60.0)):
        result = pipeline.transcribe_url(URL, source=FakeSource(duration=declared, audio=audio), asr=asr, max_seconds=60)
        assert result.transcribed_seconds is None
        assert result.metadata.duration_seconds == reported


def test_complete_captions_past_a_wrong_length_report_their_last_line() -> None:
    track = captions(Segment(0.0, 5.0, "one"), Segment(3000.0, 3005.0, "last"))
    for declared, reported in ((500.0, 3000.0), (2980.0, 2980.0), (None, None)):
        result = pipeline.transcribe_url(URL, source=FakeSource(duration=declared, manual=track), asr=None, max_seconds=3600)
        assert result.transcribed_seconds is None
        assert result.metadata.duration_seconds == reported


# --- chunks -------------------------------------------------------------------------------------------


def test_the_tail_does_not_add_an_asr_request(tmp_path: Path) -> None:
    source = FakeSource(duration=3700.0, audio=make_audio(tmp_path / "in.wav", 3700, "-c:a", "pcm_u8"))
    asr = LinesAsr(line(0.0, 5.0, "one"))
    result = pipeline.transcribe_url(URL, source=source, asr=asr, max_seconds=3600)
    assert len(asr.heard) == len(plan_chunks(3600)) == 3
    assert sum(asr.heard) <= 3600 + TAIL_SECONDS + 3 * CODEC_PADDING
    assert result.transcribed_seconds == 3600
    assert result.transcript_text.splitlines()[-1] == "[00:40:00] One"


@pytest.mark.parametrize("limit", [600, 1200, 1480, 1500, 1800, 2400, 3600, 7200])
def test_no_limit_gets_another_window_for_its_tail(limit: float) -> None:
    windows = plan_chunks(limit + TAIL_SECONDS, tail_seconds=TAIL_SECONDS)
    assert len(windows) == len(plan_chunks(limit))
    assert sum(length for _, length in windows) == pytest.approx(limit + TAIL_SECONDS)
    assert max(length for _, length in windows) <= CHUNK_SECONDS * 1.25 + TAIL_SECONDS


def test_extract_audio_reads_only_the_asked_part(tmp_path: Path) -> None:
    source = make_audio(tmp_path / "in.wav", 10)
    assert probe_duration(extract_audio(source, tmp_path / "a.ogg", max_seconds=4)) == pytest.approx(4, abs=CODEC_PADDING)
    assert probe_duration(extract_audio(source, tmp_path / "b.ogg", max_seconds=40)) == pytest.approx(10, abs=CODEC_PADDING)


# --- cache --------------------------------------------------------------------------------------------


def run(cache: TranscriptCache, limit: float, *, duration: float | None = 8043.0) -> tuple[TranscriptResult, int]:
    source = FakeSource(duration=duration, manual=captions(*GREEK))
    return pipeline.transcribe_url(URL, source=source, asr=None, max_seconds=limit, cache=cache), source.calls


@pytest.mark.parametrize("duration", [8043.0, None])
def test_a_complete_entry_is_cut_for_a_shorter_limit_and_stays_complete(tmp_path: Path, duration: float | None) -> None:
    cache = TranscriptCache(tmp_path)
    complete, _ = run(cache, 9000, duration=duration)
    cut, calls = run(cache, 600, duration=duration)
    assert calls == 0
    assert cut == run(TranscriptCache(tmp_path / "fresh"), 600, duration=duration)[0]
    assert run(cache, 9000, duration=duration) == (complete, 0)


def test_a_partial_entry_serves_the_same_or_a_shorter_limit(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    first, _ = run(cache, 1200)
    assert run(cache, 1200) == (first, 0)
    assert run(cache, 1200.9) == (first, 0)  # inside the tolerance
    shorter, calls = run(cache, 600)
    assert (shorter.transcribed_seconds, len(shorter.segments), calls) == (600, 2, 0)
    assert run(cache, 1200) == (first, 0)  # serving less did not overwrite more


def test_a_partial_entry_is_a_miss_for_a_longer_limit_and_is_replaced(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    run(cache, 600)
    longer, calls = run(cache, 1200)
    assert (longer.transcribed_seconds, len(longer.segments), calls) == (1200, 3, 1)
    complete, calls = run(cache, 9000)
    assert (complete.transcribed_seconds, len(complete.segments), calls) == (None, 4, 1)
    assert run(cache, 9000) == (complete, 0)


def test_a_failed_longer_run_leaves_the_partial_entry(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    first, _ = run(cache, 600)
    with pytest.raises(RetrievalError):
        pipeline.transcribe_url(URL, source=FakeSource(duration=8043.0), asr=None, max_seconds=1200, cache=cache)
    assert run(cache, 600) == (first, 0)


def test_a_cached_transcript_never_claims_more_than_was_heard(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path / "cache")
    source = FakeSource(duration=3000.0, audio=make_audio(tmp_path / "in.wav", 400))
    asr = LinesAsr(line(0.0, 5.0, "one"), line(390.0, 393.0, "two"))

    def at(limit: float, store: TranscriptCache | None) -> TranscriptResult:
        return pipeline.transcribe_url(URL, source=source, asr=asr, max_seconds=limit, cache=store)

    assert at(3600, cache).transcribed_seconds is None
    cut = at(1200, cache)
    assert source.calls == 1
    assert cut.transcribed_seconds == pytest.approx(400, abs=CODEC_PADDING)
    assert cut == at(1200, None)

    entry = next((tmp_path / "cache").glob("*.json"))
    document = json.loads(entry.read_text(encoding="utf-8"))
    del document["result"]["heard_seconds"]
    entry.write_text(json.dumps(document), encoding="utf-8")
    assert at(1200, cache).transcribed_seconds == 1200  # an entry from before the length was kept


def test_a_cached_transcript_with_nothing_before_the_limit_is_no_speech(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    cache.put(URL, "auto", replace(run(cache, 9000)[0], segments=[GREEK[3]]))
    with pytest.raises(NoSpeechError):
        run(cache, 600)


def test_a_partial_entry_is_never_read_as_complete(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    complete, _ = run(cache, 9000)
    entry = next(tmp_path.glob("*.json"))
    # A worker from before partial transcripts reads only schema 1 and drops anything else.
    assert json.loads(entry.read_text(encoding="utf-8"))["schema"] == 1
    cache.put(URL, "auto", replace(complete, transcribed_seconds=600.0))
    assert json.loads(entry.read_text(encoding="utf-8"))["schema"] != 1
    hit = cache.get(URL, "auto")
    assert hit is not None and hit.transcribed_seconds == 600.0


def test_an_entry_from_before_partial_transcripts_is_complete(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    complete, _ = run(cache, 9000)
    entry = next(tmp_path.glob("*.json"))
    document = json.loads(entry.read_text(encoding="utf-8"))
    del document["result"]["transcribed_seconds"]
    entry.write_text(json.dumps(document), encoding="utf-8")
    assert run(cache, 9000) == (complete, 0)
    assert run(cache, 600)[0].transcribed_seconds == 600


def test_an_entry_with_a_damaged_reach_is_dropped(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    run(cache, 600)
    entry = next(tmp_path.glob("*.json"))
    document = json.loads(entry.read_text(encoding="utf-8"))
    document["result"]["transcribed_seconds"] = "all of it"
    entry.write_text(json.dumps(document), encoding="utf-8")
    assert cache.get(URL, "auto") is None
    assert not entry.exists()


# --- output and download format -----------------------------------------------------------------------


def test_json_output_carries_transcribed_seconds_outside_source(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr(cli, "load_dotenv", lambda: None)
    monkeypatch.setattr(cli, "YtDlpSource", lambda: FakeSource(duration=8043.0, manual=captions(*GREEK)))
    for limit, expected in (("600", 600.0), ("9000", None)):
        assert cli.main([URL, "--json", "--no-cache", "--max-seconds", limit]) == 0
        payload = json.loads(capsys.readouterr().out)
        assert payload["transcribed_seconds"] == expected
        assert set(payload["source"]) == {"platform", "content_type", "title", "author", "duration_seconds"}
        assert payload["source"]["duration_seconds"] == 8043.0


def test_plain_output_says_that_the_transcript_is_partial(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr(cli, "load_dotenv", lambda: None)
    monkeypatch.setattr(cli, "YtDlpSource", lambda: FakeSource(duration=8043.0, manual=captions(*GREEK)))
    assert cli.main([URL, "--no-cache", "--max-seconds", "600"]) == 0
    assert "first 600 s" in capsys.readouterr().out


@pytest.mark.parametrize(("first_seconds", "expected"), [(None, "bestaudio/best"), (630.0, SMALL_AUDIO_FORMAT)])
def test_a_long_link_downloads_the_small_audio(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, first_seconds: float | None, expected: str
) -> None:
    from mutescroll_media import sources

    seen: list[str] = []

    class Ydl:
        def __init__(self, options: dict) -> None:
            seen.append(options["format"])

        def __enter__(self) -> "Ydl":
            return self

        def __exit__(self, *_exc: object) -> None: ...

        def extract_info(self, url: str, download: bool) -> None:
            (tmp_path / "source.m4a").write_bytes(b"x")

    monkeypatch.setattr(sources, "_NoImpersonation", Ydl)
    YtDlpSource(proxy="").download_audio(URL, tmp_path, first_seconds=first_seconds)
    assert seen == [expected]
    assert SMALL_AUDIO_FORMAT == "bestaudio[abr<=64]/bestaudio/best[height<=480]/best"
