"""Audio files as a first-class input: every accepted format is made with the installed ffmpeg and read by the worker."""

import functools
import http.server
import shutil
import subprocess
import threading
from collections.abc import Iterator
from pathlib import Path

import pytest

from mutescroll_media import pipeline
from mutescroll_media.audio import extract_audio, media_kind, probe_duration
from mutescroll_media.cache import TranscriptCache
from mutescroll_media.models import AsrOutput, Segment, TranscriptResult, VideoMetadata
from mutescroll_media.sources import CaptionResult, RetrievalError, SourceInfo, YtDlpSource, content_type_of

pytestmark = pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="ffmpeg not installed")

SECONDS = 2.0
TONE = ["-f", "lavfi", "-i", f"sine=frequency=440:duration={SECONDS}"]
PICTURE = ["-f", "lavfi", "-i", "color=c=red:s=64x64:d=1"]
ID3 = ["-write_id3v2", "1", "-metadata", "title=Memo"]

# file name -> encoder arguments
AUDIO: dict[str, list[str]] = {
    "note.ogg": ["-c:a", "libopus"],
    "vorbis.ogg": ["-c:a", "libvorbis"],
    "note.oga": ["-c:a", "libopus"],
    "note.opus": ["-c:a", "libopus"],
    "take.flac": ["-c:a", "flac"],
    "memo.aac": ["-c:a", "aac"],
    "tagged.aac": ["-c:a", "aac", *ID3],
    "memo.m4a": ["-c:a", "aac"],
    "show.mp3": ["-c:a", "libmp3lame"],
    "take.wav": [],
    "narrow.amr": ["-c:a", "libopencore_amrnb", "-ar", "8000", "-ac", "1"],
    "wide.amr": ["-c:a", "libvo_amrwbenc", "-ar", "16000", "-ac", "1"],
}


def ffmpeg(*args: object) -> None:
    subprocess.run(["ffmpeg", "-nostdin", "-y", "-loglevel", "error", *map(str, args)], check=True)


@functools.lru_cache(maxsize=1)
def encoders() -> str:
    return subprocess.run(["ffmpeg", "-hide_banner", "-encoders"], capture_output=True, text=True, check=True).stdout


def make(directory: Path, name: str) -> Path:
    args = AUDIO[name]
    if "-c:a" in args and f" {args[args.index('-c:a') + 1]} " not in encoders():
        pytest.skip(f"this ffmpeg has no encoder for {name}")
    ffmpeg(*TONE, *args, directory / name)
    return directory / name


class FakeAsr:
    name = "fake"

    def transcribe(self, audio_path: Path, language: str | None) -> AsrOutput:
        assert audio_path.read_bytes()[:4] == b"OggS"
        return AsrOutput("en", SECONDS, (Segment(0.0, SECONDS, "hello from a recording"),))


@pytest.mark.parametrize("name", sorted(AUDIO))
def test_every_audio_format_is_extracted_and_transcribed(tmp_path: Path, name: str) -> None:
    source = make(tmp_path, name)
    extracted = extract_audio(source, tmp_path / "extracted.ogg")
    assert probe_duration(extracted) == pytest.approx(SECONDS, abs=0.2)

    result = pipeline.transcribe_file(source, asr=FakeAsr())
    assert result.metadata.content_type == "audio"
    assert result.metadata.platform == "upload"
    assert result.metadata.duration_seconds == pytest.approx(SECONDS, abs=0.2)
    assert result.to_dict()["source"]["content_type"] == "audio"


@pytest.mark.parametrize("name", ["cover.mp3", "cover.m4a", "cover.flac"])
def test_cover_art_does_not_make_an_audio_file_a_video(tmp_path: Path, name: str) -> None:
    ffmpeg(*PICTURE, "-frames:v", "1", tmp_path / "cover.png")
    target = tmp_path / name
    ffmpeg(*TONE, "-i", tmp_path / "cover.png", "-map", "0:a", "-map", "1:v", "-c:v", "copy", "-disposition:v", "attached_pic", target)
    streams = subprocess.run(
        ["ffprobe", "-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0", str(target)],
        capture_output=True, text=True, check=True,
    ).stdout  # fmt: skip
    assert "video" in streams  # the picture really is in the file
    assert media_kind(target) == "audio"
    assert pipeline.transcribe_file(target, asr=FakeAsr()).metadata.content_type == "audio"


@pytest.mark.parametrize("name", ["clip.mp4", "clip.mov", "clip.webm"])
def test_a_file_with_moving_pictures_is_a_video(tmp_path: Path, name: str) -> None:
    ffmpeg(*PICTURE, *TONE, "-shortest", tmp_path / name)
    assert pipeline.transcribe_file(tmp_path / name, asr=FakeAsr()).metadata.content_type == "video"


def test_media_kind_is_none_for_something_that_is_not_media(tmp_path: Path) -> None:
    (tmp_path / "note.ogg").write_bytes(b"not media at all")
    assert media_kind(tmp_path / "note.ogg") is None


