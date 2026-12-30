"""The home relay client against a mocked API and a fake media source. No network, no yt-dlp."""

from __future__ import annotations

import http.server
import json
import shutil
import subprocess
import threading
import time
from pathlib import Path
from urllib.parse import unquote

import httpx
import pytest

import mutescroll_relay
from mutescroll_media.audio import probe_duration
from mutescroll_media.models import VideoMetadata
from mutescroll_media.sources import RetrievalError, SourceInfo, YtDlpSource
from mutescroll_relay import Relay

JOB = {"job_id": "job_1", "url": "https://example.com/video/1", "language": "auto", "max_seconds": 600}


class FakeSource:
    def __init__(self, *, duration: float = 30.0, error: RetrievalError | None = None, extension: str = "m4a") -> None:
        self.duration = duration
        self.error = error
        self.extension = extension
        self.downloads: list[Path] = []

    def fetch_info(self, url: str) -> SourceInfo:
        meta = VideoMetadata(platform="public", title="Ένας τίτλος\nμε γραμμή", author="Someone", duration_seconds=self.duration)
        return SourceInfo(metadata=meta, source_url=url)

    def fetch_captions(self, info: SourceInfo, language: str | None, *, automatic: bool) -> None:
        return None

    def download_audio(self, url: str, workdir: Path) -> Path:
        if self.error is not None:
            raise self.error
        path = workdir / f"source.{self.extension}"
        path.write_bytes(b"\x00\x00\x00\x18ftypM4A " + b"\x00" * 64)
        self.downloads.append(path)
        return path


class Api:
    """Scripted /v1/relay/next answers; records every request."""

    def __init__(self, polls: list[object], stop: threading.Event) -> None:
        self.polls = polls
        self.stop = stop
        self.requests: list[httpx.Request] = []
        self.bodies: list[bytes] = []

    def __call__(self, request: httpx.Request) -> httpx.Response:
        self.requests.append(request)
        self.bodies.append(request.read())
        if request.url.path == "/v1/relay/next":
            if not self.polls:
                self.stop.set()
                return httpx.Response(204)
            answer = self.polls.pop(0)
            if not self.polls:
                self.stop.set()
            if isinstance(answer, Exception):
                raise answer
            if isinstance(answer, int):
                return httpx.Response(answer)
            return httpx.Response(200, json=answer)
        if request.url.path.endswith("/result"):
            return httpx.Response(202, json={"status": "accepted"})
        return httpx.Response(200, json={"status": "failed"})


def relay_for(polls: list[object], source: FakeSource) -> tuple[Relay, Api, list[float]]:
    stop = threading.Event()
    api = Api(polls, stop)
    sleeps: list[float] = []
    http = httpx.Client(base_url="https://api.test", transport=httpx.MockTransport(api), headers={"authorization": "Bearer t"})
    relay = Relay(http, source=source, prepare=lambda url: url, stop=stop, sleep=sleeps.append)
    return relay, api, sleeps


def test_success_uploads_the_audio_with_metadata_headers_and_deletes_it() -> None:
    source = FakeSource()
    relay, api, sleeps = relay_for([JOB], source)
    relay.run()
    upload = next(r for r in api.requests if r.url.path == "/v1/relay/jobs/job_1/result")
    assert upload.method == "POST"
    assert upload.headers["authorization"] == "Bearer t"
    assert upload.headers["content-type"] == "audio/mp4"
    assert upload.headers["x-filename"] == "audio.m4a"
    assert unquote(upload.headers["x-relay-title"]) == "Ένας τίτλος\nμε γραμμή"
    assert unquote(upload.headers["x-relay-author"]) == "Someone"
    assert upload.headers["x-relay-duration"] == "30.000"
    assert api.bodies[api.requests.index(upload)].startswith(b"\x00\x00\x00\x18ftyp")
    assert sleeps == []
    assert source.downloads and not source.downloads[0].exists()
    assert not source.downloads[0].parent.exists()


