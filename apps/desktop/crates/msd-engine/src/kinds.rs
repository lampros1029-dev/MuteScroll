//! Stable kinds for import reasons and library-operation errors (R3-M3), so the UI can write
//! them in English or Greek. The engine's own messages stay plain English; `kind_text` gives
//! the sentence for a kind in either language (the Greek needs the operator's review, D24).
//!
//! The classifier works on the English message. A test reads the source of every file that
//! produces these messages and checks that each literal maps to a known kind, so a new message
//! cannot silently fall through to `other`.

/// `(kind, English, Greek)` for import reasons (`ImportItem.reason_kind`).
pub const IMPORT_REASON_KINDS: &[(&str, &str, &str)] = &[
    (
        "unreadable",
        "The file could not be opened or read.",
        "Δεν ήταν δυνατό να ανοίξει ή να διαβαστεί το αρχείο.",
    ),
    (
        "too_large",
        "The file is too large to import.",
        "Το αρχείο είναι πολύ μεγάλο για εισαγωγή.",
    ),
    (
        "empty",
        "No transcript lines were found in this file.",
        "Δεν βρέθηκαν γραμμές απομαγνητοφώνησης σε αυτό το αρχείο.",
    ),
    (
        "not_text",
        "This file is not text that MuteScroll Desktop can read.",
        "Αυτό το αρχείο δεν είναι κείμενο που μπορεί να διαβάσει το MuteScroll Desktop.",
    ),
    (
        "not_transcript",
        "This file is not a MuteScroll transcript.",
        "Αυτό το αρχείο δεν είναι απομαγνητοφώνηση του MuteScroll.",
    ),
    (
        "job_processing",
        "This job is still processing, so it has no transcript yet.",
        "Αυτή η εργασία είναι ακόμη σε εξέλιξη, οπότε δεν έχει ακόμη απομαγνητοφώνηση.",
    ),
    (
        "job_failed",
        "This job failed, so it has no transcript.",
        "Αυτή η εργασία απέτυχε, οπότε δεν έχει απομαγνητοφώνηση.",
    ),
    (
        "damaged_archive",
        "The file or archive is damaged.",
        "Το αρχείο ή το συμπιεσμένο αρχείο είναι κατεστραμμένο.",
    ),
    (
        "passages_too_long",
        "Passages came out too long to search well.",
        "Τα αποσπάσματα βγήκαν πολύ μεγάλα για καλή αναζήτηση.",
    ),
    (
        "unknown_library",
        "That library is no longer there.",
        "Αυτή η βιβλιοθήκη δεν υπάρχει πια.",
    ),
    (
        "busy",
        "The library is busy. Try again.",
        "Η βιβλιοθήκη είναι απασχολημένη. Δοκιμάστε ξανά.",
    ),
    (
        "save_failed",
        "The transcript was not saved.",
        "Η απομαγνητοφώνηση δεν αποθηκεύτηκε.",
    ),
    (
        "zip_needs_paths",
        "Add the zip file itself so each file in it is reported.",
        "Προσθέστε το ίδιο το αρχείο zip, ώστε να αναφερθεί κάθε αρχείο που περιέχει.",
    ),
    (
        "unknown_transcript",
        "This transcript is no longer in your library.",
        "Αυτή η απομαγνητοφώνηση δεν υπάρχει πια στη βιβλιοθήκη σας.",
    ),
    (
        "merge_same",
        "Choose two different transcripts to merge.",
        "Επιλέξτε δύο διαφορετικές απομαγνητοφωνήσεις για συγχώνευση.",
    ),
    (
        "other",
        "The file was not imported.",
        "Το αρχείο δεν εισήχθη.",
    ),
];

