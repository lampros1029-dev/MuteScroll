//! Citations, snippets and passages. Display text is always verbatim from the database; only
//! labels (`[12:34]`, `Speaker N:`) are added.

use msd_index::chunk::estimate_tokens;
use msd_index::{ChunkRow, SqliteStore};
use msd_retrieve::expand::{expand_window, merge_windows, RankedWindow, Window, WindowParams};
use msd_retrieve::snippet::query_biased_snippet;
use msd_retrieve::{citation_line, citation_link, in_app_seek, segment_label};
use msd_types::api::{AnswerSource, Passage, SearchHit, Segment};
use msd_types::CanonicalSegment;

use crate::engine::{Candidate, PassageWindow};

pub const SNIPPET_CHARS: usize = 1_200;

/// Duration used to pick `[MM:SS]` or `[HH:MM:SS]`: the export's duration, else the latest time.
pub(crate) fn total_seconds(duration_s: Option<f64>, end_ms: Option<u64>) -> f64 {
    let end = end_ms.map(|ms| ms as f64 / 1000.0).unwrap_or(0.0);
    duration_s.unwrap_or(0.0).max(end)
}

/// Segment span the snippet covers, tighter than the chunk's span. The chunk text is its
/// segments joined by one space, so the snippet's byte offsets map straight to segments.
fn snippet_span(
    store: &SqliteStore,
    row: &ChunkRow,
    snippet: &str,
) -> Option<(u32, u32, Option<u64>, Option<u64>)> {
    let chunk = &row.chunk;
    if chunk.seg_from == chunk.seg_to {
        return None;
    }
    let segments = store
        .segments_range(&chunk.transcript_id, Some((chunk.seg_from, chunk.seg_to)))
        .ok()?;
    let joined = segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if joined != chunk.text {
        return None;
    }
    let snippet = snippet.trim();
    let head: String = snippet.chars().take(60).collect();
    let start_byte = chunk.text.find(head.as_str())?;
    let end_byte = start_byte + snippet.len().min(chunk.text.len() - start_byte);
    let mut offset = 0usize;
    let (mut first, mut last) = (None, None);
    for (index, segment) in segments.iter().enumerate() {
        let seg_end = offset + segment.text.len();
        if first.is_none() && start_byte < seg_end {
            first = Some(index);
        }
        if end_byte > offset {
            last = Some(index);
        }
        offset = seg_end + 1;
    }
    let (first, last) = (first?, last?.max(first?));
    let start = segments[first].start_ms.or(chunk.start_ms);
    let end = segments[last]
        .end_ms
        .or(segments[last].start_ms)
        .or(chunk.end_ms);
    Some((segments[first].idx, segments[last].idx, start, end))
}

pub(crate) fn search_hit_from_candidate(
    store: &SqliteStore,
    candidate: &Candidate,
    also_in: &[String],
    query: &str,
) -> SearchHit {
    let row = &candidate.row;
    let chunk = &row.chunk;
    let snippet = query_biased_snippet(&chunk.text, query, row.language.as_deref(), SNIPPET_CHARS);
    // Tighten to the snippet's lines only when it matched query words; a dense-only hit keeps
    // the whole chunk span, because we cannot tell which line matched.
    let tightened = if candidate.coverage > 0.0 {
        snippet_span(store, row, &snippet)
    } else {
        None
    };
    let (seg_from, seg_to, start_ms, end_ms) =
        tightened.unwrap_or((chunk.seg_from, chunk.seg_to, chunk.start_ms, chunk.end_ms));
    let total = total_seconds(row.duration_s, chunk.end_ms);
    let timestamp = segment_label(start_ms, seg_from, total);
    let end_timestamp = match end_ms {
        Some(ms) if start_ms.is_some() => segment_label(Some(ms), seg_to, total),
        _ => segment_label(None, seg_to, total),
    };
    let (link, kind) = citation_link(row.source_url.as_deref(), &chunk.transcript_id, start_ms);
    SearchHit {
        id: chunk.public_id.clone(),
        transcript_id: chunk.transcript_id.clone(),
        timestamp: timestamp.clone(),
        text: snippet,
        title: row.title.clone(),
        start_ms,
        end_ms,
        citation: citation_line(&row.title, &timestamp, &end_timestamp),
        end_timestamp,
        link,
        link_kind: kind.to_string(),
        open_url: in_app_seek(&chunk.transcript_id, start_ms),
        speakers: chunk.speakers.clone(),
        language: row.language.clone(),
        score: candidate.ce.map(f64::from).unwrap_or(candidate.rrf),
        term_coverage: candidate.coverage,
        bm25_rank: candidate.bm25_rank,
        dense_rank: candidate.dense_rank,
        dense_cosine: candidate.cos,
        rerank_score: candidate.ce,
        also_in: also_in.to_vec(),
        has_uncertain: chunk.has_uncertain,
        injection_flag: chunk.injection_flag,
    }
}

