"""Media retrieval via yt-dlp (PRD 9.3 strategy 1-2).

Hard rules, enforced here rather than left to callers (PRD 4.2):
- never pass cookies or credentials, never read user yt-dlp config files;
- single videos only (no playlists); audio-only download; size cap;
- egress proxy comes from server config, never from user input.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import time
from collections.abc import Iterator
from contextlib import contextmanager, suppress
from dataclasses import dataclass, field, replace
from pathlib import Path
from typing import Any, Protocol
from urllib.parse import urlsplit

import httpx
import yt_dlp
from yt_dlp.downloader import external
from yt_dlp.networking import Request
from yt_dlp.utils import DownloadError

from .audio import MediaKind
from .captions import parse_json3, pick_track
from .models import Segment, VideoMetadata
from .ssrf import Resolver, assert_url_safe, system_resolver

MAX_DOWNLOAD_BYTES = 2 * 1024**3
# Below the 900 s after which the API kills the worker (MEDIA_WORKER_TIMEOUT_SECONDS). One read can hang for
# another 30 s, and automatic captions may still have to be fetched.
DOWNLOAD_SECONDS = 840.0
# Fetched past the wanted beginning of a stream: segment lengths in a playlist are rounded.
CUT_MARGIN_SECONDS = 60.0
# For a recording over the length limit: only its beginning is used, so the smallest useful file is enough.
SMALL_AUDIO_FORMAT = "bestaudio[abr<=64]/bestaudio/best[height<=480]/best"


class RetrievalError(RuntimeError):
    """Retrieval failed. `code` is stable and maps to the user-facing messages in PRD section 13."""

    def __init__(
        self, code: str, message: str, detail: str = "", *, reason: str = "", transient: bool = False
    ) -> None:
        super().__init__(message)
        self.code = code
        # Raw upstream error for operator logs only; never show this to end users.
        self.detail = detail[:500]
        # Fixed-vocabulary token saying which classification branch fired. Operator logs only.
        self.reason = reason
        # True when one more attempt a few seconds later could plausibly succeed.
        self.transient = transient


@dataclass(frozen=True)
class CaptionResult:
    segments: list[Segment]
    language: str
    automatic: bool
    # Platform captions and Groq stay False. A Groq transcript is speech recognition, not captions.
    vendor: bool = False


@dataclass
class SourceInfo:
    metadata: VideoMetadata
    manual_captions: dict[str, list[dict[str, Any]]] = field(default_factory=dict)
    automatic_captions: dict[str, list[dict[str, Any]]] = field(default_factory=dict)
    video_language: str | None = None
    source_url: str | None = None


class MediaSource(Protocol):
    def fetch_info(self, url: str) -> SourceInfo: ...

    def fetch_captions(self, info: SourceInfo, language: str | None, *, automatic: bool) -> CaptionResult | None: ...

    def download_audio(
        self, url: str, workdir: Path, *, first_seconds: float | None = None, deadline: float | None = None
    ) -> Path: ...


# These hosts need a JavaScript runtime for yt-dlp signature challenges. The check is the
# extractor requirement, not a list of links MuteScroll accepts.
_SIGNATURE_HOSTS = ("youtube.com", "youtu.be")


def _needs_js_runtime(url: str) -> bool:
    host = (urlsplit(url).hostname or "").lower().rstrip(".")
    if host.startswith("www."):
        host = host[4:]
    return any(host == domain or host.endswith(f".{domain}") for domain in _SIGNATURE_HOSTS)


_USER_MESSAGES = {
    "blocked_bot_check": "The platform blocked automated access from this server.",
    "private_or_login_required": "This link needs an account or special access.",
    "unavailable": "This link is unavailable or was removed.",
    "drm_protected": "This media is DRM-protected.",
    "retrieval_failed": "Could not retrieve video or audio from this link.",
}

_ANSI = re.compile(r"\x1b\[[0-9;]*m")
_URL = re.compile(r"https?://\S+")
# yt-dlp prefixes messages with "ERROR: [extractor] video-id: ". The id is often a slug from the link.
_PREFIX = re.compile(r"^(?:error:\s*)?\[[^\]]+\]\s+(?:\S+:\s+)?")
# Appended to every unexpected extractor error. It contains "Confirm you are on the latest version".
_BUG_REPORT = "; please report this issue on"
_HTTP_STATUS = re.compile(r"http ?error (\d{3})")

# (sub-reason, code, transient, pattern). The first match wins, so the order is part of the contract
# and is pinned by the table test in tests/test_classify_error.py.
_RULES: tuple[tuple[str, str, bool, re.Pattern[str]], ...] = (
    # 1. The host challenged or refused this server. It also says "sign in", so it must come before
    #    the login rule. It does not clear in seconds, so it is never retried.
    ("bot_check", "blocked_bot_check", False, re.compile(
        r"confirm you.{0,20}not a bot|captcha|your ip address is blocked")),
    # 2. Anonymous access was throttled. These messages mention a login page or logged-in browsers,
    #    but an account is not what the video needs: the same link opens signed out elsewhere.
    ("rate_limit", "blocked_bot_check", False, re.compile(r"rate[- ]limit")),
    ("empty_response", "blocked_bot_check", False, re.compile(r"empty media response")),
    ("drm", "drm_protected", False, re.compile(r"\bdrm\b")),
    # 3. Geo restriction. No account opens the video from here and there is no geo code in the shared
    #    list, so "unavailable" is the closest true statement: this server cannot be shown the video.
    ("geo", "unavailable", False, re.compile(
        r"geo[- ]?(?:restrict|block)|(?:in|from) your (?:country|location|region)")),
    # 4. Real login walls, as raised by yt-dlp's raise_login_required and the extractors.
    ("login_wall", "private_or_login_required", False, re.compile(
        r"\bprivate\b|members[- ]only|age[- ]restricted|confirm your age|registered users"
        r"|\blog(?:ged)?[ -]?in(?:to)?\b|\bsign(?:ed)?[ -]in\b|authentication|not authorized")),
)

# 5. HTTP status, only when no rule above matched. 403 is the host refusing this server (a block,
#    reported like a bot check: the answer is the upload path and it will not clear in seconds).
#    429 and 5xx are worth one more attempt, so they stay "retrieval_failed" and are transient.
_STATUS_RULES: dict[str, tuple[str, str, bool]] = {
    "401": ("http_401", "private_or_login_required", False),
    "403": ("http_403", "blocked_bot_check", False),
    "404": ("http_404", "unavailable", False),
    "410": ("http_404", "unavailable", False),
    "429": ("http_429", "retrieval_failed", True),
}

_TEXT_RULES: tuple[tuple[str, str, bool, re.Pattern[str]], ...] = (
    # 6. Nothing to read at that link. This is not a removed video, so it is not "unavailable".
    ("unsupported_site", "retrieval_failed", False, re.compile(r"unsupported url|is not a valid url")),
    ("no_formats", "retrieval_failed", False, re.compile(
        r"no video formats found|requested format is not available|no video (?:could be )?found|is not a video")),
    # 7. Network trouble between this server and the host.
    ("network", "retrieval_failed", True, re.compile(
        r"timed out|timeout|connection (?:reset|refused|aborted|broken)|remote end closed|name resolution|failed to resolve"
        r"|getaddrinfo|name or service not known|network is unreachable|transporterror|bytes read|\bssl")),
    # 8. The video is gone.
    ("unavailable", "unavailable", False, re.compile(
        r"unavailable|not available|\bremoved\b|\bdeleted\b|(?:does not|doesn't) exist")),
)


def classify_error(message: str) -> RetrievalError:
    """Map yt-dlp's error text to a stable code and an operator-only sub-reason."""
    text = _ANSI.sub("", message).lower().split(_BUG_REPORT)[0]
    # Links and video ids are the person's input, not the host's answer. They must not match a keyword.
    text = _PREFIX.sub("", _URL.sub(" ", text).strip())

    def build(reason: str, code: str, transient: bool) -> RetrievalError:
        return RetrievalError(code, _USER_MESSAGES[code], message, reason=reason, transient=transient)

    for reason, code, transient, pattern in _RULES:
        if pattern.search(text):
            return build(reason, code, transient)
    status = _HTTP_STATUS.search(text)
    if status:
        if status.group(1) in _STATUS_RULES:
            return build(*_STATUS_RULES[status.group(1)])
        if status.group(1).startswith("5"):
            return build("http_5xx", "retrieval_failed", True)
    for reason, code, transient, pattern in _TEXT_RULES:
        if pattern.search(text):
            return build(reason, code, transient)
    # Unrecognised text is usually an extractor that met an unexpected page. Worth one more attempt.
    return build("unknown", "retrieval_failed", True)


