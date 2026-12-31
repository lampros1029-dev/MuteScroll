//! Packing sources into the token budget (ULTRAPLAN §4.5): passages in rank order; each whole
//! window if it fits, else shrink back toward the hit lines, then to the best hit's own; stop at
//! the budget; never cut a sentence in the middle. Packed sources are renumbered 1..n.

use msd_types::api::AnswerSource;

use crate::prompt::source_block;

/// Split into sentences, keeping the end mark (`.`, `!`, `?`, `;`, `…`, Greek `;`).
pub fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    for (i, ch) in chars.iter().enumerate() {
        current.push(*ch);
        let end_mark = matches!(ch, '.' | '!' | '?' | ';' | '…' | '\u{037E}' | '\n');
        let next_is_space = chars.get(i + 1).is_none_or(|c| c.is_whitespace());
        if end_mark && next_is_space && !current.trim().is_empty() {
            out.push(std::mem::take(&mut current).trim().to_string());
        }
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

fn with_text(source: &AnswerSource, n: u32, text: &str) -> AnswerSource {
    AnswerSource {
        n,
        text: text.to_string(),
        ..source.clone()
    }
}

/// Pack sources. `count` returns exact tokens (the chat server's tokenizer).
pub fn pack_sources(
    sources: &[AnswerSource],
    budget_tokens: u32,
    max_passages: usize,
    count: &dyn Fn(&str) -> u32,
) -> Vec<AnswerSource> {
    let mut packed: Vec<AnswerSource> = Vec::new();
    let mut used = 0u32;
    for source in sources {
        if packed.len() >= max_passages {
            break;
        }
        let n = packed.len() as u32 + 1;
        let remaining = budget_tokens.saturating_sub(used);
        let mut candidates = vec![source.text.clone()];
        for smaller in [source.quote.trim(), source.best_quote.trim()] {
            if !smaller.is_empty() && candidates.last().is_some_and(|c| c.trim() != smaller) {
                candidates.push(smaller.to_string());
            }
        }
        let mut chosen: Option<(AnswerSource, u32)> = None;
        for text in &candidates {
            let item = with_text(source, n, text);
            let tokens = count(&source_block(&item));
            if tokens <= remaining {
                chosen = Some((item, tokens));
                break;
            }
        }
        if chosen.is_none() {
            // Keep whole leading sentences of the smallest part that still fit.
            let sentences = split_sentences(candidates.last().map_or("", String::as_str));
            let mut best: Option<(AnswerSource, u32)> = None;
            for take in 1..=sentences.len() {
                let text = sentences[..take].join(" ");
                let item = with_text(source, n, &text);
                let tokens = count(&source_block(&item));
                if tokens <= remaining {
                    best = Some((item, tokens));
                } else {
                    break;
                }
            }
            chosen = best;
        }
        match chosen {
            Some((item, tokens)) => {
                used += tokens;
                packed.push(item);
            }
            None => break,
        }
    }
    packed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::estimate_tokens;

    fn src(n: u32, text: &str, quote: &str) -> AnswerSource {
        AnswerSource {
            n,
            transcript_id: "t".into(),
            title: "Talk".into(),
            timestamp: "[00:10]".into(),
            text: text.into(),
            quote: quote.into(),
            ..AnswerSource::default()
        }
    }

    #[test]
    fn renumbers_in_rank_order_and_respects_the_passage_cap() {
        let sources = vec![
            src(7, "First.", ""),
            src(3, "Second.", ""),
            src(9, "Third.", ""),
        ];
        let packed = pack_sources(&sources, 10_000, 2, &estimate_tokens);
        assert_eq!(packed.len(), 2);
        assert_eq!(packed[0].n, 1);
        assert_eq!(packed[0].text, "First.");
        assert_eq!(packed[1].n, 2);
        assert_eq!(packed[1].text, "Second.");
    }

    #[test]
    fn shrinks_to_the_hit_lines_then_to_whole_sentences() {
        let window = format!(
            "{} The hit sentence. {}",
            "Before. ".repeat(40),
            "After. ".repeat(40)
        );
        let sources = vec![src(
            1,
            &window,
            "The hit sentence. And a second one. And a third one.",
        )];
        let whole = estimate_tokens(&source_block(&sources[0]));
        let packed = pack_sources(&sources, whole - 1, 4, &estimate_tokens);
        assert_eq!(packed[0].text, sources[0].quote);
        let quote_only = with_text(&sources[0], 1, &sources[0].quote);
        let tight = estimate_tokens(&source_block(&quote_only)) - 1;
        let packed = pack_sources(&sources, tight, 4, &estimate_tokens);
        assert_eq!(packed[0].text, "The hit sentence. And a second one.");
        assert!(packed[0].text.ends_with('.'));
    }

    #[test]
    fn a_source_of_several_hits_shrinks_to_the_best_one_wherever_it_was_said() {
        let best = "[24:10] The price went up to 3.20 euros. Nobody expected that.";
        let quote = format!("{}\n{best}", "[23:00] Something about bread. ".repeat(30));
        let source = AnswerSource {
            best_quote: best.into(),
            ..src(1, &format!("Before.\n{quote}\nAfter."), &quote)
        };
        let whole = estimate_tokens(&source_block(&with_text(&source, 1, &quote)));
        let packed = pack_sources(std::slice::from_ref(&source), whole, 4, &estimate_tokens);
        assert_eq!(packed[0].text, quote);
        let packed = pack_sources(
            std::slice::from_ref(&source),
            whole - 1,
            4,
            &estimate_tokens,
        );
        assert_eq!(packed[0].text, best);
        let tight = estimate_tokens(&source_block(&with_text(&source, 1, best))) - 1;
        let packed = pack_sources(std::slice::from_ref(&source), tight, 4, &estimate_tokens);
        assert_eq!(packed[0].text, "[24:10] The price went up to 3.20 euros.");
    }

    #[test]
    fn stops_at_the_budget() {
        let sources = vec![
            src(1, &"Long sentence here. ".repeat(30), ""),
            src(2, "Short.", ""),
        ];
        let packed = pack_sources(&sources, 12, 4, &estimate_tokens);
        assert_eq!(packed.len(), 1);
        assert_eq!(packed[0].text, "Long sentence here.");
        assert!(pack_sources(&sources, 5, 4, &estimate_tokens).is_empty());
        assert_eq!(
            split_sentences("Τι; Ναι. 3.5 μέτρα!"),
            vec!["Τι;", "Ναι.", "3.5 μέτρα!"]
        );
    }
}
