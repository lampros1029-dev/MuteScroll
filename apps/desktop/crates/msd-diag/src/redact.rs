//! Redaction for logs and diagnostics files.
//!
//! Removes the Windows user name from paths (`%USERPROFILE%` becomes `~`), secrets
//! (API keys, tokens, passwords, bearer values) and user content fields such as transcript
//! text, questions and answers. Redaction never fails: unknown text passes through.

use std::sync::OnceLock;

use regex::{Captures, Regex};

#[derive(Debug, Clone, Default)]
pub struct Redactor {
    /// Profile folder spellings to replace with `~`, longest first.
    profiles: Vec<String>,
    user_name: Option<String>,
}

impl Redactor {
    /// Redactor for this Windows session (`USERPROFILE`, `USERNAME`).
    pub fn from_env() -> Self {
        let profile = std::env::var("USERPROFILE").ok();
        let user = std::env::var("USERNAME").ok();
        Self::new(profile.as_deref(), user.as_deref())
    }

    pub fn new(user_profile: Option<&str>, user_name: Option<&str>) -> Self {
        let mut profiles = Vec::new();
        if let Some(profile) = user_profile.map(str::trim).filter(|p| p.len() > 3) {
            let trimmed = profile.trim_end_matches(['\\', '/']);
            profiles.push(trimmed.to_string());
            profiles.push(trimmed.replace('\\', "/"));
            profiles.push(trimmed.replace('\\', "\\\\"));
        }
        profiles.sort_by_key(|p| std::cmp::Reverse(p.len()));
        profiles.dedup();
        let user_name = user_name
            .map(str::trim)
            .filter(|name| name.chars().count() >= 3)
            .map(str::to_string);
        Self {
            profiles,
            user_name,
        }
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for profile in &self.profiles {
            out = replace_ignore_case(&out, profile, "~");
        }
        out = users_path().replace_all(&out, "${1}<user>").into_owned();
        out = account_sid().replace_all(&out, "<user SID>").into_owned();
        if let Some(name) = &self.user_name {
            out = replace_word_ignore_case(&out, name, "<user>");
        }
        out = flag_secret()
            .replace_all(&out, "$1 [redacted]")
            .into_owned();
        out = bearer().replace_all(&out, "$1 [redacted]").into_owned();
        out = key_value_secret()
            .replace_all(&out, |caps: &Captures<'_>| {
                let quoted = caps[2].starts_with('"');
                format!(
                    "{}{}",
                    &caps[1],
                    if quoted {
                        "\"[redacted]\""
                    } else {
                        "[redacted]"
                    }
                )
            })
            .into_owned();
        out = content_field()
            .replace_all(&out, |caps: &Captures<'_>| {
                let chars = caps[2].chars().count();
                format!("{}\"[{} chars redacted]\"", &caps[1], chars)
            })
            .into_owned();
        out
    }
}

/// Windows account SIDs (`S-1-5-21-<machine>-<RID>`, and the `S-1-12-1-…` Entra ID form): a
/// stable identifier of this user on this PC (the assistant pipe name carries one).
fn account_sid() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bS-1-(?:5-21|12-1)(?:-\d+){2,}").expect("regex"))
}

/// `C:\Users\<name>\...` and `/Users/<name>/` style paths that were not the current profile.
fn users_path() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)([\\/]+Users[\\/]+)[^\\/\s:*?<>|]+").expect("regex"))
}

/// `--api-key VALUE` command-line flags.
fn flag_secret() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(--api[-_]?key)[\s=]+\S+").expect("regex"))
}

fn bearer() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(bearer)\s+[A-Za-z0-9._~+/=-]+").expect("regex"))
}

/// `token=...`, `"password": "..."`, `api_key: ...` and similar.
fn key_value_secret() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(\b(?:api[_-]?key|access[_-]?token|refresh[_-]?token|id[_-]?token|token|password|passwd|secret|client[_-]?secret|authorization|cookie|set-cookie)\b"?\s*[:=]\s*)("(?:[^"\\]|\\.)*"|[^\s,;&}\]]+)"#,
        )
        .expect("regex")
    })
}