/// `(kind, English, Greek)` for library and transcript operations (rename, delete, share,
/// membership, titles, merge).
pub const LIBRARY_ERROR_KINDS: &[(&str, &str, &str)] = &[
    (
        "busy",
        "The library is busy. Try again.",
        "Η βιβλιοθήκη είναι απασχολημένη. Δοκιμάστε ξανά.",
    ),
    (
        "unknown_library",
        "That library is no longer there.",
        "Αυτή η βιβλιοθήκη δεν υπάρχει πια.",
    ),
    (
        "unknown_transcript",
        "This transcript is no longer in your library.",
        "Αυτή η απομαγνητοφώνηση δεν υπάρχει πια στη βιβλιοθήκη σας.",
    ),
    (
        "name_empty",
        "Give the library a name.",
        "Δώστε ένα όνομα στη βιβλιοθήκη.",
    ),
    (
        "name_too_long",
        "Library names can be up to 80 characters.",
        "Τα ονόματα βιβλιοθηκών μπορούν να έχουν έως 80 χαρακτήρες.",
    ),
    (
        "name_taken",
        "A library with this name already exists.",
        "Υπάρχει ήδη βιβλιοθήκη με αυτό το όνομα.",
    ),
    (
        "default_library",
        "\"All transcripts\" cannot be changed this way.",
        "Οι «Όλες οι απομαγνητοφωνήσεις» δεν αλλάζουν με αυτόν τον τρόπο.",
    ),
    (
        "title_too_long",
        "Titles can be up to 200 characters.",
        "Οι τίτλοι μπορούν να έχουν έως 200 χαρακτήρες.",
    ),
    (
        "choose_first",
        "Choose a library or transcript first.",
        "Επιλέξτε πρώτα μια βιβλιοθήκη ή μια απομαγνητοφώνηση.",
    ),
    (
        "merge_same",
        "Choose two different transcripts to merge.",
        "Επιλέξτε δύο διαφορετικές απομαγνητοφωνήσεις για συγχώνευση.",
    ),
    (
        "choose_files",
        "Drop the files on the window or choose them with Add files.",
        "Αφήστε τα αρχεία στο παράθυρο ή επιλέξτε τα με την Προσθήκη αρχείων.",
    ),
    (
        "save_failed",
        "The change was not saved.",
        "Η αλλαγή δεν αποθηκεύτηκε.",
    ),
    (
        "other",
        "That did not work. Try again.",
        "Αυτό δεν λειτούργησε. Δοκιμάστε ξανά.",
    ),
];

fn has(message: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| message.contains(needle))
}

/// Kind of an import rejection reason (see [`IMPORT_REASON_KINDS`]).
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

/// Kind of a library or transcript operation error (see [`LIBRARY_ERROR_KINDS`]).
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

/// The sentence for a kind in `lang` (`el` for Greek, anything else English).
pub fn kind_text(table: &[(&str, &str, &str)], kind: &str, lang: &str) -> String {
    let row = table
        .iter()
        .find(|(k, _, _)| *k == kind)
        .or_else(|| table.iter().find(|(k, _, _)| *k == "other"));
    match row {
        Some((_, en, el)) => if lang == "el" { el } else { en }.to_string(),
        None => String::new(),
    }
}

/// A library error message in the user's language: English keeps the engine's own words
/// (they name the library or the limit); Greek uses the kind's sentence.
pub fn localize_library_error(message: &str, lang: &str) -> String {
    if lang == "el" {
        kind_text(LIBRARY_ERROR_KINDS, library_error_kind(message), "el")
    } else {
        message.to_string()
    }
}

/// The import reason in the user's language (same rule as [`localize_library_error`]).
pub fn localize_import_reason(reason: &str, lang: &str) -> String {
    if lang == "el" {
        kind_text(IMPORT_REASON_KINDS, import_reason_kind(reason), "el")
    } else {
        reason.to_string()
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
    fn every_kind_has_english_and_greek_and_is_unique() {
        for table in [IMPORT_REASON_KINDS, LIBRARY_ERROR_KINDS] {
            let mut keys: Vec<&str> = table.iter().map(|(k, _, _)| *k).collect();
            let before = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), before, "kinds are unique");
            assert!(keys.contains(&"other"));
            for (kind, en, el) in table {
                assert!(!en.is_empty() && !el.is_empty(), "{kind}");
                assert!(
                    el.chars().any(|c| ('\u{0370}'..='\u{03ff}').contains(&c)),
                    "{kind}: Greek text"
                );
            }
        }
        // Every kind a classifier can return is in its table.
        let import_keys: Vec<&str> = IMPORT_REASON_KINDS.iter().map(|(k, _, _)| *k).collect();
        for message in [
            "x",
            "File is larger than 50 MB.",
            "DOCX zip data is truncated.",
        ] {
            assert!(import_keys.contains(&import_reason_kind(message)));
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
        assert_eq!(
            kind_text(LIBRARY_ERROR_KINDS, "nope", "en"),
            "That did not work. Try again."
        );
    }
}
