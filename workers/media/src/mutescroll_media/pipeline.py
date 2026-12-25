"""End-to-end transcription pipeline (PRD section 9.1).

URL -> safety checks -> info -> captions (manual) -> audio -> ASR -> post-process.
Local files take the same ASR path, so output is identical (PRD section 14).
A recording longer than `max_seconds` gives the transcript of its beginning (see partial.py).
"""

from __future__ import annotations

import os
import re
import shutil
import sys
import tempfile
import time
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from pathlib import Path
from typing import TypeVar

from .agreement import find_disagreements
from .asr import AsrError, TranscriptionProvider
from .audio import (
    MediaError,
    NoSpeechError,
    audio_end,
    detect_silences,
    extract_audio,
    media_kind,
    probe_duration,
    split_audio,
)
from .cache import TranscriptCache
from .models import AsrOutput, Method, Segment, TranscriptResult, UncertainSpan, VideoMetadata, Word
from .partial import TAIL_SECONDS, TOLERANCE_SECONDS, clip, is_over, reuse, runs_past, true_length
from .postprocess import (
    clean_text,
    find_on_screen_references,
    find_uncertain_spans,
    render_transcript,
)
from .resume import resume_from, same_recording
from .sources import CaptionResult, MediaSource, RetrievalError, SourceInfo
from .ssrf import assert_url_safe, resolve_redirects

DEFAULT_MAX_SECONDS = 2 * 60 * 60
# One more attempt after a transient retrieval failure (network, timeout, 429, 5xx, extractor hiccup).
RETRY_BACKOFF_SECONDS = 3.0
# A first attempt that already ran this long is not repeated, so the retry cannot double a slow job.
RETRY_ONLY_IF_FAILED_WITHIN_SECONDS = 60.0

WORKSPACE_PREFIX = "mutescroll_"
# No run lasts this long: the API kills a worker after 15 minutes.
STALE_WORKSPACE_SECONDS = 3600.0

T = TypeVar("T")


def _once_more(call: Callable[[], T], sleep: Callable[[float], None]) -> T:
    """Run `call`; on a transient RetrievalError wait briefly and run it exactly one more time."""
    started = time.monotonic()
    try:
        return call()
    except RetrievalError as exc:
        if not exc.transient or time.monotonic() - started > RETRY_ONLY_IF_FAILED_WITHIN_SECONDS:
            raise
    sleep(RETRY_BACKOFF_SECONDS)
    return call()


def transcribe_url(
    url: str,
    *,
    source: MediaSource,
    asr: TranscriptionProvider | None,
    second_listen: TranscriptionProvider | None = None,
    language: str = "auto",
    max_seconds: float = DEFAULT_MAX_SECONDS,
    allow_auto_captions: bool = True,
    workdir: Path | None = None,
    cache: TranscriptCache | None = None,
    sleep: Callable[[float], None] = time.sleep,
    deadline: float | None = None,
    previous: TranscriptResult | None = None,
) -> TranscriptResult:
    """`deadline`: when to give up on the download, by `time.monotonic()`. `previous`: a partial transcript of this
    link to go on from."""
    url = _prepare_url(url)
    if cache is not None:
        stored = cache.get(url, language)
        hit = reuse(stored, max_seconds) if stored is not None else None
        if hit is not None:
            return hit
        previous = previous or stored
    result = _transcribe_uncached(
        url, source, asr, second_listen, language, max_seconds, allow_auto_captions, workdir, sleep, deadline, previous
    )
    if cache is not None:
        cache.put(url, language, result)
    return result


def _transcribe_uncached(
    url: str,
    source: MediaSource,
    asr: TranscriptionProvider | None,
    second_listen: TranscriptionProvider | None,
    language: str,
    max_seconds: float,
    allow_auto_captions: bool,
    workdir: Path | None,
    sleep: Callable[[float], None] = time.sleep,
    deadline: float | None = None,
    previous: TranscriptResult | None = None,
) -> TranscriptResult:
    requested = None if language == "auto" else language
    info = _once_more(lambda: source.fetch_info(url), sleep)

    manual = source.fetch_captions(info, requested, automatic=False)
    if manual is not None:
        return _from_captions(info.metadata, manual, "captions", max_seconds)

    options = {} if deadline is None else {"deadline": deadline}
    if is_over(info.metadata.duration_seconds, max_seconds):
        options["first_seconds"] = max_seconds + TAIL_SECONDS
    with _workspace(workdir) as tmp:
        try:
            audio = _once_more(lambda: source.download_audio(url, tmp, **options), sleep)
        except RetrievalError:
            # Audio could not be fetched (e.g. datacenter IP block). Auto-captions beat nothing.
            if allow_auto_captions:
                auto = source.fetch_captions(info, requested, automatic=True)
                if auto is not None:
                    # Automatic platform captions stay captions_auto.
                    # Groq audio transcription below is asr, never a caption method.
                    method: Method = "captions_vendor" if auto.vendor else "captions_auto"
                    return _from_captions(info.metadata, auto, method, max_seconds)
            raise
        if previous is not None and not same_recording(previous, info.metadata.duration_seconds):
            previous = None
        return _transcribe_media(audio, tmp, info.metadata, asr, second_listen, requested, max_seconds, previous)