/// Quoted user content in JSON or Rust debug output: `"text": "..."`, `question: "..."`.
fn content_field() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)("?\b(?:text|question|answer|content|query|prompt|snippet|title|instructions|message|passage|transcript)\b"?\s*:\s*)"((?:[^"\\]|\\.)*)""#,
        )
        .expect("regex")
    })
}

fn replace_ignore_case(haystack: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    let lower_hay = haystack.to_lowercase();
    let lower_needle = needle.to_lowercase();
    // Lowercasing can change byte lengths for some scripts; fall back to exact matching then.
    if lower_hay.len() != haystack.len() || lower_needle.len() != needle.len() {
        return haystack.replace(needle, with);
    }
    let mut out = String::with_capacity(haystack.len());
    let mut last = 0;
    for (start, _) in lower_hay.match_indices(&lower_needle) {
        if start < last {
            continue;
        }
        out.push_str(&haystack[last..start]);
        out.push_str(with);
        last = start + needle.len();
    }
    out.push_str(&haystack[last..]);
    out
}

fn replace_word_ignore_case(haystack: &str, word: &str, with: &str) -> String {
    let pattern = format!(r"(?i)\b{}\b", regex::escape(word));
    match Regex::new(&pattern) {
        Ok(re) => re.replace_all(haystack, with).into_owned(),
        Err(_) => haystack.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_sids_are_removed() {
        let r = Redactor::new(None, None);
        let line = r"pipe listening pipe=\\.\pipe\mutescroll-library-S-1-5-21-937679900-1037104341-1736539740-1001";
        let out = r.redact(line);
        assert!(!out.contains("S-1-5-21"), "{out}");
        assert!(out.ends_with("mutescroll-library-<user SID>"), "{out}");
        assert!(!r
            .redact("aad S-1-12-1-111-222-333-444 seen")
            .contains("S-1-12-1-111"));
        // Well-known short SIDs carry nothing about this user and stay readable.
        assert!(r.redact("owner S-1-5-18").contains("S-1-5-18"));
    }

    fn ada() -> Redactor {
        Redactor::new(Some(r"C:\Users\Ada"), Some("Ada"))
    }

    #[test]
    fn removes_the_user_name_from_paths() {
        let r = ada();
        assert_eq!(r.redact(r"opened C:\Users\Ada\logs"), r"opened ~\logs");
        assert_eq!(r.redact("opened c:/users/ada/logs"), "opened ~/logs");
        assert_eq!(
            r.redact(r#"{"path":"C:\\Users\\Ada\\x"}"#),
            r#"{"path":"~\\x"}"#
        );
        assert_eq!(r.redact(r"D:\Users\Bob\file"), r"D:\Users\<user>\file");
        assert_eq!(
            r.redact("signed in as Ada today"),
            "signed in as <user> today"
        );
        assert_eq!(r.redact("Adamant stays"), "Adamant stays");
    }

    #[test]
    fn removes_secrets_but_keeps_counts() {
        let r = ada();
        assert_eq!(
            r.redact("llama-server --api-key 5f3a9 --port 8080"),
            "llama-server --api-key [redacted] --port 8080"
        );
        assert_eq!(
            r.redact("Authorization: Bearer abc.def"),
            "Authorization: [redacted] [redacted]"
        );
        assert_eq!(
            r.redact("GET /x?token=abc&b=1"),
            "GET /x?token=[redacted]&b=1"
        );
        assert_eq!(
            r.redact(r#"{"password": "hunter2", "n": 1}"#),
            r#"{"password": "[redacted]", "n": 1}"#
        );
        assert_eq!(
            r.redact("tokens per second: 12.5"),
            "tokens per second: 12.5"
        );
        assert_eq!(r.redact(r#""prompt_tokens": 40"#), r#""prompt_tokens": 40"#);
    }

    #[test]
    fn removes_transcript_text_questions_and_answers() {
        let r = ada();
        assert_eq!(
            r.redact(r#"{"question": "Where was 1,250 said?", "k": 5}"#),
            r#"{"question": "[21 chars redacted]", "k": 5}"#
        );
        assert_eq!(
            r.redact(r#"Hit { text: "We sold \"many\" units", score: 1.0 }"#),
            r#"Hit { text: "[22 chars redacted]", score: 1.0 }"#
        );
        assert_eq!(
            r.redact("search took 12 ms, 5 results"),
            "search took 12 ms, 5 results"
        );
    }
}
