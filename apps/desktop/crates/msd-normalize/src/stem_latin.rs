//! Light stemmers for Spanish, German, French and Portuguese, on folded words (lower case, no
//! accents). In the manner of the light stemmers of J. Savoy (UniNE): plural, gender and the
//! common verb endings go, the rest stays. A light stemmer joins fewer words than a full one,
//! and joins fewer wrong ones; the meaning search covers what it misses.
//!
//! Every rule only shortens a word (or swaps its last letter), and both the question and the
//! passage go through the same rules, so an odd stem ("preci") does no harm.

/// Drops the first ending that fits and leaves at least `keep` letters.
fn drop_first<'a>(word: &'a str, endings: &[&str], keep: usize) -> Option<&'a str> {
    endings
        .iter()
        .filter_map(|ending| word.strip_suffix(ending))
        .find(|stem| stem.len() >= keep)
}

fn drop_vowel<'a>(word: &'a str, vowels: &[char], min_len: usize) -> &'a str {
    if word.len() >= min_len {
        word.strip_suffix(vowels).unwrap_or(word)
    } else {
        word
    }
}

pub(crate) fn spanish(word: &str) -> String {
    if word.len() < 4 {
        return word.to_string();
    }
    if let Some(stem) = drop_first(word, &["amente", "mente"], 4) {
        return stem.to_string();
    }
    // voces → voz, precios → precio, ciudades → ciudad
    let mut stem = word.to_string();
    if word.len() >= 5 {
        if let Some(head) = word.strip_suffix("ces") {
            stem = format!("{head}z");
        } else if let Some(head) = word.strip_suffix("es") {
            stem = head.to_string();
        } else if word.ends_with("os") || word.ends_with("as") {
            stem.pop();
        }
    }
    const VERBS: &[&str] = &[
        "aciones", "acion", "ieron", "iendo", "abamos", "iamos", "aron", "ando", "aban", "ados",
        "adas", "idos", "idas", "ado", "ada", "ido", "ida", "aba", "amos", "emos", "imos", "aran",
        "eran", "iran", "ar", "er", "ir", "an", "en",
    ];
    if let Some(head) = drop_first(&stem, VERBS, 4) {
        return head.to_string();
    }
    let stem = drop_vowel(&stem, &['o', 'a'], 5);
    drop_vowel(stem, &['e'], 4).to_string()
}

pub(crate) fn portuguese(word: &str) -> String {
    if word.len() < 4 {
        return word.to_string();
    }
    if let Some(stem) = drop_first(word, &["amente", "mente"], 4) {
        return stem.to_string();
    }
    let mut stem = word.to_string();
    // acoes, paes, maos → acao, pao, mao; animais → animal; imagens → imagem; vozes → voz
    let plural: &[(&str, &str)] = &[
        ("oes", "ao"),
        ("aes", "ao"),
        ("aos", "ao"),
        ("ais", "al"),
        ("eis", "el"),
        ("ois", "ol"),
        ("ns", "m"),
        ("res", "r"),
        ("zes", "z"),
    ];
    let found = plural.iter().find_map(|(ending, single)| {
        word.strip_suffix(ending)
            .filter(|head| head.len() >= 2)
            .map(|head| format!("{head}{single}"))
    });
    if let Some(single) = found {
        stem = single;
    } else if word.ends_with('s') && !word.ends_with("ss") {
        stem.pop();
    }
    const VERBS: &[&str] = &[
        "acao", "aram", "eram", "iram", "avam", "ando", "endo", "indo", "ado", "ada", "ido", "ida",
        "ava", "amos", "emos", "imos", "amo", "emo", "imo", "ar", "er", "ir", "am", "em", "ou",
        "eu", "iu",
    ];
    if let Some(head) = drop_first(&stem, VERBS, 4) {
        return head.to_string();
    }
    let stem = drop_vowel(&stem, &['o', 'a'], 5);
    drop_vowel(stem, &['e'], 4).to_string()
}

pub(crate) fn french(word: &str) -> String {
    if word.len() < 4 {
        return word.to_string();
    }
    // chevaux → cheval, bureaux → bureau, prix stays
    let mut stem = word.to_string();
    if let Some(head) = word.strip_suffix("eaux") {
        stem = format!("{head}eau");
    } else if let Some(head) = word.strip_suffix("aux").filter(|head| head.len() >= 2) {
        stem = format!("{head}al");
    } else if word.len() >= 5 && word.ends_with('s') && !word.ends_with("ss") {
        stem.pop();
    }
    if let Some(head) = drop_first(&stem, &["ablement", "ement", "ment"], 5) {
        return double(drop_vowel(head, &['e'], 4)).to_string();
    }
    const VERBS: &[&str] = &[
        "ation", "erait", "eront", "aient", "erai", "era", "ait", "ant", "ees", "ee", "ez", "er",
        "ai",
    ];
    if stem.len() >= 6 {
        if let Some(head) = drop_first(&stem, VERBS, 4)
            .filter(|_| !stem.ends_with("tion") || stem.ends_with("ation"))
        {
            return double(head).to_string();
        }
    }
    double(drop_vowel(&stem, &['e'], 4)).to_string()
}

/// `nouvell` → `nouvel`: the feminine doubles the last consonant.
fn double(word: &str) -> &str {
    let bytes = word.as_bytes();
    let n = bytes.len();
    if n >= 5 && bytes[n - 1] == bytes[n - 2] && !b"aeiou".contains(&bytes[n - 1]) {
        &word[..n - 1]
    } else {
        word
    }
}

