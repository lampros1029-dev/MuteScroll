//! Citations, snippets and passages. Display text is always verbatim from the database; only
//! labels (`[12:34]`, `Speaker N:`) are added.

use msd_index::chunk::{estimate_tokens, long_segment_pieces};
use msd_index::{ChunkRow, SqliteStore};
use msd_retrieve::expand::{expand_window, merge_windows, RankedWindow, Window, WindowParams};
use msd_retrieve::snippet::query_biased_snippet;
use msd_retrieve::{citation_line, citation_link, in_app_seek, segment_label};
use msd_types::api::{AnswerSource, Passage, SearchHit, Segment};
use msd_types::{CanonicalSegment, IndexedChunk, TimeQuality};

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
    // A line without a time has the one of the last timed line before it, never of a later one.
    let start = segments[..=first].iter().rev().find_map(|s| s.start_ms);
    let end = start.and_then(|_| {
        segments[last]
            .end_ms
            .or(segments[last].start_ms)
            .or(chunk.end_ms)
    });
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
        score: candidate.score,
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
        (None, _) => {
            let mut segments = store.segments_range(
                &chunk.transcript_id,
                Some((
                    chunk.seg_from.saturating_sub(3),
                    chunk.seg_to.saturating_add(3),
                )),
            )?;
            // A timed line around these would lend them its time.
            let timed = |s: &CanonicalSegment| s.start_ms.is_some();
            let to = segments
                .iter()
                .position(|s| s.idx > chunk.seg_to && timed(s))
                .unwrap_or(segments.len());
            segments.truncate(to);
            let from = segments
                .iter()
                .rposition(|s| s.idx < chunk.seg_from && timed(s))
                .map_or(0, |at| at + 1);
            segments.drain(..from);
            segments
        }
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

/// One line of a passage: a segment, or the part of an over-long one that a hit is about.
struct PassageLine {
    segment: CanonicalSegment,
    /// The hits' own words in this line, each with its own time (empty for context lines).
    quotes: Vec<CanonicalSegment>,
    /// The ranks of those hits.
    hits: Vec<usize>,
    /// The line holds the beginning of its segment, and the end of it.
    starts: bool,
    ends: bool,
}

/// The run of consecutive `pieces` of segment `idx` that `chunk` is made of: the longest one in
/// its text, at the edge of the segment where the chunk goes on in the neighbouring one, and
/// nearest to the chunk's own time when the same words are said twice.
fn run_in_chunk(
    pieces: &[String],
    idx: u32,
    chunk: &IndexedChunk,
    time_at: &dyn Fn(usize) -> Option<u64>,
) -> Option<(usize, usize)> {
    let last = pieces.len().checked_sub(1)?;
    let mut best: Option<(usize, usize, usize, u64)> = None;
    for from in 0..=last {
        if from > 0 && chunk.seg_from < idx {
            break;
        }
        if !chunk.text.contains(pieces[from].as_str()) {
            continue;
        }
        let mut text = pieces[from].clone();
        let mut to = from;
        while to < last {
            let longer = format!("{text} {}", pieces[to + 1]);
            if !chunk.text.contains(&longer) {
                break;
            }
            text = longer;
            to += 1;
        }
        if to < last && chunk.seg_to > idx {
            continue;
        }
        let away = match (time_at(from), chunk.start_ms) {
            (Some(at), Some(start)) if chunk.seg_from == idx => at.abs_diff(start),
            _ => 0,
        };
        if best.is_none_or(|(_, _, len, off)| text.len() > len || (text.len() == len && away < off))
        {
            best = Some((from, to, text.len(), away));
        }
    }
    best.map(|(from, to, _, _)| (from, to))
}

