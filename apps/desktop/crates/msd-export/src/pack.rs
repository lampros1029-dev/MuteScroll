//! Knowledge packs for assistants that run in a browser and cannot reach this PC.
//!
//! A pack is a folder of Markdown files: a citing header, a snapshot note, then the
//! transcripts as `[mm:ss] Speaker N: text` paragraphs with a link to the source at that
//! second when the source link has a known start-time form. Files are merged and split to
//! each target's limits. Numbers and words are copied exactly as imported.

use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use msd_types::{CanonicalSegment, CanonicalTranscript};

use crate::seek::seek_url;

/// Most words in one pack file (the strictest per-file limit among the targets).
pub const MAX_WORDS_PER_FILE: usize = 500_000;

/// Paragraphs close after this much time from their first line.
const PARAGRAPH_SPAN_MS: u64 = 45_000;
/// Paragraphs close after this many characters.
const PARAGRAPH_CHARS: usize = 700;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackTarget {
    /// ChatGPT Project: at most 25 files (Free plans allow fewer; the UI says so).
    ChatGptProject,
    /// Claude Project: no file cap; one file per transcript.
    ClaudeProject,
    /// Gemini: at most 10 files.
    Gemini,
    /// NotebookLM: at most 50 sources.
    NotebookLm,
    /// Another assistant, with the file limit the user chose (1..=500).
    Other { max_files: usize },
}

