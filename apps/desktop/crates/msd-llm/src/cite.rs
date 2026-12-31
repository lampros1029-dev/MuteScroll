//! Point the source numbers of an answer at the passages that hold its words.
//!
//! The small answer model writes a true sentence and then sometimes the number of a neighbouring
//! passage: a Spanish sentence about a café cited a Greek talk about tourism (languages run,
//! 31 Dec). The words and numbers of an answer are never changed here, only a `[n]`, and only when
//! the passage it names shares little with the sentence and another passage, in the sentence's own
//! language, holds most of its words and every number it states. Everything else stays as
//! written, for the checks to flag.

use msd_types::api::AnswerSource;

use crate::focus::words;
use crate::lang::{detect_known, Lang};
use crate::numbers::{mentions_in, Mention};
use crate::verify::{
    answer_language, citation_group_at, citation_groups, citation_numbers, passage_lang,
    without_citations,
};

/// The other passage holds at least this part of the sentence's content words …
const HOLDS: f32 = 0.6;
/// … this much more of them than the passage the answer named …
const CLEARER_BY: f32 = 0.35;
/// … and at least this many.
const MIN_WORDS: usize = 4;
/// As many are enough, and no part, when the answer already used this number for that passage by
/// mistake.
const MIN_WORDS_AGAIN: usize = 3;

/// Short forms with a full stop that does not end the sentence, in the app's languages.
const SHORT_FORMS: &[&str] = &[
    "approx", "aprox", "bzw", "ca", "dr", "dra", "etc", "evtl", "ggf", "inkl", "mlle", "mme", "mr",
    "mrs", "ms", "nr", "núm", "pág", "prof", "sr", "sra", "st", "usw", "vs", "αρ", "δρ", "κα",
    "κλπ", "σελ",
];

/// The sentences of `text` with their place in it. A line break always ends one. Citations after
/// the full stop ("… 75%. [1]") stay with their sentence; one that opens the next line does not.
pub(crate) fn sentence_slices(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        if i < start {
            continue;
        }
        let mut end = i + ch.len_utf8();
        let next = text[end..].chars().next();
        let at_break = next.is_none_or(|next| next.is_whitespace() || next == '[');
        let stops = match ch {
            '\n' => true,
            '.' => at_break && !goes_on(&text[start..i]),
            '!' | '?' | ';' | '…' => at_break,
            _ => false,
        };
        if !stops {
            continue;
        }
        // After a line break nothing more belongs to the sentence.
        let mut more = ch != '\n';
        while more {
            let rest = &text[end..];
            let marker = rest.trim_start_matches([' ', '\t']);
            match citation_group_at(marker, 0) {
                Some(group) => end += rest.len() - marker.len() + group.end,
                None => more = false,
            }
        }
        if !text[start..end].trim().is_empty() {
            out.push((start, &text[start..end]));
        }
        start = end;
    }
    if !text[start..].trim().is_empty() {
        out.push((start, &text[start..]));
    }
    out
}

/// Whether a full stop after `before` belongs to a list number ("2. ") or a short form ("Dr. ").
fn goes_on(before: &str) -> bool {
    let word = before.rsplit(char::is_whitespace).next().unwrap_or("");
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_digit()) {
        return before.trim() == word;
    }
    let word = word.trim_start_matches(['(', '«', '"']).to_lowercase();
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    // "B.", "z. B.", "π.χ.", "e.g."
    (letters == 1 && word.chars().count() == 1)
        || (word.contains('.')
            && letters <= 4
            && letters + word.matches('.').count() == word.chars().count())
        || SHORT_FORMS.contains(&word.as_str())
}

