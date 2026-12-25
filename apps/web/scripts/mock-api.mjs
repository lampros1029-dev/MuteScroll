#!/usr/bin/env node
/**
 * Local stand-in for the MuteScroll REST API (docs/rest-api.md), so the web app can be built and
 * tested without the real backend. Canned data only, no network calls, no secrets.
 *
 * Add ?mock=<mode> to a link to pick a behaviour (the rest of the link is ignored):
 *   slow            202, completes after 25 s (exercises polling at the 3 s cadence)
 *   medium          202, completes after 6 s
 *   fail-retrieval  502 retrieval_failed with upload_url (charges nothing)
 *   async-fail      202, then the job reports failed with retrieval_failed
 *   no-speech       202, then the job reports failed with no_speech
 *   quota           429 quota_exceeded
 *   too-long        413 too_long with limit_seconds
 *   blocked         502 blocked_bot_check with upload_url
 *   login           502 private_or_login_required with upload_url
 *   timeout         500 internal (the transcription ran out of time)
 *   rate            429 rate_limited
 *   partial-length    the first 10:00 of 2:14:03, stopped by the plan's length; nothing to continue
 *   partial-credits   the first 20:00, stopped by the credits; nothing to continue
 *   partial-unknown   the first 10:00 of a recording whose length is not known
 *   partial-continue  the first 20:00, and the account has credits again: sending the link again runs the
 *                     same job for 6 s and returns all of it
 *   partial-stuck     like partial-continue, but the second run adds nothing (as when it fails)
 * The partial modes have two speakers, pauses and a long Greek title. Without ?mock the link completes at once.
 * Uploads take 4 s; a filename containing "fail" fails, one containing "long" is partial.
 *
 * Exports take the same options as the API (timestamps, layout, details, speakers). DOCX answers 403
 * plan_required, to show how a refused export looks.
 *
 * The account page and /team/join need a signed-in account. Set MOCK_ACCOUNT, or a `mock_account`
 * cookie in the browser (the cookie wins), to one of:
 *   owner      Team plan with one member and one pending invite
 *   over       Team plan with more members than seats
 *   member     Free account that is a member of a team (credits are the team's pool)
 *   inactive   member of a team that has no seat for them
 *   free       Free account in no team
 *   signedout  401 on /v1/me
 * Unset, the account routes answer 404 as before. Team changes are kept in memory per account kind.
 *
 * Promo codes for that signed-in account (POST /v1/promo, any letter case), all invented:
 *   Plum/Kite+77 free unlimited use, kept in memory for the account kind
 *   MOCKSAVE     a discount for Pro yearly: applied to /checkout?_ptxn=txn_mock_pro_year, refused with
 *                promo_not_applicable on any other _ptxn, and a new checkout when there is none
 *   MOCKFULL     409 promo_used_up
 *   MOCKBUSY     429 rate_limited
 * POST /v1/checkout answers with a /checkout link, except the Founding Pass, which is sold out here.
 * The payment form itself comes from Paddle and needs NEXT_PUBLIC_PADDLE_CLIENT_TOKEN.
 *
 * POST /v1/team/accept: a token containing "expired", "wrong", "unverified" or "full" fails that way.
 */

import { randomUUID } from "node:crypto";
import { createServer } from "node:http";

const PORT = Number(process.env.PORT ?? 8080);
const MAX_UPLOAD_BYTES = 50 * 1024 * 1024;
const MAX_JSON_BYTES = 64 * 1024;
const ACCEPTED_EXTENSIONS = new Set(["mp3", "m4a", "wav", "ogg", "oga", "opus", "flac", "aac", "amr", "mp4", "mov", "webm"]);
const UNSUPPORTED_FILE = "This file type isn't supported. Audio: MP3, M4A, WAV, OGG, OPUS, FLAC, AAC, AMR. Video: MP4, MOV, WebM.";
const PLANS_URL = "https://mutescroll.xyz/plans";

const RETRIEVAL_FAILED = "Reason: MuteScroll could not fetch a video from this link. The hosting site returned no readable video or audio: the link may not open a single video, the site may not be one MuteScroll can read, or the fetch failed. Nothing was charged. Check that the link opens the video itself, or use the one-time upload path.";

const jobs = new Map();
/** Partial jobs that can be continued, by link. */
const continuable = new Map();

const ACCOUNT_KINDS = new Set(["owner", "over", "member", "inactive", "free", "signedout"]);
const DAY_MS = 86_400_000;
const PRO_YEAR_CHECKOUT = "/checkout?_ptxn=txn_mock_pro_year";
/** Account kinds that redeemed the free-use code since the server started. */
const unlimitedKinds = new Set();

function daysFromNow(days) {
  return new Date(Date.now() + days * DAY_MS).toISOString();
}

