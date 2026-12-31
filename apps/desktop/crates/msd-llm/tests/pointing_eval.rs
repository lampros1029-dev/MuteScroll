//! Do the citations of saved answers point at the right passage and line? Offline: it reads
//! answers saved from the real app (question, answer, the passages the model read, gold lines)
//! and runs the app's own [`msd_llm::cite::repoint`] and [`msd_llm::focus::focus_cited_for`].
//!
//!     MSD_POINTING_ROWS=answers.json cargo test -p msd-llm --test pointing_eval -- --ignored --nocapture

use std::collections::BTreeMap;

use msd_llm::Lang;
use msd_types::api::AnswerSource;
use serde::Deserialize;

#[derive(Deserialize)]
struct Gold {
    start: f64,
    end: f64,
}

#[derive(Deserialize)]
struct Row {
    qid: String,
    lang: String,
    query: String,
    status: Option<String>,
    text: Option<String>,
    language: Option<String>,
    gold: Vec<Gold>,
    /// The title of each gold span's talk.
    titles: Vec<String>,
    full: Option<Vec<AnswerSource>>,
}

fn seconds(line: &str) -> Option<f64> {
    let inner = line.strip_prefix('[')?.split(']').next()?;
    inner.split(':').try_fold(0.0, |total, part| {
        Some(total * 60.0 + part.parse::<f64>().ok()?)
    })
}

#[derive(Default)]
struct Count {
    asked: usize,
    passage: usize,
    line: usize,
}

#[test]
#[ignore = "needs answers saved from the real app"]
fn citations_point_at_the_right_line() {
    let path = std::env::var("MSD_POINTING_ROWS").expect("MSD_POINTING_ROWS");
    let rows: Vec<Row> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut counts: BTreeMap<String, Count> = BTreeMap::new();
    for row in &rows {
        if row.status.as_deref() != Some("answered") {
            continue;
        }
        let answer = row.text.clone().unwrap_or_default();
        let mut sources = row.full.clone().unwrap_or_default();
        let lang = row
            .language
            .as_deref()
            .and_then(Lang::from_code)
            .unwrap_or(Lang::En);
        let fixed = msd_llm::cite::repoint(&answer, &sources, lang);
        let cited = msd_llm::verify::cited_sources(&fixed, sources.len());
        msd_llm::focus::focus_cited_for(&row.query, &fixed, &mut sources, &cited);
        let meant = |s: &AnswerSource, start: f64, end: f64| {
            let spans = row.gold.iter().zip(&row.titles);
            spans
                .filter(|(_, title)| **title == s.title)
                .any(|(g, _)| start < g.end && end >= g.start)
        };
        let own: Vec<&AnswerSource> = sources.iter().filter(|s| cited.contains(&s.n)).collect();
        let passage = own.iter().any(|s| {
            let mut times = s.text.lines().filter_map(seconds);
            let first = times.next().unwrap_or(0.0);
            meant(s, first, times.next_back().unwrap_or(first))
        });
        let at = |ms: Option<u64>| ms.unwrap_or(0) as f64 / 1000.0;
        // "Open at": the line itself, give or take the one before it.
        let line = own
            .iter()
            .any(|s| s.start_ms.is_some() && meant(s, at(s.start_ms), at(s.start_ms) + 1.0));
        for key in [row.lang.as_str(), "all"] {
            let count = counts.entry(key.to_string()).or_default();
            count.asked += 1;
            count.passage += usize::from(passage);
            count.line += usize::from(line);
        }
        if !line || fixed != answer {
            let places: Vec<String> = own
                .iter()
                .map(|s| format!("[{}] {}", s.n, s.timestamp))
                .collect();
            let gold: Vec<String> = row
                .gold
                .iter()
                .map(|g| format!("{}-{}", g.start, g.end))
                .collect();
            println!(
                "{} {:12} passage {passage} line {line} opens {} gold {} | {} → {}",
                if line { " " } else { "!" },
                row.qid,
                places.join(" "),
                gold.join(" "),
                row.query,
                fixed
                    .chars()
                    .take(220)
                    .collect::<String>()
                    .replace('\n', " ")
            );
        }
    }
    for (lang, c) in &counts {
        println!(
            "{lang:3} answers {:3} · right passage {:3} · opens at the right line {:3}",
            c.asked, c.passage, c.line
        );
    }
    assert!(!counts.is_empty(), "no answered row");
}