/// `answer` with every clearly misplaced source number corrected (see the module's text). An
/// answer without any number gets one after each sentence that a passage clearly holds: the small
/// model sometimes copies a line with its time and forgets the number.
pub fn repoint(answer: &str, sources: &[AnswerSource], expected: Lang) -> String {
    let passages: Vec<Passage> = sources.iter().map(Passage::new).collect();
    let judged: Vec<(usize, &str, Held)> = sentence_slices(answer)
        .into_iter()
        .map(|(at, sentence)| {
            let clean = without_citations(sentence);
            let lang = answer_language(&clean, expected);
            (at, sentence, Held::new(&clean, &passages, lang))
        })
        .collect();
    let mut out = String::with_capacity(answer.len());
    let mut last = 0;
    if citation_groups(answer).is_empty() {
        // Stopped in the middle of a "[1": that sentence is left alone.
        let open = answer
            .rfind('[')
            .filter(|&at| !answer[at..].contains(']'))
            .unwrap_or(answer.len());
        for (at, sentence, held) in &judged {
            let end = at + sentence.trim_end().len();
            if let Some((n, _)) = held.best.filter(|_| end <= open) {
                out.push_str(&answer[last..end]);
                out.push_str(&format!(" [{n}]"));
                last = end;
            }
        }
        out.push_str(&answer[last..]);
        return out;
    }
    let moved = moved_numbers(&judged);
    for (at, sentence, held) in &judged {
        // The numbers written right before, where they end, and whether one of them was moved.
        let mut before: (usize, Vec<usize>, bool) = (usize::MAX, Vec::new(), false);
        for group in citation_groups(sentence) {
            let mut numbers: Vec<usize> = group
                .numbers
                .iter()
                .map(|&n| held.number(n, &moved))
                .collect();
            let mut changed = numbers != group.numbers;
            let (end, written, moved_before) = &before;
            let next_to = *end <= group.start && sentence[*end..group.start].trim().is_empty();
            let written = if next_to { written.clone() } else { Vec::new() };
            // "[1][2]" with both meaning 1 is "[1]". What the model wrote twice stays.
            if changed || (next_to && *moved_before) {
                let mut once: Vec<usize> = written.clone();
                numbers.retain(|n| {
                    let new = !once.contains(n);
                    once.push(*n);
                    new
                });
                changed = numbers != group.numbers;
            }
            let now = written.iter().chain(&numbers).copied().collect();
            before = (group.end, now, changed || (next_to && *moved_before));
            if !changed {
                continue;
            }
            out.push_str(&answer[last..at + group.start]);
            if numbers.is_empty() {
                out.truncate(out.trim_end_matches([' ', '\t']).len());
            } else {
                let list: Vec<String> = numbers.iter().map(usize::to_string).collect();
                out.push_str(&format!("[{}]", list.join(", ")));
            }
            last = at + group.end;
        }
    }
    out.push_str(&answer[last..]);
    out
}

/// A number the answer uses for the wrong passage in one sentence means the same passage in its
/// other sentences that this passage holds too (see [`Held::holds_again`]), unless one of them
/// fits the passage it names or is moved elsewhere.
fn moved_numbers(judged: &[(usize, &str, Held)]) -> Vec<(usize, usize)> {
    let mut moved: Vec<(usize, usize)> = Vec::new();
    let mut kept: Vec<usize> = Vec::new();
    for (_, sentence, held) in judged {
        for n in citation_numbers(sentence) {
            let to = held.number(n, &[]);
            if to != n {
                if moved.iter().any(|&(from, other)| from == n && other != to) {
                    kept.push(n);
                }
                moved.push((n, to));
            } else if held.part(n) >= CLEARER_BY || held.told_by_numbers(n) {
                kept.push(n);
            }
        }
    }
    moved.retain(|(from, _)| !kept.contains(from));
    moved
}

/// The numbers a text states: no speaker labels, and not "one", which is an article in most of
/// the app's languages.
pub(crate) fn stated_numbers(text: &str, lang: Option<Lang>) -> Vec<Mention> {
    mentions_in(text, lang)
        .into_iter()
        .filter(|m| {
            let article = m.words && m.forms.iter().any(|f| f == "1");
            !article && !m.names_a_speaker()
        })
        .collect()
}

