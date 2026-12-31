//! Point each cited source at the line the answer actually used.
//!
//! A source is a passage window of about ±45 s (often several merged hits), so its first line can
//! sit well before the cited moment: "Open at 00:00" for a line said at 00:38. After the answer
//! is written, each cited `[n]` is matched to the line in its passage that shares the most words
//! and numbers with the sentences citing it. The quote becomes that line plus one line on each
//! side, and the timestamp, reader link and source link move to it. A number of the answer that
//! was said elsewhere in the passage brings its own line along. The window the model read (`text`)
//! is kept, so the rest can still be shown.

use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use msd_normalize::noise::is_stopword;
use msd_normalize::{normalize_text, stem_token, tokens};
use msd_types::api::AnswerSource;
use msd_types::Embedder;

use crate::cancel::CancelToken;
use crate::cite::{sentence_slices, stated_numbers};
use crate::lang::{self, Lang};
use crate::verify::{answer_language, citation_numbers, passage_lang};

/// Lines on each side of the cited line that stay in the quote.
const CONTEXT_LINES: usize = 1;
/// Lines from elsewhere in the passage that join the quote for the numbers they hold.
const NUMBER_LINES: usize = 3;

/// A word counts this many times when the question holds it too: the line that answers the
/// question comes before the line that a remark of the answer paraphrased.
const ASKED: f32 = 2.0;
/// What a word counts that only the second or a later sentence citing the passage holds. The
/// first one answers the question; the small model then likes to add what stands next to it.
const LATER: f32 = 0.4;
/// What a number counts, against 1 for a word.
const NUMBER: f32 = 3.0;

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
        let claims = citing_sentences(answer, source.n as usize);
        if !claims.is_empty() {
            focus_source(source, &claims, question);
        }
    }
}

/// The sentences of `answer` that cite `[n]`, in order.
fn citing_sentences(answer: &str, n: usize) -> Vec<&str> {
    sentence_slices(answer)
        .into_iter()
        .map(|(_, sentence)| sentence)
        .filter(|sentence| citation_numbers(sentence).contains(&n))
        .collect()
}

/// "28" or "3p5" (3.5), but not "b12".
fn is_plain_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
        && word.chars().all(|c| c.is_ascii_digit() || c == 'p')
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

/// A word or a number a line is looked for by, and what it counts.
struct Wanted {
    /// The word, or every way to write the number's value ("28", also for "achtundzwanzig").
    forms: Vec<String>,
    number: bool,
    weight: f32,
}

/// What a text says, for [`Wanted`]: its content words and the values of its numbers.
struct Said {
    words: Vec<String>,
    numbers: Vec<Vec<String>>,
}

impl Said {
    /// `language` is the passage's: the words of a question or an answer are compared in it. The
    /// numbers are read in the text's own ("thirty-two" over a Spanish passage is 32).
    fn new(text: &str, language: Option<&str>) -> Self {
        let own = lang::detect_known(text).or_else(|| language.and_then(Lang::from_code));
        let words = words(text, language)
            .into_iter()
            .filter(|w| !is_plain_number(w))
            .collect();
        Self {
            words,
            numbers: stated_numbers(text, own)
                .into_iter()
                .map(|m| m.forms)
                .collect(),
        }
    }

    fn holds(&self, wanted: &Wanted) -> bool {
        if wanted.number {
            let same = |own: &Vec<String>| own.iter().any(|f| wanted.forms.contains(f));
            self.numbers.iter().any(same)
        } else {
            self.words.contains(&wanted.forms[0])
        }
    }

    /// Adds what this text asks for to `list`; what is there already keeps its larger weight.
    fn want(self, weight: f32, list: &mut Vec<Wanted>) {
        let words = self.words.into_iter().map(|w| (vec![w], false));
        let numbers = self.numbers.into_iter().map(|forms| (forms, true));
        for (forms, number) in words.chain(numbers) {
            let known = list
                .iter_mut()
                .find(|w| w.number == number && w.forms.iter().any(|f| forms.contains(f)));
            match known {
                Some(known) => known.weight = known.weight.max(weight),
                None => list.push(Wanted {
                    forms,
                    number,
                    weight,
                }),
            }
        }
    }
}