def content_type_of(info: dict[str, Any]) -> MediaKind | None:
    """What the link is, from yt-dlp's formats. The download cannot tell: for a video it is audio only.

    yt-dlp marks a format without pictures `vcodec: "none"` and leaves `vcodec` out when it does not know.
    "audio" needs every format marked. None means no format says either way; then the one that is
    downloaded is the whole media, so the pipeline looks at that file.
    """
    formats = info.get("formats") or [info]
    if any((f.get("vcodec") or "none") != "none" for f in formats):
        return "video"
    marked = [f for f in formats if f.get("vcodec") == "none" and f.get("acodec") != "none"]  # not storyboards
    if not marked:
        return None
    return "audio" if all(f.get("vcodec") == "none" for f in formats) else "video"


class _SilentLogger:
    """yt-dlp writes progress to the console even in quiet mode; failures arrive as exceptions."""

    def debug(self, _msg: str) -> None: ...
    def info(self, _msg: str) -> None: ...
    def warning(self, _msg: str) -> None: ...
    def error(self, _msg: str) -> None: ...


@dataclass(frozen=True)
class _Limits:
    """What one download may use. yt-dlp's own `max_filesize` looks at one response, so at one segment."""

    workdir: Path
    deadline: float  # time.monotonic()
    first_seconds: float | None

    def check_time(self) -> None:
        if time.monotonic() >= self.deadline:
            raise RetrievalError("retrieval_failed", "The download took too long.", reason="time_limit")

    def check_size(self) -> None:
        if sum(f.stat().st_size for f in self.workdir.glob("source.*")) > MAX_DOWNLOAD_BYTES:
            raise RetrievalError("retrieval_failed", "The file is too large.", reason="size_limit")

    def on_progress(self, _status: object) -> None:
        self.check_time()
        self.check_size()

    @contextmanager
    def on_ffmpeg(self) -> Iterator[None]:
        """yt-dlp gives a few streams to ffmpeg, which reports no progress: stop it at the deadline."""
        original, deadline = external.Popen, self.deadline

        class Popen(original):  # type: ignore[misc, valid-type]
            def wait(self, timeout: float | None = None) -> int:
                return super().wait(max(deadline - time.monotonic(), 5.0) if timeout is None else timeout)

        external.Popen = Popen
        try:
            yield
        except subprocess.TimeoutExpired:
            self.check_time()
            raise
        finally:
            external.Popen = original


