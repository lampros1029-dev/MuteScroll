"""The home relay client against a mocked API and a fake media source. No network, no yt-dlp."""

from __future__ import annotations

import json
import threading
from pathlib import Path
from urllib.parse import unquote

import httpx
import pytest

import mutescroll_relay
from mutescroll_media.models import VideoMetadata
from mutescroll_media.sources import RetrievalError, SourceInfo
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


def test_too_long_fails_before_downloading() -> None:
    source = FakeSource(duration=601)
    relay, api, _ = relay_for([JOB], source)
    relay.run()
    failed = next(r for r in api.requests if r.url.path.endswith("/fail"))
    assert json.loads(api.bodies[api.requests.index(failed)]) == {"code": "too_long", "reason": "too_long"}
    assert source.downloads == []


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