def transcribe_file(
    path: Path,
    *,
    asr: TranscriptionProvider | None,
    second_listen: TranscriptionProvider | None = None,
    language: str = "auto",
    max_seconds: float = DEFAULT_MAX_SECONDS,
    title: str | None = None,
    workdir: Path | None = None,
    previous: TranscriptResult | None = None,
) -> TranscriptResult:
    """`previous`: a partial transcript to go on from. The caller vouches that it is of the same recording."""
    if not path.is_file():
        raise RetrievalError("file_not_found", f"File not found: {path.name}")
    requested = None if language == "auto" else language
    metadata = VideoMetadata(platform="upload", title=title or path.name)
    with _workspace(workdir) as tmp:
        return _transcribe_media(path, tmp, metadata, asr, second_listen, requested, max_seconds, previous)


def _prepare_url(url: str) -> str:
    """Reject private targets, follow redirects safely, then hand the final link to yt-dlp."""
    url = url.strip()
    assert_url_safe(url)
    return resolve_redirects(url)


class _workspace:
    """Use the caller's directory, or a temp dir that is always deleted (PRD 17: media is ephemeral)."""

    def __init__(self, workdir: Path | None) -> None:
        self._given = workdir
        self._tmp: tempfile.TemporaryDirectory[str] | None = None

    def __enter__(self) -> Path:
        if self._given is not None:
            self._given.mkdir(parents=True, exist_ok=True)
            return self._given
        # Windows cannot delete a file that a failed download still has open. Such a folder goes with the stale ones.
        self._tmp = tempfile.TemporaryDirectory(prefix=WORKSPACE_PREFIX, ignore_cleanup_errors=True)
        return Path(self._tmp.name)

    def __exit__(self, *_exc: object) -> None:
        if self._tmp is not None:
            self._tmp.cleanup()


def remove_stale_workspaces() -> None:
    """Delete the temp folders of runs that were killed before they could do it. Never fails."""
    ours = re.compile(re.escape(WORKSPACE_PREFIX) + r"[a-z0-9_]{8}")  # as tempfile names them
    try:
        entries = list(os.scandir(tempfile.gettempdir()))
    except OSError:
        return
    for entry in entries:
        try:
            if (
                ours.fullmatch(entry.name)
                and entry.is_dir(follow_symlinks=False)
                and time.time() - entry.stat(follow_symlinks=False).st_mtime > STALE_WORKSPACE_SECONDS
            ):
                shutil.rmtree(entry.path, ignore_errors=True)
        except OSError:
            continue


def _transcribe_media(
    media: Path,
    workdir: Path,
    metadata: VideoMetadata,
    asr: TranscriptionProvider | None,
    second_listen: TranscriptionProvider | None,
    language: str | None,
    max_seconds: float,
    previous: TranscriptResult | None = None,
) -> TranscriptResult:
    if asr is None:
        raise AsrError("no ASR provider configured (set GROQ_API_KEY)")
    # Nothing past the limit and its tail is decoded, so nothing past it is ever sent to be heard.
    audio = extract_audio(media, workdir / "audio.ogg", max_seconds=max_seconds + TAIL_SECONDS)
    duration = probe_duration(audio)
    sound = _sound_end(media, duration, max_seconds)
    partial = is_over(metadata.duration_seconds, max_seconds) or is_over(sound, max_seconds)

    # What an earlier run heard is not sent again.
    silences = None if previous is None else detect_silences(audio)
    resume = None if previous is None or silences is None else resume_from(previous, silences, duration)
    segments: list[Segment] = [] if resume is None else resume.segments
    doubts: list[UncertainSpan] = [] if resume is None else resume.doubts
    detected = language or (None if resume is None else resume.language)
    start = 0.0 if resume is None else resume.at
    tail = min(max(0.0, duration - max_seconds), duration - start)
    for chunk in split_audio(audio, workdir, duration, tail_seconds=tail, start_seconds=start, silences=silences):
        output, second = _listen_twice(asr, second_listen, chunk.path, detected)
        if detected is None and output.segments:
            detected = output.language  # keep later chunks consistent with the first speech chunk
        heard = [_shift(s, chunk.offset_seconds) for s in output.segments]
        segments.extend(heard)
        if second is not None and second.language == output.language:
            doubts.extend(_shift_doubts(find_disagreements(output.segments, output.words, second.words), chunk.offset_seconds))

    segments = [replace(s, text=clean_text(s.text)) for s in segments if s.text.strip()]
    if not segments:
        raise NoSpeechError("Processed the media but found no meaningful speech (music or sound only).")
    metadata = replace(
        metadata,
        duration_seconds=(
            _full_length(metadata.duration_seconds, media, sound, max_seconds)
            if partial
            else true_length(metadata.duration_seconds, duration, max_seconds) or duration
        ),
        # An upload, or a link whose formats did not say: look at the file itself.
        content_type=metadata.content_type or media_kind(media),
    )
    result = replace(_assemble(metadata, detected, "asr", segments, duration, doubts), heard_seconds=sound)
    return clip(result, max_seconds, heard=sound) if partial else result


