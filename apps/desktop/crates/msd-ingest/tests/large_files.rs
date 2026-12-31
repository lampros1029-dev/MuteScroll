//! Reading time grows with the size of a file, never with its square: the app waits while a file
//! is read. Every file here has a few megabytes and is read in a second or two; before the
//! parsers were fixed each of them took minutes or hours. The limit is generous on purpose.

use std::io::{Cursor, Write};
use std::sync::mpsc;
use std::time::Duration;

use msd_ingest::{ingest_bytes, IngestOutcome};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

const LIMIT: Duration = Duration::from_secs(60);

fn read_in_time(name: &'static str, bytes: Vec<u8>) -> Result<IngestOutcome, String> {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(ingest_bytes(name, &bytes));
    });
    result
        .recv_timeout(LIMIT)
        .unwrap_or_else(|_| panic!("{name} was not read within {LIMIT:?}"))
}

fn words(outcome: &IngestOutcome) -> usize {
    outcome.transcript.joined_text().split_whitespace().count()
}

#[test]
fn a_word_file_full_of_ampersands() {
    let signs = "&".repeat(3_000_000);
    let xml = format!(
        "<w:document><w:body><w:p><w:r><w:t>{signs}</w:t></w:r></w:p></w:body></w:document>"
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("word/document.xml", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(xml.as_bytes()).unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let outcome = read_in_time("signs.docx", bytes).unwrap();
    assert_eq!(outcome.transcript.joined_text(), signs);
}

#[test]
fn a_markdown_file_with_one_time_and_many_lines() {
    let text = format!("[00:01] Start.\n{}", "ab\n".repeat(1_300_000));
    let outcome = read_in_time("notes.md", text.into_bytes()).unwrap();
    assert_eq!(words(&outcome), 1_300_001);
}

#[test]
fn a_markdown_file_that_begins_with_many_blank_lines() {
    let text = format!("{}{}", "\n".repeat(1_500_000), "ab\n".repeat(500_000));
    let outcome = read_in_time("blank.md", text.into_bytes()).unwrap();
    assert_eq!(words(&outcome), 500_000);
}

#[test]
fn a_text_file_whose_times_stop_after_the_start() {
    let text = format!(
        "{}{}",
        "[00:01] a\n".repeat(7_000),
        "ab\n".repeat(1_300_000)
    );
    let outcome = read_in_time("talk.txt", text.into_bytes()).unwrap();
    assert_eq!(words(&outcome), 1_307_000);
}

#[test]
fn a_json_file_with_many_lines_and_many_uncertain_words() {
    let count = 40_000;
    let list = |end: f64, text: &str| {
        (0..count)
            .map(|i| {
                format!(
                    r#"{{"start":{i},"end":{},"text":"{text}"}}"#,
                    i as f64 + end
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let raw = format!(
        r#"{{"title":"T","segments":[{}],"uncertain_spans":[{}]}}"#,
        list(0.9, "we paid 1,250 euro"),
        list(0.5, "1,250")
    );
    let outcome = read_in_time("talk.json", raw.into_bytes()).unwrap();
    let segments = &outcome.transcript.segments;
    assert_eq!(segments.len(), count);
    assert!(segments.iter().all(|s| s.uncertain.len() == 1));
}

#[test]
fn a_json_file_in_which_every_line_has_its_own_speaker() {
    let lines: Vec<String> = (0..200_000)
        .map(|i| format!(r#"{{"start":{},"text":"a","speaker":"p{i}"}}"#, i / 1_000))
        .collect();
    let raw = format!(r#"{{"title":"T","segments":[{}]}}"#, lines.join(","));
    // Too many lines for a transcript, and that is said in time.
    let err = read_in_time("speakers.json", raw.into_bytes()).unwrap_err();
    assert!(err.contains("50,000"), "{err}");
}
