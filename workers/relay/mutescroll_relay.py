"""MuteScroll home relay.

Runs on the operator's own always-on computer. It long-polls the MuteScroll API for links that the
server could not read because the host showed its automated-access check (`blocked_bot_check`),
fetches the audio once from this home connection with the media worker's own yt-dlp source, and posts
the file back. Same rules as the server worker: public links only, the worker's SSRF and redirect
checks, no cookies, no sign-in, no browser impersonation, no proxy. Nothing is kept: every temp file
is deleted after the upload.

Environment: MUTESCROLL_API (default https://api.mutescroll.xyz) and RELAY_TOKEN. The token, the
links and upstream error text are never logged; log lines carry job ids, codes and status numbers.
"""

from __future__ import annotations

import inspect
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any
from urllib.parse import quote

import httpx

from mutescroll_media.pipeline import _once_more, _prepare_url
from mutescroll_media.sources import MediaSource, RetrievalError, YtDlpSource

DEFAULT_API = "https://api.mutescroll.xyz"
# Low bitrate saves the home connection. Speech recognition does not need more.
AUDIO_FORMAT = "bestaudio[abr<=64]/bestaudio/best"
# Posted as they are. The API accepts more audio formats (apps/api-mcp/src/upload/media-types.ts), but
# anything not listed here is re-encoded to MP3, which is small and works with an older API too.
UPLOAD_TYPES = {
    "m4a": "audio/mp4",
    "mp4": "video/mp4",
    "mov": "video/quicktime",
    "webm": "video/webm",
    "mp3": "audio/mpeg",
    "wav": "audio/wav",
}
# A link over the job's length limit is cut to the limit plus this. The server reads the limit plus 30 s
# and must see that the recording goes on.
CLIP_EXTRA_SECONDS = 60.0
# The server waits 600 s for a result (RELAY_RESULT_TIMEOUT_SECONDS). A fetch that is slower than this is given
# up, so there is time left to re-encode and upload.
FETCH_SECONDS = 360.0
METADATA_MAX_CHARS = 300
BACKOFF_START_SECONDS = 1.0
BACKOFF_MAX_SECONDS = 300.0
# 401 or 404 means the token was rejected or the relay is switched off on the server.
DISABLED_SLEEP_SECONDS = 600.0
# The server holds the poll for up to 25 s; leave room for that.
POLL_TIMEOUT_SECONDS = 70.0
UPLOAD_TIMEOUT_SECONDS = 600.0


def log(event: str, **fields: Any) -> None:
    """One JSON line on stdout (journald). Callers pass ids, codes and numbers only."""
    print(json.dumps({"event": event, **fields}), flush=True)