fn focus_source(source: &mut AnswerSource, claims: &[&str], question: &str) {
    let language = source.language.clone();
    let lines: Vec<&str> = source
        .text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    if lines.len() <= 1 + 2 * CONTEXT_LINES {
        return;
    }
    let mut wanted: Vec<Wanted> = Vec::new();
    for (i, claim) in claims.iter().enumerate() {
        let weight = if i == 0 { 1.0 } else { LATER };
        Said::new(&without_markers(claim), language.as_deref()).want(weight, &mut wanted);
    }
    if wanted.is_empty() {
        return;
    }
    let mut asked: Vec<Wanted> = Vec::new();
    Said::new(question, language.as_deref()).want(ASKED, &mut asked);
    let said: Vec<Said> = lines
        .iter()
        .map(|line| Said::new(spoken(line), language.as_deref()))
        .collect();
    // A word that half of the lines hold tells little about which one is meant.
    let rarity = |w: &Wanted| {
        let holding = said.iter().filter(|line| line.holds(w)).count().max(1);
        (1.0 + lines.len() as f32 / holding as f32).ln()
    };
    let worth: Vec<(&Wanted, f32)> = wanted
        .iter()
        .chain(&asked)
        .map(|w| {
            // "B12" and "Q3" name a thing as clearly as a number.
            let named = w.forms[0].contains(|c: char| c.is_ascii_digit());
            let kind = if w.number || named { NUMBER } else { 1.0 };
            (w, w.weight * kind * rarity(w))
        })
        .collect();
    let mut best: Option<(usize, f32)> = None;
    for (index, have) in said.iter().enumerate() {
        let score: f32 = worth
            .iter()
            .filter(|(w, _)| have.holds(w))
            .map(|(_, worth)| worth)
            .sum();
        if score > 0.0 && best.is_none_or(|(_, top)| score > top) {
            best = Some((index, score));
        }
    }
    let Some((index, _)) = best else {
        return;
    };
    let mut quoted = around(index, lines.len());
    add_number_lines(&mut quoted, &wanted, &said, false);
    let lines: Vec<String> = lines.into_iter().map(str::to_string).collect();
    point_at(source, &lines, index, quoted);
}

/// The lines from elsewhere in the passage that hold the numbers of the answer.
fn add_number_lines(quoted: &mut Vec<usize>, wanted: &[Wanted], said: &[Said], foreign: bool) {
    let most = quoted.len() + NUMBER_LINES;
    for number in wanted.iter().filter(|w| w.number) {
        if quoted.len() == most {
            break;
        }
        if quoted.iter().any(|&i| said[i].holds(number)) {
            continue;
        }
        // The line must share a word with the claim too: "14" alone may count something else.
        // In another language no word can be shared; there a number of three digits will do.
        let long = foreign && number.forms.iter().any(|f| f.len() >= 3);
        let shared = |i: usize| wanted.iter().filter(|w| said[i].holds(w)).count();
        let line = (0..said.len())
            .filter(|&i| said[i].holds(number))
            .filter(|&i| long || wanted.iter().any(|w| !w.number && said[i].holds(w)))
            .max_by_key(|&i| (shared(i), std::cmp::Reverse(i)));
        quoted.extend(line);
    }
}

/// The line at `index` with its neighbours.
fn around(index: usize, lines: usize) -> Vec<usize> {
    let to = (index + CONTEXT_LINES).min(lines - 1);
    (index.saturating_sub(CONTEXT_LINES)..=to).collect()
}