/** Mutable canned teams, one per account kind, so invite, revoke, remove and leave can be clicked through. */
const teams = {
  owner: {
    owned: {
      seats: { total: 3, used: 2 },
      members: [{ id: "tm_mock1", email: "dana@example.test", joined_at: daysFromNow(-12), status: "active" }],
      invites: [{ id: "tinv_mock1", email: "sam@example.test", expires_at: daysFromNow(5) }],
    },
    member_of: null,
  },
  over: {
    owned: {
      seats: { total: 3, used: 4 },
      members: [
        { id: "tm_mock1", email: "dana@example.test", joined_at: daysFromNow(-40), status: "active" },
        { id: "tm_mock2", email: "lee@example.test", joined_at: daysFromNow(-20), status: "active" },
        { id: "tm_mock3", email: "a-rather-long-address-for-wrapping@subdomain.example.test", joined_at: daysFromNow(-3), status: "over_limit" },
      ],
      invites: [],
    },
    member_of: null,
  },
  member: { owned: null, member_of: { owner_email: "owner@example.test", joined_at: daysFromNow(-12), active: true } },
  inactive: { owned: null, member_of: { owner_email: "owner@example.test", joined_at: daysFromNow(-12), active: false } },
  free: null,
};

function accountKind(req) {
  const cookie = /(?:^|;\s*)mock_account=([a-z]+)/.exec(req.headers.cookie ?? "");
  const kind = cookie?.[1] ?? (process.env.MOCK_ACCOUNT ?? "").toLowerCase();
  return ACCOUNT_KINDS.has(kind) ? kind : null;
}

function teamView(kind) {
  const team = teams[kind] ?? null;
  if (team === null) return null;
  return { role: team.owned !== null ? "owner" : "member", owned: team.owned, member_of: team.member_of };
}

function meFor(kind) {
  const owns = kind === "owner" || kind === "over";
  const pooled = owns || kind === "member";
  return {
    email: owns ? "owner@example.test" : "reader@example.test",
    email_verified: true,
    plan: owns ? "team" : "free",
    billing_interval: owns ? "month" : null,
    credits: pooled
      ? { remaining: 5788, allowance: 6000, used: 212, bonus: 0, resets_at: resetsAt() }
      : { remaining: 17, allowance: 20, used: 3, bonus: 0, resets_at: resetsAt() },
    seats: { included: owns ? 3 : 1, extra: 0 },
    unlimited: unlimitedKinds.has(kind),
    team: teamView(kind),
    created_at: daysFromNow(-90),
  };
}

function redeemPromo(res, kind, body) {
  const code = typeof body.code === "string" ? body.code.trim().toLowerCase() : "";
  switch (code) {
    case "plum/kite+77":
      unlimitedKinds.add(kind);
      return sendJson(res, 200, { kind: "unlimited" });
    case "mocksave":
      if (body.transaction_id === undefined) return sendJson(res, 200, { kind: "checkout", url: PRO_YEAR_CHECKOUT });
      if (body.transaction_id === "txn_mock_pro_year") return sendJson(res, 200, { kind: "discount_applied" });
      return sendError(res, 409, "promo_not_applicable", "This code is for Pro, billed yearly.");
    case "mockfull":
      return sendError(res, 409, "promo_used_up", "This code has reached its limit.");
    case "mockbusy":
      return sendError(res, 429, "rate_limited", "Too many requests in a short time. Try again in 30 seconds.");
    default:
      return sendError(res, 404, "promo_not_found", "That code isn't valid.");
  }
}

function recount(owned) {
  owned.seats.used = 1 + owned.members.length;
  owned.members.forEach((member, index) => {
    member.status = index < owned.seats.total - 1 ? "active" : "over_limit";
  });
}