class Relay:
    def __init__(
        self,
        http: httpx.Client,
        *,
        source: MediaSource | None = None,
        prepare: Callable[[str], str] = _prepare_url,
        stop: threading.Event | None = None,
        sleep: Callable[[float], None] | None = None,
        transcode: Callable[..., Path] | None = None,
    ) -> None:
        self.http = http
        self.source = source if source is not None else YtDlpSource(proxy="", audio_format=AUDIO_FORMAT)
        self.prepare = prepare
        self.stop = stop if stop is not None else threading.Event()
        # Waiting on the stop event lets SIGTERM end a back-off at once.
        self.sleep = sleep if sleep is not None else (lambda seconds: self.stop.wait(seconds) and None)
        self.transcode = transcode if transcode is not None else to_mp3

    def run(self) -> None:
        backoff = BACKOFF_START_SECONDS
        while not self.stop.is_set():
            try:
                response = self.http.get("/v1/relay/next", timeout=POLL_TIMEOUT_SECONDS)
            except httpx.HTTPError as exc:
                log("relay.network_error", error=exc.__class__.__name__, retry_in=backoff)
                self.sleep(backoff)
                backoff = min(backoff * 2, BACKOFF_MAX_SECONDS)
                continue
            if response.status_code == 204:
                backoff = BACKOFF_START_SECONDS
                continue
            if response.status_code in (401, 404):
                log("relay.disabled", status=response.status_code)
                self.sleep(DISABLED_SLEEP_SECONDS)
                continue
            if response.status_code != 200:
                log("relay.poll_error", status=response.status_code, retry_in=backoff)
                self.sleep(backoff)
                backoff = min(backoff * 2, BACKOFF_MAX_SECONDS)
                continue
            backoff = BACKOFF_START_SECONDS
            try:
                job = response.json()
                self.handle(str(job["job_id"]), str(job["url"]), str(job.get("language") or "auto"), float(job["max_seconds"]))
            except (ValueError, KeyError, TypeError):
                log("relay.bad_assignment")
            except httpx.HTTPError as exc:
                # The server falls back on its own deadline; just wait a little before polling again.
                log("relay.network_error", error=exc.__class__.__name__, retry_in=backoff)
                self.sleep(backoff)

    def handle(self, job_id: str, url: str, language: str, max_seconds: float) -> None:
        """Fetch one job's audio and post it, or post why it could not be fetched."""
        del language  # the server transcribes; the relay only fetches
        log("relay.job", job_id=job_id)
        limits = {"deadline": time.monotonic() + FETCH_SECONDS}
        workdir = Path(tempfile.mkdtemp(prefix="mutescroll-relay-"))
        try:
            try:
                url = self.prepare(url)
            except PermissionError:
                return self.fail(job_id, "blocked", "unsafe_url")
            except httpx.HTTPError:
                return self.fail(job_id, "retrieval_failed", "network")
            try:
                info = _once_more(lambda: self.source.fetch_info(url), self.sleep)
                duration = info.metadata.duration_seconds
                too_long = duration is not None and duration > max_seconds
                if too_long:
                    limits["first_seconds"] = max_seconds + CLIP_EXTRA_SECONDS
                limits = _known_options(self.source.download_audio, limits)
                audio = _once_more(lambda: self.source.download_audio(url, workdir, **limits), self.sleep)
            except RetrievalError as exc:
                return self.fail(job_id, exc.code, exc.reason or "unknown")
            except Exception as exc:  # anything unexpected still answers the job, without its text
                log("relay.fetch_crash", job_id=job_id, error=exc.__class__.__name__)
                return self.fail(job_id, "retrieval_failed", "relay_error")
            extension = audio.suffix.lstrip(".").lower()
            if too_long or extension not in UPLOAD_TYPES:
                window = (max_seconds + CLIP_EXTRA_SECONDS,) if too_long else ()
                try:
                    audio = self.transcode(audio, workdir / "relay.mp3", *window)
                except (OSError, subprocess.SubprocessError):
                    return self.fail(job_id, "media_error", "transcode")
                extension = "mp3"
            self.upload(job_id, audio, extension, info.metadata.title, info.metadata.author, duration)
        finally:
            shutil.rmtree(workdir, ignore_errors=True)

    def upload(
        self, job_id: str, audio: Path, extension: str, title: str | None, author: str | None, duration: float | None
    ) -> None:
        headers = {"content-type": UPLOAD_TYPES[extension], "x-filename": f"audio.{extension}"}
        if title:
            headers["x-relay-title"] = _header_text(title)
        if author:
            headers["x-relay-author"] = _header_text(author)
        if duration:
            headers["x-relay-duration"] = f"{duration:.3f}"
        with audio.open("rb") as body:
            response = self.http.post(
                f"/v1/relay/jobs/{job_id}/result", content=body, headers=headers, timeout=UPLOAD_TIMEOUT_SECONDS
            )
        log("relay.uploaded" if response.status_code == 202 else "relay.upload_refused", job_id=job_id, status=response.status_code)

    def fail(self, job_id: str, code: str, reason: str) -> None:
        response = self.http.post(f"/v1/relay/jobs/{job_id}/fail", json={"code": code, "reason": _reason(reason)})
        log("relay.failed", job_id=job_id, code=code, status=response.status_code)


def _known_options(call: Callable[..., Any], options: dict[str, float]) -> dict[str, float]:
    """The options that `call` takes. An older installed media package has none of the limits."""
    known = inspect.signature(call).parameters
    return {name: value for name, value in options.items() if name in known}


def _header_text(value: str) -> str:
    """Percent-encoded UTF-8, capped like the server caps it."""
    return quote(value[:METADATA_MAX_CHARS], safe="")


def _reason(value: str) -> str:
    cleaned = "".join(ch for ch in value.lower() if ch.isascii() and (ch.isalnum() or ch == "_"))[:32]
    return cleaned or "unknown"


def to_mp3(source: Path, target: Path, max_seconds: float | None = None) -> Path:
    """Re-encode to mono 64 kbit/s MP3: audio that is not in UPLOAD_TYPES (for example Ogg Opus), or only
    the first `max_seconds` of a recording that is over the job's length limit."""
    window = [] if max_seconds is None else ["-t", f"{max_seconds:.3f}"]
    subprocess.run(
        ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y", *window, "-i", str(source), "-vn", "-ac", "1", "-b:a", "64k", str(target)],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=600,
    )
    return target


def main() -> int:
    token = os.environ.get("RELAY_TOKEN", "").strip()
    if not token:
        log("relay.no_token")
        return 2
    api = (os.environ.get("MUTESCROLL_API") or DEFAULT_API).rstrip("/")
    stop = threading.Event()

    def on_signal(_signum: int, _frame: object) -> None:
        log("relay.stopping")
        stop.set()

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    headers = {"authorization": f"Bearer {token}", "user-agent": "MuteScrollRelay/1.0"}
    with httpx.Client(base_url=api, headers=headers, timeout=30.0, follow_redirects=False) as http:
        log("relay.started")
        Relay(http, stop=stop).run()
    log("relay.stopped")
    return 0


if __name__ == "__main__":
    sys.exit(main())