def first_of_playlist(playlist: str, seconds: float) -> str:
    """An HLS media playlist up to the segment that reaches `seconds`. Unchanged when it cannot be told."""
    if "#ANVATO-SEGMENT-INFO" in playlist or "#UPLYNK-SEGMENT" in playlist:
        return playlist  # yt-dlp leaves out the ads, so the lengths do not add up
    kept: list[str] = []
    total = 0.0
    for line in playlist.splitlines():
        kept.append(line)
        if line.startswith("#EXTINF:"):
            try:
                total += float(line[len("#EXTINF:") :].split(",")[0])
            except ValueError:
                return playlist
        elif line.strip() and not line.startswith("#") and total >= seconds:
            return "\n".join([*kept, "#EXT-X-ENDLIST"])
    return playlist


def _first_fragments(fragments: list[dict[str, Any]], seconds: float) -> list[dict[str, Any]]:
    """The DASH fragments up to `seconds`. All of them when they do not say their length."""
    total = 0.0
    for index, fragment in enumerate(fragments):
        total += fragment.get("duration") or 0.0
        if total >= seconds:
            return fragments[: index + 1]
    return fragments


class _NoImpersonation(yt_dlp.YoutubeDL):
    """Extractors may ask for browser impersonation. Public fetches never do it."""

    limits: _Limits | None = None

    def _parse_impersonate_targets(self, _impersonate: object) -> tuple[None, list[object]]:
        return None, []

    def urlopen(self, req: Any) -> Any:
        if self.limits is not None:
            self.limits.check_time()  # a segment that fails is skipped without any progress report
        return super().urlopen(req)

    def dl(self, name: str, info: dict[str, Any], *args: Any, **kwargs: Any) -> Any:
        if self.limits is not None and self.limits.first_seconds is not None:
            info = self._beginning(info, self.limits.first_seconds + CUT_MARGIN_SECONDS)
        return super().dl(name, info, *args, **kwargs)

    def _beginning(self, info: dict[str, Any], seconds: float) -> dict[str, Any]:
        """The same download with only the segments that `seconds` needs. yt-dlp still does the fetching."""
        if isinstance(info.get("fragments"), list):
            return {**info, "fragments": _first_fragments(info["fragments"], seconds)}
        # A `format_index` picks one part of a playlist, so its lengths do not count from the start.
        if info.get("protocol") != "m3u8_native" or info.get("format_index") is not None:
            return info
        playlist = info.get("hls_media_playlist_data")
        if not playlist:
            response = self.urlopen(Request(info["url"], headers=info.get("http_headers") or {}))
            info = {**info, "url": response.url}
            playlist = response.read().decode("utf-8", "ignore")
        return {**info, "hls_media_playlist_data": first_of_playlist(playlist, seconds)}