/// Segment as the UI and MCP see it.
pub(crate) fn api_segment(segment: &CanonicalSegment, total: f64) -> Segment {
    Segment {
        idx: segment.idx,
        start_ms: segment.start_ms,
        end_ms: segment.end_ms,
        speaker: segment.speaker.clone(),
        text: segment.text.clone(),
        timestamp: segment_label(segment.start_ms, segment.idx, total),
        time_quality: segment.time_quality.as_str().to_string(),
        uncertain_words: segment
            .uncertain
            .iter()
            .map(|span| span.text.clone())
            .collect(),
    }
}

/// `[mm:ss] Speaker N: text` (the speaker label only when the export had one).
pub(crate) fn segment_line(segment: &CanonicalSegment, total: f64) -> String {
    let label = segment_label(segment.start_ms, segment.idx, total);
    match &segment.speaker {
        Some(speaker) => format!("{label} {speaker}: {}", segment.text),
        None => format!("{label} {}", segment.text),
    }
}

/// The window around one chunk, and the neighbourhood it was cut from.
fn window_for(
    store: &SqliteStore,
    row: &ChunkRow,
    window: PassageWindow,
) -> Result<Window, String> {
    let chunk = &row.chunk;
    if window.token_budget == 0 {
        return Ok(Window {
            from: chunk.seg_from,
            to: chunk.seg_to,
        });
    }
    let context_ms = u64::from(window.context_seconds) * 1000;
    let neighbourhood = match (chunk.start_ms, chunk.end_ms) {
        (Some(start), end) => {
            let end = end.unwrap_or(start);
            let mut segments = store.segments_in_time(
                &chunk.transcript_id,
                start.saturating_sub(context_ms),
                end.saturating_add(context_ms),
            )?;
            // Hit segments always belong, even with odd timestamps.
            let hit =
                store.segments_range(&chunk.transcript_id, Some((chunk.seg_from, chunk.seg_to)))?;
            for segment in hit {
                if !segments.iter().any(|s| s.idx == segment.idx) {
                    segments.push(segment);
                }
            }
            segments.sort_by_key(|s| s.idx);
            segments
        }
        (None, _) => store.segments_range(
            &chunk.transcript_id,
            Some((
                chunk.seg_from.saturating_sub(3),
                chunk.seg_to.saturating_add(3),
            )),
        )?,
    };
    let language = row.language.clone();
    let estimate = move |text: &str| estimate_tokens(text, language.as_deref());
    let hit_tokens: u32 = neighbourhood
        .iter()
        .filter(|s| s.idx >= chunk.seg_from && s.idx <= chunk.seg_to)
        .map(|s| estimate(&s.text))
        .sum();
    Ok(expand_window(
        &neighbourhood,
        chunk.seg_from,
        chunk.seg_to,
        WindowParams {
            context_ms,
            token_budget: window.token_budget.max(hit_tokens),
        },
        &estimate,
    ))
}