impl PackTarget {
    /// Parse the id the UI sends. `max_files` is only read for `other`.
    pub fn from_id(id: &str, max_files: Option<usize>) -> Option<Self> {
        match id {
            "chatgpt_project" => Some(Self::ChatGptProject),
            "claude_project" => Some(Self::ClaudeProject),
            "gemini" => Some(Self::Gemini),
            "notebooklm" => Some(Self::NotebookLm),
            "other" => {
                let max = max_files?;
                if (1..=500).contains(&max) {
                    Some(Self::Other { max_files: max })
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn id(&self) -> &'static str {
        match self {
            Self::ChatGptProject => "chatgpt_project",
            Self::ClaudeProject => "claude_project",
            Self::Gemini => "gemini",
            Self::NotebookLm => "notebooklm",
            Self::Other { .. } => "other",
        }
    }

    /// File cap for this target, if it has one.
    pub fn max_files(&self) -> Option<usize> {
        match self {
            Self::ChatGptProject => Some(25),
            Self::ClaudeProject => None,
            Self::Gemini => Some(10),
            Self::NotebookLm => Some(50),
            Self::Other { max_files } => Some(*max_files),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackLanguage {
    En,
    El,
}

impl PackLanguage {
    pub fn from_code(code: &str) -> Self {
        if code.eq_ignore_ascii_case("el") {
            Self::El
        } else {
            Self::En
        }
    }
}

#[derive(Debug, Clone)]
pub struct PackOptions {
    pub target: PackTarget,
    pub library_name: String,
    /// Export date shown in the snapshot note, for example `2026-12-23`.
    pub exported_on: String,
    pub language: PackLanguage,
    /// Defaults to [`MAX_WORDS_PER_FILE`]; tests use smaller values.
    pub max_words_per_file: usize,
}

impl PackOptions {
    pub fn new(target: PackTarget, library_name: &str, exported_on: &str) -> Self {
        Self {
            target,
            library_name: library_name.to_string(),
            exported_on: exported_on.to_string(),
            language: PackLanguage::En,
            max_words_per_file: MAX_WORDS_PER_FILE,
        }
    }
}

/// One transcript to put in the pack.
#[derive(Debug, Clone)]
pub struct PackItem<'a> {
    pub transcript_id: &'a str,
    pub transcript: &'a CanonicalTranscript,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PackFile {
    pub name: String,
    pub body: String,
    pub words: usize,
    /// Transcript ids whose text is in this file.
    pub transcript_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    pub files: Vec<PackFile>,
    pub transcripts: usize,
    pub words: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackError {
    /// Nothing to export.
    Empty,
    /// The library needs more files than the target allows.
    TooLarge {
        files_needed: usize,
        max_files: usize,
    },
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "This library has no transcripts to export yet."),
            Self::TooLarge {
                files_needed,
                max_files,
            } => write!(
                f,
                "This library needs {files_needed} files, and this assistant takes {max_files}. Export a smaller library or choose another assistant."
            ),
        }
    }
}

/// A rendered transcript (or one part of a long transcript).
#[derive(Debug, Clone)]
struct Section {
    transcript_id: String,
    title: String,
    body: String,
    words: usize,
}

/// Build the pack files in memory. Nothing is written.
pub fn build_pack(items: &[PackItem<'_>], options: &PackOptions) -> Result<Pack, PackError> {
    if items.is_empty() {
        return Err(PackError::Empty);
    }
    let max_words = options.max_words_per_file.max(1);
    let mut sections = Vec::new();
    for item in items {
        sections.extend(render_sections(item, options.language, max_words));
    }
    let total_words: usize = sections.iter().map(|section| section.words).sum();
    let groups = group_sections(&sections, options.target.max_files(), max_words)?;
    let count = groups.len();
    let library = clean_line(&options.library_name);
    let files = groups
        .into_iter()
        .enumerate()
        .map(|(index, group)| {
            let header = file_header(&library, index + 1, count, options);
            let mut body = header;
            let mut ids: Vec<String> = Vec::new();
            let mut words = 0usize;
            for section in &group {
                body.push_str(&section.body);
                words += section.words;
                if !ids.contains(&section.transcript_id) {
                    ids.push(section.transcript_id.clone());
                }
            }
            let label = if group.len() == 1 {
                group[0].title.clone()
            } else {
                match options.language {
                    PackLanguage::En => format!("part {}", index + 1),
                    PackLanguage::El => format!("μέρος {}", index + 1),
                }
            };
            PackFile {
                name: file_name(index + 1, count, &library, &label),
                body,
                words,
                transcript_ids: ids,
            }
        })
        .collect();
    Ok(Pack {
        files,
        transcripts: items.len(),
        words: total_words,
    })
}

/// Write the pack into a new folder inside `parent`. Returns the folder.
///
/// The folder name never overwrites an earlier pack: a number is added when it exists.
pub fn write_pack(parent: &Path, folder_name: &str, pack: &Pack) -> Result<PathBuf, WriteError> {
    let base = safe_file_stem(folder_name, 80);
    let mut dir = parent.join(&base);
    let mut n = 2;
    while dir.exists() {
        dir = parent.join(format!("{base} ({n})"));
        n += 1;
        if n > 999 {
            return Err(WriteError::Io(
                "Too many packs with the same name here.".into(),
            ));
        }
    }
    fs::create_dir_all(&dir).map_err(WriteError::from_io)?;
    for file in &pack.files {
        let path = dir.join(&file.name);
        let tmp = dir.join(format!("{}.partial", file.name));
        {
            let mut out = fs::File::create(&tmp).map_err(WriteError::from_io)?;
            out.write_all(file.body.as_bytes())
                .map_err(WriteError::from_io)?;
            out.sync_all().map_err(WriteError::from_io)?;
        }
        fs::rename(&tmp, &path).map_err(WriteError::from_io)?;
    }
    Ok(dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// Windows refused the folder (for example Controlled folder access in Documents).
    Blocked,
    Io(String),
}

impl WriteError {
    fn from_io(err: std::io::Error) -> Self {
        if err.kind() == ErrorKind::PermissionDenied || err.raw_os_error() == Some(5) {
            Self::Blocked
        } else {
            Self::Io(err.to_string())
        }
    }
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocked => write!(
                f,
                "Windows security blocked saving to this folder. Save to Downloads instead?"
            ),
            Self::Io(message) => write!(f, "The pack could not be saved: {message}"),
        }
    }
}

fn file_header(library: &str, index: usize, count: usize, options: &PackOptions) -> String {
    let date = clean_line(&options.exported_on);
    match options.language {
        PackLanguage::En => format!(
            "# {library} · MuteScroll Desktop knowledge pack\n\n\
             File {index} of {count}. Exported {date}. Transcripts added later are not included.\n\n\
             How to cite: every paragraph starts with the time it was said, as [mm:ss] or [hh:mm:ss]. \
             When you use a paragraph, name the transcript title and that time, for example \"Title @ 12:34\". \
             Keep numbers exactly as written. Speakers are labelled Speaker 1, Speaker 2 and so on. \
             Paragraphs marked ¶ have no timestamp. A link after a paragraph opens the source at that second.\n\n"
        ),
        PackLanguage::El => format!(
            "# {library} · Πακέτο γνώσης του MuteScroll Desktop\n\n\
             Αρχείο {index} από {count}. Εξαγωγή {date}. Οι απομαγνητοφωνήσεις που προστέθηκαν αργότερα δεν περιλαμβάνονται.\n\n\
             Πώς να παραπέμπεις: κάθε παράγραφος ξεκινά με τη στιγμή που ειπώθηκε, ως [λλ:δδ] ή [ωω:λλ:δδ]. \
             Όταν χρησιμοποιείς μια παράγραφο, γράψε τον τίτλο της απομαγνητοφώνησης και αυτή τη στιγμή, για παράδειγμα «Τίτλος @ 12:34». \
             Κράτα τους αριθμούς ακριβώς όπως γράφονται. Οι ομιλητές λέγονται Speaker 1, Speaker 2 κ.ο.κ. \
             Οι παράγραφοι με ¶ δεν έχουν χρονική σήμανση. Ο σύνδεσμος μετά από μια παράγραφο ανοίγει την πηγή σε εκείνο το δευτερόλεπτο.\n\n"
        ),
    }
}

/// Render one transcript, split into parts when it is longer than `max_words`.
fn render_sections(item: &PackItem<'_>, language: PackLanguage, max_words: usize) -> Vec<Section> {
    let transcript = item.transcript;
    let title = {
        let cleaned = clean_line(&transcript.title);
        if cleaned.is_empty() {
            item.transcript_id.to_string()
        } else {
            cleaned
        }
    };
    let duration_s = transcript.duration_s.unwrap_or_else(|| {
        transcript
            .segments
            .iter()
            .filter_map(|segment| segment.end_ms.or(segment.start_ms))
            .max()
            .unwrap_or(0) as f64
            / 1000.0
    });
    let speakers = speaker_labels(&transcript.segments);
    let source = transcript
        .source_url
        .as_deref()
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"));
    let paragraphs: Vec<String> = paragraphs(&transcript.segments)
        .into_iter()
        .map(|para| render_paragraph(&para, &speakers, source, duration_s))
        .collect();

    let mut meta = String::new();
    if let Some(url) = source {
        let label = match language {
            PackLanguage::En => "Source",
            PackLanguage::El => "Πηγή",
        };
        meta.push_str(&format!("{label}: <{url}>\n\n"));
    }

    // Split paragraphs into parts that fit `max_words` (a part always has at least one paragraph).
    let mut parts: Vec<Vec<&String>> = vec![Vec::new()];
    let mut words = words_in(&meta) + words_in(&title) + 4;
    for para in &paragraphs {
        let para_words = words_in(para);
        let current = parts.last_mut().expect("one part");
        if !current.is_empty() && words + para_words > max_words {
            parts.push(Vec::new());
            words = words_in(&meta) + words_in(&title) + 4;
        }
        parts.last_mut().expect("one part").push(para);
        words += para_words;
    }
    let count = parts.len();
    parts
        .into_iter()
        .enumerate()
        .map(|(index, paras)| {
            let heading = if count == 1 {
                title.clone()
            } else {
                match language {
                    PackLanguage::En => format!("{title} (part {} of {count})", index + 1),
                    PackLanguage::El => format!("{title} (μέρος {} από {count})", index + 1),
                }
            };
            let mut body = format!("## {heading}\n\n{meta}");
            for para in paras {
                body.push_str(para);
                body.push_str("\n\n");
            }
            Section {
                transcript_id: item.transcript_id.to_string(),
                words: words_in(&body),
                title: if count == 1 {
                    title.clone()
                } else {
                    format!("{title} {}", index + 1)
                },
                body,
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
struct Paragraph {
    start_ms: Option<u64>,
    untimed_idx: Option<u32>,
    speaker: Option<String>,
    text: String,
}

fn paragraphs(segments: &[CanonicalSegment]) -> Vec<Paragraph> {
    let mut out: Vec<Paragraph> = Vec::new();
    for segment in segments {
        let text = segment.text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut() {
            let same_speaker = last.speaker == segment.speaker;
            let timed = last.start_ms.is_some() && segment.start_ms.is_some();
            let span_ok = match (last.start_ms, segment.start_ms) {
                (Some(first), Some(now)) => now.saturating_sub(first) < PARAGRAPH_SPAN_MS,
                _ => false,
            };
            if same_speaker && timed && span_ok && last.text.len() + text.len() < PARAGRAPH_CHARS {
                last.text.push(' ');
                last.text.push_str(text);
                continue;
            }
        }
        out.push(Paragraph {
            start_ms: segment.start_ms,
            untimed_idx: if segment.start_ms.is_none() {
                Some(segment.idx)
            } else {
                None
            },
            speaker: segment.speaker.clone(),
            text: text.to_string(),
        });
    }
    out
}

fn render_paragraph(
    para: &Paragraph,
    speakers: &HashMap<String, String>,
    source: Option<&str>,
    duration_s: f64,
) -> String {
    let stamp = match para.start_ms {
        Some(ms) => format_timestamp(ms, duration_s),
        None => format!("¶ {}", para.untimed_idx.unwrap_or(0) + 1),
    };
    let speaker = para
        .speaker
        .as_ref()
        .and_then(|label| speakers.get(label))
        .map(|label| format!(" {label}:"))
        .unwrap_or_default();
    let text = para.text.replace(['\r', '\n'], " ");
    let link = para
        .start_ms
        .and_then(|ms| seek_url(source, ms as f64 / 1000.0))
        .map(|url| format!(" <{url}>"))
        .unwrap_or_default();
    if para.start_ms.is_some() {
        format!("[{stamp}]{speaker} {text}{link}")
    } else {
        format!("{stamp}.{speaker} {text}")
    }
}

/// Speakers are only ever "Speaker N". Labels that are already in that form stay; otherwise every
/// distinct label is numbered by first appearance.
fn speaker_labels(segments: &[CanonicalSegment]) -> HashMap<String, String> {
    let mut order: Vec<String> = Vec::new();
    for segment in segments {
        if let Some(label) = &segment.speaker {
            if !order.contains(label) {
                order.push(label.clone());
            }
        }
    }
    let all_numbered = order.iter().all(|label| is_speaker_n(label));
    order
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let shown = if all_numbered {
                label.clone()
            } else {
                format!("Speaker {}", index + 1)
            };
            (label.clone(), shown)
        })
        .collect()
}

fn is_speaker_n(label: &str) -> bool {
    label
        .strip_prefix("Speaker ")
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// `mm:ss` under one hour of total duration, `hh:mm:ss` otherwise (as in `msd-retrieve`).
fn format_timestamp(ms: u64, duration_s: f64) -> String {
    let whole = ms / 1000;
    let h = whole / 3600;
    let m = (whole % 3600) / 60;
    let s = whole % 60;
    if duration_s >= 3600.0 || h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Group sections into files: one per section when the cap allows, otherwise merged evenly.
fn group_sections(
    sections: &[Section],
    max_files: Option<usize>,
    max_words: usize,
) -> Result<Vec<Vec<Section>>, PackError> {
    let fits_one_each = max_files.is_none_or(|max| sections.len() <= max);
    if fits_one_each {
        return Ok(sections.iter().cloned().map(|s| vec![s]).collect());
    }
    let max_files = max_files.unwrap_or(usize::MAX).max(1);
    let total: usize = sections.iter().map(|s| s.words).sum();
    let largest = sections.iter().map(|s| s.words).max().unwrap_or(0);
    let widest = greedy(sections, max_words);
    if widest.len() > max_files {
        return Err(PackError::TooLarge {
            files_needed: widest.len(),
            max_files,
        });
    }
    // Smallest capacity whose greedy packing still fits the cap: files come out evenly sized.
    let mut low = total.div_ceil(max_files).max(largest).min(max_words);
    let mut high = max_words;
    while low < high {
        let mid = low + (high - low) / 2;
        if greedy(sections, mid).len() <= max_files {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    Ok(greedy(sections, low))
}

fn greedy(sections: &[Section], capacity: usize) -> Vec<Vec<Section>> {
    let mut groups: Vec<Vec<Section>> = Vec::new();
    let mut words = 0usize;
    for section in sections {
        let start_new = match groups.last() {
            None => true,
            Some(_) => words + section.words > capacity,
        };
        if start_new {
            groups.push(Vec::new());
            words = 0;
        }
        groups.last_mut().expect("group").push(section.clone());
        words += section.words;
    }
    groups
}

fn words_in(text: &str) -> usize {
    text.split_whitespace().count()
}

/// One line of user text for a heading: no line breaks, no Markdown heading marks at the start.
fn clean_line(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    flat.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_start_matches('#')
        .trim()
        .to_string()
}

fn file_name(index: usize, count: usize, library: &str, label: &str) -> String {
    let width = count.to_string().len().max(2);
    let stem = safe_file_stem(&format!("{library} - {label}"), 90);
    format!("{index:0width$} {stem}.md")
}

/// A Windows-safe file or folder name.
pub fn safe_file_stem(text: &str, max_chars: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if out.chars().count() > max_chars {
        out = out.chars().take(max_chars).collect();
    }
    let out = out.trim_end_matches(['.', ' ']).trim().to_string();
    let upper = out.to_ascii_uppercase();
    let reserved = matches!(
        upper.split('.').next().unwrap_or(""),
        "CON" | "PRN" | "AUX" | "NUL"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        upper.split('.').next().is_some_and(|head| {
            head.len() == 4 && head.starts_with(prefix) && head.as_bytes()[3].is_ascii_digit()
        })
    });
    if out.is_empty() {
        "MuteScroll pack".to_string()
    } else if reserved {
        format!("_{out}")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use msd_types::TimeQuality;

    fn segment(
        idx: u32,
        start_s: Option<u64>,
        speaker: Option<&str>,
        text: &str,
    ) -> CanonicalSegment {
        CanonicalSegment {
            idx,
            start_ms: start_s.map(|s| s * 1000),
            end_ms: start_s.map(|s| s * 1000 + 4000),
            speaker: speaker.map(str::to_string),
            text: text.to_string(),
            time_quality: if start_s.is_some() {
                TimeQuality::Exact
            } else {
                TimeQuality::None
            },
            uncertain: Vec::new(),
        }
    }

    fn transcript(
        title: &str,
        source: Option<&str>,
        segments: Vec<CanonicalSegment>,
    ) -> CanonicalTranscript {
        CanonicalTranscript {
            schema_v: 1,
            title: title.to_string(),
            creator: None,
            language: Some("en".into()),
            method: None,
            source_url: source.map(str::to_string),
            job_id: None,
            platform: None,
            content_type: None,
            duration_s: Some(600.0),
            source_format: "txt".into(),
            format_rank: 3,
            segments,
            uncertain_spans: Vec::new(),
        }
    }

    fn sample() -> CanonicalTranscript {
        transcript(
            "Interview",
            Some("https://youtu.be/abc123"),
            vec![
                segment(
                    0,
                    Some(12),
                    Some("Speaker 1"),
                    "We sold 1,250 units in 2025.",
                ),
                segment(1, Some(15), Some("Speaker 1"), "That was 3.5% more."),
                segment(2, Some(80), Some("Speaker 2"), "Where was it said?"),
            ],
        )
    }

    #[test]
    fn renders_cited_paragraphs_with_links_and_snapshot_note() {
        let t = sample();
        let items = [PackItem {
            transcript_id: "t1",
            transcript: &t,
        }];
        let pack = build_pack(
            &items,
            &PackOptions::new(PackTarget::ChatGptProject, "Research", "2026-12-23"),
        )
        .unwrap();
        assert_eq!(pack.files.len(), 1);
        let body = &pack.files[0].body;
        assert!(body.contains("Exported 2026-12-23. Transcripts added later are not included."));
        assert!(body.contains("How to cite"));
        assert!(body.contains(
            "[00:12] Speaker 1: We sold 1,250 units in 2025. That was 3.5% more. <https://www.youtube.com/watch?v=abc123&t=12s>"
        ));
        assert!(body.contains(
            "[01:20] Speaker 2: Where was it said? <https://www.youtube.com/watch?v=abc123&t=80s>"
        ));
        assert_eq!(pack.files[0].name, "01 Research - Interview.md");
        assert_eq!(pack.files[0].transcript_ids, vec!["t1".to_string()]);
    }

    #[test]
    fn unknown_hosts_keep_the_source_once_and_untimed_lines_use_pilcrow() {
        let t = transcript(
            "Notes",
            Some("https://example.test/v/1"),
            vec![
                segment(0, None, Some("Alice"), "First line."),
                segment(1, None, Some("Bob"), "Second line."),
            ],
        );
        let items = [PackItem {
            transcript_id: "t2",
            transcript: &t,
        }];
        let pack = build_pack(
            &items,
            &PackOptions::new(PackTarget::ClaudeProject, "Lib", "2026-12-23"),
        )
        .unwrap();
        let body = &pack.files[0].body;
        assert!(body.contains("Source: <https://example.test/v/1>"));
        assert!(body.contains("¶ 1. Speaker 1: First line."));
        assert!(body.contains("¶ 2. Speaker 2: Second line."));
        assert!(!body.contains("Alice"));
        assert!(!body.contains("t=0"));
    }

    #[test]
    fn merges_to_the_target_file_cap() {
        let many: Vec<CanonicalTranscript> = (0..30)
            .map(|i| {
                transcript(
                    &format!("Talk {i}"),
                    None,
                    vec![segment(0, Some(1), None, "Short words here.")],
                )
            })
            .collect();
        let ids: Vec<String> = (0..30).map(|i| format!("t{i}")).collect();
        let items: Vec<PackItem<'_>> = many
            .iter()
            .zip(&ids)
            .map(|(t, id)| PackItem {
                transcript_id: id,
                transcript: t,
            })
            .collect();
        let chatgpt = build_pack(
            &items,
            &PackOptions::new(PackTarget::ChatGptProject, "Lib", "2026-12-23"),
        )
        .unwrap();
        assert!(chatgpt.files.len() <= 25);
        let gemini = build_pack(&items, &PackOptions::new(PackTarget::Gemini, "Lib", "d")).unwrap();
        assert!(gemini.files.len() <= 10);
        let covered: usize = gemini.files.iter().map(|f| f.transcript_ids.len()).sum();
        assert_eq!(covered, 30);
        assert!(gemini.files[0].name.contains("part 1"));
        let notebook = build_pack(
            &items,
            &PackOptions::new(PackTarget::NotebookLm, "Lib", "d"),
        )
        .unwrap();
        assert_eq!(notebook.files.len(), 30);
        let claude = build_pack(
            &items,
            &PackOptions::new(PackTarget::ClaudeProject, "Lib", "d"),
        )
        .unwrap();
        assert_eq!(claude.files.len(), 30);
    }

    #[test]
    fn splits_long_transcripts_and_refuses_when_too_large() {
        let segments: Vec<CanonicalSegment> = (0..40)
            .map(|i| {
                segment(
                    i,
                    Some(u64::from(i) * 60),
                    Some("Speaker 1"),
                    "one two three four five six seven eight nine ten",
                )
            })
            .collect();
        let t = transcript("Long", None, segments);
        let items = [PackItem {
            transcript_id: "t1",
            transcript: &t,
        }];
        let mut options = PackOptions::new(PackTarget::ChatGptProject, "Lib", "d");
        options.max_words_per_file = 120;
        let pack = build_pack(&items, &options).unwrap();
        assert!(pack.files.len() > 1);
        assert!(pack.files.iter().all(|f| f.words <= 120 + 120));
        assert!(pack.files[0].body.contains("(part 1 of"));

        let mut tiny = PackOptions::new(PackTarget::Other { max_files: 2 }, "Lib", "d");
        tiny.max_words_per_file = 60;
        match build_pack(&items, &tiny) {
            Err(PackError::TooLarge { max_files, .. }) => assert_eq!(max_files, 2),
            other => panic!("expected TooLarge, got {other:?}"),
        }
        assert_eq!(build_pack(&[], &options), Err(PackError::Empty));
    }

    #[test]
    fn greek_header_and_safe_names() {
        let t = sample();
        let items = [PackItem {
            transcript_id: "t1",
            transcript: &t,
        }];
        let mut options = PackOptions::new(PackTarget::Gemini, "Έρευνα: CON?", "2026-12-23");
        options.language = PackLanguage::El;
        let pack = build_pack(&items, &options).unwrap();
        assert!(pack.files[0]
            .body
            .contains("Οι απομαγνητοφωνήσεις που προστέθηκαν αργότερα δεν περιλαμβάνονται."));
        assert!(!pack.files[0].name.contains(':'));
        assert!(!pack.files[0].name.contains('?'));
        assert_eq!(safe_file_stem("CON", 20), "_CON");
        assert_eq!(safe_file_stem("com1.txt", 20), "_com1.txt");
        assert_eq!(safe_file_stem("..  ", 20), "MuteScroll pack");
        assert_eq!(
            PackTarget::from_id("other", Some(7)),
            Some(PackTarget::Other { max_files: 7 })
        );
        assert_eq!(PackTarget::from_id("other", Some(0)), None);
        assert_eq!(PackTarget::from_id("nope", None), None);
    }

    #[test]
    fn writes_a_new_folder_each_time() {
        let root = std::env::temp_dir().join(format!(
            "msd-pack-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let t = sample();
        let items = [PackItem {
            transcript_id: "t1",
            transcript: &t,
        }];
        let pack = build_pack(
            &items,
            &PackOptions::new(PackTarget::ClaudeProject, "Lib", "d"),
        )
        .unwrap();
        let first = write_pack(&root, "MuteScroll pack Lib", &pack).unwrap();
        let second = write_pack(&root, "MuteScroll pack Lib", &pack).unwrap();
        assert_ne!(first, second);
        assert!(second.ends_with("MuteScroll pack Lib (2)"));
        let written = fs::read_to_string(first.join(&pack.files[0].name)).unwrap();
        assert_eq!(written, pack.files[0].body);
        assert!(fs::read_dir(&first).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".partial")));
        let _ = fs::remove_dir_all(root);
    }
}