/** The account, key, grant and team routes. Returns false when the path is not one of them. */
async function handleAccount(req, res, path, method) {
  const kind = accountKind(req);
  if (kind === null) return false;
  const signedOut = kind === "signedout";
  const needsAccount = () => sendError(res, 401, "unauthorized", "Sign in to see this account.");

  if (path === "/v1/me" && method === "GET") {
    if (signedOut) needsAccount();
    else sendJson(res, 200, meFor(kind));
    return true;
  }
  if (path === "/v1/api-keys" && method === "GET") {
    if (signedOut) needsAccount();
    else sendJson(res, 200, { items: [] });
    return true;
  }
  if (path === "/v1/oauth/grants" && method === "GET") {
    if (signedOut) needsAccount();
    else sendJson(res, 200, { grants: [] });
    return true;
  }
  if (path === "/v1/checkout" && method === "POST") {
    const body = JSON.parse((await readBody(req, MAX_JSON_BYTES)).toString("utf8") || "{}");
    if (signedOut) needsAccount();
    else if (body.plan === "founding") sendError(res, 409, "promo_used_up", "All 100 Founding Passes are taken. Pro billed yearly is still available.");
    else if (body.plan === "pro" && body.interval === "year") sendJson(res, 200, { url: PRO_YEAR_CHECKOUT });
    else sendJson(res, 200, { url: "/checkout?_ptxn=txn_mock_other" });
    return true;
  }
  if (path === "/v1/promo" && method === "POST") {
    const body = JSON.parse((await readBody(req, MAX_JSON_BYTES)).toString("utf8") || "{}");
    if (signedOut) needsAccount();
    else redeemPromo(res, kind, body);
    return true;
  }
  if (!path.startsWith("/v1/team")) return false;
  if (signedOut) {
    needsAccount();
    return true;
  }
  const team = teams[kind] ?? null;
  if (path === "/v1/team" && method === "GET") {
    sendJson(res, 200, { team: teamView(kind) });
    return true;
  }
  if (path === "/v1/team/invites" && method === "POST") {
    if (team === null || team.owned === null) {
      sendError(res, 403, "plan_required", "Team members are available on the Team plan.");
      return true;
    }
    const body = JSON.parse((await readBody(req, MAX_JSON_BYTES)).toString("utf8") || "{}");
    const email = typeof body.email === "string" ? body.email.trim().toLowerCase() : "";
    if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email)) {
      sendError(res, 400, "invalid_request", "Enter a valid email address.");
    } else if (email.startsWith("nomail")) {
      sendError(res, 503, "email_not_configured", "Email is not configured.");
    } else if (team.owned.members.some((member) => member.email === email)) {
      sendError(res, 409, "already_in_team", "This person is already in your team.");
    } else if (team.owned.members.length + team.owned.invites.filter((invite) => invite.email !== email).length >= team.owned.seats.total - 1) {
      sendError(res, 409, "seats_full", "Every seat is in use or has a pending invite. Remove a member or revoke an invite first.");
    } else {
      team.owned.invites = team.owned.invites.filter((invite) => invite.email !== email);
      const invite = { id: `tinv_${randomUUID()}`, email, expires_at: daysFromNow(7) };
      team.owned.invites.push(invite);
      sendJson(res, 201, { invite });
    }
    return true;
  }
  const inviteMatch = /^\/v1\/team\/invites\/([^/]+)$/.exec(path);
  if (inviteMatch && method === "DELETE") {
    const before = team?.owned?.invites.length ?? 0;
    if (team?.owned) team.owned.invites = team.owned.invites.filter((invite) => invite.id !== inviteMatch[1]);
    if ((team?.owned?.invites.length ?? 0) === before) sendError(res, 404, "not_found", "No pending invite with that id exists for this team.");
    else res.writeHead(204).end();
    return true;
  }
  const memberMatch = /^\/v1\/team\/members\/([^/]+)$/.exec(path);
  if (memberMatch && method === "DELETE") {
    const before = team?.owned?.members.length ?? 0;
    if (team?.owned) {
      team.owned.members = team.owned.members.filter((member) => member.id !== memberMatch[1]);
      recount(team.owned);
    }
    if ((team?.owned?.members.length ?? 0) === before) sendError(res, 404, "not_found", "No member with that id exists in this team.");
    else res.writeHead(204).end();
    return true;
  }
  if (path === "/v1/team/leave" && method === "POST") {
    if (team === null || team.member_of === null) {
      sendError(res, 404, "not_found", "This account is not a member of a team.");
    } else {
      teams[kind] = null;
      res.writeHead(204).end();
    }
    return true;
  }
  if (path === "/v1/team/accept" && method === "POST") {
    const body = JSON.parse((await readBody(req, MAX_JSON_BYTES)).toString("utf8") || "{}");
    const token = typeof body.token === "string" ? body.token : "";
    if (token === "" || token.includes("expired")) {
      sendError(res, 400, "invalid_request", "This invite link is not valid or has expired.");
    } else if (token.includes("wrong")) {
      sendError(res, 403, "forbidden", "This invite was sent to a different email address. Sign in with that address to accept it.");
    } else if (token.includes("unverified")) {
      sendError(res, 403, "email_not_verified", "Confirm your email address first, then open the invite link again.");
    } else if (token.includes("full")) {
      sendError(res, 409, "seats_full", "This team has no free seat. Ask the team owner to make room.");
    } else if (team !== null) {
      sendError(res, 409, "already_in_team", "You are already in a team. Leave it before joining another.");
    } else {
      teams[kind] = { owned: null, member_of: { owner_email: "owner@example.test", joined_at: daysFromNow(0), active: true } };
      sendJson(res, 200, { team: teamView(kind) });
    }
    return true;
  }
  return false;
}

function log(method, path, status, started) {
  const ms = Date.now() - started;
  console.log(`[mock-api] ${method} ${path} ${status} ${ms}ms`);
}

function sendJson(res, status, body) {
  const payload = JSON.stringify(body);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
    "Cache-Control": "no-store",
  });
  res.end(payload);
}

function sendError(res, status, code, message, extra = {}) {
  sendJson(res, status, { error: { code, message, ...extra } });
}

function sendFile(res, body, contentType, filename) {
  const payload = Buffer.from(body, "utf8");
  res.writeHead(200, {
    "Content-Type": contentType,
    "Content-Length": payload.length,
    "Content-Disposition": `attachment; filename="${filename}"`,
    "Cache-Control": "no-store",
  });
  res.end(payload);
}

function readBody(req, limit) {
  return new Promise((resolve, reject) => {
    let size = 0;
    const chunks = [];
    req.on("data", (chunk) => {
      size += chunk.length;
      if (size > limit) {
        reject(Object.assign(new Error("too large"), { code: "TOO_LARGE" }));
        req.resume();
        return;
      }
      chunks.push(chunk);
    });
    req.on("end", () => resolve(Buffer.concat(chunks)));
    req.on("error", reject);
  });
}

