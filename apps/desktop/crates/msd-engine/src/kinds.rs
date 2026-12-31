//! Stable kinds for import reasons and library-operation errors (R3-M3), so the UI can write
//! them in its language. The engine's own messages stay plain English; the sentences for a kind
//! are in `msd_types::texts` (`import_reasons`, `library_errors`), one list per language.
//!
//! The classifier works on the English message. A test reads the source of every file that
//! produces these messages and checks that each literal maps to a known kind, so a new message
//! cannot silently fall through to `other`.

use msd_types::texts::{kind_text, texts};
use msd_types::Lang;

/// Every kind an import reason can have (`ImportItem.reason_kind`).
pub fn import_reason_kinds() -> impl Iterator<Item = &'static str> {
    texts(Lang::En).import_reasons.iter().map(|(kind, _)| *kind)
}

/// Every kind a library or transcript operation (rename, delete, share, membership, titles,
/// merge) can fail with.
pub fn library_error_kinds() -> impl Iterator<Item = &'static str> {
    texts(Lang::En).library_errors.iter().map(|(kind, _)| *kind)
}

fn has(message: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| message.contains(needle))
}

/// Kind of an import rejection reason (see [`import_reason_kinds`]).
pub fn import_reason_kind(reason: &str) -> &'static str {
    let r = reason;
    if has(r, &["Open a zip archive with import_paths"]) {
        "zip_needs_paths"
    } else if has(r, &["is busy"]) {
        "busy"
    } else if has(r, &["Unknown library"]) {
        "unknown_library"
    } else if has(r, &["was not saved"]) {
        "save_failed"
    } else if has(r, &["no longer in your library"]) {
        "unknown_transcript"
    } else if has(r, &["Choose two different transcripts"]) {
        "merge_same"
    } else if has(r, &["Passages came out too long"]) {
        "passages_too_long"
    } else if has(r, &["still processing"]) {
        "job_processing"
    } else if has(r, &["This job failed"]) {
        "job_failed"
    } else if has(r, &["could not be opened", "could not be read"]) && !r.starts_with("JSON") {
        "unreadable"
    } else if has(
        r,
        &[
            "larger than",
            "more than 50,000 segments",
            "files.",
            "over 100 MB",
            "over the limit",
            "too many zip entries",
        ],
    ) {
        "too_large"
    } else if has(
        r,
        &[
            "No transcript lines",
            "Paste some transcript text",
            "no readable paragraphs",
        ],
    ) {
        "empty"
    } else if has(r, &["not text", "UTF-16", "not UTF-8"]) {
        "not_text"
    } else if has(
        r,
        &[
            "JSON could not be read",
            "not a MuteScroll transcript",
            "missing word/document.xml",
        ],
    ) {
        "not_transcript"
    } else if has(
        r,
        &[
            "damaged",
            "truncated",
            "deflate",
            "zip compression",
            "overlap",
            "checksum",
            "does not match its data",
            "directory is missing",
            "unsafe",
            "not safe",
            "inflates past",
        ],
    ) {
        "damaged_archive"
    } else {
        "other"
    }
}

/// Kind of a library or transcript operation error (see [`library_error_kinds`]).
pub fn library_error_kind(message: &str) -> &'static str {
    let m = message;
    if has(m, &["is busy"]) {
        "busy"
    } else if has(m, &["Choose two different transcripts"]) {
        "merge_same"
    } else if has(m, &["Drop the files on the window"]) {
        "choose_files"
    } else if has(m, &["Choose a library", "Choose a transcript"]) {
        "choose_first"
    } else if has(m, &["Unknown library"]) {
        "unknown_library"
    } else if has(
        m,
        &[
            "Unknown transcript",
            "no longer in your library",
            "transcript was not found",
        ],
    ) {
        "unknown_transcript"
    } else if has(m, &["Give the library a name"]) {
        "name_empty"
    } else if has(m, &["up to 80 characters"]) {
        "name_too_long"
    } else if has(m, &["already exists"]) {
        "name_taken"
    } else if has(m, &["All transcripts", "cannot be deleted"]) {
        "default_library"
    } else if has(m, &["up to 200 characters"]) {
        "title_too_long"
    } else if has(m, &["was not saved"]) {
        "save_failed"
    } else {
        "other"
    }
}

/// A library error message in the user's language: English keeps the engine's own words
/// (they name the library or the limit); the other languages use the kind's sentence.
pub fn localize_library_error(message: &str, lang: &str) -> String {
    match Lang::of(lang) {
        Lang::En => message.to_string(),
        other => kind_text(texts(other).library_errors, library_error_kind(message)).to_string(),
    }
}

