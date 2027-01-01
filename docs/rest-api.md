# MuteScroll REST API v1

Contract for `apps/api-mcp` (implemented) and `apps/web` (consumer). Base URL: `PUBLIC_BASE_URL`. JSON in, JSON out, UTF-8.
Input is a public video link (`POST /v1/transcriptions`) or an audio or video file (`POST /v1/uploads`).
There are no CORS headers: call the API from the web app's own origin, or through the same host.

Every error, on every `/v1` route, has this shape:

```json
{ "error": { "code": "unsupported_url", "message": "Human-readable, safe to show.", "upload_url": "only for retrieval failures", "limit_seconds": "only for too_long, when known" } }
```

Messages are copy from `apps/api-mcp/src/mcp/messages.ts` (PRD 13). Responses never include stack traces, upstream text or internal ids.

## Error codes and HTTP status

| Status | Codes | Meaning |
|---|---|---|
| 400 | `invalid_request`, `invalid_url`, `unsupported_url`, `unsafe_url`, `invalid_language`, `blocked` | Bad body, field, query or link. No work is started. |
| 401 | `unauthorized`, `invalid_credentials` | A presented API key is unknown or malformed, or the endpoint needs an account. Wrong email or password gives the same answer for unknown addresses. |
| 402 | `quota_exceeded` | Account has too few credits left this period. |
| 403 | `forbidden`, `csrf_failed`, `plan_required`, `insufficient_scope` | API keys cannot manage API keys. A cookie-authenticated write lacks a matching `x-csrf-token`. Creating an API key requires the Team plan. An OAuth token lacks the scope that call needs. `email_not_verified` (403): a team invite was opened by an account whose address is not confirmed. |
| 404 | `not_found`, `promo_not_found` | Unknown id, or a job the caller may not see. Never 403. A promo code that is not valid. |
| 405 | `method_not_allowed` | `Allow` header lists the methods. |
| 409 | `email_taken`, `not_ready`, `job_failed`, `already_in_team`, `seats_full`, `promo_used_up`, `promo_not_applicable`, `promo_payment_started` | Address already registered. Export or delete while a job runs. Export of a failed job. The person is already in a team, or holds their own Team plan. The team has no free seat. A promo code reached its limit, the open checkout is for something the code does not cover, or its payment has already started. |
| 413 | `too_large`, `too_long` | Body or upload over its limit. `too_long` is no longer given for a long recording, which now gets a [partial transcript](#partial-transcripts); an older home relay can still report it. |
| 415 | `unsupported_media_type`, `unsupported_file_type` | Wrong request `Content-Type`. Upload extension, MIME type or file bytes not supported. |
| 422 | `no_speech`, `no_audio_track`, `media_error`, `live_stream`, `drm_protected` | The media cannot be transcribed. Nothing is charged. |
| 429 | `rate_limited`, `quota_exceeded` | Too many requests, or an anonymous caller's quota is spent. `Retry-After` gives seconds. |
| 500 | `internal` | Our side failed. Worker-internal codes all map here. |
| 502 | `retrieval_failed`, `private_or_login_required`, `blocked_bot_check`, `unavailable`, `asr_error` | The platform or the speech provider failed. Retrieval failures include `upload_url` and charge nothing. |
| 503 | `billing_not_configured`, `email_not_configured` | Checkout or the billing portal has no configured price, or a route that would send mail has no mailer configured. This document does not claim that mail is configured in production. |

## Authentication

- **Anonymous:** no credentials. Anonymous use is 5 credits per rolling 7 days (`ANON_CREDITS`, default 5), keyed by client IP, plus `ANON_REQUESTS_PER_MINUTE`. Those results are kept for 24 hours.
- **API key:** Team plan only. `Authorization: Bearer msk_...`. A key that is presented but not valid, or whose account is not on Team, is a 401, never a silent fallback to anonymous. `POST /v1/api-keys` on any other plan is 403 `plan_required`.
- **OAuth access token:** `Authorization: Bearer` with a token from `/oauth/token`. This works on every plan. ChatGPT, Claude, and Cursor connect with `transcribe`. Discovery advertises that scope only. `library:read` is for the library API on a token whose resource is not the MCP server, and it is not granted on the ChatGPT connection. A token that lacks the scope for that call is 403 `insufficient_scope`. Sessions and API keys are not scope-limited.
- **Session cookie:** `ms_session`, set by sign-up and log-in. `HttpOnly`, `SameSite=Lax`, `Path=/`, `Secure` when `PUBLIC_BASE_URL` is https. 30 days, sliding on use.
- **CSRF:** a readable `ms_csrf` cookie is set alongside the session. A cookie-authenticated `POST` or `DELETE` must send `x-csrf-token` with the same value, or it gets 403 `csrf_failed`. Read the value from `document.cookie` and echo it.
- **JSON bodies** must be sent as `Content-Type: application/json`. A cross-site form cannot do that without a CORS preflight, which is never granted.
- **MCP** (`/mcp`) accepts an OAuth access token on every plan, or a Team API key. Cookies are ignored there.

## Accounts

| Method and path | Auth | Response |
|---|---|---|
| `POST /v1/auth/signup` `{ email, password }` | anonymous, rate-limited per IP | 201 + session cookies, `Me` body |
| `POST /v1/auth/login` `{ email, password }` | anonymous, rate-limited per IP | 200 + new session cookies, `Me` body |
| `POST /v1/auth/logout` | session + CSRF when cookie present | 204, clears both cookies |
| `GET /v1/me` | account | `Me` body |
| `GET /v1/api-keys` | account | `{ "items": [{ id, prefix, created_at, last_used_at }] }` |
| `POST /v1/api-keys` | session + CSRF, Team plan | 201 `{ id, key }`. The key is shown once. Other plans get 403 `plan_required`. |
| `DELETE /v1/api-keys/:id` | session + CSRF | 204. 404 for another account's id. |
| `GET /v1/oauth/grants` | session or Bearer | `{ "grants": [{ id, client_name, scope, created_at }] }`. Names and scopes only. `id` is the OAuth client id. No tokens or hashes. |
| `DELETE /v1/me` | session + CSRF | 204. Deletes the account. The cascade removes transcripts, API keys, and OAuth grants, and cancels a Paddle subscription when one is stored. |
| `POST /v1/checkout` | session + CSRF | Body `{ "plan": "creator" \| "pro" \| "team" \| "founding", "interval": "month" \| "year" }`, or `{ "addon": "pack_500" \| "pack_2000" \| "seat" }` with no plan and no interval. Plan bodies map to the price keys `creator_month`, `creator_year`, `pro_month`, `pro_year`, `team_month`, `team_year`, and `founding` (`founding` uses the founding price). A pack adds credits and does not replace the subscription. `seat` adds one Team seat and does not replace the Team plan; on any other plan it is 403. 200 `{ "url" }` is the Paddle checkout address. 503 `billing_not_configured` when that price is not configured. 409 `promo_used_up` for `founding` when all 100 Founding Passes are taken. |
| `POST /v1/promo` | session + CSRF | Redeems a promo code. See [`POST /v1/promo`](#post-v1promo). |
| `POST /v1/billing/portal` | session + CSRF | 200 `{ "url" }` opens the Paddle customer portal. 503 `billing_not_configured` when billing is not configured. |

Rules: email is trimmed and lower-cased, and must be a plausible address. Password is 10 to 128 characters. Passwords are stored as scrypt hashes with a per-user salt. Sign-ups are limited per IP (`AUTH_SIGNUPS_PER_IP_PER_HOUR`, default 5). Log-in attempts are limited per IP (`AUTH_LOGINS_PER_IP_PER_MINUTE`, default 10).

`Me` body: `{ "email", "plan", "unlimited", "credits": { "remaining", "resets_at" }, "team", "created_at" }`. `unlimited` is a boolean: when it is `true`, no run is refused for credits, and the `credits` figures are only a finite stand-in. It does not change `plan`. `resets_at` is the next UTC month start. `plan` is always the account's own plan. `team` is the `Team` object below, or `null`. For a member whose membership is in effect, `credits` is the team's pool, not the member's own allowance.

Keys have the form `msk_` plus 43 random base64url characters. Only a SHA-256 hash is stored.

## Teams

The Team plan holds three people: the owner and two members. Each extra seat the owner buys adds one. Members are other MuteScroll accounts that the owner invited by email.

Every route here needs the signed-in website session (the cookie). An API key or an OAuth token gets 403 `forbidden`. Writes need the CSRF header. No route takes an owner id or a user id: the team is always the session account's own, and a membership is always the session account's own.

| Method and path | Who | Response |
|---|---|---|
| `GET /v1/team` | any account | `{ "team": Team \| null }` |
| `POST /v1/team/invites` `{ email }` | account on the Team plan | 201 `{ "invite": { id, email, expires_at } }`. Sends one mail with a link to `/team/join?token=...` on the website. The answer is the same whether or not the address has an account. 403 `plan_required` on any other plan. 400 for the owner's own address. 409 `already_in_team` when that address is already a member of this team. 409 `seats_full` when members plus pending invites fill every seat. 429 over the mail limit (`AUTH_MAIL_PER_IP_PER_HOUR`, counted per IP and per owner). 503 `email_not_configured` when no mailer is set up, and 502 `unavailable` when delivery fails: in both cases nothing is stored. A second invite to the same address replaces the first, and the first link stops working. |
| `DELETE /v1/team/invites/:id` | the owner who sent it | 204. 404 for an id that is not one of this account's pending invites. |
| `DELETE /v1/team/members/:id` | the team's owner | 204. 404 for an id that is not a member of this account's team. |
| `POST /v1/team/accept` `{ token }` | the invited account | 200 `{ "team": Team }`. 400 `invalid_request` for a token that is malformed, unknown, used, revoked or older than 7 days, and when the inviting account is no longer on Team. 403 `forbidden` when the signed-in address is not the invited one. 403 `email_not_verified` when it is not confirmed. 409 `already_in_team` when the account is already in a team or holds its own Team plan. 409 `seats_full` when the team has no free seat. Only a successful join uses the token. |
| `POST /v1/team/leave` | a member | 204. 404 when the account is not a member of a team. |

`Team` object:

```json
{
  "role": "owner",
  "owned": {
    "seats": { "total": 3, "used": 2 },
    "members": [{ "id": "tm_...", "email": "a@example.com", "joined_at": "...", "status": "active" }],
    "invites": [{ "id": "tinv_...", "email": "b@example.com", "expires_at": "..." }]
  },
  "member_of": null
}
```

- `owned` is set for an account on the Team plan. `seats.used` counts the owner. `status` is `active` or `over_limit`.
- `member_of` is `{ "owner_email", "joined_at", "active" }` for a member, and `role` is then `member`.
- Other people appear by email and date only. `id` is the handle of the member or invite row, used to remove or revoke it. It is not a user id.

Rules:

- **Invite tokens** are 32 random bytes. Only the SHA-256 hash is stored. A token works once and for 7 days.
- **One team per person.** An account is a member of at most one team, and an account on the Team plan cannot join another team.
- **Pooled credits.** While a membership is in effect, the member's runs are held and charged against the owner's monthly Team allowance and then the owner's pack credits. The member gets the Team length limit and the Team export formats. The member's own plan and credits are not used and not changed. A run that started while the person was a member is charged to the team even if they are removed before it finishes.
- **When a membership is in effect.** Only while the owner is on the Team plan and the member is inside the seat count. Members are counted in the order they joined. If the owner leaves Team, no membership is in effect. If a seat is cancelled, the members who joined last are `over_limit`. In both cases those people are on their own plan and credits at once, nothing is deleted, and the membership is in effect again when the plan or the seat returns. The owner sees who is `over_limit`, and cannot send invites until the team fits its seats.
- **Removal and leaving** take effect on the next request.
- **API keys** stay with the account that holds the Team plan. A member cannot create or use them.
- **Billing** is the owner's. A member cannot see or change it. Anything a member buys is for the member's own account.
- **Deleting an account** removes its membership, or, for an owner, the whole team and its pending invites. The members then use their own plans.

## Credits and plans

- Free accounts get **20 credits per calendar month (UTC)**. 1 credit = up to 10 minutes of audio (started minutes round up).
- A run **holds 1 credit** when it starts. On success the hold is released and the real cost charged. On failure the hold is released and nothing is charged. A run that never finishes (for example, the server restarted mid-job) has its hold released by maintenance once the active-job window (2 h) has passed.
- Each plan has a **longest transcript of one recording**, the same for a link, a video file and an audio file: free 10 min, creator 60 min, pro and team 3 h. `MEDIA_MAX_SECONDS` still caps every plan. A longer recording is transcribed from the start up to that length.
- One run goes as far as the plan's length **and** the remaining credits allow, whichever is shorter: `min(plan length, MEDIA_MAX_SECONDS, credits left x 10 minutes)`. The 1 credit the run holds counts as left. Accounts with `unlimited: true` have no credit limit. With no credit left a new recording is refused with `quota_exceeded`.
- A partial transcript is charged only for the part that was transcribed.
- Anonymous use is 5 credits per rolling 7 days. That allowance is separate from a signed-in plan's monthly credits. The longest transcript without an account is the Free plan's 10 min. Anonymous results are kept for 24 hours.
- The plan table is `apps/api-mcp/src/billing/plans.ts`.

`GET /v1/plans` (public, no auth): `{ "plans": [{ id, name, monthly_credits, max_video_minutes, price_usd_monthly }] }`. `max_video_minutes` keeps its name and covers audio files too. The list has no checkout URLs. Signed-in checkout is `POST /v1/checkout` on the website.

### `POST /v1/promo`

Website session and CSRF, like `POST /v1/checkout`. An API key or an OAuth token gets 403 `forbidden`.

Body: `{ "code": string (1 to 64 characters), "transaction_id"?: string }`. `transaction_id` is the Paddle transaction of the checkout that is open on the page. The code is trimmed and matched without regard to letter case, and it may contain symbols.

| Response | Meaning |
|---|---|
| 200 `{ "kind": "unlimited" }` | The account now has free unlimited use. Sending the same code again from the same account gives the same answer. |
| 200 `{ "kind": "discount_applied" }` | The discount is on the open transaction. Load the payment form again. |
| 200 `{ "kind": "checkout", "url": "https://..." }` | A discount code was sent with no `transaction_id`. `url` is a new Pro yearly checkout with the discount already on it. |
| 404 `promo_not_found` | "That code isn't valid." |
| 409 `promo_used_up` | "This code has reached its limit." |
| 409 `promo_not_applicable` | "This code is for Pro, billed yearly." The open transaction is for something else. Send the code again without `transaction_id` to open the right checkout. |
| 409 `promo_payment_started` | "This payment is already being processed or is finished, so a code can't be added to it." Do not open another checkout for the person: it could charge them twice. |
| 429 `rate_limited` | Too many attempts, counted per account and per client IP (`PROMO_ATTEMPTS_PER_15_MINUTES`, default 10). `Retry-After` gives seconds. |

The API stores a hash of a free-use code, the account, and the time. Deleting the account deletes that row. Paddle counts the uses of a discount.

### `POST /v1/paddle/webhook`

Called by Paddle, not by the browser. No session, no API key, and no CSRF cookie. The only check is the `Paddle-Signature` header: HMAC-SHA256 of `ts` + `:` + the raw body, using the notification destination secret. A timestamp older than 5 minutes is rejected.

`subscription.activated` and `subscription.updated` set the account's plan from the subscription's price id (`custom_data.user_id` is the account). `subscription.canceled` returns the account to free immediately, or at period end when Paddle's `scheduled_change` (or the billing period) is still in the future. Any other event is `200` and changes nothing. A repeated `event_id` is a no-op. So is an event that Paddle says happened (`occurred_at`) before the last one that set the plan. A bad signature is `401`.

The Founding Pass price entitles the Pro plan. It is not a fifth plan id.

### `GET /v1/oauth/grants`

Cookie session or Bearer (an OAuth access token, or a Team API key). 200 `{ "grants": [{ "id", "client_name", "scope", "created_at" }] }`. One row per connected client. `id` is the client id the account page uses to revoke. The body has no access tokens, refresh tokens, or hashes. 401 when the caller is anonymous.

### `POST /oauth/revoke`

Not under `/v1`. Two ways to call it:

- Session cookie plus `x-csrf-token`. Body is `{ "grant_id": "<id from GET /v1/oauth/grants>" }`, `{ "client_id": "<same id>" }`, or `{ "token": "<access or refresh token>" }`. `grant_id` and `client_id` revoke that client for the signed-in account.
- Bearer OAuth access token, with no body. That revokes the token's own family.

200 `{ "revoked": true }`. The account page lists grants and revokes by `grant_id`.

### Mail

Routes that would send verification or password-reset mail respond `503` with `email_not_configured` when the mailer variables are missing. The same reply is used whether or not the address exists, once mail can be sent. This document does not claim that mail is configured in production.

## Transcriptions

### `POST /v1/transcriptions`

Body: `{ "url": string, "language"?: "auto" | "<ISO 639-1>" }`. Anonymous, session or Bearer.

- `200` `{ "status": "completed", "job_id", "transcription": Transcription }`
- `202` `{ "status": "processing", "job_id" }`. The server waits up to `TOOL_WAIT_MS` first. Poll `GET`.
- Errors per the table above. A retrieval failure answers 502 with `upload_url`. The body has no `job_id`. Accounts find the job in the library.

An identical request from the same account, or from anonymous callers, returns the existing job and charges nothing. Accounts never share jobs with each other. The one exception is a partial transcript that can now go further.

#### Partial transcripts

When a recording is longer than one run may go (see [Credits and plans](#credits-and-plans)), the job still completes. `transcription.partial` says how much it covers, and `transcript_text`, `segments`, `uncertain_spans` and `on_screen_references` stop there: the last line is the last one that starts before that second, and it is kept whole. A recording up to one second over the limit counts as complete, and that second is not charged.

```json
"partial": { "transcribed_seconds": 600, "total_seconds": 8043, "limited_by": "length", "can_continue": false, "language": "auto" }
```

- `total_seconds` is the full length, or `null` when it is not known. `metadata.duration_seconds` is the full length too.
- `limited_by` is `length` (the longest transcript of one recording on the plan) or `credits` (as far as the remaining credits went).
- `can_continue` is only in the answers of `POST /v1/transcriptions` and `GET /v1/transcriptions/:job_id`. It is `true` when the same caller, sending the same link now, would get more. It is always `false` for an uploaded file, which has to be uploaded again, and for anonymous callers.
- `language` is the one the transcription was asked for (`auto` when none was), not the one that was heard. It comes with `can_continue`, in the same answers.

To continue, send the same `POST /v1/transcriptions` again, with the same `url` and with `partial.language` as `language`. Another language is another transcription, and is charged in full:

- When the caller's limit now goes further (a longer plan, or more credits) and at least 1 credit is left, the same `job_id` runs again and is `processing` meanwhile. It goes on from the last pause in the earlier transcript when it can (see [Known limits](#known-limits-m3)). The credits already charged for it count towards the new limit, and only the difference is charged. `credits_charged` is the total.
- Otherwise the stored partial transcript is returned. Nothing runs, nothing is charged, and the answer is never `quota_exceeded`.
- If the new run fails or covers less than before, the job goes back to the partial transcript it had, and nothing is charged. A job has one run at a time: identical requests while it runs or waits join it.

### `GET /v1/transcriptions/:job_id`

- `200` completed `{ "status": "completed", "job_id", "transcription" }`
- `202` processing `{ "status": "processing", "job_id" }`
- `200` failed `{ "status": "failed", "error": { code, message, upload_url?, limit_seconds? } }`. A failed job is a 200 here, not an error.
- `404` for unknown ids and for jobs the caller may not see.

### `DELETE /v1/transcriptions/:job_id`

- `204` deleted. Credits are not refunded.
- `409 not_ready` while the job is still running.
- `404` as above. Session + CSRF when cookie auth.
- `403 forbidden` for a teammate's transcription. In a team, the person who created a transcription and the team's owner can delete it.

### `GET /v1/transcriptions/:job_id/export?format=txt|md|srt|vtt|json|docx`

`format` defaults to `txt`. The response is an attachment: `Content-Disposition: attachment; filename="transcript-<job_id>.<ext>"`. The four parameters under [Export options](#export-options) are optional. The table describes the file when none of them is sent.

| Format | Content type | Body |
|---|---|---|
| `txt` | `text/plain` | `transcript_text`, with a final newline |
| `md` | `text/markdown` | `# <title>`, one metadata line (source, author, language, method, duration, and how far a partial transcript goes), then one `[MM:SS] text` paragraph per segment. `[HH:MM:SS]` past one hour. Speaker prefix only when the worker supplied one. |
| `srt` | `application/x-subrip` | Numbered cues, `HH:MM:SS,mmm --> HH:MM:SS,mmm` |
| `vtt` | `text/vtt` | `WEBVTT`, then cues with `HH:MM:SS.mmm`. Markup in text is escaped. |
| `json` | `application/json` | The Transcription object |
| `docx` | `application/vnd.openxmlformats-officedocument.wordprocessingml.document` | A Word file: title when present, then one paragraph per segment with its timestamp |

Cue rules for `srt` and `vtt`: segments longer than 7 s or 84 characters are split at word boundaries, with time shared by character count. Cues never overlap or run backwards. Empty segments are dropped. A speaker label is printed only when the worker supplied one. Names are never invented.

#### Export options

| Parameter | Values | Applies to | When omitted |
|---|---|---|---|
| `timestamps` | `on`, `off` | `txt`, `md`, `docx` | `on` |
| `layout` | `lines`, `paragraphs` | `txt`, `md`, `docx` | `lines` |
| `details` | `on`, `off` | `txt`, `md`, `docx` | `txt`: off. `md`: on. `docx`: the title only, when there is one. |
| `speakers` | `on`, `off` | all but `json` | `on` |

- A parameter that does not apply to the format is ignored: subtitles always carry times, and JSON is always the whole object. Its value is still checked.
- `timestamps=off` leaves out the time at the start of each line, and lines with no words. A transcript stored without segments loses only a `[MM:SS]` or `[HH:MM:SS]` at the start of a line. In `md`, a line that starts with a Markdown marker (`-`, `>`, `#`, `7.`, `[Name]:`) gets a backslash, so a reader still shows it as spoken.
- `layout=paragraphs` joins consecutive segments with one space. A new paragraph starts when the speaker changes, after a silence of 2 seconds or more, after a sentence end once the paragraph has 500 characters, and in any case once it has 1200. A paragraph carries the time of its first segment and one speaker label. Paragraphs are separated by a blank line. A transcript stored without segments keeps its lines.
- `details=on` writes the title (`Transcript` when there is none) and the metadata line above the text. In `txt` nothing is escaped.
- For a partial transcript the metadata line ends with how much is covered, for example `first 00:10:00 of 02:14:03`, or `first 00:10:00` when the full length is not known. `duration` is always the full length, and is left out when that is not known.
- Words and numbers are never changed. Only whitespace is.
- A signed-in Free account exports `txt` only (`403 plan_required` for the rest). Every option works on `txt`.

Errors: `400 invalid_request` for an unknown format or an unknown option value, `409 not_ready` while running, `409 job_failed` for a failed job, `404` as above.

### `Transcription` object

```json
{
  "metadata": { "platform": "upload", "content_type": "audio", "title": "…", "author": "…", "duration_seconds": 58 },
  "language": "en",
  "method": "asr",
  "transcript_text": "[00:00] …",
  "segments": [{ "start": 0.0, "end": 4.2, "speaker": null, "text": "…" }],
  "uncertain_spans": [{ "start": 21.3, "end": 22.0, "text": "…", "reason": "low_confidence" }],
  "on_screen_references": [{ "at": 34.5, "phrase": "…" }],
  "credits_charged": 1,
  "partial": null
}
```

`partial` is always present: `null` when the transcript covers the whole recording, otherwise the object under [Partial transcripts](#partial-transcripts). The JSON export has it without `can_continue` and `language`.

`metadata` is the worker's `source` block, renamed as the contract requires. The MCP tools keep the name `source`. `platform` is `public` or `upload`. `content_type` is `audio`, `video` or `null` when it is not known.

## Uploads

### `POST /v1/uploads`

- The body is an audio or video file: a voice note, an interview, a meeting, a podcast, a lecture, or a video.
- Raw body, up to `MAX_UPLOAD_BYTES` (2 GB). `Content-Type` must be `video/*`, `audio/*` or `application/ogg`, and on the allow-list. The table has the one to send; common variants such as `audio/x-m4a`, `audio/opus` and `audio/x-flac` are accepted too.
- `X-Filename` is required, percent-encoded if needed. Only its extension is used.

  | Kind | Extension | Content-Type |
  |---|---|---|
  | Audio | `mp3` | `audio/mpeg` |
  | Audio | `m4a` | `audio/mp4` |
  | Audio | `wav` | `audio/wav` |
  | Audio | `ogg`, `oga`, `opus` | `audio/ogg` |
  | Audio | `flac` | `audio/flac` |
  | Audio | `aac` | `audio/aac` |
  | Audio | `amr` | `audio/amr` |
  | Video | `mp4` | `video/mp4` |
  | Video | `mov` | `video/quicktime` |
  | Video | `webm` | `video/webm` |

- Same validation as the `/upload/:token` page: extension, MIME type, magic bytes and size.
- `202` `{ "status": "processing", "job_id" }`. Each upload is a new job and is never shared between users.
- Anonymous uploads use the IP quota. Account uploads use credits and the plan's length limit, and a longer file gives a partial transcript. Audio and video files cost the same: 1 credit per started 10 minutes.
- Errors: 415 `unsupported_media_type` or `unsupported_file_type`, 413 `too_large`, 400 `invalid_request` (missing name, or interrupted), 402 or 429 `quota_exceeded`, 429 `rate_limited`.

The single-use upload links from a failed job (`upload_url`, the `/upload/:token` page) still continue that job under the same `job_id`. The job's owner pays.

## Library

### `GET /v1/library?limit=&offset=`

Account only. `limit` 1 to 100 (default 50), `offset` 0 or more. Newest first. The list holds the account's own transcriptions and, while the account is in a team, every transcription made in that team.

`{ "items": [{ "id", "title", "platform", "created_at", "status" }], "limit", "offset" }`

Succeeded jobs are kept for `ACCOUNT_JOB_TTL_DAYS` (default 7). Failed jobs follow `JOB_FAILED_TTL_SECONDS`. Anonymous jobs follow `JOB_TTL_SECONDS` (24 h).

## Ownership

- **Account jobs** belong to the account that created them. Only that account can read, export or delete them. Everyone else gets 404.
- **Team jobs** are jobs created by the owner of a team, or by a member while the membership was in effect. Everyone currently in that team can list, read and export them. The creator and the team's owner can delete them. A person who leaves or is removed keeps the transcriptions they created, and those stay in the team's library. They can no longer see anyone else's. Transcriptions a person made before joining stay private to them. Transcriptions an owner made before this feature existed are not shared.
- **Anonymous jobs** are capability-by-`job_id`: anyone holding the id can read, export or delete them. `job_id` is a random UUID.
- The MCP `get_transcription` tool follows the same rule when the MCP request carries a Bearer key.

## Internal: home relay

Used only by the operator's relay (`workers/relay`). Every `/v1/relay/*` path is `404` while `RELAY_TOKEN` is unset. Every call needs `Authorization: Bearer <RELAY_TOKEN>`; a missing or wrong token is `401`.

A link job that fails with `blocked_bot_check` is handed to the relay only when the relay polled in the last 30 seconds (or is polling now), has no other job, and is under `RELAY_MAX_PER_HOUR`. The job then stays `processing` on its original credit hold, limit and, for a continued partial transcript, its earlier result. Otherwise, and on every relay failure or timeout, the caller gets the usual `blocked_bot_check` answer (or the relay's code) with `upload_url`, and nothing is charged. A continued partial transcript goes back to its earlier result instead.

- `GET /v1/relay/next`: long poll. `200 { "job_id", "url", "language", "max_seconds" }` claims that job. `max_seconds` is how far from the start the transcript may go: a longer recording is still fetched, and the relay may cut the audio a little past that point. `204` (empty) after `RELAY_POLL_SECONDS` (default 25) with nothing to do. A handed-off job not claimed within `RELAY_CLAIM_TIMEOUT_SECONDS` (default 20) fails as `blocked_bot_check`.
- `POST /v1/relay/jobs/:job_id/result`: the raw body is the audio file, checked like an upload (`X-Filename` extension, `Content-Type`, `MAX_UPLOAD_BYTES`, file bytes). Optional `X-Relay-Title` and `X-Relay-Author` (percent-encoded UTF-8, at most 300 characters kept) and `X-Relay-Duration` (seconds, the full length of the recording) fill the metadata. The billed length is the server's own measure of the audio, never past `max_seconds`. For a partial transcript the longer of the two lengths is shown as the full length. `202 { "status": "accepted" }`; the worker then runs on the file under the job's original hold, language and length limit, and the transcript keeps `platform: "public"` with the link's title and author. `404` unknown job, `409 not_waiting` for a job that is not claimed by the relay (never handed off, already finished, or timed out), `413`, `415`, `400`.
- `POST /v1/relay/jobs/:job_id/fail`: `{ "code": "<worker error code>", "reason": "[a-z0-9_]{1,32}" }`. The job fails with that code (an older relay's `too_long` is replaced by the server's own failure when credits, not the plan, set `max_seconds`), settles to 0 and offers the upload link when the code is a retrieval failure. `200 { "status": "failed" }`, `400` for a bad code or reason, `404`, `409 not_waiting`.
- A claimed job with no result or failure within `RELAY_RESULT_TIMEOUT_SECONDS` (default 600) fails as `blocked_bot_check`. The relay state is in memory: if the API restarts mid-relay, the job is left to the active-job TTL and the stale-hold release.
- `GET /v1/admin/job-outcomes` counts each relayed job once, by its final outcome. The handoff itself is not counted.

## Operator counters: GET /v1/admin/job-outcomes?days=N

Needs `Authorization: Bearer <ADMIN_STATS_TOKEN>`; `404` while that is unset. Counts per UTC day and client label (`chatgpt`, `claude`, `cursor`, `web`, `other`), for 1 to 90 days (default 14). No links, job ids, accounts or addresses.

- `outcomes` and `totals`: jobs that finished, by `succeeded` or their failure code.
- `failed_calls`: MCP calls that were answered with a failure, by `reason`, added up in memory and written every 5 seconds. A job that failed is in `outcomes` too, and asking for the same failed job again counts again, so the two lists are not added up. Reasons:
  - an error code of the tools, for example `invalid_url`, `upload_required` (a file was given instead of a link, and an upload link was returned), `quota_exceeded`, `rate_limited`, `not_found` or a job's failure code.
  - `arguments_<field>_<problem>`: refused by the input schema before the tool ran, for example `arguments_url_too_big` (a link over 2048 characters) or `arguments_url_invalid_type` (no link).
  - `unknown_tool`, `rejected` (not a valid tool call), `internal_error`.
  - `disconnected`: the host closed the connection before it had the whole answer.
  - `unsupported_protocol_version`: the host speaks an MCP version this server does not know. Every call of that host fails.
  - `http_<status>`: refused before any tool, for example `http_401` for an expired connection. A host that renews its token and repeats the call also leaves one.

  The last three count every `POST /mcp`, also connecting and listing the tools, so they can be higher than the failed tool calls a host shows. `http_401` is labelled from the user agent alone.
- Not counted: calls that a restart or crash of the API cut off, and calls that never reached it. Compare their time with the deploys.
- After a rollback to a version without `failed_calls`, rows whose `outcome` starts with `call:` are failed calls and not jobs.

## Deviations from the first draft of this contract

These were decided while implementing M3. Each is also called out in `README.md`.

1. List responses are wrapped: `{ "items": [...] }`. The library adds `limit` and `offset`. `GET /v1/plans` returns `{ "plans": [...] }`.
2. `metadata` is the worker's `source` block (see above).
3. Added status codes: 402 for accounts out of credits (429 stays for anonymous quota), 403, 405, 415, 422 and 502.
4. Added error codes: `invalid_request`, `unauthorized`, `invalid_credentials`, `forbidden`, `csrf_failed`, `email_taken`, `not_found`, `not_ready`, `job_failed`, `unsupported_media_type`, `unsupported_file_type`, `too_large`, `method_not_allowed`, `internal`. Worker-internal codes map to `internal`.
5. CSRF is a double-submit cookie (`ms_csrf` with `x-csrf-token`), not a server-issued token.
6. API keys can be created and deleted only from a web session, so a leaked key cannot mint more keys.
7. Account plans cap the longest transcript of one recording (PRD 20.2), which the first draft did not say.
8. A failed `POST /v1/transcriptions` has no `job_id` in its error body. The error shape is fixed.
9. Anonymous uploads are accepted (IP quota), as well as account uploads.
10. Anonymous jobs can be deleted by `job_id`, matching their read access.

## Known limits (M3)

- Email verification and password reset are not claimed to be configured in production. When the mailer variables are missing, those routes respond `503` `email_not_configured`.
- Rate limits, anonymous quota and upload links are per process, even with Postgres. They reset on restart.
- Jobs run in the process that accepted them. A restart loses in-flight work, which then expires, so clients must treat a job that stops moving as failed after its active window.
- A run holds 1 credit and is limited to what is left when it starts. Runs of one account that overlap can each count the same credits, so together they can transcribe more than was left. The charge never passes the balance. `credits_charged` is what was really paid, and continuing such a job later charges the rest.
- Continuing a partial transcript transcribes only what comes after its last pause between two lines, and keeps the lines before it as they were. The recording is transcribed again from the start, so that the wording of the earlier part can change slightly, when the sound has no such pause (for example music under the speech), when the length of the recording is unknown or has changed, and when the earlier transcript came from captions.
- If the process stops while a partial transcript is being continued, the job stays `processing` until the active-job window (2 h) has passed. The next request for it, or maintenance, then puts the earlier transcript back.
