"""One link cannot fill the disk or hold the worker: total bytes, a deadline, and only the needed beginning."""

import functools
import http.server
import os
import shutil
import subprocess
import threading
import time
from collections.abc import Iterator
from pathlib import Path

import pytest

from mutescroll_media import cli, pipeline, sources
from mutescroll_media.audio import probe_duration
from mutescroll_media.models import AsrOutput, Segment
from mutescroll_media.partial import TAIL_SECONDS
from mutescroll_media.sources import CaptionResult, RetrievalError, SourceInfo, YtDlpSource

pytestmark = pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="ffmpeg not installed")

SECONDS = 300
SEGMENT_SECONDS = 4


class Server:
    """Serves one folder on 127.0.0.1 and notes every path. `slow` and `broken` act on the media segments."""

    def __init__(self, root: Path) -> None:
        self.paths: list[str] = []
        self.slow = 0.0
        self.broken = False
        outer = self

        class Handler(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *_args: object) -> None: ...

            def do_GET(self) -> None:
                outer.paths.append(self.path)
                if self.path.endswith((".ts", ".m4s")):
                    time.sleep(outer.slow)
                    if outer.broken:
                        return self.send_error(500)
                super().do_GET()

        self.http = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=str(root)))
        threading.Thread(target=self.http.serve_forever, daemon=True).start()

    def url(self, name: str) -> str:
        return f"http://127.0.0.1:{self.http.server_port}/{name}"

    @property
    def segments(self) -> int:
        return sum(path.endswith((".ts", ".m4s")) for path in self.paths)


@pytest.fixture(scope="module")
def media(tmp_path_factory: pytest.TempPathFactory) -> Path:
    root = tmp_path_factory.mktemp("www")

    def make(*args: str) -> None:
        noise = f"anoisesrc=r=16000:a=0.1:d={SECONDS}"
        subprocess.run(
            ["ffmpeg", "-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", noise, "-c:a", "aac", "-b:a", "48k", *args],
            check=True,
            cwd=root,
        )

    hls = ["-f", "hls", "-hls_time", str(SEGMENT_SECONDS), "-hls_playlist_type", "vod"]
    make(*hls, "ts.m3u8")
    make(*hls, "-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", "init.mp4", "fmp4.m3u8")
    make("-f", "dash", "-seg_duration", str(SEGMENT_SECONDS), "-media_seg_name", "dash$Number$.m4s", "dash.mpd")
    make("whole.m4a")
    make("-t", "8", *hls, "small.m3u8")
    (root / "pictures.m3u8").write_text(
        "#EXTM3U\n"
        '#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,CODECS="avc1.640028,mp4a.40.2"\nts.m3u8\n'
        '#EXT-X-STREAM-INF:BANDWIDTH=500000,RESOLUTION=640x360,CODECS="avc1.4d401e,mp4a.40.2"\nsmall.m3u8\n',
        encoding="utf-8",
    )
    (root / "key").write_bytes(b"0123456789abcdef")
    (root / "key.info").write_text("key\nkey\n", encoding="utf-8")
    make(*hls, "-hls_key_info_file", "key.info", "aes.m3u8")
    return root


@pytest.fixture
def server(media: Path) -> Iterator[Server]:
    running = Server(media)
    yield running
    running.http.shutdown()
    running.http.server_close()


SEGMENTED = ["ts.m3u8", "fmp4.m3u8", "dash.mpd", "aes.m3u8"]


@pytest.mark.parametrize("name", SEGMENTED)
def test_the_size_cap_counts_all_the_segments_together(
    server: Server, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, name: str
) -> None:
    monkeypatch.setattr(sources, "MAX_DOWNLOAD_BYTES", 300_000)  # each segment is about 25 kB
    with pytest.raises(RetrievalError) as err:
        YtDlpSource(proxy="").download_audio(server.url(name), tmp_path)
    assert (err.value.code, err.value.reason, err.value.transient) == ("retrieval_failed", "size_limit", False)
    assert sum(f.stat().st_size for f in tmp_path.iterdir()) < 400_000