/** Drains a raw upload without keeping it, so a 50 MB limit costs no memory. */
function drainUpload(req) {
  return new Promise((resolve, reject) => {
    let size = 0;
    req.on("data", (chunk) => {
      size += chunk.length;
    });
    req.on("end", () => resolve(size));
    req.on("error", reject);
  });
}

function pad(value) {
  return value.toString().padStart(2, "0");
}

function clock(seconds, total) {
  const whole = Math.floor(seconds);
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  return total >= 3600 ? `${pad(h)}:${pad(m)}:${pad(s)}` : `${pad(h * 60 + m)}:${pad(s)}`;
}

function stamp(seconds, total) {
  return `[${clock(seconds, total)}]`;
}

function readableDuration(seconds) {
  const whole = Math.floor(seconds);
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

function srtTime(seconds, separator) {
  const ms = Math.round(seconds * 1000);
  const h = Math.floor(ms / 3600000);
  const m = Math.floor((ms % 3600000) / 60000);
  const s = Math.floor((ms % 60000) / 1000);
  const rest = ms % 1000;
  return `${pad(h)}:${pad(m)}:${pad(s)}${separator}${rest.toString().padStart(3, "0")}`;
}

const PUBLIC_FIXTURE = {
  metadata: {
    platform: "public",
    content_type: "video",
    title: "How to read a transcript in 60 seconds (mock)",
    author: "Mock Channel",
    duration_seconds: 58,
  },
    method: "captions",
    segments: [
      { start: 0, end: 6.1, speaker: null, text: "Welcome back. In this clip I'll show you how to read a transcript quickly." },
      { start: 6.1, end: 13.8, speaker: null, text: "Start with the timestamps. They tell you where each claim was made." },
      { start: 13.8, end: 22.4, speaker: null, text: "Next, check the numbers. If the video says ten dollars, the transcript keeps ten dollars." },
      { start: 22.4, end: 36.0, speaker: null, text: "Flagged words deserve a second look. Play that moment and listen again." },
      { start: 36.0, end: 58, speaker: null, text: "That's it. Copy the text, export it, or ask your assistant for a summary." },
    ],
    uncertain: [],
  refs: [],
};

const LONG_SECONDS = 8043;
const LONG_LINES = [
  "Καλησπέρα σε όλους και καλώς ήρθατε.",
  "Σήμερα μιλάμε για το πρώτο βήμα, που κοστίζει 10 ευρώ.",
  "Πόσο χρόνο χρειάζεται;",
  "Περίπου 45 λεπτά την ημέρα.",
  "Και μετά, λέει, «το αφήνεις»",
  "και συνεχίζεις την επόμενη εβδομάδα.",
];

/** The first `seconds` of the long talk: 8-second lines, two speakers in turns, a pause now and then. */
function longTalk(seconds, { limitedBy = null, total = LONG_SECONDS, canContinue = false, upload = false } = {}) {
  const segments = [];
  for (let index = 0; index * 8 < seconds; index += 1) {
    const start = index * 8;
    const end = start + (index % 9 === 8 ? 5 : 7.6);
    segments.push({ start, end, speaker: Math.floor(index / 24) % 2 === 0 ? "Speaker 1" : "Speaker 2", text: LONG_LINES[index % LONG_LINES.length] });
  }
  const transcription = buildTranscription({
    metadata: {
      platform: upload ? "upload" : "public",
      content_type: "video",
      title: "Συνέντευξη για την επιχειρηματικότητα, τη διαχείριση χρημάτων και όλα όσα πρέπει να ξέρεις πριν ξεκινήσεις (mock)",
      author: upload ? null : "Mock Channel",
      duration_seconds: total,
    },
    method: "asr",
    segments,
    uncertain: [{ start: 9, end: 11, text: "10 ευρώ", reason: "low_confidence" }],
    refs: [],
  });
  return {
    ...transcription,
    language: "el",
    credits_charged: Math.ceil(seconds / 600),
    partial: limitedBy === null ? null : { transcribed_seconds: seconds, total_seconds: total, limited_by: limitedBy, can_continue: canContinue, language: "auto" },
  };
}

function buildTranscription({ metadata, method, segments, uncertain, refs }) {
  const duration = metadata.duration_seconds ?? (segments.at(-1)?.end ?? 0);
  const numbers = new Map();
  const labelled = segments.map((segment) => {
    if (segment.speaker !== null && !numbers.has(segment.speaker)) numbers.set(segment.speaker, numbers.size + 1);
    return segment;
  });
  const transcript_text = labelled
    .map((segment) => {
      const prefix = segment.speaker === null ? "" : `Speaker ${numbers.get(segment.speaker)}: `;
      return `${stamp(segment.start, duration)} ${prefix}${segment.text}`;
    })
    .join("\n");
  return {
    metadata,
    language: "en",
    method,
    transcript_text,
    segments,
    uncertain_spans: uncertain,
    on_screen_references: refs,
    credits_charged: Math.max(1, Math.ceil(duration / 600)),
    partial: null,
  };
}

function uploadFixture(fileName) {
  const base = fileName.replace(/\.[^.]+$/, "").trim() || "Uploaded file";
  return buildTranscription({
    metadata: {
      platform: "upload",
      content_type: "file",
      title: base,
      author: null,
      duration_seconds: 42,
    },
    method: "asr",
    segments: [
      { start: 0, end: 9.5, speaker: null, text: `This is the mock transcript for ${base}.` },
      { start: 9.5, end: 21.0, speaker: null, text: "Uploads run through the same pipeline and produce the same output." },
      { start: 21.0, end: 33.0, speaker: null, text: "The price was $10, and the date was 2026-10-12." },
      { start: 33.0, end: 42, speaker: null, text: "End of the mock upload." },
    ],
    uncertain: [{ start: 9.5, end: 11.0, text: "same output", reason: "low_confidence" }],
    refs: [],
  });
}

function isPublicLink(url) {
  if (url.username || url.password) return false;
  if (url.port && url.port !== "80" && url.port !== "443") return false;
  const host = url.hostname.toLowerCase().replace(/\.$/, "");
  if (!host.includes(".")) return false;
  if (host === "localhost" || host.endsWith(".localhost") || host.endsWith(".local") || host.endsWith(".internal")) return false;
  if (host.startsWith("[") || /^\d+(\.\d+){0,3}$/.test(host)) return false;
  return true;
}

function resetsAt() {
  const next = new Date();
  next.setUTCHours(24, 0, 0, 0);
  return next.toUTCString();
}

function newJob(outcome, readyInMs) {
  const id = `job_${randomUUID()}`;
  jobs.set(id, { id, readyAt: Date.now() + readyInMs, outcome });
  return id;
}

function completedOutcome(transcription) {
  return { type: "completed", transcription };
}

function failedOutcome(code, message, uploadUrl) {
  return { type: "failed", error: uploadUrl ? { code, message, upload_url: uploadUrl } : { code, message } };
}

function uploadLink() {
  return `http://localhost:${PORT}/upload/${randomUUID().replace(/-/g, "").slice(0, 24)}`;
}

async function handleTranscriptions(req, res) {
  let body;
  try {
    body = JSON.parse((await readBody(req, MAX_JSON_BYTES)).toString("utf8"));
  } catch (error) {
    if (error && error.code === "TOO_LARGE") return sendError(res, 413, "file_too_large", "Request is too large.");
    return sendError(res, 400, "invalid_url", "The request body must be JSON with a url field.");
  }

  const language = body?.language ?? "auto";
  if (typeof language !== "string" || !(language === "auto" || /^[a-z]{2}$/.test(language))) {
    return sendError(res, 400, "invalid_language", "Language must be 'auto' or a two-letter ISO 639-1 code such as 'en' or 'el'.");
  }

  let url;
  try {
    url = new URL(String(body?.url ?? ""));
  } catch {
    return sendError(res, 400, "invalid_url", "That doesn't look like a valid video link. Paste the full https:// link, or upload the file.");
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    return sendError(res, 400, "unsafe_url", "Only public http(s) video links are accepted.");
  }

  const mode = (url.searchParams.get("mock") ?? "").toLowerCase();
  if (mode === "quota") {
    return sendError(res, 429, "quota_exceeded", `You've used this period's transcriptions. They reset on ${resetsAt()}. Plan details: ${PLANS_URL}`);
  }
  if (mode === "rate") {
    return sendError(res, 429, "rate_limited", "Too many requests in a short time. Try again in 30 seconds.");
  }
  if (mode === "too-long") {
    return sendError(res, 413, "too_long", `Reason: this video is longer than the 1-hour limit for one transcription on this account. Nothing was charged. Plan details: ${PLANS_URL}. You can also upload a shorter file.`, { upload_url: uploadLink(), limit_seconds: 3600 });
  }
  if (mode === "blocked") {
    return sendError(res, 502, "blocked_bot_check", "Reason: the site that hosts this video stopped MuteScroll's server with an automated-access check, so the link could not be read. This is a block on this link, not a problem with the account or its credits, and nothing was charged. MuteScroll does not sign in or bypass that check. Use the one-time upload path: upload the video or audio file and it is transcribed the same way.", { upload_url: uploadLink() });
  }
  if (mode === "login") {
    return sendError(res, 502, "private_or_login_required", "Reason: the site that hosts this video asked for a sign-in or special access before serving it. That happens with private, members-only, and age-restricted videos, and with some videos that play in a browser but are closed to automated readers. MuteScroll does not sign in or bypass access controls. Nothing was charged. Use the one-time upload path.", { upload_url: uploadLink() });
  }
  if (mode === "timeout") {
    return sendError(res, 500, "internal", "Reason: the transcription ran out of time before it finished, which can happen with long or slow-to-fetch videos. You weren't charged for this. Try again in a few minutes, or upload a shorter file.");
  }
  if (mode === "fail-retrieval") {
    return sendError(res, 502, "retrieval_failed", RETRIEVAL_FAILED, { upload_url: uploadLink() });
  }

  if (!isPublicLink(url)) {
    return sendError(res, 400, "unsafe_url", "Only public http(s) video links are accepted.");
  }
  const transcription = buildTranscription({ ...PUBLIC_FIXTURE, metadata: { ...PUBLIC_FIXTURE.metadata } });

  if (mode.startsWith("partial-")) return handlePartial(res, mode, url);

  if (mode === "async-fail") {
    const jobId = newJob(failedOutcome("retrieval_failed", RETRIEVAL_FAILED, uploadLink()), 3000);
    return sendJson(res, 202, { status: "processing", job_id: jobId });
  }
  if (mode === "no-speech") {
    const jobId = newJob(failedOutcome("no_speech", "Reason: the video was fetched, but no meaningful speech was found in it (music or sound only). Nothing was charged."), 3000);
    return sendJson(res, 202, { status: "processing", job_id: jobId });
  }
  if (mode === "slow") {
    const jobId = newJob(completedOutcome(transcription), 25000);
    return sendJson(res, 202, { status: "processing", job_id: jobId });
  }
  if (mode === "medium") {
    const jobId = newJob(completedOutcome(transcription), 6000);
    return sendJson(res, 202, { status: "processing", job_id: jobId });
  }

  const jobId = newJob(completedOutcome(transcription), 0);
  return sendJson(res, 200, { status: "completed", job_id: jobId, transcription });
}

function handlePartial(res, mode, url) {
  const done = (transcription) => {
    const jobId = newJob(completedOutcome({ ...transcription, metadata: { ...transcription.metadata, source_url: url.href } }), 0);
    sendJson(res, 200, { status: "completed", job_id: jobId, transcription: jobs.get(jobId).outcome.transcription });
    return jobId;
  };
  switch (mode) {
    case "partial-length":
      return done(longTalk(600, { limitedBy: "length" }));
    case "partial-credits":
      return done(longTalk(1200, { limitedBy: "credits" }));
    case "partial-unknown":
      return done(longTalk(600, { limitedBy: "length", total: null }));
    case "partial-continue":
    case "partial-stuck": {
      const job = jobs.get(continuable.get(url.href));
      if (job === undefined) {
        continuable.set(url.href, done(longTalk(1200, { limitedBy: "credits", canContinue: true })));
        return undefined;
      }
      if (Date.now() >= job.readyAt && job.outcome.transcription.partial === null) {
        return sendJson(res, 200, { status: "completed", job_id: job.id, transcription: job.outcome.transcription });
      }
      if (Date.now() >= job.readyAt) {
        job.readyAt = Date.now() + 6000;
        if (mode === "partial-continue") {
          const whole = longTalk(LONG_SECONDS);
          job.outcome = completedOutcome({ ...whole, metadata: { ...whole.metadata, source_url: url.href } });
        }
      }
      return sendJson(res, 202, { status: "processing", job_id: job.id });
    }
    default:
      return sendError(res, 400, "invalid_url", "The mock API has no such partial mode.");
  }
}

function jobStatus(res, jobId) {
  const job = jobs.get(jobId);
  if (job === undefined) {
    return sendError(res, 404, "not_found", "No transcription was found for that job. It may have expired.");
  }
  if (Date.now() < job.readyAt) {
    return sendJson(res, 202, { status: "processing", job_id: job.id });
  }
  if (job.outcome.type === "failed") {
    return sendJson(res, 200, { status: "failed", job_id: job.id, error: job.outcome.error });
  }
  return sendJson(res, 200, { status: "completed", job_id: job.id, transcription: job.outcome.transcription });
}

/** The export options of the API, or null after answering 400 for an unknown value. */
function exportOptions(res, query) {
  const allowed = { timestamps: ["on", "off"], layout: ["lines", "paragraphs"], details: ["on", "off"], speakers: ["on", "off"] };
  for (const [name, values] of Object.entries(allowed)) {
    const value = query.get(name);
    if (value !== null && !values.includes(value)) {
      sendError(res, 400, "invalid_request", `${name} must be one of ${values.join(", ")}.`);
      return null;
    }
  }
  return {
    timestamps: query.get("timestamps") !== "off",
    layout: query.get("layout") ?? "lines",
    details: query.get("details"),
    speakers: query.get("speakers") !== "off",
  };
}

/** The API's paragraph rule, in short (apps/api-mcp/src/export/paragraphs.ts). */
function joinParagraphs(segments) {
  const paragraphs = [];
  let previousEnd = 0;
  for (const segment of segments) {
    const last = paragraphs.at(-1);
    const isNew =
      last === undefined ||
      last.speaker !== segment.speaker ||
      Math.round((segment.start - previousEnd) * 1000) >= 2000 ||
      last.text.length >= 1200 ||
      (last.text.length >= 500 && /[.!?…;\u037e\u00b7\u0387]["'”’»)\]]*$/.test(last.text));
    if (isNew) paragraphs.push({ start: segment.start, speaker: segment.speaker, text: segment.text });
    else last.text += ` ${segment.text}`;
    previousEnd = segment.end;
  }
  return paragraphs;
}

function exportLines(t, options, duration) {
  const blocks = options.layout === "paragraphs" ? joinParagraphs(t.segments) : t.segments;
  return blocks.map((block) => {
    const time = options.timestamps ? `${stamp(block.start, duration)} ` : "";
    return `${time}${options.speakers && block.speaker !== null ? `${block.speaker}: ` : ""}${block.text}`;
  });
}

function exportFacts(t) {
  const { duration_seconds: duration, platform } = t.metadata;
  const facts = [platform === "upload" ? "uploaded file" : "public video", `language ${t.language}`, `method ${t.method}`];
  if (duration !== null) facts.push(`duration ${readableDuration(duration)}`);
  if (t.partial !== null) {
    const { transcribed_seconds: covered, total_seconds: total } = t.partial;
    facts.push(`first ${readableDuration(covered)}${total === null ? "" : ` of ${readableDuration(total)}`}`);
  }
  return facts.join(" · ");
}

/** JSON exports carry `partial` without `can_continue` and `language`, and no source link. */
function exportObject(t) {
  const { source_url: _link, ...metadata } = t.metadata;
  if (t.partial === null) return { ...t, metadata };
  const { can_continue: _flag, language: _asked, ...partial } = t.partial;
  return { ...t, metadata, partial };
}

function exportJob(res, jobId, format, query) {
  const job = jobs.get(jobId);
  if (job === undefined) return sendError(res, 404, "not_found", "No transcription was found for that job.");
  if (Date.now() < job.readyAt || job.outcome.type !== "completed") {
    return sendError(res, 409, "conflict", "This job has no finished transcript yet.");
  }
  const t = job.outcome.transcription;
  const base = (t.metadata.title || "transcript").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "transcript";
  const duration = t.metadata.duration_seconds ?? t.segments.at(-1)?.end ?? 0;
  const options = exportOptions(res, query);
  if (options === null) return undefined;
  const cueText = (segment) => (options.speakers && segment.speaker !== null ? `${segment.speaker}: ${segment.text}` : segment.text);

  switch (format) {
    case "txt": {
      const head = options.details === "on" ? `${t.metadata.title}\n${exportFacts(t)}\n\n` : "";
      const lines = exportLines(t, options, duration).join(options.layout === "paragraphs" ? "\n\n" : "\n");
      return sendFile(res, `${head}${lines}\n`, "text/plain; charset=utf-8", `${base}.txt`);
    }
    case "md": {
      const head = options.details === "off" ? "" : `# ${t.metadata.title}\n\n${exportFacts(t)}\n\n`;
      return sendFile(res, `${head}${exportLines(t, options, duration).join("\n\n")}\n`, "text/markdown; charset=utf-8", `${base}.md`);
    }
    case "srt": {
      const cues = t.segments.map(
        (segment, index) => `${index + 1}\n${srtTime(segment.start, ",")} --> ${srtTime(segment.end, ",")}\n${cueText(segment)}\n`,
      );
      return sendFile(res, `${cues.join("\n")}`, "application/x-subrip; charset=utf-8", `${base}.srt`);
    }
    case "vtt": {
      const cues = t.segments.map(
        (segment) => `${srtTime(segment.start, ".")} --> ${srtTime(segment.end, ".")}\n${cueText(segment)}\n`,
      );
      return sendFile(res, `WEBVTT\n\n${cues.join("\n")}`, "text/vtt; charset=utf-8", `${base}.vtt`);
    }
    case "json":
      return sendFile(res, JSON.stringify(exportObject(t), null, 2), "application/json; charset=utf-8", `${base}.json`);
    case "docx":
      return sendError(res, 403, "plan_required", "The Free plan can export plain text only.");
    default:
      return sendError(res, 400, "bad_request", "Format must be one of txt, md, srt, vtt or json.");
  }
}

async function handleUpload(req, res) {
  const contentType = String(req.headers["content-type"] ?? "");
  if (!/^(video|audio)\//.test(contentType)) {
    await drainUpload(req);
    return sendError(res, 415, "unsupported_file", UNSUPPORTED_FILE);
  }
  const rawName = String(req.headers["x-filename"] ?? "");
  if (rawName === "") {
    await drainUpload(req);
    return sendError(res, 400, "bad_request", "The X-Filename header is required.");
  }
  let fileName = rawName;
  try {
    fileName = decodeURIComponent(rawName);
  } catch {
    fileName = rawName;
  }
  const extension = fileName.includes(".") ? fileName.split(".").pop().toLowerCase() : "";
  if (!ACCEPTED_EXTENSIONS.has(extension)) {
    await drainUpload(req);
    return sendError(res, 415, "unsupported_file", UNSUPPORTED_FILE);
  }

  const size = await drainUpload(req);
  if (size > MAX_UPLOAD_BYTES) {
    return sendError(res, 413, "file_too_large", `This file is larger than the ${Math.round(MAX_UPLOAD_BYTES / (1024 * 1024))} MB upload limit.`);
  }

  if (fileName.toLowerCase().includes("fail")) {
    const jobId = newJob(failedOutcome("asr_error", "Reason: the video was fetched, but the speech-recognition step failed. This is a temporary fault on MuteScroll's side, not a problem with the link. You weren't charged for this. Try again in a few minutes."), 4000);
    return sendJson(res, 202, { status: "processing", job_id: jobId });
  }
  const isLong = fileName.toLowerCase().includes("long");
  const jobId = newJob(completedOutcome(isLong ? longTalk(600, { limitedBy: "length", upload: true }) : uploadFixture(fileName)), 4000);
  return sendJson(res, 202, { status: "processing", job_id: jobId });
}

const server = createServer(async (req, res) => {
  const started = Date.now();
  const url = new URL(req.url ?? "/", `http://localhost:${PORT}`);
  const path = url.pathname;
  const method = req.method ?? "GET";
  const send = (status, handler) => {
    handler();
    log(method, path + url.search, status, started);
  };

  try {
    if (path === "/v1/auth/google" && method === "GET") {
      const mode = url.searchParams.get("mode") === "signup" ? "signup" : "login";
      res.writeHead(302, { location: `/${mode}?error=google_not_configured`, "cache-control": "no-store" });
      res.end();
      return log(method, path, 302, started);
    }
    if (path === "/v1/auth/google/callback" && method === "GET") {
      res.writeHead(302, { location: "/login?error=google_not_configured", "cache-control": "no-store" });
      res.end();
      return log(method, path, 302, started);
    }
    if (path === "/v1/auth/chatgpt" && method === "GET") {
      const mode = url.searchParams.get("mode") === "signup" ? "signup" : "login";
      const clientId = url.searchParams.get("client_id") ?? "";
      const redirectUri = url.searchParams.get("redirect_uri") ?? "";
      const codeChallenge = url.searchParams.get("code_challenge") ?? "";
      const state = url.searchParams.get("state") ?? "";
      if (clientId === "" || redirectUri === "" || codeChallenge === "" || state === "") {
        res.writeHead(302, { location: `/${mode}?error=chatgpt_start`, "cache-control": "no-store" });
        res.end();
        return log(method, path, 302, started);
      }
      const next = new URLSearchParams({
        client_id: clientId,
        redirect_uri: redirectUri,
        code_challenge: codeChallenge,
        code_challenge_method: url.searchParams.get("code_challenge_method") || "S256",
        state,
        scope: url.searchParams.get("scope") || "transcribe",
      });
      const resource = url.searchParams.get("resource");
      if (resource) next.set("resource", resource);
      res.writeHead(302, { location: `/${mode}?${next.toString()}`, "cache-control": "no-store" });
      res.end();
      return log(method, path, 302, started);
    }
    if (path === "/v1/auth/chatgpt" && method === "POST") {
      sendError(res, 401, "unauthorized", "Sign in with email or Google, then continue with ChatGPT.");
      return log(method, path, 401, started);
    }
    if (path === "/healthz" && method === "GET") {
      return send(200, () => sendJson(res, 200, { status: "ok", mock: true }));
    }
    if (path === "/v1/plans" && method === "GET") {
      return send(200, () =>
        sendJson(res, 200, {
          plans: [
            { id: "free", name: "Free", monthly_usd: 0, annual_usd: null },
            { id: "creator", name: "Creator", monthly_usd: 7.99, annual_usd: 59 },
            { id: "pro", name: "Pro", monthly_usd: 16.99, annual_usd: 119 },
            { id: "team", name: "Team / API", monthly_usd: 49, annual_usd: 468 },
          ],
        }),
      );
    }
    if (await handleAccount(req, res, path, method)) {
      return log(method, path, res.statusCode, started);
    }
    if (path === "/v1/transcriptions" && method === "POST") {
      await handleTranscriptions(req, res);
      return log(method, path, res.statusCode, started);
    }
    if (path === "/v1/uploads" && method === "POST") {
      await handleUpload(req, res);
      return log(method, path, res.statusCode, started);
    }
    const exportMatch = /^\/v1\/transcriptions\/([^/]+)\/export$/.exec(path);
    if (exportMatch && method === "GET") {
      exportJob(res, exportMatch[1], url.searchParams.get("format") ?? "", url.searchParams);
      return log(method, path + url.search, res.statusCode, started);
    }
    const jobMatch = /^\/v1\/transcriptions\/([^/]+)$/.exec(path);
    if (jobMatch && method === "GET") {
      jobStatus(res, jobMatch[1]);
      return log(method, path, res.statusCode, started);
    }
    sendError(res, 404, "not_found", "No such endpoint.");
    return log(method, path, 404, started);
  } catch (error) {
    console.error("[mock-api] unexpected error", error);
    if (!res.headersSent) sendError(res, 500, "internal", "Something went wrong on our side.");
    return undefined;
  }
});

server.listen(PORT, () => {
  console.log(`[mock-api] MuteScroll mock API listening on http://localhost:${PORT} (canned data, no network)`);
});

process.on("SIGINT", () => {
  server.close(() => process.exit(0));
});