/// Build the passage for `[from, to]` of one transcript; `hit_ranges` mark the quoted lines.
fn passage_from_range(
    store: &SqliteStore,
    row: &ChunkRow,
    range: Window,
    ids: &[String],
    hit_ranges: &[(u32, u32)],
    score: f64,
) -> Result<Passage, String> {
    let segments = store.segments_range(&row.chunk.transcript_id, Some((range.from, range.to)))?;
    let last_end = segments.iter().rev().find_map(|s| s.end_ms.or(s.start_ms));
    let total = total_seconds(row.duration_s, last_end);
    let start_ms = segments.iter().find_map(|s| s.start_ms);
    let end_ms = last_end;
    let first_idx = segments.first().map(|s| s.idx).unwrap_or(range.from);
    let last_idx = segments.last().map(|s| s.idx).unwrap_or(range.to);
    let timestamp = segment_label(start_ms, first_idx, total);
    let end_timestamp = segment_label(
        if start_ms.is_some() { end_ms } else { None },
        last_idx,
        total,
    );
    let (link, kind) = citation_link(
        row.source_url.as_deref(),
        &row.chunk.transcript_id,
        start_ms,
    );
    let in_hit = |idx: u32| hit_ranges.iter().any(|(a, b)| idx >= *a && idx <= *b);
    let mut speakers: Vec<String> = Vec::new();
    for segment in &segments {
        if let Some(speaker) = &segment.speaker {
            if !speakers.contains(speaker) {
                speakers.push(speaker.clone());
            }
        }
    }
    let text = segments
        .iter()
        .map(|s| segment_line(s, total))
        .collect::<Vec<_>>()
        .join("\n");
    let quote = segments
        .iter()
        .filter(|s| in_hit(s.idx))
        .map(|s| segment_line(s, total))
        .collect::<Vec<_>>()
        .join("\n");
    let mut uncertain_words: Vec<String> = Vec::new();
    for span in segments.iter().flat_map(|s| s.uncertain.iter()) {
        if !uncertain_words.contains(&span.text) {
            uncertain_words.push(span.text.clone());
        }
    }
    let injection_flag = segments
        .iter()
        .any(|s| msd_index::injection::looks_like_injection(&s.text));
    Ok(Passage {
        ids: ids.to_vec(),
        transcript_id: row.chunk.transcript_id.clone(),
        title: row.title.clone(),
        start_ms,
        end_ms,
        citation: citation_line(&row.title, &timestamp, &end_timestamp),
        timestamp,
        end_timestamp,
        link,
        link_kind: kind.to_string(),
        open_url: in_app_seek(&row.chunk.transcript_id, start_ms),
        source_url: row.source_url.clone(),
        language: row.language.clone(),
        speakers,
        est_tokens: estimate_tokens(&text, row.language.as_deref()),
        has_uncertain: !uncertain_words.is_empty(),
        uncertain_words,
        injection_flag,
        segments: segments.iter().map(|s| api_segment(s, total)).collect(),
        text,
        quote,
        score,
    })
}

/// Passage around one chunk (`get_passage`, closest passages, summaries).
pub(crate) fn build_passage(
    store: &SqliteStore,
    row: &ChunkRow,
    ids: &[String],
    window: PassageWindow,
    score: f64,
) -> Result<Passage, String> {
    let range = window_for(store, row, window)?;
    passage_from_range(
        store,
        row,
        range,
        ids,
        &[(row.chunk.seg_from, row.chunk.seg_to)],
        score,
    )
}

/// Windows for ranked hits, merged per transcript when they overlap or sit within 30 s.
pub(crate) fn merged_passages(
    store: &SqliteStore,
    hits: &[&Candidate],
    window: PassageWindow,
) -> Result<Vec<Passage>, String> {
    let mut windows = Vec::with_capacity(hits.len());
    for (index, hit) in hits.iter().enumerate() {
        let range = window_for(store, &hit.row, window)?;
        let bounds =
            store.segments_range(&hit.row.chunk.transcript_id, Some((range.from, range.to)))?;
        windows.push(RankedWindow {
            transcript_id: hit.row.chunk.transcript_id.clone(),
            window: range,
            start_ms: bounds.iter().find_map(|s| s.start_ms),
            end_ms: bounds.iter().rev().find_map(|s| s.end_ms.or(s.start_ms)),
            hits: vec![index],
        });
    }
    let mut out = Vec::new();
    for merged in merge_windows(windows) {
        let best = hits[merged.hits[0]];
        let ids: Vec<String> = merged
            .hits
            .iter()
            .map(|i| hits[*i].row.chunk.public_id.clone())
            .collect();
        let ranges: Vec<(u32, u32)> = merged
            .hits
            .iter()
            .map(|i| (hits[*i].row.chunk.seg_from, hits[*i].row.chunk.seg_to))
            .collect();
        let score = best.ce.map(f64::from).unwrap_or(best.rrf);
        out.push(passage_from_range(
            store,
            &best.row,
            merged.window,
            &ids,
            &ranges,
            score,
        )?);
    }
    Ok(out)
}

/// L3's numbered source from a passage. `source_url` is the seek link only when the host has a
/// known seek form; `open_url` always opens the in-app reader.
pub(crate) fn answer_source_from_passage(n: u32, passage: &Passage) -> AnswerSource {
    AnswerSource {
        n,
        chunk_id: passage.ids.first().cloned().unwrap_or_default(),
        transcript_id: passage.transcript_id.clone(),
        title: passage.title.clone(),
        start_ms: passage.start_ms,
        end_ms: passage.end_ms,
        timestamp: passage.timestamp.clone(),
        end_timestamp: passage.end_timestamp.clone(),
        speakers: passage.speakers.clone(),
        language: passage.language.clone(),
        text: passage.text.clone(),
        quote: passage.quote.clone(),
        citation: passage.citation.clone(),
        source_url: (passage.link_kind == "source").then(|| passage.link.clone()),
        open_url: passage.open_url.clone(),
        injection_flag: passage.injection_flag,
        has_uncertain: passage.has_uncertain,
        uncertain_words: passage.uncertain_words.clone(),
        score: passage.score,
    }
}
