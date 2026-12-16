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
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Protocol
from urllib.parse import urlsplit

import httpx
import yt_dlp
from yt_dlp.utils import DownloadError

from .audio import MediaKind
from .captions import parse_json3, pick_track
from .models import Segment, VideoMetadata
from .ssrf import Resolver, assert_url_safe, system_resolver

MAX_DOWNLOAD_BYTES = 2 * 1024**3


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

    def download_audio(self, url: str, workdir: Path) -> Path: ...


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


class _NoImpersonation(yt_dlp.YoutubeDL):
    """Extractors may ask for browser impersonation. Public fetches never do it."""

    def _parse_impersonate_targets(self, _impersonate: object) -> tuple[None, list[object]]:
        return None, []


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

    def download_audio(self, url: str, workdir: Path) -> Path:
        options = {
            **self._base_options(),
            "format": self._audio_format,
            "outtmpl": str(workdir / "source.%(ext)s"),
            "max_filesize": MAX_DOWNLOAD_BYTES,
            "overwrites": True,
        }
        try:
            with _NoImpersonation(options) as ydl:
                ydl.extract_info(url, download=True)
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
