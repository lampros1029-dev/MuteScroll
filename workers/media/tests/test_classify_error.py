"""classify_error: yt-dlp error text -> stable code + operator-only sub-reason. Order is part of the contract.

The messages are the strings yt-dlp builds (utils ExtractorError / UnsupportedError / GeoRestrictedError,
extractor/common.py raise_login_required / raise_geo_restricted / raise_no_formats, networking HTTPError,
and the larger extractors), with made-up ids and links.
"""

from __future__ import annotations

import pytest

from mutescroll_media.sources import classify_error

COOKIES_HINT = (
    "Use --cookies-from-browser or --cookies for the authentication. "
    "See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies"
)
BUG_REPORT = (
    "; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues?q= , filling out the appropriate "
    "issue template. Confirm you are on the latest version using  yt-dlp -U"
)

# (message, code, sub-reason, transient)
CASES: list[tuple[str, str, str, bool]] = [
    # 1. bot check and blocks: before the login rule, although the text says "Sign in" and "cookies".
    (f"ERROR: [youtube] abc123: Sign in to confirm you're not a bot. {COOKIES_HINT}", "blocked_bot_check", "bot_check", False),
    ("ERROR: [youtube] abc123: Sign in to confirm you’re not a bot", "blocked_bot_check", "bot_check", False),
    ("ERROR: [youtube] abc123: Video unavailable. YouTube is requiring a captcha challenge before playback", "blocked_bot_check", "bot_check", False),
    ("ERROR: [TikTok] 123: Your IP address is blocked from accessing this post", "blocked_bot_check", "bot_check", False),
    # 2. anonymous access throttled: the text mentions a login page or logged-in browsers, yet no account is needed.
    (
        "ERROR: [Instagram] Cabc: The webpage request was redirected to the login page. "
        f"You have exceeded the rate-limit for accessing posts anonymously. {COOKIES_HINT}",
        "blocked_bot_check", "rate_limit", False,
    ),
    (
        "ERROR: [youtube] abc123: Video unavailable. This content isn't available, try again later. The current session "
        "has been rate-limited by YouTube for up to an hour.",
        "blocked_bot_check", "rate_limit", False,
    ),
    (
        "ERROR: [Instagram] Cabc: Instagram sent an empty media response. Check if this post is accessible in your "
        f"browser without being logged-in. If it is not, then u{COOKIES_HINT[1:]}. Otherwise, if the post is accessible "
        f"in browser without being logged-in, {BUG_REPORT[2:]}",
        "blocked_bot_check", "empty_response", False,
    ),
    # drm
    ("ERROR: [youtube] abc123: This video is DRM protected", "drm_protected", "drm", False),
    # 3. geo restriction is not a login wall.
    (
        "ERROR: [generic] abc: This video is not available from your location due to geo restriction\n"
        "You might want to use a VPN or a proxy server (with --proxy) to workaround.",
        "unavailable", "geo", False,
    ),
    ("ERROR: [youtube] abc123: The uploader has not made this video available in your country", "unavailable", "geo", False),
    ("ERROR: [BiliBili] 1: This video may be deleted or geo-restricted. You might want to try a VPN", "unavailable", "geo", False),
    # 4. real login walls.
    (f"ERROR: [youtube] abc123: Private video. Sign in if you've been granted access to this video. {COOKIES_HINT}", "private_or_login_required", "login_wall", False),
    (f"ERROR: [youtube] abc123: Sign in to confirm your age. This video may be inappropriate for some users. {COOKIES_HINT}", "private_or_login_required", "login_wall", False),
    ("ERROR: [youtube] abc123: Join this channel to get access to members-only content like this video", "private_or_login_required", "login_wall", False),
    (f"ERROR: [vimeo] 1: This video is only available for registered users. {COOKIES_HINT}", "private_or_login_required", "login_wall", False),
    (f"ERROR: [Instagram] Cabc: You need to log in to access this content. {COOKIES_HINT}", "private_or_login_required", "login_wall", False),
    (f"ERROR: [TikTok] 123: You do not have permission to view this post. Log into an account that has access. {COOKIES_HINT}", "private_or_login_required", "login_wall", False),
    (f"ERROR: [facebook] 1: This video is age-restricted and requires authentication. {COOKIES_HINT}", "private_or_login_required", "login_wall", False),
    (f"ERROR: [twitter] 1: You are not authorized to view this protected tweet. {COOKIES_HINT}", "private_or_login_required", "login_wall", False),
    # a login phrase beats the HTTP status
    ("ERROR: [x] 1: Unable to download JSON metadata: HTTP Error 403: Forbidden. You must be logged in", "private_or_login_required", "login_wall", False),
    # 5. HTTP status without a login phrase.
    ("ERROR: [generic] clip: Unable to download webpage: HTTP Error 401: Unauthorized (caused by <HTTPError 401: Unauthorized>)", "private_or_login_required", "http_401", False),
    ("ERROR: [generic] clip: Unable to download webpage: HTTP Error 403: Forbidden (caused by <HTTPError 403: Forbidden>)", "blocked_bot_check", "http_403", False),
    ("ERROR: unable to download video data: HTTP Error 403: Forbidden", "blocked_bot_check", "http_403", False),
    ("ERROR: [generic] clip: Unable to download webpage: HTTP Error 404: Not Found (caused by <HTTPError 404: Not Found>)", "unavailable", "http_404", False),
    ("ERROR: [generic] clip: Unable to download webpage: HTTP Error 410: Gone (caused by <HTTPError 410: Gone>)", "unavailable", "http_404", False),
    ("ERROR: [generic] clip: Unable to download webpage: HTTP Error 429: Too Many Requests (caused by <HTTPError 429: Too Many Requests>)", "retrieval_failed", "http_429", True),
    # "Service Unavailable" is a server error, not a removed video.
    ("ERROR: [generic] clip: Unable to download webpage: HTTP Error 503: Service Unavailable (caused by <HTTPError 503: Service Unavailable>)", "retrieval_failed", "http_5xx", True),
    ("ERROR: [generic] clip: Unable to download webpage: HTTP Error 502: Bad Gateway", "retrieval_failed", "http_5xx", True),
    # 6. nothing to read at the link: not "unavailable".
    ("ERROR: Unsupported URL: https://example.com/login/private-video-removed-404", "retrieval_failed", "unsupported_site", False),
    ("ERROR: [generic] 'notalink' is not a valid URL", "retrieval_failed", "unsupported_site", False),
    ("ERROR: [youtube] abc123: No video formats found!" + BUG_REPORT, "retrieval_failed", "no_formats", False),
    ("ERROR: [youtube] abc123: Requested format is not available. Use --list-formats for a list of available formats", "retrieval_failed", "no_formats", False),
    ("ERROR: [twitter] 1: No video could be found in this tweet", "retrieval_failed", "no_formats", False),
    ("ERROR: [facebook] 1: No video found" + BUG_REPORT, "retrieval_failed", "no_formats", False),
    # 7. network trouble.
    ("ERROR: [generic] clip: Unable to download webpage: timed out (caused by TransportError('timed out'))", "retrieval_failed", "network", True),
    ("ERROR: [generic] clip: Unable to download webpage: [Errno 104] Connection reset by peer (caused by TransportError('[Errno 104] Connection reset by peer'))", "retrieval_failed", "network", True),
    ("ERROR: [generic] clip: Unable to download webpage: [Errno -3] Temporary failure in name resolution", "retrieval_failed", "network", True),
    ("ERROR: 1024 bytes read, 2048 more expected", "retrieval_failed", "network", True),
    # 8. gone.
    ("ERROR: [youtube] abc123: Video unavailable. This video is no longer available because the uploader has closed their account", "unavailable", "unavailable", False),
    ("ERROR: [youtube] abc123: This video has been removed by the uploader", "unavailable", "unavailable", False),
    ("ERROR: [TikTok] 123: Video not available, status code 10204" + BUG_REPORT, "unavailable", "unavailable", False),
    ("ERROR: [twitter] 1: Requested tweet is unavailable", "unavailable", "unavailable", False),
    # 9. anything else.
    ("ERROR: [TikTok] 123: Unable to extract aweme detail info" + BUG_REPORT, "retrieval_failed", "unknown", True),
    ("", "retrieval_failed", "unknown", True),
]