struct Passage {
    lang: Lang,
    /// The source or its text tells the language; else [`passage_lang`] assumes English.
    known: bool,
    words: Vec<String>,
    numbers: Vec<Mention>,
}

impl Passage {
    fn new(source: &AnswerSource) -> Self {
        let lang = passage_lang(source);
        let tagged = source.language.as_deref().and_then(Lang::from_code);
        Self {
            lang,
            known: tagged.or_else(|| detect_known(&source.text)).is_some(),
            words: words(&source.text, Some(lang.code())),
            numbers: stated_numbers(&source.text, Some(lang)),
        }
    }
}

/// What each passage holds of one sentence.
struct Held {
    /// The part of the sentence's words in each passage; 0 for one in another language.
    parts: Vec<f32>,
    /// How many of the sentence's words each passage has; 0 for one in another language.
    found: Vec<usize>,
    /// Whether each passage states every number of the sentence.
    numbers: Vec<bool>,
    /// The sentence states a number.
    states_numbers: bool,
    /// Whether each passage is in another or an unknown language, where only numbers can be
    /// compared.
    foreign: Vec<bool>,
    /// The passage that holds most of it, when that is enough to go by.
    best: Option<(usize, f32)>,
}

impl Held {
    fn new(sentence: &str, passages: &[Passage], lang: Lang) -> Self {
        let mut wanted = words(sentence, Some(lang.code()));
        wanted.sort();
        wanted.dedup();
        let stated = stated_numbers(sentence, Some(lang));
        let numbers: Vec<bool> = passages
            .iter()
            .map(|p| {
                let has = |n: &Mention| p.numbers.iter().any(|own| own.shares_value(n));
                stated.iter().all(has)
            })
            .collect();
        let mut parts = Vec::with_capacity(passages.len());
        let mut counts = vec![0; passages.len()];
        let mut best: Option<(usize, f32)> = None;
        for (i, passage) in passages.iter().enumerate() {
            if passage.lang != lang || wanted.is_empty() {
                parts.push(0.0);
                continue;
            }
            let found = wanted.iter().filter(|w| passage.words.contains(w)).count();
            let part = found as f32 / wanted.len() as f32;
            parts.push(part);
            counts[i] = found;
            let enough = found >= MIN_WORDS && part >= HOLDS && numbers[i];
            if enough && best.is_none_or(|(_, top)| part > top) {
                best = Some((i + 1, part));
            }
        }
        Self {
            parts,
            found: counts,
            numbers,
            states_numbers: !stated.is_empty(),
            foreign: passages
                .iter()
                .map(|p| p.lang != lang || !p.known)
                .collect(),
            best,
        }
    }

    fn part(&self, n: usize) -> f32 {
        let at = n.checked_sub(1);
        at.and_then(|i| self.parts.get(i).copied()).unwrap_or(0.0)
    }

    /// Passage `n` is in another language and states the sentence's numbers: it is the right one.
    fn told_by_numbers(&self, n: usize) -> bool {
        let at = |list: &[bool]| n.checked_sub(1).and_then(|i| list.get(i).copied()) == Some(true);
        self.states_numbers && at(&self.foreign) && at(&self.numbers)
    }

    /// Passage `to`, where another sentence's `n` was moved, holds clearly more of this sentence
    /// too. The words of a passage `n` in another language cannot be compared, so more of them
    /// must be in `to`, unless the sentence states a number that `n` does not
    /// (see [`Self::told_by_numbers`]).
    fn holds_again(&self, n: usize, to: usize) -> bool {
        let at = |list: &[bool], n: usize| n.checked_sub(1).and_then(|i| list.get(i).copied());
        let comparable = at(&self.foreign, n) != Some(true) || self.states_numbers;
        let found = to.checked_sub(1).and_then(|i| self.found.get(i).copied());
        found.unwrap_or(0)
            >= if comparable {
                MIN_WORDS_AGAIN
            } else {
                MIN_WORDS
            }
            && at(&self.numbers, to) == Some(true)
            && self.part(to) >= self.part(n) + CLEARER_BY
    }