@pytest.mark.parametrize(
    ("info", "expected"),
    [
        ({"formats": [{"vcodec": "none", "acodec": "mp4a"}, {"vcodec": "avc1", "acodec": "none"}]}, "video"),
        ({"formats": [{"vcodec": "none"}]}, "audio"),  # a direct audio/* link
        ({"formats": [{"vcodec": "none", "acodec": "none"}, {"vcodec": "none", "acodec": "opus"}]}, "audio"),
        ({"formats": [{"vcodec": "none", "acodec": "opus"}, {"vcodec": None}]}, "video"),  # audio track plus an undescribed video
        ({"formats": [{"vcodec": None}]}, None),
        ({"formats": [{"vcodec": "none", "acodec": "none"}]}, None),  # storyboards only
        ({"url": "https://example.com/a.mp3", "vcodec": "none"}, "audio"),
        ({}, None),
    ],
)
def test_link_content_type_comes_from_the_formats(info: dict, expected: str | None) -> None:
    assert content_type_of(info) == expected


def test_captions_without_a_known_kind_are_labelled_video() -> None:
    class Captioned:
        def fetch_info(self, url: str) -> SourceInfo:
            return SourceInfo(metadata=VideoMetadata(platform="public"))

        def fetch_captions(self, info, language, *, automatic: bool) -> CaptionResult:
            return CaptionResult([Segment(0.0, 1.0, "hello")], "en", automatic)

        def download_audio(self, url: str, workdir: Path) -> Path:
            raise AssertionError("captions need no download")

    result = pipeline._transcribe_uncached("https://example.com/v", Captioned(), None, None, "auto", 60, True, None)
    assert result.metadata.content_type == "video"


def test_cached_rows_from_before_audio_still_read_back(tmp_path: Path) -> None:
    cache = TranscriptCache(tmp_path)
    for kind in ("video", "audio", None):
        metadata = VideoMetadata(platform="public", content_type=kind)
        cache.put("https://example.com/a", "auto", TranscriptResult(metadata, "en", "asr", [], "hi"))
        hit = cache.get("https://example.com/a", "auto")
        assert hit is not None and hit.metadata.content_type == kind


class _Handler(http.server.SimpleHTTPRequestHandler):
    content_types: dict[str, str] = {}

    def guess_type(self, path: object) -> str:
        return self.content_types.get(Path(str(path)).name, "application/octet-stream")

    def log_message(self, *_args: object) -> None: ...


@pytest.fixture
def host(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Iterator[tuple[str, Path]]:
    """A local file host. URL safety is covered in test_ssrf, so it is stubbed: a test server is never public."""
    monkeypatch.setattr(pipeline, "assert_url_safe", lambda url, *a, **k: None)
    monkeypatch.setattr(pipeline, "resolve_redirects", lambda url, *a, **k: url)
    root = tmp_path / "www"
    root.mkdir()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(_Handler, directory=str(root)))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{server.server_address[1]}", root
    server.shutdown()
    server.server_close()


@pytest.mark.parametrize(
    ("name", "served_as"),
    [
        ("show.mp3", "audio/mpeg"),
        ("memo.m4a", "audio/mp4"),
        ("take.wav", "audio/wav"),
        ("note.ogg", "audio/ogg"),
        ("note.ogg", "application/ogg"),
        ("note.opus", "audio/ogg"),
        ("take.flac", "audio/flac"),
        ("memo.aac", "audio/aac"),
        ("note.oga", "audio/ogg"),
        ("show.mp3", "application/octet-stream"),
        ("note.ogg", "application/octet-stream"),
        ("narrow.amr", "application/octet-stream"),
    ],
)
def test_a_public_link_to_an_audio_file_is_read_by_yt_dlp(
    host: tuple[str, Path], monkeypatch: pytest.MonkeyPatch, name: str, served_as: str
) -> None:
    base, root = host
    make(root, name)
    monkeypatch.setattr(_Handler, "content_types", {name: served_as})
    result = pipeline.transcribe_url(f"{base}/{name}", source=YtDlpSource(proxy=""), asr=FakeAsr())
    assert result.method == "asr"
    assert result.metadata.platform == "public"
    assert result.metadata.content_type == "audio"
    assert result.metadata.duration_seconds == pytest.approx(SECONDS, abs=0.2)


def test_yt_dlp_refuses_a_link_served_as_amr_so_the_person_gets_the_upload_path(
    host: tuple[str, Path], monkeypatch: pytest.MonkeyPatch
) -> None:
    """yt-dlp keeps its own list of safe file extensions and amr is not on it. Pinned so a change is noticed."""
    base, root = host
    make(root, "narrow.amr")
    monkeypatch.setattr(_Handler, "content_types", {"narrow.amr": "audio/amr"})
    with pytest.raises(RetrievalError) as err:
        pipeline.transcribe_url(f"{base}/narrow.amr", source=YtDlpSource(proxy=""), asr=FakeAsr(), sleep=lambda _s: None)
    assert err.value.code == "retrieval_failed"  # a code that offers the one-time upload link


def test_a_public_link_to_a_video_file_stays_a_video(host: tuple[str, Path], monkeypatch: pytest.MonkeyPatch) -> None:
    base, root = host
    ffmpeg(*PICTURE, *TONE, "-shortest", root / "clip.mp4")
    monkeypatch.setattr(_Handler, "content_types", {"clip.mp4": "video/mp4"})
    result = pipeline.transcribe_url(f"{base}/clip.mp4", source=YtDlpSource(proxy=""), asr=FakeAsr())
    assert result.metadata.content_type == "video"