/// Umlauts are gone from a folded word, so the two letters people type for them on another
/// keyboard go first: Anfaenger finds Anfänger. In "neuen", "Frauen" and "quer" the u and the e
/// belong to two sounds and stay.
pub(crate) fn german(word: &str) -> String {
    let mut plain = String::with_capacity(word.len());
    let mut last = [' ', ' '];
    for ch in word.chars() {
        let typed_umlaut = ch == 'e'
            && match last {
                [_, 'a' | 'o'] => true,
                [first, 'u'] => !matches!(first, 'a' | 'e' | 'q'),
                _ => false,
            };
        if !typed_umlaut {
            plain.push(ch);
        }
        last = [last[1], ch];
    }
    german_stem(&plain)
}

fn german_stem(word: &str) -> String {
    if word.len() < 4 {
        return word.to_string();
    }
    // Case and plural: Preise, Preisen, Preises → Preis; Häuser → Haus.
    let mut stem = word;
    if let Some(head) = drop_first(stem, &["ern", "ers"], 4) {
        stem = head;
    } else if let Some(head) = drop_first(stem, &["em", "en", "er", "es"], 3) {
        stem = head;
    } else if let Some(head) = drop_first(stem, &["e"], 3) {
        stem = head;
    } else if stem.len() >= 5 && ends_after(stem, "s", b"bdfghklmnt") {
        stem = &stem[..stem.len() - 1];
    }
    // Comparison and nouns from verbs: Empfehlung, empfehlen; schnellste, schneller.
    if let Some(head) = drop_first(stem, &["ung"], 4) {
        return head.to_string();
    }
    if let Some(head) = drop_first(stem, &["est", "er", "en"], 4) {
        return head.to_string();
    }
    if stem.len() >= 7 && ends_after(stem, "st", b"bdfghklmnt") {
        return stem[..stem.len() - 2].to_string();
    }
    stem.to_string()
}

/// `word` ends with `ending` and the letter before it is one of `before`.
fn ends_after(word: &str, ending: &str, before: &[u8]) -> bool {
    word.strip_suffix(ending)
        .and_then(|head| head.as_bytes().last())
        .is_some_and(|last| before.contains(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(stemmer: fn(&str) -> String, groups: &[&[&str]]) {
        for group in groups {
            let first = stemmer(group[0]);
            for word in *group {
                assert_eq!(stemmer(word), first, "{word} and {}", group[0]);
            }
        }
    }

    fn apart(stemmer: fn(&str) -> String, pairs: &[(&str, &str)]) {
        for (a, b) in pairs {
            assert_ne!(stemmer(a), stemmer(b), "{a} and {b}");
        }
    }

    #[test]
    fn spanish_forms_meet() {
        same(
            spanish,
            &[
                &["precio", "precios"],
                &["accion", "acciones"],
                &["ciudad", "ciudades"],
                &["cliente", "clientes"],
                &["voz", "voces"],
                &["mes", "meses"],
                &["casa", "casas"],
                &["semana", "semanas"],
                &["presupuesto", "presupuestos"],
                &["aumentar", "aumentaron", "aumento", "aumentado", "aumenta"],
                &["rapido", "rapida", "rapidamente"],
                &[
                    "recomendar",
                    "recomendaron",
                    "recomendacion",
                    "recomendaciones",
                ],
            ],
        );
        apart(
            spanish,
            &[("mes", "mesa"), ("precio", "preso"), ("caso", "casa")],
        );
    }

    #[test]
    fn portuguese_forms_meet() {
        same(
            portuguese,
            &[
                &["preco", "precos"],
                &["acao", "acoes"],
                &["animal", "animais"],
                &["imagem", "imagens"],
                &["cliente", "clientes"],
                &["casa", "casas"],
                &["semana", "semanas"],
                &["orcamento", "orcamentos"],
                &["aumentar", "aumentou", "aumentaram", "aumento", "aumentada"],
                &["recomendar", "recomendou", "recomendacao", "recomendacoes"],
                &["trabalhador", "trabalhadores"],
            ],
        );
        apart(portuguese, &[("mao", "mes"), ("caso", "casa")]);
    }

    #[test]
    fn french_forms_meet() {
        same(
            french,
            &[
                &["client", "clients", "cliente", "clientes"],
                &["cheval", "chevaux"],
                &["bureau", "bureaux"],
                &["semaine", "semaines"],
                &[
                    "augmenter",
                    "augmente",
                    "augmentee",
                    "augmentation",
                    "augmentait",
                ],
                &["nouvelle", "nouvelles", "nouvel"],
                &["reunion", "reunions"],
                &["prix", "prix"],
            ],
        );
        apart(
            french,
            &[("prix", "pris"), ("poisson", "poison"), ("action", "acte")],
        );
    }

    #[test]
    fn german_forms_meet() {
        same(
            german,
            &[
                &["preis", "preise", "preisen", "preises"],
                &["haus", "hauser", "hausern", "hauses"],
                &["kunde", "kunden"],
                &["woche", "wochen"],
                &["empfehlung", "empfehlungen", "empfehlen"],
                &["mitarbeiter", "mitarbeitern", "mitarbeiters"],
                &["projekt", "projekte", "projekts", "projekten"],
                &["schnell", "schnelle", "schneller", "schnellste"],
                &["anfanger", "anfaenger", "anfaengern"],
                &["konnen", "koennen"],
                &["grun", "gruen"],
            ],
        );
        apart(
            german,
            &[
                ("hand", "handel"),
                ("wand", "wind"),
                ("neuen", "neun"),
                ("frauen", "fraun"),
            ],
        );
    }

    #[test]
    fn stems_never_vanish() {
        for word in [
            "es", "ano", "ante", "eran", "este", "oes", "mens", "ernte", "ungern", "ment",
        ] {
            for stemmer in [spanish, portuguese, french, german] {
                assert!(stemmer(word).len() >= 2, "{word}");
            }
        }
    }
}
