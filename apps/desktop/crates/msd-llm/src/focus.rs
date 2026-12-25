//! Point each cited source at the line the answer actually used.
//!
//! A source is a passage window of about ±45 s (often several merged hits), so its first line can
//! sit well before the cited moment: "Open at 00:00" for a line said at 00:38. After the answer
//! is written, each cited `[n]` is matched to the line in its passage that shares the most words
//! and numbers with the sentences citing it. The quote becomes that line plus one line on each
//! side, and the timestamp, reader link and source link move to it. A number of the answer that
//! was said elsewhere in the passage brings its own line along. The window the model read (`text`)
//! is kept, so the rest can still be shown.

use msd_normalize::noise::is_stopword;
use msd_normalize::{normalize_text, stem_token, tokens};
use msd_types::api::AnswerSource;

use crate::verify::citation_numbers;

/// Lines on each side of the cited line that stay in the quote.
const CONTEXT_LINES: usize = 1;
/// Lines from elsewhere in the passage that join the quote for the numbers they hold.
const NUMBER_LINES: usize = 3;

/// Focus every cited source on its best-matching line. Sources the answer does not cite, and
/// sources where no line shares a word with the citing sentences, are left as they are.
pub fn focus_cited(answer: &str, sources: &mut [AnswerSource], cited: &[u32]) {
    focus_cited_for("", answer, sources, cited);
}

/// [`focus_cited`], with the question's words counted twice as much as the answer's. When an
/// answer cites one long passage for several sentences, "Open at" then goes to the line that
/// answers the question, not to the line a later sentence paraphrased (answer eval, 24 Dec:
/// "monthly churn 3.5%" opened at the next line, about cancellations).
pub fn focus_cited_for(question: &str, answer: &str, sources: &mut [AnswerSource], cited: &[u32]) {
    for source in sources.iter_mut().filter(|s| cited.contains(&s.n)) {
        let claim = citing_text(answer, source.n as usize);
        if !claim.trim().is_empty() {
            focus_source(source, &claim, question);
        }
    }
}

/// The sentences of `answer` that cite `[n]`.
fn citing_text(answer: &str, n: usize) -> String {
    sentences(answer)
        .into_iter()
        .filter(|sentence| citation_numbers(sentence).contains(&n))
        .collect::<Vec<_>>()
        .join(" ")
}

fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    for (i, ch) in text.char_indices() {
        let end_of_sentence = matches!(ch, '.' | '!' | '?' | ';' | '\n')
            && bytes
                .get(i + ch.len_utf8())
                .is_none_or(|next| next.is_ascii_whitespace() || *next == b'[');
        if end_of_sentence {
            // Keep a citation that follows the full stop ("… 75%. [1]") with its sentence.
            let mut end = i + ch.len_utf8();
            let rest = &text[end..];
            let trimmed = rest.trim_start();
            if trimmed.starts_with('[') {
                if let Some(close) = trimmed.find(']') {
                    end += rest.len() - trimmed.len() + close + 1;
                }
            }
            if end > start {
                out.push(&text[start..end]);
            }
            start = end;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Content words (stemmed) and numbers of a text, normalized (accents, case).
pub(crate) fn words(text: &str, language: Option<&str>) -> Vec<String> {
    tokens(&normalize_text(text, language))
        .into_iter()
        .filter(|t| t.chars().any(|c| c.is_ascii_digit()) || t.chars().count() >= 3)
        .filter(|t| !is_stopword(t, language))
        .map(|t| stem_token(&t, language))
        .collect()
}

/// The claim without its `[1]`, `[1, 2]` markers (their digits are not content).
fn without_markers(claim: &str) -> String {
    let mut out = String::with_capacity(claim.len());
    let mut rest = claim;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open..];
        match after.find(']') {
            Some(close)
                if after[1..close]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ',' || c == ' ' || c == '-') =>
            {
                out.push(' ');
                rest = &after[close + 1..];
            }
            _ => {
                out.push('[');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A passage line's spoken words: no `[mm:ss]` or `¶ n, no timestamp` label, no `Speaker N:`.
fn spoken(line: &str) -> &str {
    let mut rest = line.trim_start();
    if let Some(label) = line_label(rest) {
        rest = &rest[label.len()..];
    } else if let Some(after) = rest.strip_prefix('¶') {
        rest = after
            .split_once("no timestamp")
            .map(|(_, r)| r)
            .unwrap_or(after);
    }
    let rest = rest.trim_start();
    // Speakers are only ever "Speaker N".
    if let Some((head, tail)) = rest.split_once(':') {
        let label = head.trim();
        if label
            .strip_prefix("Speaker ")
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        {
            return tail;
        }
    }
    rest
}

/// `[mm:ss]` or `[h:mm:ss]` at the start of a passage line, in seconds.
fn line_seconds(line: &str) -> Option<u64> {
    let inner = line.strip_prefix('[')?.split(']').next()?;
    let mut total = 0u64;
    let mut parts = 0;
    for part in inner.split(':') {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        total = total * 60 + part.parse::<u64>().ok()?;
        parts += 1;
    }
    (2..=3).contains(&parts).then_some(total)
}

/// The `[…]` label at the start of a line.
fn line_label(line: &str) -> Option<&str> {
    line.starts_with('[')
        .then(|| line.find(']').map(|end| &line[..=end]))
        .flatten()
}

/// Replace the seconds of a `t=` parameter (`t=38`, `t=38s`) in a link.
fn with_seconds(link: &str, seconds: u64) -> String {
    let mut out = String::with_capacity(link.len() + 4);
    let mut rest = link;
    while let Some(at) = rest.find("t=") {
        let before = rest[..at].chars().last();
        let digits: usize = rest[at + 2..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if matches!(before, Some('?' | '&' | '#')) && digits > 0 {
            out.push_str(&rest[..at + 2]);
            out.push_str(&seconds.to_string());
            rest = &rest[at + 2 + digits..];
        } else {
            out.push_str(&rest[..at + 2]);
            rest = &rest[at + 2..];
        }
    }
    out.push_str(rest);
    out
}

fn focus_source(source: &mut AnswerSource, claim: &str, question: &str) {
    let language = source.language.clone();
    let lines: Vec<&str> = source
        .text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    if lines.len() <= 1 + 2 * CONTEXT_LINES {
        return;
    }
    let wanted = words(&without_markers(claim), language.as_deref());
    if wanted.is_empty() {
        return;
    }
    let mut asked = words(question, language.as_deref());
    asked.dedup();
    let is_number = |w: &String| w.chars().any(|c| c.is_ascii_digit());
    let weight = |w: &String| if is_number(w) { 3 } else { 1 };
    let said: Vec<Vec<String>> = lines
        .iter()
        .map(|line| words(spoken(line), language.as_deref()))
        .collect();
    let mut best: Option<(usize, usize)> = None;
    for (index, have) in said.iter().enumerate() {
        let score: usize = wanted
            .iter()
            .filter(|w| have.contains(w))
            .map(weight)
            .sum::<usize>()
            + 2 * asked
                .iter()
                .filter(|w| have.contains(w))
                .map(weight)
                .sum::<usize>();
        if score > 0 && best.is_none_or(|(_, top)| score > top) {
            best = Some((index, score));
        }
    }
    let Some((index, _)) = best else {
        return;
    };
    let from = index.saturating_sub(CONTEXT_LINES);
    let to = (index + CONTEXT_LINES).min(lines.len() - 1);
    let mut quoted: Vec<usize> = (from..=to).collect();
    let most = quoted.len() + NUMBER_LINES;
    for number in wanted.iter().filter(|w| is_number(w)) {
        if quoted.len() == most {
            break;
        }
        if quoted.iter().any(|&i| said[i].contains(number)) {
            continue;
        }
        // The line must share a word with the claim too: "14" alone may count something else.
        let shared = |i: usize| wanted.iter().filter(|w| said[i].contains(w)).count();
        let line = (0..lines.len())
            .filter(|&i| said[i].contains(number))
            .filter(|&i| wanted.iter().any(|w| !is_number(w) && said[i].contains(w)))
            .max_by_key(|&i| (shared(i), std::cmp::Reverse(i)));
        quoted.extend(line);
    }
    quoted.sort_unstable();
    source.quote = quoted
        .iter()
        .map(|&i| lines[i])
        .collect::<Vec<_>>()
        .join("\n");
    let to = quoted.last().copied().unwrap_or(to);
    let (Some(label), Some(seconds)) = (line_label(lines[index]), line_seconds(lines[index]))
    else {
        // Untimed paragraphs: the quote is focused, the paragraph label stays.
        return;
    };
    let end_line = lines[to];
    source.timestamp = label.to_string();
    source.start_ms = Some(seconds * 1000);
    if let (Some(end_label), Some(end_seconds)) = (line_label(end_line), line_seconds(end_line)) {
        source.end_timestamp = end_label.to_string();
        source.end_ms = Some(end_seconds * 1000).max(source.start_ms);
    }
    source.citation = if source.end_timestamp.is_empty() || source.end_timestamp == source.timestamp
    {
        format!("{} @ {}", source.title, source.timestamp)
    } else {
        format!(
            "{} @ {}–{}",
            source.title, source.timestamp, source.end_timestamp
        )
    };
    source.open_url = with_seconds(&source.open_url, seconds);
    source.source_url = source
        .source_url
        .as_deref()
        .map(|url| with_seconds(url, seconds));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(n: u32, text: &str) -> AnswerSource {
        AnswerSource {
            n,
            chunk_id: "c1".into(),
            transcript_id: "tr_1".into(),
            title: "Sourdough at home".into(),
            start_ms: Some(0),
            end_ms: Some(255_000),
            timestamp: "[00:00]".into(),
            end_timestamp: "[04:15]".into(),
            speakers: vec!["Speaker 1".into()],
            language: Some("en".into()),
            text: text.into(),
            quote: text.into(),
            best_quote: String::new(),
            citation: "Sourdough at home @ [00:00]–[04:15]".into(),
            source_url: Some("https://www.youtube.com/watch?v=abc&t=0s".into()),
            open_url: "mutescroll-desktop://open?transcript=tr_1&t=0".into(),
            injection_flag: false,
            has_uncertain: false,
            uncertain_words: vec![],
            score: 1.0,
        }
    }

    const WINDOW: &str = "[00:00] Speaker 1: Welcome back to the kitchen.\n\
[00:10] Speaker 1: Today we feed the starter in the morning.\n\
[00:24] Speaker 1: Flour matters less than you think.\n\
[00:38] Speaker 1: I keep the dough at 75% hydration for an open crumb.\n\
[00:52] Speaker 1: Then ten grams of salt go in after the rest.\n\
[01:05] Speaker 1: Shape it gently.\n\
[04:15] Speaker 1: That is all for today.";

    #[test]
    fn the_cited_line_becomes_the_quote_and_the_open_point() {
        let mut sources = vec![source(1, WINDOW)];
        focus_cited(
            "The dough is kept at 75% hydration for an open crumb [1].",
            &mut sources,
            &[1],
        );
        let s = &sources[0];
        assert_eq!(s.timestamp, "[00:38]");
        assert_eq!(s.start_ms, Some(38_000));
        assert_eq!(s.quote.lines().count(), 3, "{}", s.quote);
        assert!(s.quote.contains("75% hydration"));
        assert!(s.quote.starts_with("[00:24]") && s.quote.ends_with("after the rest."));
        assert_eq!(s.end_timestamp, "[00:52]");
        assert_eq!(s.citation, "Sourdough at home @ [00:38]–[00:52]");
        assert_eq!(s.open_url, "mutescroll-desktop://open?transcript=tr_1&t=38");
        assert_eq!(
            s.source_url.as_deref(),
            Some("https://www.youtube.com/watch?v=abc&t=38s")
        );
        assert_eq!(s.text, WINDOW, "the window the model read is kept");
    }

    #[test]
    fn a_citation_after_the_full_stop_stays_with_its_sentence() {
        let mut sources = vec![source(1, WINDOW), source(2, WINDOW)];
        focus_cited(
            "Ten grams of salt go in after the rest. [2] The dough is shaped gently [1].",
            &mut sources,
            &[1, 2],
        );
        assert_eq!(sources[1].timestamp, "[00:52]");
        assert_eq!(sources[0].timestamp, "[01:05]");
    }

    #[test]
    fn the_question_picks_the_line_when_one_source_backs_several_sentences() {
        let answer =
            "The dough is kept at 75% hydration and ten grams of salt go in after the rest [1].";
        let mut plain = vec![source(1, WINDOW)];
        focus_cited(answer, &mut plain, &[1]);
        assert_eq!(plain[0].timestamp, "[00:38]");
        let mut asked = vec![source(1, WINDOW)];
        focus_cited_for(
            "How much salt goes in after the rest?",
            answer,
            &mut asked,
            &[1],
        );
        assert_eq!(asked[0].timestamp, "[00:52]");
        // A question in another language changes nothing.
        let mut greek = vec![source(1, WINDOW)];
        focus_cited_for("Πόσο αλάτι μπαίνει;", answer, &mut greek, &[1]);
        assert_eq!(greek[0].timestamp, "[00:38]");
    }

    #[test]
    fn numbers_weigh_more_than_words_and_greek_matches_without_accents() {
        let text = "[00:05] Speaker 1: Η συγκομιδή ξεκινά τον Οκτώβριο.\n\
[00:20] Speaker 1: Το ελαιόλαδο βγαίνει από τον καρπό.\n\
[00:41] Speaker 2: Χρειάζονται 5 κιλά ελιές για ένα λίτρο.\n\
[00:58] Speaker 1: Μετά αποθηκεύεται στο σκοτάδι.";
        let mut s = vec![source(1, text)];
        s[0].language = Some("el".into());
        focus_cited(
            "Για ένα λιτρο ελαιολαδο χρειαζονται 5 κιλα [1].",
            &mut s,
            &[1],
        );
        assert_eq!(s[0].timestamp, "[00:41]");
    }

    #[test]
    fn every_number_of_the_answer_is_among_the_quoted_lines() {
        let text = "[00:00] Welcome back to the show.\n\
[00:04] Today we talk about pricing and the 3.5% fee.\n\
[00:12] We kept the words as they were said.\n\
[00:20] Every answer shows where it was said.\n\
[00:31] Costs went from 1,000 to 1,250 dollars.\n\
[00:40] There are 14 people here today.\n\
[00:47] Thanks for listening.";
        let answer = "They talk about a 3.5% fee, and costs went up to 1,250 dollars [1]. \
                      Nobody else said 14 [2].";
        let mut s = vec![source(1, text)];
        focus_cited_for("What fee do they talk about?", answer, &mut s, &[1]);
        let quoted: Vec<&str> = s[0].quote.lines().collect();
        assert_eq!(s[0].timestamp, "[00:04]");
        assert_eq!(quoted.len(), 4, "{}", s[0].quote);
        assert_eq!(
            quoted[1],
            "[00:04] Today we talk about pricing and the 3.5% fee."
        );
        assert_eq!(quoted[3], "[00:31] Costs went from 1,000 to 1,250 dollars.");
        assert_eq!(s[0].end_timestamp, "[00:31]");

        // A number that only happens to stand in an unrelated line brings nothing in.
        let mut s = vec![source(1, text)];
        focus_cited("The 3.5% fee and 14 other things [1].", &mut s, &[1]);
        assert_eq!(s[0].quote.lines().count(), 3, "{}", s[0].quote);
    }

    #[test]
    fn uncited_and_unmatched_sources_are_left_alone() {
        let mut sources = vec![source(1, WINDOW), source(2, WINDOW)];
        focus_cited("Nothing in common here [1].", &mut sources, &[1]);
        assert_eq!(sources[0].timestamp, "[00:00]");
        assert_eq!(sources[1].quote, WINDOW);
        let mut short = vec![source(1, "[00:10] Speaker 1: Only line.")];
        focus_cited("Only line [1].", &mut short, &[1]);
        assert_eq!(short[0].timestamp, "[00:00]");
    }

    #[test]
    fn untimed_paragraphs_get_a_focused_quote_and_keep_their_label() {
        let text = "¶ 1, no timestamp First paragraph about apples.\n\
¶ 2, no timestamp Second paragraph about pricing.\n\
¶ 3, no timestamp Third paragraph about pears.\n\
¶ 4, no timestamp Fourth about plums.";
        let mut s = vec![source(1, text)];
        s[0].timestamp = "¶ 1, no timestamp".into();
        s[0].start_ms = None;
        focus_cited("They discussed pricing [1].", &mut s, &[1]);
        assert!(s[0].quote.contains("pricing"));
        assert_eq!(s[0].quote.lines().count(), 3);
        assert_eq!(s[0].timestamp, "¶ 1, no timestamp");
    }

    #[test]
    fn seconds_in_links_are_replaced_only_in_t_parameters() {
        assert_eq!(
            with_seconds("https://x.test/v?id=7&t=12", 40),
            "https://x.test/v?id=7&t=40"
        );
        assert_eq!(
            with_seconds("https://x.test/v#t=12s", 40),
            "https://x.test/v#t=40s"
        );
        assert_eq!(
            with_seconds("https://x.test/start=12", 40),
            "https://x.test/start=12"
        );
        assert_eq!(line_seconds("[1:02:03] Speaker 1: x"), Some(3723));
        assert_eq!(line_seconds("¶ 2, no timestamp"), None);
    }
}