/// The lines of a passage around its `hits` (rank and row, best first). A segment longer than a
/// chunk (a transcript pasted as one paragraph) is cut to one line per hit: the hit's sentences
/// and, up to `token_budget` tokens, the ones around it that belong to none of the transcript's
/// other hits (`all`). Without this the passage would be the whole talk.
fn passage_lines(
    segments: Vec<CanonicalSegment>,
    hits: &[(usize, &ChunkRow)],
    all: &[&ChunkRow],
    language: Option<&str>,
    token_budget: u32,
) -> Vec<PassageLine> {
    let holds = |row: &ChunkRow, idx: u32| idx >= row.chunk.seg_from && idx <= row.chunk.seg_to;
    let mut out = Vec::with_capacity(segments.len());
    for segment in segments {
        let here: Vec<(usize, &ChunkRow)> = hits
            .iter()
            .copied()
            .filter(|(_, row)| holds(row, segment.idx))
            .collect();
        let Some(pieces) = long_segment_pieces(&segment.text, language) else {
            let quotes = if here.is_empty() {
                Vec::new()
            } else {
                vec![segment.clone()]
            };
            out.push(PassageLine {
                segment,
                quotes,
                hits: here.iter().map(|(rank, _)| *rank).collect(),
                starts: true,
                ends: true,
            });
            continue;
        };
        let last = pieces.len() - 1;
        let sizes: Vec<u32> = pieces
            .iter()
            .map(|p| estimate_tokens(p, language))
            .collect();
        let chars: Vec<usize> = pieces.iter().map(|p| p.chars().count()).collect();
        let total: usize = chars.iter().sum::<usize>().max(1);
        // The time of a sentence inside a long segment is its share of the segment, as in the
        // chunker.
        let time_at = |piece: usize| match (segment.start_ms, segment.end_ms) {
            (Some(start), Some(end)) if end > start => {
                let share = chars[..piece].iter().sum::<usize>() as f64 / total as f64;
                Some(start + (share * (end - start) as f64).round() as u64)
            }
            _ => None,
        };
        let cut = |from: usize, to: usize| {
            let text = pieces[from..=to].join(" ");
            let timed = time_at(from);
            CanonicalSegment {
                idx: segment.idx,
                start_ms: timed.or(segment.start_ms),
                end_ms: time_at(to + 1).or(segment.end_ms),
                speaker: segment.speaker.clone(),
                time_quality: if timed.is_some() {
                    TimeQuality::Interpolated
                } else {
                    segment.time_quality
                },
                uncertain: segment
                    .uncertain
                    .iter()
                    .filter(|span| text.contains(&span.text))
                    .cloned()
                    .collect(),
                text,
            }
        };

        let mut taken = vec![false; pieces.len()];
        for row in all.iter().filter(|row| holds(row, segment.idx)) {
            if let Some((from, to)) = run_in_chunk(&pieces, segment.idx, &row.chunk, &time_at) {
                taken[from..=to].fill(true);
            }
        }
        // (the hit's sentences, the line around them, the ranks)
        type Run = ((usize, usize), (usize, usize), Vec<usize>);
        let mut runs: Vec<Run> = Vec::new();
        for (rank, row) in &here {
            if let Some(core) = run_in_chunk(&pieces, segment.idx, &row.chunk, &time_at) {
                match runs.iter_mut().find(|(known, _, _)| *known == core) {
                    Some((_, _, ranks)) => ranks.push(*rank),
                    None => runs.push((core, core, vec![*rank])),
                }
            }
        }
        // Only context: its beginning is enough.
        let context_only = runs.is_empty();
        if context_only {
            runs.push(((0, 0), (0, 0), Vec::new()));
        }
        for (_, (from, to), _) in &mut runs {
            let mut used: u32 = sizes[*from..=*to].iter().sum();
            loop {
                let before = used;
                if *to < last && !taken[*to + 1] && used + sizes[*to + 1] <= token_budget {
                    *to += 1;
                    taken[*to] = true;
                    used += sizes[*to];
                }
                if *from > 0 && !taken[*from - 1] && used + sizes[*from - 1] <= token_budget {
                    *from -= 1;
                    taken[*from] = true;
                    used += sizes[*from];
                }
                if used == before {
                    break;
                }
            }
        }
        runs.sort_by_key(|(_, (from, _), _)| *from);
        for (core, (from, to), ranks) in runs {
            out.push(PassageLine {
                segment: cut(from, to),
                quotes: if context_only {
                    Vec::new()
                } else {
                    vec![cut(core.0, core.1)]
                },
                hits: ranks,
                starts: from == 0,
                ends: to == last,
            });
        }
    }
    out
}