def test_a_stream_too_large_because_of_its_pictures_is_fetched_smaller(
    server: Server, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(sources, "MAX_DOWNLOAD_BYTES", 300_000)
    audio = YtDlpSource(proxy="").download_audio(server.url("pictures.m3u8"), tmp_path)
    assert probe_duration(audio) == pytest.approx(8, abs=1)


def test_a_download_under_the_caps_is_whole(server: Server, tmp_path: Path) -> None:
    for name in [*SEGMENTED, "whole.m4a"]:
        workdir = tmp_path / name
        workdir.mkdir()
        audio = YtDlpSource(proxy="").download_audio(server.url(name), workdir)
        assert probe_duration(audio) == pytest.approx(SECONDS, abs=1)


@pytest.mark.parametrize("broken", [False, True])
def test_a_slow_host_is_given_up_at_the_deadline(
    server: Server, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, broken: bool
) -> None:
    monkeypatch.setattr(sources, "DOWNLOAD_SECONDS", 2.0, raising=False)
    # 75 segments would take over 20 seconds. A broken one is skipped by yt-dlp and reports no progress.
    server.slow, server.broken = 0.3, broken
    started = time.monotonic()
    with pytest.raises(RetrievalError) as err:
        YtDlpSource(proxy="").download_audio(server.url("ts.m3u8"), tmp_path)
    assert (err.value.code, err.value.reason, err.value.transient) == ("retrieval_failed", "time_limit", False)
    assert time.monotonic() - started < 10


class CaptionedSource(YtDlpSource):
    def fetch_captions(self, info: SourceInfo, language: str | None, *, automatic: bool) -> CaptionResult | None:
        return CaptionResult([Segment(0.0, 2.0, "hello")], "en", True) if automatic else None


@pytest.fixture
def local_links(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(pipeline, "assert_url_safe", lambda url, *a, **k: None)
    monkeypatch.setattr(pipeline, "resolve_redirects", lambda url, *a, **k: url)


def test_a_download_over_the_cap_falls_back_to_automatic_captions(
    server: Server, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, local_links: None
) -> None:
    monkeypatch.setattr(sources, "MAX_DOWNLOAD_BYTES", 300_000)
    monkeypatch.setattr(pipeline.tempfile, "tempdir", str(tmp_path))
    result = pipeline.transcribe_url(server.url("ts.m3u8"), source=CaptionedSource(proxy=""), asr=None)
    assert result.method == "captions_auto"
    if os.name != "nt":  # Windows cannot delete a file that yt-dlp still has open
        assert list(tmp_path.iterdir()) == []


class NoteAsr:
    name = "note"

    def transcribe(self, audio_path: Path, language: str | None) -> AsrOutput:
        self.heard = probe_duration(audio_path)
        return AsrOutput("en", self.heard, (Segment(0.0, 3.0, "one", confidence=0.9),))


@pytest.mark.parametrize("name", SEGMENTED)
def test_only_the_beginning_of_a_stream_is_fetched_when_asked(server: Server, tmp_path: Path, name: str) -> None:
    audio = YtDlpSource(proxy="").download_audio(server.url(name), tmp_path, first_seconds=40)
    assert probe_duration(audio) == pytest.approx(40 + sources.CUT_MARGIN_SECONDS, abs=SEGMENT_SECONDS)
    assert server.segments < 110 / SEGMENT_SECONDS


@pytest.mark.parametrize("name", ["ts.m3u8", "fmp4.m3u8", "aes.m3u8"])  # the test manifest for DASH declares no length
def test_a_link_over_the_limit_downloads_only_its_beginning(server: Server, local_links: None, name: str) -> None:
    asr = NoteAsr()
    result = pipeline.transcribe_url(server.url(name), source=YtDlpSource(proxy=""), asr=asr, max_seconds=10)
    assert asr.heard == pytest.approx(10 + TAIL_SECONDS, abs=0.2)
    assert result.transcribed_seconds == 10
    assert result.metadata.duration_seconds == pytest.approx(SECONDS, abs=1)
    # The limit, its tail and the margin: 100 of 300 seconds.
    assert 40 / SEGMENT_SECONDS < server.segments < 110 / SEGMENT_SECONDS


PLAYLIST = "#EXTM3U\n#EXT-X-MAP:URI=\"i.mp4\"\n" + "".join(f"#EXTINF:4.0,\ns{i}.m4s\n" for i in range(10)) + "#EXT-X-ENDLIST\n"


def test_a_playlist_is_cut_after_the_segment_that_covers_the_wanted_part() -> None:
    cut = sources.first_of_playlist(PLAYLIST, 9)
    assert [line for line in cut.splitlines() if not line.startswith("#")] == ["s0.m4s", "s1.m4s", "s2.m4s"]
    assert "#EXT-X-MAP" in cut
    for whole in (
        sources.first_of_playlist(PLAYLIST, 41),
        sources.first_of_playlist(PLAYLIST.replace("4.0,", "x,"), 9),
        sources.first_of_playlist("#ANVATO-SEGMENT-INFO:type=ad\n" + PLAYLIST, 9),
    ):
        assert "s9.m4s" in whole


def test_a_stream_that_yt_dlp_gives_to_ffmpeg_is_bounded_too(
    server: Server, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    from yt_dlp.downloader import hls

    monkeypatch.setattr(hls.HlsFD, "can_download", classmethod(lambda *_a, **_k: False))
    url = server.url("ts.m3u8")

    def fetch(name: str, **options: float) -> Path:
        (tmp_path / name).mkdir()
        return YtDlpSource(proxy="").download_audio(url, tmp_path / name, **options)

    assert probe_duration(fetch("whole")) == pytest.approx(SECONDS, abs=1)
    assert probe_duration(fetch("beginning", first_seconds=40)) == pytest.approx(40 + sources.CUT_MARGIN_SECONDS, abs=1)

    monkeypatch.setattr(sources, "MAX_DOWNLOAD_BYTES", 300_000)
    with pytest.raises(RetrievalError) as size:
        fetch("size")
    assert size.value.reason == "size_limit"

    monkeypatch.undo()
    monkeypatch.setattr(hls.HlsFD, "can_download", classmethod(lambda *_a, **_k: False))
    server.slow = 0.6
    started = time.monotonic()
    with pytest.raises(RetrievalError) as late:
        fetch("late", deadline=time.monotonic() + 3)
    assert late.value.reason == "time_limit"
    assert time.monotonic() - started < 12


def test_the_worker_starts_the_clock_when_it_starts(monkeypatch: pytest.MonkeyPatch) -> None:
    seen: dict[str, object] = {}

    def fake(_url: str, **options: object) -> object:
        seen.update(options)
        raise RetrievalError("retrieval_failed", "slow", reason="time_limit")

    monkeypatch.setattr(cli, "load_dotenv", lambda: None)
    monkeypatch.setattr(cli, "transcribe_url", fake)
    before = time.monotonic()
    assert cli.main(["https://example.com/v", "--json", "--no-cache"]) == 2
    assert 0 <= seen["deadline"] - before - sources.DOWNLOAD_SECONDS < 5  # type: ignore[operator]
    # The API stops the worker at 900 s. A read can hang 30 s, and the captions still have to be fetched.
    assert 800 <= sources.DOWNLOAD_SECONDS <= 850


def test_the_worker_removes_what_a_killed_run_left(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr(cli, "load_dotenv", lambda: None)
    monkeypatch.setattr(pipeline.tempfile, "tempdir", str(tmp_path))

    def folder(name: str, hours: float) -> Path:
        path = tmp_path / name
        path.mkdir()
        (path / "source.mp4.part").write_bytes(b"x")
        os.utime(path, (time.time() - hours * 3600,) * 2)
        return path

    stale = folder("mutescroll_abcd1234", 1.1)
    kept = [
        folder("mutescroll_efgh5678", 0.9),
        folder("mutescroll-upload-abc123", 5),
        folder("mutescroll-relay-abcd1234", 5),
        folder("mutescroll_cache", 5),
        folder("else", 5),
    ]
    old_file = tmp_path / "mutescroll_file1234"
    old_file.write_bytes(b"x")
    os.utime(old_file, (time.time() - 7200,) * 2)
    link = tmp_path / "mutescroll_link1234"
    try:
        link.symlink_to(kept[-1], target_is_directory=True)
        os.utime(link, (time.time() - 7200,) * 2, follow_symlinks=False)
    except (OSError, NotImplementedError):
        pass  # no right to make links here
    assert cli.main([str(tmp_path / "none.mp3"), "--json"]) != 0
    capsys.readouterr()
    assert not stale.exists()
    assert old_file.exists()
    assert all((path / "source.mp4.part").exists() for path in kept)