class YtDlpSource:
    def __init__(
        self,
        *,
        proxy: str | None = None,
        http: httpx.Client | None = None,
        resolver: Resolver = system_resolver,
        audio_format: str = "bestaudio/best",
    ) -> None:
        self._proxy = proxy if proxy is not None else (os.environ.get("MEDIA_EGRESS_PROXY_URL") or None)
        self._http = http or httpx.Client(timeout=20.0, follow_redirects=False)
        self._resolver = resolver
        # yt-dlp format selector for download_audio. The home relay asks for a low bitrate.
        self._audio_format = audio_format

    def _base_options(self) -> dict[str, Any]:
        # Some extractors need a JS runtime for signature challenges (yt-dlp EJS).
        runtimes = {name: {} for name in ("deno", "node") if shutil.which(name)}
        return {
            "js_runtimes": runtimes or {"deno": {}},
            "logger": _SilentLogger(),
            "quiet": True,
            "noprogress": True,
            "no_warnings": True,
            "noplaylist": True,
            "ignoreconfig": True,
            "socket_timeout": 30,
            "retries": 3,
            "restrictfilenames": True,
            "cookiefile": None,
            "cookiesfrombrowser": None,
            "username": None,
            "password": None,
            "proxy": self._proxy,
        }

    def fetch_info(self, url: str) -> SourceInfo:
        if _needs_js_runtime(url) and not (shutil.which("deno") or shutil.which("node")):
            raise RetrievalError(
                "worker_misconfigured", "This worker needs a JavaScript runtime (deno or node)."
            )
        try:
            with _NoImpersonation({**self._base_options(), "skip_download": True}) as ydl:
                info = ydl.extract_info(url, download=False)
        except DownloadError as exc:
            raise classify_error(str(exc)) from exc
        except Exception as exc:  # yt-dlp raises many types for extractor bugs
            raise RetrievalError(
                "retrieval_failed",
                f"Could not read media info ({exc.__class__.__name__}).",
                reason="extractor_error",
                transient=True,
            ) from exc
        if not isinstance(info, dict):
            raise RetrievalError(
                "retrieval_failed", "Could not read media info.", reason="extractor_error", transient=True
            )
        if info.get("is_live"):
            raise RetrievalError("live_stream", "Live streams are not supported.")
        metadata = VideoMetadata(
            platform="public",
            title=info.get("title"),
            author=info.get("uploader") or info.get("channel"),
            duration_seconds=float(info["duration"]) if info.get("duration") else None,
            content_type=content_type_of(info),
        )
        return SourceInfo(
            metadata=metadata,
            manual_captions=info.get("subtitles") or {},
            automatic_captions=info.get("automatic_captions") or {},
            video_language=info.get("language"),
            source_url=url,
        )

    def fetch_captions(self, info: SourceInfo, language: str | None, *, automatic: bool) -> CaptionResult | None:
        tracks = info.automatic_captions if automatic else info.manual_captions
        picked = pick_track(tracks, language, info.video_language)
        if picked is None:
            return None
        code, fmt = picked
        url = fmt.get("url")
        if not isinstance(url, str):
            return None
        try:
            # Same scheme, allow-list, credential, port, and public-address checks as other fetches.
            assert_url_safe(url, self._resolver)
            response = self._http.get(url, follow_redirects=False)
            if response.is_redirect:
                return None
            response.raise_for_status()
            segments = parse_json3(response.json())
        except (httpx.HTTPError, ValueError, PermissionError):
            return None
        if not segments:
            return None
        return CaptionResult(segments=segments, language=code.split("-")[0], automatic=automatic)

    def download_audio(
        self, url: str, workdir: Path, *, first_seconds: float | None = None, deadline: float | None = None
    ) -> Path:
        """`first_seconds`: only that much of the start is needed, so the smallest useful file is fetched, and of
        a segmented stream only the beginning. `deadline`: when to give up, by `time.monotonic()`."""
        limits = _Limits(workdir, time.monotonic() + DOWNLOAD_SECONDS if deadline is None else deadline, first_seconds)
        if first_seconds is not None:
            return self._download(url, SMALL_AUDIO_FORMAT, limits)
        try:
            return self._download(url, self._audio_format, limits)
        except RetrievalError as exc:
            if exc.reason != "size_limit":
                raise
        # Without an audio-only format it was mostly pictures. The smaller ones have the same sound.
        for file in workdir.glob("source.*"):
            with suppress(OSError):  # Windows keeps a file that is still open; the new folder has its own cap
                file.unlink()
        smaller = workdir / "smaller"
        smaller.mkdir(exist_ok=True)
        return self._download(url, SMALL_AUDIO_FORMAT, replace(limits, workdir=smaller))

    def _download(self, url: str, audio_format: str, limits: _Limits) -> Path:
        workdir, first_seconds = limits.workdir, limits.first_seconds
        # One byte over the cap, so that `check_size` can tell a file that ffmpeg cut off from one that fits.
        ffmpeg_args = ["-fs", str(MAX_DOWNLOAD_BYTES + 1)]
        if first_seconds is not None:
            ffmpeg_args += ["-t", f"{first_seconds + CUT_MARGIN_SECONDS:.3f}"]
        options = {
            **self._base_options(),
            "format": audio_format,
            "outtmpl": str(workdir / "source.%(ext)s"),
            "max_filesize": MAX_DOWNLOAD_BYTES,
            "overwrites": True,
            "progress_hooks": [limits.on_progress],
            "external_downloader_args": {"ffmpeg_o": ffmpeg_args},
        }
        try:
            with limits.on_ffmpeg(), _NoImpersonation(options) as ydl:
                ydl.limits = limits
                ydl.extract_info(url, download=True)
            limits.check_size()
        except RetrievalError:
            raise
        except DownloadError as exc:
            raise classify_error(str(exc)) from exc
        except Exception as exc:
            raise RetrievalError(
                "retrieval_failed",
                f"Download failed ({exc.__class__.__name__}).",
                reason="extractor_error",
                transient=True,
            ) from exc
        files = sorted(workdir.glob("source.*"))
        files = [f for f in files if f.suffix not in (".part", ".ytdl")]
        if not files:
            raise RetrievalError(
                "retrieval_failed", "No audio was downloaded (file too large or blocked).", reason="no_file"
            )
        return files[0]