/// The lines in groups that read on without a gap, best hit first; each group is one passage.
/// Ordinary segments form one group, but text above the first time and the timed lines after it
/// are two: a passage has one time. Groups that hold no hit are left out.
fn without_gaps(lines: Vec<PassageLine>) -> Vec<Vec<PassageLine>> {
    let times_begin = |group: &[PassageLine], line: &PassageLine| {
        line.segment.start_ms.is_some()
            && group.iter().all(|l| l.segment.start_ms.is_none())
            // One passage of an older version may hold both; it stays whole.
            && !group.iter().flat_map(|l| &l.hits).any(|hit| line.hits.contains(hit))
    };
    let mut groups: Vec<Vec<PassageLine>> = Vec::new();
    for line in lines {
        match groups.last_mut() {
            Some(group)
                if line.starts
                    && group.last().is_some_and(|l| l.ends)
                    && !times_begin(group, &line) =>
            {
                group.push(line)
            }
            _ => groups.push(vec![line]),
        }
    }
    let best = |group: &Vec<PassageLine>| group.iter().flat_map(|l| l.hits.iter().copied()).min();
    groups.retain(|group| best(group).is_some());
    groups.sort_by_key(best);
    groups
}

/// The passage made of `lines`, from the transcript of `row`.
fn passage_of(
    lines: &[PassageLine],
    row: &ChunkRow,
    ids: Vec<String>,
    range: Window,
    score: f64,
) -> Passage {
    let segments: Vec<&CanonicalSegment> = lines.iter().map(|l| &l.segment).collect();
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
    let quoted = |of: &dyn Fn(&PassageLine) -> bool| {
        lines
            .iter()
            .filter(|line| of(line))
            .flat_map(|line| line.quotes.iter().map(|q| segment_line(q, total)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let best = lines.iter().flat_map(|l| l.hits.iter().copied()).min();
    let quote = quoted(&|_| true);
    let best_quote = quoted(&|line| best.is_some_and(|rank| line.hits.contains(&rank)));
    let mut uncertain_words: Vec<String> = Vec::new();
    for span in segments.iter().flat_map(|s| s.uncertain.iter()) {
        if !uncertain_words.contains(&span.text) {
            uncertain_words.push(span.text.clone());
        }
    }
    let injection_flag = segments
        .iter()
        .any(|s| msd_index::injection::looks_like_injection(&s.text));
    Passage {
        ids,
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
        best_quote,
        score,
    }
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
    let lines = passage_lines(
        store.segments_range(&row.chunk.transcript_id, Some((range.from, range.to)))?,
        &[(0, row)],
        &[row],
        row.language.as_deref(),
        window.token_budget,
    );
    let lines = without_gaps(lines).into_iter().next().unwrap_or_default();
    Ok(passage_of(&lines, row, ids.to_vec(), range, score))
}

/// The sources for ranked hits, best first. Windows of one transcript merge when they overlap or
/// sit within 30 s, except where a long paragraph lies between them.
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
    let mut out: Vec<(usize, Passage)> = Vec::new();
    for merged in merge_windows(windows) {
        let ranked: Vec<(usize, &ChunkRow)> =
            merged.hits.iter().map(|i| (*i, &hits[*i].row)).collect();
        let row = ranked[0].1;
        let all: Vec<&ChunkRow> = hits
            .iter()
            .map(|hit| &hit.row)
            .filter(|other| other.chunk.transcript_id == row.chunk.transcript_id)
            .collect();
        let range = merged.window;
        let lines = passage_lines(
            store.segments_range(&row.chunk.transcript_id, Some((range.from, range.to)))?,
            &ranked,
            &all,
            row.language.as_deref(),
            window.token_budget,
        );
        for group in without_gaps(lines) {
            let mut ranks: Vec<usize> = group.iter().flat_map(|l| l.hits.clone()).collect();
            ranks.sort_unstable();
            ranks.dedup();
            let ids = ranks
                .iter()
                .map(|i| hits[*i].row.chunk.public_id.clone())
                .collect();
            let best = hits[ranks[0]];
            out.push((
                ranks[0],
                passage_of(&group, &best.row, ids, range, best.score),
            ));
        }
    }
    out.sort_by_key(|(rank, _)| *rank);
    Ok(out.into_iter().map(|(_, passage)| passage).collect())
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
        best_quote: passage.best_quote.clone(),
        citation: passage.citation.clone(),
        source_url: (passage.link_kind == "source").then(|| passage.link.clone()),
        open_url: passage.open_url.clone(),
        injection_flag: passage.injection_flag,
        has_uncertain: passage.has_uncertain,
        uncertain_words: passage.uncertain_words.clone(),
        score: passage.score,
    }
}