/// The import reason in the user's language (same rule as [`localize_library_error`]).
pub fn localize_import_reason(reason: &str, lang: &str) -> String {
    match Lang::of(lang) {
        Lang::En => reason.to_string(),
        other => kind_text(texts(other).import_reasons, import_reason_kind(reason)).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// String literals that start a user-facing message on lines that produce an error, outside
    /// test code. A marker line without a literal takes the first literal of the next two lines.
    fn messages(source: &str) -> Vec<String> {
        let code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let lines: Vec<&str> = code.lines().collect();
        let markers = [
            "Err(",
            "rejected(",
            "ok_or_else(|| ",
            "map_err(|_| ",
            "reason: \"",
            "reason = format!(",
        ];
        let mut out = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            if line.trim_start().starts_with("//") || !markers.iter().any(|m| line.contains(m)) {
                continue;
            }
            // The literal is on the marker line, or on the next lines of a call that the
            // marker line leaves open (`return Err(format!(` / `rejected(`).
            let open = line.trim_end().ends_with('(') || line.trim_end().ends_with(',');
            let span = if first_literal(line).is_some() {
                1
            } else if open {
                3
            } else {
                0
            };
            for candidate in lines.iter().skip(i).take(span) {
                if let Some(literal) = first_literal(candidate) {
                    if literal
                        .chars()
                        .next()
                        .map(|c| c.is_uppercase())
                        .unwrap_or(false)
                        && literal.contains(' ')
                    {
                        out.push(literal);
                    }
                    break;
                }
            }
        }
        out
    }

    fn first_literal(line: &str) -> Option<String> {
        let start = line.find('"')? + 1;
        let mut out = String::new();
        let mut escaped = false;
        for ch in line[start..].chars() {
            if escaped {
                out.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return Some(out);
            } else {
                out.push(ch);
            }
        }
        None
    }

    const IMPORT_SOURCES: &[(&str, &str)] = &[
        (
            "msd-ingest/lib.rs",
            include_str!("../../msd-ingest/src/lib.rs"),
        ),
        (
            "msd-ingest/json.rs",
            include_str!("../../msd-ingest/src/json.rs"),
        ),
        (
            "msd-ingest/decode.rs",
            include_str!("../../msd-ingest/src/decode.rs"),
        ),
        (
            "msd-ingest/docx.rs",
            include_str!("../../msd-ingest/src/docx.rs"),
        ),
        (
            "msd-engine/ingest_queue.rs",
            include_str!("ingest_queue.rs"),
        ),
    ];

    const LIBRARY_SOURCES: &[(&str, &str)] = &[
        ("msd-engine/lib_ops.rs", include_str!("lib_ops.rs")),
        (
            "src-tauri/commands/library.rs",
            include_str!("../../../src-tauri/src/commands/library.rs"),
        ),
        (
            "src-tauri/commands/transcript.rs",
            include_str!("../../../src-tauri/src/commands/transcript.rs"),
        ),
    ];

    /// Library-store messages that are not about libraries (the corpus failing to open).
    const NOT_LIBRARY: &[&str] = &[
        "SQLite",
        "FTS5",
        "Migration",
        "No migration",
        "newer MuteScroll",
    ];

    #[test]
    fn every_import_reason_the_code_can_produce_has_a_known_kind() {
        let mut seen = 0;
        for (file, source) in IMPORT_SOURCES {
            for message in messages(source) {
                seen += 1;
                assert_ne!(
                    import_reason_kind(&message),
                    "other",
                    "{file}: \"{message}\" needs a kind in kinds.rs"
                );
            }
        }
        assert!(seen >= 40, "the scan found the messages ({seen})");
        // The store's import errors too.
        for message in ["Unknown library \"x\".", "The transcript was not saved."] {
            assert_ne!(import_reason_kind(message), "other");
        }
    }

    #[test]
    fn every_library_error_the_code_can_produce_has_a_known_kind() {
        let store = include_str!("../../msd-index/src/sqlite.rs");
        let mut seen = 0;
        let mut sources: Vec<(&str, &str)> = LIBRARY_SOURCES.to_vec();
        sources.push(("msd-index/sqlite.rs", store));
        for (file, source) in sources {
            for message in messages(source) {
                if NOT_LIBRARY.iter().any(|n| message.contains(n)) {
                    continue;
                }
                seen += 1;
                assert_ne!(
                    library_error_kind(&message),
                    "other",
                    "{file}: \"{message}\" needs a kind in kinds.rs"
                );
            }
        }
        assert!(seen >= 10, "the scan found the messages ({seen})");
    }

    #[test]
    fn every_kind_is_unique_and_has_a_sentence() {
        // The same kinds are in every language: `msd_types::texts` tests that.
        for mut keys in [
            import_reason_kinds().collect::<Vec<_>>(),
            library_error_kinds().collect::<Vec<_>>(),
        ] {
            let before = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), before, "kinds are unique");
            assert!(keys.contains(&"other"));
        }
        // Every kind a classifier can return is in its table.
        for message in [
            "x",
            "File is larger than 50 MB.",
            "DOCX zip data is truncated.",
        ] {
            assert!(import_reason_kinds().any(|kind| kind == import_reason_kind(message)));
        }
        assert_eq!(
            localize_import_reason("File is larger than 50 MB.", "en"),
            "File is larger than 50 MB."
        );
        assert_eq!(
            localize_import_reason("File is larger than 50 MB.", "el"),
            "Το αρχείο είναι πολύ μεγάλο για εισαγωγή."
        );
        assert_eq!(
            localize_library_error("Titles can be up to 200 characters.", "el"),
            "Οι τίτλοι μπορούν να έχουν έως 200 χαρακτήρες."
        );
    }
}