@pytest.mark.parametrize(("message", "code", "reason", "transient"), CASES)
def test_classification_table(message: str, code: str, reason: str, transient: bool) -> None:
    err = classify_error(message)
    assert (err.code, err.reason, err.transient) == (code, reason, transient)
    assert err.detail == message[:500]
    assert message == "" or message not in str(err)  # the user-facing text is fixed, never upstream text


@pytest.mark.parametrize(
    ("message", "code"),
    [
        # The link and the video id are the person's input. Words inside them decide nothing.
        ("ERROR: [generic] how-to-login-private: Unable to download webpage: HTTP Error 404: Not Found", "unavailable"),
        ("ERROR: [generic] drm-removed-404: Unable to download webpage: timed out", "retrieval_failed"),
        ("ERROR: Unsupported URL: https://example.com/sign-in?next=/members-only", "retrieval_failed"),
        # A numeric id that happens to contain 404 is not a missing page.
        ("ERROR: [TikTok] 7404123456789: Unable to extract aweme detail info", "retrieval_failed"),
        # yt-dlp's bug-report footer says "Confirm you are on the latest version": not a bot check.
        ("ERROR: [generic] clip: Unable to parse both manifests" + BUG_REPORT, "retrieval_failed"),
    ],
)
def test_links_ids_and_the_bug_report_footer_do_not_match(message: str, code: str) -> None:
    assert classify_error(message).code == code


def test_only_existing_codes_are_used() -> None:
    allowed = {"blocked_bot_check", "private_or_login_required", "unavailable", "drm_protected", "retrieval_failed"}
    assert {case[1] for case in CASES} == allowed