def _sound_end(media: Path, heard: float, max_seconds: float) -> float:
    """How far the sound goes. A gap with no audio around the limit ends the decoded part before the limit, so a
    file that goes on after it is looked at. A video can outlast its sound, so the file's length is no answer."""
    if is_over(heard, max_seconds):
        return heard
    try:
        length = probe_duration(media)
    except MediaError:
        length = None  # some recorders write no length
    if length is not None and not is_over(length, max_seconds):
        return heard
    try:
        end = audio_end(media)
    except MediaError:
        return heard
    return end if end is not None and is_over(end, max_seconds) else heard


def _full_length(declared: float | None, media: Path, heard: float, max_seconds: float) -> float | None:
    """The length of the whole recording, when only its beginning was read. None when nothing says it."""
    if declared is not None and declared >= heard - TOLERANCE_SECONDS:
        return declared
    if is_over(declared, max_seconds):
        return None  # the declared length is wrong, and only the beginning may have been fetched
    try:
        probed = probe_duration(media)
    except MediaError:
        probed = 0.0  # some recorders write no length
    if probed >= heard - TOLERANCE_SECONDS:
        return probed
    # The audio ended before the reading did, so all of it was measured.
    return heard if heard < max_seconds + TAIL_SECONDS - TOLERANCE_SECONDS else None


def _listen_twice(
    asr: TranscriptionProvider, second_listen: TranscriptionProvider | None, audio: Path, language: str | None
) -> tuple[AsrOutput, AsrOutput | None]:
    """The transcript, and what a second model heard in the same audio at the same time.

    The second listen only marks words. When it fails, the job goes on without those marks.
    """
    if second_listen is None:
        return asr.transcribe(audio, language), None
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(second_listen.transcribe, audio, language)
        output = asr.transcribe(audio, language)
        try:
            return output, pending.result()
        except Exception as exc:  # noqa: BLE001 - whatever goes wrong here must not lose the transcript
            print(f"second listen skipped: {exc.__class__.__name__}", file=sys.stderr)
            return output, None


def _from_captions(
    metadata: VideoMetadata, captions: CaptionResult, method: Method, max_seconds: float
) -> TranscriptResult:
    segments = [replace(s, text=clean_text(s.text)) for s in captions.segments if s.text.strip()]
    metadata = replace(metadata, content_type=metadata.content_type or "video")  # captions belong to a video
    partial = runs_past(metadata.duration_seconds, segments, max_seconds)
    if segments and not partial:
        length = true_length(metadata.duration_seconds, segments[-1].start, max_seconds)
        metadata = replace(metadata, duration_seconds=length)
    duration = metadata.duration_seconds or (segments[-1].end if segments else 0.0)
    result = _assemble(metadata, captions.language, method, segments, duration)
    return clip(result, max_seconds) if partial else result


def _assemble(
    metadata: VideoMetadata,
    language: str | None,
    method: Method,
    segments: list[Segment],
    duration: float,
    doubts: list[UncertainSpan] | None = None,
) -> TranscriptResult:
    return TranscriptResult(
        metadata=metadata,
        language=language,
        method=method,
        segments=segments,
        transcript_text=render_transcript(segments, duration),
        uncertain_spans=sorted([*find_uncertain_spans(segments), *(doubts or [])], key=lambda span: span.start),
        on_screen_references=find_on_screen_references(segments),
    )


def _shift(segment: Segment, offset: float) -> Segment:
    if offset == 0:
        return segment
    words = tuple(Word(w.start + offset, w.end + offset, w.text, w.probability) for w in segment.words)
    return replace(segment, start=segment.start + offset, end=segment.end + offset, words=words)


def _shift_doubts(spans: list[UncertainSpan], offset: float) -> list[UncertainSpan]:
    return [replace(span, start=span.start + offset, end=span.end + offset) for span in spans]


__all__ = ["SourceInfo", "transcribe_file", "transcribe_url"]