def test_private_video_reports_its_code_and_reason() -> None:
    error = RetrievalError("private_or_login_required", "needs an account", "raw upstream", reason="login_wall")
    relay, api, _ = relay_for([JOB], FakeSource(error=error))
    relay.run()
    failed = next(r for r in api.requests if r.url.path == "/v1/relay/jobs/job_1/fail")
    body = json.loads(api.bodies[api.requests.index(failed)])
    assert body == {"code": "private_or_login_required", "reason": "login_wall"}
    assert not any(r.url.path.endswith("/result") for r in api.requests)


class ClipSource(FakeSource):
    """Real audio, shorter than the length the page declares."""

    def __init__(self, *, duration: float, seconds: float) -> None:
        super().__init__(duration=duration, extension="m4a")
        self.seconds = seconds

    def download_audio(self, url: str, workdir: Path) -> Path:  # the signature of an older media package
        path = workdir / "source.m4a"
        tone = f"sine=frequency=440:duration={self.seconds}"
        subprocess.run(["ffmpeg", "-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", tone, str(path)], check=True)
        self.downloads.append(path)
        return path


@pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="ffmpeg not installed")
def test_a_link_over_the_limit_uploads_only_its_beginning(tmp_path: Path) -> None:
    source = ClipSource(duration=8043.0, seconds=100.0)
    relay, api, _ = relay_for([{**JOB, "max_seconds": 10}], source)
    relay.run()
    assert not any(r.url.path.endswith("/fail") for r in api.requests)
    upload = next(r for r in api.requests if r.url.path.endswith("/result"))
    assert upload.headers["content-type"] == "audio/mpeg"
    assert upload.headers["x-filename"] == "audio.mp3"
    assert upload.headers["x-relay-duration"] == "8043.000"  # the whole recording, not the clip
    clip = tmp_path / "clip.mp3"
    clip.write_bytes(api.bodies[api.requests.index(upload)])
    # Past max_seconds + 1, so the server sees that the recording goes on, and past its 30 s tail.
    assert probe_duration(clip) == pytest.approx(10 + mutescroll_relay.CLIP_EXTRA_SECONDS, abs=0.5)
    assert not source.downloads[0].parent.exists()


class LimitedSource(FakeSource):
    """`download_audio` of a media package that knows limits."""

    def download_audio(
        self, url: str, workdir: Path, *, first_seconds: float | None = None, deadline: float | None = None
    ) -> Path:
        self.options = (first_seconds, deadline)
        return super().download_audio(url, workdir)


@pytest.mark.parametrize(("duration", "first_seconds"), [(8043.0, 600 + mutescroll_relay.CLIP_EXTRA_SECONDS), (30.0, None)])
def test_the_download_gets_a_deadline_and_only_the_needed_beginning(duration: float, first_seconds: float | None) -> None:
    source = LimitedSource(duration=duration)
    relay, _, _ = relay_for([JOB], source)
    before = time.monotonic()
    relay.run()
    assert source.options[0] == first_seconds
    assert 0 <= source.options[1] - before - mutescroll_relay.FETCH_SECONDS < 5
    # The server waits 600 s for the result. The rest is for the re-encoding and the upload.
    assert mutescroll_relay.FETCH_SECONDS <= 400


@pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="ffmpeg not installed")
def test_a_host_that_is_too_slow_is_reported_and_the_relay_goes_on(monkeypatch: pytest.MonkeyPatch) -> None:
    playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:20\n" + "".join(f"#EXTINF:20.0,\n{i}.ts\n" for i in range(400)) + "#EXT-X-ENDLIST\n"

    class Slow(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args: object) -> None: ...

        def do_GET(self) -> None:
            body = playlist.encode() if self.path.endswith(".m3u8") else b"\x47" + b"\x00" * 187
            if self.path.endswith(".ts"):
                time.sleep(0.4)
            self.send_response(200)
            self.send_header("content-type", "application/vnd.apple.mpegurl" if self.path.endswith(".m3u8") else "video/mp2t")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            if self.command == "GET":
                self.wfile.write(body)

        do_HEAD = do_GET

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Slow)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    monkeypatch.setattr(mutescroll_relay, "FETCH_SECONDS", 3.0, raising=False)
    try:
        job = {**JOB, "url": f"http://127.0.0.1:{server.server_port}/live.m3u8"}
        relay, api, _ = relay_for([job, 204], YtDlpSource(proxy=""))  # type: ignore[arg-type]
        started = time.monotonic()
        relay.run()
        assert time.monotonic() - started < 10
    finally:
        server.shutdown()
        server.server_close()
    failed = next(i for i, r in enumerate(api.requests) if r.url.path == "/v1/relay/jobs/job_1/fail")
    assert json.loads(api.bodies[failed]) == {"code": "retrieval_failed", "reason": "time_limit"}
    assert api.requests[failed + 1].url.path == "/v1/relay/next"


