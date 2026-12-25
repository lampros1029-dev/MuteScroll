"""`mutescroll-transcribe <url-or-file>`: run the pipeline locally (M1 exit-criteria tool)."""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
from pathlib import Path

from .asr import AsrError, GroqProvider, second_listener
from .audio import MediaError, NoSpeechError
from .cache import TranscriptCache
from .config import load_dotenv
from .models import TranscriptResult
from .pipeline import DEFAULT_MAX_SECONDS, remove_stale_workspaces, transcribe_file, transcribe_url
from .sources import DOWNLOAD_SECONDS, RetrievalError, YtDlpSource


def _cache_dir() -> Path:
    return Path(os.environ.get("MUTESCROLL_CACHE_DIR") or Path.home() / ".mutescroll" / "cache")


def _fail(args: argparse.Namespace, code: str, exit_code: int, reason: str = "") -> int:
    """In --json mode, also emit a machine-readable error object on stdout (no message, no upstream detail).

    `reason` is the fixed classification token, for the operator's logs. It is never upstream text.
    """
    if args.json:
        error: dict[str, object] = {"code": code, "exit_code": exit_code}
        if reason:
            error["reason"] = reason
        print(json.dumps({"status": "error", "error": error}))
    return exit_code


def _previous() -> TranscriptResult | None:
    """The partial transcript on stdin. One that cannot be read only costs the saving: all of it is heard again."""
    try:
        return TranscriptResult.from_dict(json.loads(sys.stdin.buffer.read()))
    except (ValueError, KeyError, TypeError, AttributeError):
        print("the earlier transcript could not be read; starting from the beginning", file=sys.stderr)
        return None


def main(argv: list[str] | None = None) -> int:
    deadline = time.monotonic() + DOWNLOAD_SECONDS
    parser = argparse.ArgumentParser(prog="mutescroll-transcribe", description=__doc__)
    parser.add_argument("target", help="public video or audio URL, or path to a local media file")
    parser.add_argument("--language", default="auto", help="ISO 639-1 code or 'auto' (default)")
    parser.add_argument("--json", action="store_true", help="print the full structured result")
    parser.add_argument(
        "--max-seconds", type=float, default=DEFAULT_MAX_SECONDS,
        help="transcribe at most the first N seconds; a longer recording gives a partial transcript",
    )  # fmt: skip
    parser.add_argument("--no-auto-captions", action="store_true", help="never fall back to auto-generated captions")
    parser.add_argument("--verbose", action="store_true", help="show raw upstream error details on failure")
    parser.add_argument("--no-cache", action="store_true", help="skip the 24 h transcript cache (URLs only)")
    parser.add_argument(
        "--continue-stdin", action="store_true",
        help="go on from the partial transcript (the --json output of an earlier run) on stdin",
    )  # fmt: skip
    args = parser.parse_args(argv)

    # Transcripts contain arbitrary Unicode; never let a legacy console codepage crash the run.
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")

    load_dotenv()
    remove_stale_workspaces()
    api_key = os.environ.get("GROQ_API_KEY", "")
    asr = GroqProvider(api_key) if api_key else None
    second_listen = second_listener(api_key) if api_key and os.environ.get("SECOND_LISTEN", "on") != "off" else None

    previous = _previous() if args.continue_stdin else None

    try:
        if Path(args.target).is_file():
            result = transcribe_file(
                Path(args.target),
                asr=asr,
                second_listen=second_listen,
                language=args.language,
                max_seconds=args.max_seconds,
                previous=previous,
            )
        else:
            result = transcribe_url(
                args.target,
                source=YtDlpSource(),
                asr=asr,
                second_listen=second_listen,
                language=args.language,
                max_seconds=args.max_seconds,
                allow_auto_captions=not args.no_auto_captions,
                cache=None if args.no_cache else TranscriptCache(_cache_dir()),
                deadline=deadline,
                previous=previous,
            )
    except RetrievalError as exc:
        # `reason` is a fixed token (which classification branch fired), never upstream text or the link.
        reason = f" reason={exc.reason}" if exc.reason else ""
        print(f"retrieval failed [{exc.code}]{reason}: {exc}", file=sys.stderr)
        if args.verbose and exc.detail:
            print(f"  detail: {exc.detail}", file=sys.stderr)
        print("Tip: if you have the video or audio file, upload it instead (same pipeline).", file=sys.stderr)
        return _fail(args, exc.code, 2, exc.reason or "")
    except NoSpeechError as exc:
        print(f"no speech [{exc.code}]: {exc}", file=sys.stderr)
        return _fail(args, exc.code, 5)
    except MediaError as exc:
        print(f"media processing failed: {exc}", file=sys.stderr)
        return _fail(args, "media_error", 6)
    except AsrError as exc:
        print(f"transcription failed: {exc}", file=sys.stderr)
        return _fail(args, "asr_error", 3, exc.reason)
    except PermissionError as exc:
        print(f"blocked: {exc}", file=sys.stderr)
        return _fail(args, "blocked", 4)

    if args.json:
        print(json.dumps(result.to_dict(), ensure_ascii=False, indent=2))
    else:
        meta = result.metadata
        print(f"# {meta.title or '(untitled)'} | {meta.platform} | lang={result.language} | method={result.method}")
        if result.transcribed_seconds is not None:
            print(f"(partial: the first {result.transcribed_seconds:.0f} s of the recording)")
        print(result.transcript_text)
        if result.uncertain_spans:
            print("\nUncertain spans:")
            for span in result.uncertain_spans:
                print(f"  {span.start:7.1f}s  {span.text!r} ({span.reason})")
        if result.on_screen_references:
            print("\nOn-screen references:")
            for ref in result.on_screen_references:
                print(f"  {ref.at:7.1f}s  {ref.phrase!r}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