    /// The number to write for `n`.
    fn number(&self, n: usize, moved: &[(usize, usize)]) -> usize {
        // The model read one passage, whatever number it wrote.
        if self.parts.len() == 1 {
            return 1;
        }
        if self.told_by_numbers(n) {
            return n;
        }
        let named = self.part(n);
        match self.best {
            Some((best, part)) if part >= named + CLEARER_BY => best,
            _ => moved
                .iter()
                .find(|&&(from, to)| from == n && self.holds_again(n, to))
                .map_or(n, |&(_, to)| to),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(n: u32, language: &str, text: &str) -> AnswerSource {
        AnswerSource {
            n,
            language: Some(language.into()),
            text: text.into(),
            ..AnswerSource::default()
        }
    }

    fn two() -> Vec<AnswerSource> {
        vec![
            source(
                1,
                "es",
                "[02:28] Speaker 2: Abrir los domingos. Trabajábamos siete días a la semana y perdíamos dinero ese día. Lo dejamos a los tres meses.",
            ),
            source(
                2,
                "el",
                "[02:35] Speaker 2: Οι επιχειρήσεις ψάχνουν μάγειρες και καμαριέρες από τον Μάρτιο.",
            ),
        ]
    }

    #[test]
    fn a_wrong_number_goes_to_the_passage_that_holds_the_words() {
        let answer = "Trabajaban siete días a la semana y perdían dinero los domingos [2].";
        assert_eq!(
            repoint(answer, &two(), Lang::Es),
            "Trabajaban siete días a la semana y perdían dinero los domingos [1]."
        );
        // After the full stop, in a list, and next to the right one.
        for (written, read) in [
            (". [2]", ". [1]"),
            (" [1, 2].", " [1]."),
            (" [1][2].", " [1]."),
            (" [1] [2].", " [1]."),
            (" [2] [2].", " [1]."),
            (" [7].", " [1]."),
        ] {
            let said = "Trabajaban siete días a la semana y perdían dinero los domingos";
            assert_eq!(
                repoint(&format!("{said}{written} Y nada más."), &two(), Lang::Es),
                format!("{said}{read} Y nada más.")
            );
        }
    }

    #[test]
    fn only_the_number_changes_and_only_when_it_is_clear() {
        for answer in [
            // Right already.
            "Trabajaban siete días a la semana y perdían dinero los domingos [1].",
            // Said by neither passage: the checks flag it.
            "La terraza abre en primavera con veinte mesas nuevas y música en directo [2].",
            // Too short to tell.
            "Perdían dinero [2].",
            // From a passage in another language, and no Spanish passage holds it.
            "Las empresas buscan cocineros y camareras desde marzo para la temporada [2].",
            // No number at all, and no passage that holds it.
            "La terraza abre en primavera con veinte mesas nuevas y música en directo.",
            "",
        ] {
            assert_eq!(repoint(answer, &two(), Lang::Es), answer);
        }
    }

    #[test]
    fn a_wrong_number_means_the_same_passage_all_through_the_answer() {
        let first = "Trabajaban siete días a la semana y perdían dinero los domingos";
        assert_eq!(
            repoint(
                &format!("{first} [2]. Decidieron dejarlo a los tres meses de abrir [2]."),
                &two(),
                Lang::Es
            ),
            format!("{first} [1]. Decidieron dejarlo a los tres meses de abrir [1].")
        );
        // Not when the passage it names has a sentence of its own.
        let greek = "Οι επιχειρήσεις ψάχνουν μάγειρες και καμαριέρες [2].";
        assert_eq!(
            repoint(
                &format!("{first} [2]. {greek} Cerraron pronto [2]."),
                &two(),
                Lang::Es
            ),
            format!("{first} [1]. {greek} Cerraron pronto [2].")
        );
    }

    #[test]
    fn a_corrected_number_stays_where_the_new_passage_does_not_hold_the_sentence() {
        let first = "Trabajaban siete días a la semana y perdían dinero los domingos";
        // Right about the Greek passage, whose words cannot be compared; "semana" is in both.
        let hiring = "Las empresas buscan cocineros y camareras varias semanas antes [2].";
        assert_eq!(
            repoint(&format!("{first} [2]. {hiring}"), &two(), Lang::Es),
            format!("{first} [1]. {hiring}")
        );
        // Three words of its own passage are not enough when the other one cannot be compared.
        let short = "Perdían dinero los domingos [2].";
        assert_eq!(
            repoint(&format!("{first} [2]. {short}"), &two(), Lang::Es),
            format!("{first} [1]. {short}")
        );
        // The same in one language, for a sentence in the model's own words.
        let talks = vec![
            source(
                1,
                "en",
                "[00:10] We opened the café on Sundays and lost money every week for three months.",
            ),
            source(
                2,
                "en",
                "[04:20] Hotels look for cooks and maids from March, well before the season.",
            ),
        ];
        let opened = "They opened the café on Sundays and lost money every week";
        let own_words = "Recruiting staff starts many a week ahead of summer [2].";
        assert_eq!(
            repoint(&format!("{opened} [2]. {own_words}"), &talks, Lang::En),
            format!("{opened} [1]. {own_words}")
        );
        // A short sentence that the new passage clearly holds, and the named one does not.
        assert_eq!(
            repoint(
                &format!("{opened} [2]. They lost money on Sundays [2]."),
                &talks,
                Lang::En
            ),
            format!("{opened} [1]. They lost money on Sundays [1].")
        );
        // Not when the named one is in a language the app cannot read.
        let italian = "[04:20] Gli alberghi cercano cuochi e cameriere da marzo.";
        let mixed = [talks[0].clone(), source(2, "it", italian)];
        assert_eq!(
            repoint(
                &format!("{opened} [2]. They lost money on Sundays [2]."),
                &mixed,
                Lang::En
            ),
            format!("{opened} [1]. They lost money on Sundays [2].")
        );
    }

    #[test]
    fn a_corrected_number_moves_with_a_sentence_in_the_models_own_words() {
        // Under six words in ten are in the passage, and the other one is in another language.
        let talks = vec![
            source(
                1,
                "pt",
                "[01:59] A prefeitura deu 40% do dinheiro no primeiro ano e o resto veio de uma vaquinha.\n[02:13] O custo fixo é de trezentos reais por mês, para ferramentas e sementes.",
            ),
            source(
                2,
                "el",
                "[03:24] Οι επιχειρήσεις ψάχνουν μάγειρες και σερβιτόρους από τον Μάρτιο.",
            ),
        ];
        let paid = "O projeto foi financiado com 40% pela prefeitura e o restante veio de uma vaquinha, conforme relatado no ano inicial";
        let costs = "O custo fixo é de trezentos reais para ferramentas e sementes";
        assert_eq!(
            repoint(&format!("{paid} [2]. {costs} [2]."), &talks, Lang::Pt),
            format!("{paid} [1]. {costs} [1].")
        );
        // Not to a passage that does not state the number.
        let other = paid.replace("40%", "70%");
        assert_eq!(
            repoint(&format!("{other} [2]. {costs} [2]."), &talks, Lang::Pt),
            format!("{other} [2]. {costs} [1].")
        );
    }

    #[test]
    fn an_answer_that_copies_a_line_without_a_number_gets_one() {
        assert_eq!(
            repoint(
                "Lo dicen así.\n[02:28] Speaker 2: Trabajábamos siete días a la semana y perdíamos dinero ese día.\n",
                &two(),
                Lang::Es
            ),
            "Lo dicen así.\n[02:28] Speaker 2: Trabajábamos siete días a la semana y perdíamos dinero ese día. [1]\n"
        );
    }

    #[test]
    fn a_source_that_the_model_wrote_twice_stays_twice() {
        for answer in [
            "- Trabajaban siete días [1]\n- Perdían dinero los domingos [1]\n- Οι επιχειρήσεις ψάχνουν μάγειρες [2]",
            "Trabajaban siete días [1] y perdían dinero los domingos a la semana [1].",
            "[1] Trabajaban siete días a la semana y perdían dinero los domingos.\n[2] Οι επιχειρήσεις ψάχνουν μάγειρες.",
            "Trabajaban siete días a la semana [1][1].",
        ] {
            assert_eq!(repoint(answer, &two(), Lang::Es), answer);
        }
    }

    #[test]
    fn a_number_is_never_moved_to_a_passage_that_states_another_one() {
        let bread = |spanish: &str| {
            vec![
                source(
                    1,
                    "en",
                    "[00:38] I keep the dough at 70% hydration for an open crumb.",
                ),
                source(2, "es", spanish),
            ]
        };
        let answer = "The dough is kept at 75% hydration for an open crumb [2].";
        let right = bread("[00:12] La masa va al 75% de hidratación para una miga abierta.");
        assert_eq!(repoint(answer, &right, Lang::En), answer);
        // Neither states it: left for the number check.
        let none = bread("[00:12] La masa va muy hidratada para una miga abierta.");
        assert_eq!(repoint(answer, &none, Lang::En), answer);
        // The words fit passage 1, the number fits the Spanish one: the model is believed.
        let both = "The dough is kept at 70% hydration for an open crumb [2].";
        assert_eq!(repoint(both, &right, Lang::En), both.replace("[2]", "[1]"));
        // An answer without a source number gets none for a number the passage does not state.
        let bare = "The dough is kept at 75% hydration for an open crumb.";
        assert_eq!(repoint(bare, &none, Lang::En), bare);
    }

    #[test]
    fn lists_short_forms_and_cut_answers_get_their_number_at_the_end() {
        let said = "Trabajábamos siete días a la semana y perdíamos dinero ese día";
        assert_eq!(
            repoint(&format!("1. {said}.\n2. Nada más."), &two(), Lang::Es),
            format!("1. {said}. [1]\n2. Nada más.")
        );
        assert_eq!(
            repoint(&format!("{said} con el Dr. Ruiz."), &two(), Lang::Es),
            format!("{said} con el Dr. Ruiz. [1]")
        );
        let cut = format!("{said} [1");
        assert_eq!(repoint(&cut, &two(), Lang::Es), cut);
    }

    #[test]
    fn with_one_passage_every_number_means_that_passage() {
        let one = vec![source(
            1,
            "de",
            "[00:53] Der Akku kommt mit in die Wohnung.",
        )];
        assert_eq!(
            repoint(
                "The battery goes into the flat [3]. It lasts 55 km when it is cold [4].",
                &one,
                Lang::En
            ),
            "The battery goes into the flat [1]. It lasts 55 km when it is cold [1]."
        );
    }

    #[test]
    fn a_long_text_is_cut_into_sentences_in_one_pass() {
        let count =
            crate::numbers::in_time(|| sentence_slices(&"Ab cd [1]. ".repeat(20_000)).len());
        assert_eq!(count, 20_000);
    }

    #[test]
    fn sentences_keep_their_place_and_their_citations() {
        let text = "Το πρώτο. [1] [2] Το δεύτερο [3]! Costs 3.5 euros… [1]\n- last\n[2] π.χ. next";
        let got = sentence_slices(text);
        let only: Vec<&str> = got.iter().map(|(_, s)| s.trim()).collect();
        assert_eq!(
            only,
            [
                "Το πρώτο. [1] [2]",
                "Το δεύτερο [3]!",
                "Costs 3.5 euros… [1]",
                "- last",
                "[2] π.χ. next"
            ]
        );
        for (at, s) in got {
            assert_eq!(&text[at..at + s.len()], s);
        }
    }
}