def test_the_clip_reaches_past_what_the_server_reads() -> None:
    assert mutescroll_relay.CLIP_EXTRA_SECONDS == 60.0


def test_a_clip_that_cannot_be_made_is_a_media_error() -> None:
    source = FakeSource(duration=601)  # the bytes are not real audio
    relay, api, _ = relay_for([JOB], source)
    relay.run()
    failed = next(r for r in api.requests if r.url.path.endswith("/fail"))
    assert json.loads(api.bodies[api.requests.index(failed)]) == {"code": "media_error", "reason": "transcode"}


def test_a_link_at_the_limit_is_uploaded_as_it_is() -> None:
    relay, api, _ = relay_for([JOB], FakeSource(duration=600))
    relay.run()
    upload = next(r for r in api.requests if r.url.path.endswith("/result"))
    assert upload.headers["content-type"] == "audio/mp4"
    assert upload.headers["x-relay-duration"] == "600.000"


def test_unsafe_link_is_reported_as_blocked() -> None:
    relay, api, _ = relay_for([JOB], FakeSource())

    def refuse(_url: str) -> str:
        raise PermissionError("private address")

    relay.prepare = refuse
    relay.run()
    failed = next(r for r in api.requests if r.url.path.endswith("/fail"))
    assert json.loads(api.bodies[api.requests.index(failed)]) == {"code": "blocked", "reason": "unsafe_url"}


def test_unsupported_container_is_re_encoded_to_mp3() -> None:
    source = FakeSource(extension="opus")
    relay, api, _ = relay_for([JOB], source)

    def fake_mp3(src: Path, target: Path) -> Path:
        target.write_bytes(b"ID3" + src.read_bytes())
        return target

    relay.transcode = fake_mp3
    relay.run()
    upload = next(r for r in api.requests if r.url.path.endswith("/result"))
    assert upload.headers["content-type"] == "audio/mpeg"
    assert upload.headers["x-filename"] == "audio.mp3"


def test_network_errors_back_off_exponentially_then_recover() -> None:
    error = httpx.ConnectError("down")
    relay, api, sleeps = relay_for([error, error, error, 204], FakeSource())
    relay.run()
    assert sleeps == [1.0, 2.0, 4.0]
    assert len(api.requests) == 4


def test_back_off_is_capped() -> None:
    relay, _, sleeps = relay_for([httpx.ConnectError("down")] * 12, FakeSource())
    relay.run()
    assert max(sleeps) == mutescroll_relay.BACKOFF_MAX_SECONDS


def test_204_polls_again_without_sleeping() -> None:
    relay, api, sleeps = relay_for([204, 204, 204], FakeSource())
    relay.run()
    assert len(api.requests) == 3
    assert sleeps == []


@pytest.mark.parametrize("status", [401, 404])
def test_rejected_or_disabled_sleeps_long(status: int) -> None:
    relay, _, sleeps = relay_for([status], FakeSource())
    relay.run()
    assert sleeps == [mutescroll_relay.DISABLED_SLEEP_SECONDS]


def test_main_refuses_to_start_without_a_token(monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]) -> None:
    monkeypatch.delenv("RELAY_TOKEN", raising=False)
    assert mutescroll_relay.main() == 2
    assert "relay.no_token" in capsys.readouterr().out


def test_logs_never_carry_the_link(capsys: pytest.CaptureFixture[str]) -> None:
    error = RetrievalError("unavailable", "gone", "upstream text https://example.com/video/1", reason="unavailable")
    relay, _, _ = relay_for([JOB], FakeSource(error=error))
    relay.run()
    out = capsys.readouterr().out
    assert "example.com" not in out
    assert "upstream text" not in out