/// Make the lines `quoted` the quote of `source` and open it at the line `index`.
fn point_at(source: &mut AnswerSource, lines: &[String], index: usize, mut quoted: Vec<usize>) {
    quoted.sort_unstable();
    source.quote = quoted
        .iter()
        .map(|&i| lines[i].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let to = quoted.last().copied().unwrap_or(index);
    // A segment may hold a line break: its second line starts where the segment does.
    let timed = |at: usize| (0..=at).rev().find(|&i| line_seconds(&lines[i]).is_some());
    let Some(at) = timed(index) else {
        // Untimed paragraphs: the quote is focused, the paragraph label stays.
        return;
    };
    let (Some(label), Some(seconds)) = (line_label(&lines[at]), line_seconds(&lines[at])) else {
        return;
    };
    let end_line = &lines[timed(to).unwrap_or(at)];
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

/// A passage longer than this is not read line by line for its meaning.
const MEANING_LINES: usize = 60;

/// The search model answers in well under a second. When it does not, the answer does not wait.
const MEANING_WAIT: Duration = Duration::from_secs(4);

/// Focus the cited sources that are in another language than the sentences citing them. They
/// share no words, so the search model compares the question and the first of those sentences with
/// each line (languages run, 31 Dec: the right line in 8 of 9 answers, by words in 3). When the
/// model does not answer in time, or the person stops, the source keeps the place it has.
pub fn focus_by_meaning(
    question: &str,
    answer: &str,
    sources: &mut [AnswerSource],
    cited: &[u32],
    expected: Lang,
    embedder: &Arc<dyn Embedder>,
    cancel: &CancelToken,
) {
    let mut jobs: Vec<(usize, String, Vec<String>)> = Vec::new();
    for (i, source) in sources.iter().enumerate() {
        if !cited.contains(&source.n) {
            continue;
        }
        let claims = citing_sentences(answer, source.n as usize);
        let Some(first) = claims.first().map(|claim| without_markers(claim)) else {
            continue;
        };
        if passage_lang(source) == answer_language(&first, expected) {
            continue;
        }
        let lines = passage_lines(source);
        if lines.len() <= 1 + 2 * CONTEXT_LINES || lines.len() > MEANING_LINES {
            continue;
        }
        let said = lines.iter().map(|l| spoken(l).trim().to_string()).collect();
        let asked = format!("{} {}", question.trim(), first.trim());
        jobs.push((i, asked.trim().to_string(), said));
    }
    if jobs.is_empty() {
        return;
    }
    // On its own thread: a search model that hangs holds nobody up.
    let (tx, rx) = mpsc::channel();
    let model = Arc::clone(embedder);
    let reader = std::thread::Builder::new().name("msd-focus".into());
    let started = reader.spawn(move || {
        for (i, asked, said) in jobs {
            let line = closest_line(model.as_ref(), &asked, &said);
            if tx.send((i, line)).is_err() {
                return;
            }
        }
    });
    if started.is_err() {
        return;
    }
    let until = Instant::now() + MEANING_WAIT;
    while !cancel.is_cancelled() && Instant::now() < until {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((i, Some(index))) => {
                let source = &mut sources[i];
                let claims = citing_sentences(answer, source.n as usize);
                let lines = passage_lines(source);
                let language = source.language.clone();
                let mut wanted = Vec::new();
                for claim in claims {
                    Said::new(&without_markers(claim), language.as_deref()).want(1.0, &mut wanted);
                }
                let said: Vec<Said> = lines
                    .iter()
                    .map(|line| Said::new(spoken(line), language.as_deref()))
                    .collect();
                let mut quoted = around(index, lines.len());
                add_number_lines(&mut quoted, &wanted, &said, true);
                point_at(source, &lines, index, quoted);
            }
            Ok((_, None)) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The lines of a passage that say something.
fn passage_lines(source: &AnswerSource) -> Vec<String> {
    let lines = source.text.lines().filter(|l| !l.trim().is_empty());
    lines.map(str::to_string).collect()
}

fn closest_line(model: &dyn Embedder, asked: &str, said: &[String]) -> Option<usize> {
    let asked = model.embed_query(asked).ok()?;
    let said = model.embed_documents(said).ok()?;
    said.iter()
        .map(|line| cosine(&asked, line))
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let size = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (size(a) * size(b)).max(f32::EPSILON)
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
        assert_eq!(plain[0].timestamp, "[00:52]");
        let mut asked = vec![source(1, WINDOW)];
        focus_cited_for(
            "What hydration is the dough kept at?",
            answer,
            &mut asked,
            &[1],
        );
        assert_eq!(asked[0].timestamp, "[00:38]");
        // A question in another language changes nothing.
        let mut greek = vec![source(1, WINDOW)];
        focus_cited_for("Πόση ενυδάτωση έχει;", answer, &mut greek, &[1]);
        assert_eq!(greek[0].timestamp, "[00:52]");
    }

    #[test]
    fn the_first_sentence_counts_more_than_the_remarks_after_it() {
        // Languages run, 31 Dec: "28 Tage" opened at the costs, two lines further down.
        let text = "[00:41] Speaker 1: Was wächst am schnellsten?\n\
[00:54] Speaker 2: Radieschen. Die kann man nach achtundzwanzig Tagen ernten.\n\
[01:07] Speaker 2: Tomaten dürfen erst nach den Eisheiligen raus.\n\
[01:41] Speaker 1: Was kostet das im Jahr?\n\
[01:56] Speaker 2: Im ersten Jahr waren es rund 180 Euro für Kästen und Erde, danach 40 Euro pro Saison.";
        let answer =
            "Radieschen kann man nach 28 Tagen ernten [1]. Im ersten Jahr kosteten Kästen und \
                      Erde rund 180 Euro [1]. Danach sind es 40 Euro pro Saison [1].";
        let mut s = vec![source(1, text)];
        s[0].language = Some("de".into());
        focus_cited_for("Radieschen Ernte nach 28 Tagen", answer, &mut s, &[1]);
        assert_eq!(s[0].timestamp, "[00:54]");
        // The costs stay among the quoted lines, for their numbers.
        assert!(s[0].quote.contains("180 Euro"), "{}", s[0].quote);
    }

    #[test]
    fn a_number_finds_its_line_across_languages() {
        let text = "[00:10] Speaker 2: Hay tres en la terraza.\n\
[00:22] Speaker 1: ¿Y cuánto entrenabas?\n\
[00:35] Speaker 2: Cada tirada larga eran treinta y dos kilómetros.\n\
[00:50] Speaker 2: Después descansaba dos días.\n\
[01:02] Speaker 1: Gracias por venir.";
        let mut s = vec![source(1, text)];
        s[0].language = Some("es".into());
        focus_cited_for(
            "How long was the long run?",
            "The long run was 32 kilometres [1].",
            &mut s,
            &[1],
        );
        assert_eq!(s[0].timestamp, "[00:35]");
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

    /// Knows two meanings: rain and honey, in any language.
    struct TwoMeanings;

    impl Embedder for TwoMeanings {
        fn model_id(&self) -> String {
            "two".into()
        }
        fn dim(&self) -> usize {
            3
        }
        fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            texts.iter().map(|t| self.embed_query(t)).collect()
        }
        fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
            let has = |words: &[&str]| f32::from(words.iter().any(|w| text.contains(w)));
            Ok(vec![has(&["rain", "chuva"]), has(&["honey", "mel"]), 0.1])
        }
    }

    #[test]
    fn a_passage_in_another_language_opens_at_the_line_that_means_the_same() {
        let text = "[00:00] Speaker 1: Bem-vindos à horta do bairro.\n\
[00:21] Speaker 1: Quantas famílias participam?\n\
[00:24] Speaker 2: Hoje são muitas, e no começo eram poucas.\n\
[01:09] Speaker 2: Captamos a chuva em duas caixas.\n\
[01:23] Speaker 1: E o que deu errado?";
        let talk = || {
            let mut s = vec![source(1, text)];
            s[0].language = Some("pt".into());
            s
        };
        let question = "Where does the garden get its water?";
        let answer = "The garden collects rain in two tanks [1]. The families sell honey [1].";
        let model: Arc<dyn Embedder> = Arc::new(TwoMeanings);
        let free = CancelToken::new();
        let mut s = talk();
        focus_by_meaning(question, answer, &mut s, &[1], Lang::En, &model, &free);
        assert_eq!(s[0].timestamp, "[01:09]");
        assert_eq!(s[0].quote.lines().count(), 3);
        assert_eq!(
            s[0].open_url,
            "mutescroll-desktop://open?transcript=tr_1&t=69"
        );
        // In the passage's own language the words decide.
        let mut s = talk();
        let own = "No começo eram poucas famílias na horta, e não havia chuva [1].";
        focus_by_meaning("", own, &mut s, &[1], Lang::Pt, &model, &free);
        assert_eq!(s[0].timestamp, "[00:00]");
        // After a Stop nothing waits for the model.
        let stopped = CancelToken::new();
        stopped.cancel();
        let mut s = talk();
        focus_by_meaning(question, answer, &mut s, &[1], Lang::En, &model, &stopped);
        assert_eq!(s[0].timestamp, "[00:00]");
        // The number of the answer brings its own line along.
        let mut s = talk();
        s[0].text +=
            "\n[01:40] Speaker 2: Gastamos 1.250 reais com terra.\n[01:55] Speaker 1: Obrigado.";
        let answer = "The garden collects rain in two tanks and paid 1,250 for soil [1].";
        focus_by_meaning(question, answer, &mut s, &[1], Lang::En, &model, &free);
        assert_eq!(s[0].timestamp, "[01:09]");
        assert!(s[0].quote.contains("1.250 reais"), "{}", s[0].quote);
        assert_eq!(s[0].end_timestamp, "[01:40]");
    }

    #[test]
    fn a_name_with_a_digit_counts_like_a_number() {
        let text = "[00:00] Speaker 1: Welcome.\n\
[00:10] Speaker 1: Every morning I walk for an hour.\n\
[00:20] Speaker 1: Then I read the paper.\n\
[00:30] Speaker 1: I take B12 with breakfast.\n\
[00:40] Speaker 1: That is all.";
        let mut s = vec![source(1, text)];
        focus_cited_for(
            "What about B12?",
            "B12 is taken every morning [1].",
            &mut s,
            &[1],
        );
        assert_eq!(s[0].timestamp, "[00:30]");
    }

    #[test]
    fn a_line_inside_a_segment_opens_where_the_segment_starts() {
        let text = "[00:00] Speaker 1: Welcome.\n\
[00:10] Speaker 1: First the news.\n\
[00:20] Speaker 1: Then the weather,\n\
and after that the prices of olive oil.\n\
[00:40] Speaker 1: That is all.";
        let mut s = vec![source(1, text)];
        focus_cited("They talk about the prices of olive oil [1].", &mut s, &[1]);
        assert_eq!(s[0].timestamp, "[00:20]");
        assert!(s[0].quote.contains("olive oil"));
        assert_eq!(s[0].end_timestamp, "[00:40]");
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
