//! Number words, units and bounds in Spanish, German, French and Portuguese, for the number
//! checks of [`crate::numbers`]. English and Greek are read together there, as before; these four
//! are read one at a time, because the same word is a number in one and something else in
//! another (`once` is eleven in Spanish, `dos` is two in Spanish and "of the" in Portuguese).
//!
//! Words are folded (lower case, no accents, `ß` as `ss`).

use crate::lang::Lang;
use crate::numbers::{Qualifier, Word};

type Values = &'static [(&'static str, u64)];

fn lookup(table: Values, word: &str) -> Option<u64> {
    table.iter().find(|(w, _)| *w == word).map(|(_, v)| *v)
}

/// True for the languages this module reads.
pub(crate) fn speaks(lang: Lang) -> bool {
    matches!(lang, Lang::Es | Lang::De | Lang::Fr | Lang::Pt)
}

// ---------------------------------------------------------------- Spanish

const ES: Values = &[
    ("cero", 0),
    ("un", 1),
    ("uno", 1),
    ("una", 1),
    ("dos", 2),
    ("tres", 3),
    ("cuatro", 4),
    ("cinco", 5),
    ("seis", 6),
    ("siete", 7),
    ("ocho", 8),
    ("nueve", 9),
    ("diez", 10),
    ("once", 11),
    ("doce", 12),
    ("trece", 13),
    ("catorce", 14),
    ("quince", 15),
    ("dieciseis", 16),
    ("diecisiete", 17),
    ("dieciocho", 18),
    ("diecinueve", 19),
    ("veintiun", 21),
    ("veintiuno", 21),
    ("veintiuna", 21),
    ("veintidos", 22),
    ("veintitres", 23),
    ("veinticuatro", 24),
    ("veinticinco", 25),
    ("veintiseis", 26),
    ("veintisiete", 27),
    ("veintiocho", 28),
    ("veintinueve", 29),
];
const ES_TENS: Values = &[
    ("veinte", 20),
    ("treinta", 30),
    ("cuarenta", 40),
    ("cincuenta", 50),
    ("sesenta", 60),
    ("setenta", 70),
    ("ochenta", 80),
    ("noventa", 90),
];
/// By stem: each takes `os` or `as`.
const ES_HUNDREDS: Values = &[
    ("doscient", 200),
    ("trescient", 300),
    ("cuatrocient", 400),
    ("quinient", 500),
    ("seiscient", 600),
    ("setecient", 700),
    ("ochocient", 800),
    ("novecient", 900),
];

// ---------------------------------------------------------------- Portuguese

const PT: Values = &[
    ("zero", 0),
    ("um", 1),
    ("uma", 1),
    ("dois", 2),
    ("duas", 2),
    ("tres", 3),
    ("quatro", 4),
    ("cinco", 5),
    ("seis", 6),
    ("sete", 7),
    ("oito", 8),
    ("nove", 9),
    ("dez", 10),
    ("onze", 11),
    ("doze", 12),
    ("treze", 13),
    ("quatorze", 14),
    ("catorze", 14),
    ("quinze", 15),
    ("dezesseis", 16),
    ("dezasseis", 16),
    ("dezessete", 17),
    ("dezassete", 17),
    ("dezoito", 18),
    ("dezenove", 19),
    ("dezanove", 19),
];
const PT_TENS: Values = &[
    ("vinte", 20),
    ("trinta", 30),
    ("quarenta", 40),
    ("cinquenta", 50),
    ("sessenta", 60),
    ("setenta", 70),
    ("oitenta", 80),
    ("noventa", 90),
];
const PT_HUNDREDS: Values = &[
    ("duzent", 200),
    ("trezent", 300),
    ("quatrocent", 400),
    ("quinhent", 500),
    ("seiscent", 600),
    ("setecent", 700),
    ("oitocent", 800),
    ("novecent", 900),
];

// ---------------------------------------------------------------- French

const FR: Values = &[
    ("zero", 0),
    ("un", 1),
    ("une", 1),
    ("deux", 2),
    ("trois", 3),
    ("quatre", 4),
    ("cinq", 5),
    ("six", 6),
    ("sept", 7),
    ("huit", 8),
    ("neuf", 9),
    ("dix", 10),
    ("onze", 11),
    ("douze", 12),
    ("treize", 13),
    ("quatorze", 14),
    ("quinze", 15),
    ("seize", 16),
];
const FR_TENS: Values = &[
    ("vingt", 20),
    ("trente", 30),
    ("quarante", 40),
    ("cinquante", 50),
    ("soixante", 60),
    ("septante", 70),
    ("huitante", 80),
    ("nonante", 90),
];

// ---------------------------------------------------------------- German

const DE: Values = &[
    ("null", 0),
    ("ein", 1),
    ("eins", 1),
    ("eine", 1),
    ("einer", 1),
    ("einen", 1),
    ("einem", 1),
    ("zwei", 2),
    ("zwo", 2),
    ("drei", 3),
    ("vier", 4),
    ("funf", 5),
    ("sechs", 6),
    ("sieben", 7),
    ("acht", 8),
    ("neun", 9),
    ("zehn", 10),
    ("elf", 11),
    ("zwolf", 12),
    ("dreizehn", 13),
    ("vierzehn", 14),
    ("funfzehn", 15),
    ("sechzehn", 16),
    ("siebzehn", 17),
    ("achtzehn", 18),
    ("neunzehn", 19),
];
const DE_TENS: Values = &[
    ("zwanzig", 20),
    ("dreissig", 30),
    ("vierzig", 40),
    ("funfzig", 50),
    ("sechzig", 60),
    ("siebzig", 70),
    ("achtzig", 80),
    ("neunzig", 90),
];

/// `funfundzwanzig` → 25.
fn german_small(word: &str) -> Option<u64> {
    if let Some(v) = lookup(DE, word).or_else(|| lookup(DE_TENS, word)) {
        return Some(v);
    }
    DE_TENS.iter().find_map(|(tens, value)| {
        let unit = word.strip_suffix(tens)?.strip_suffix("und")?;
        lookup(DE, unit).filter(|v| *v < 10).map(|v| value + v)
    })
}

/// Text before and after a joining word: `zweihundertfunfzig` → 2 and 50.
fn german_split(
    word: &str,
    joint: &str,
    most: u64,
    left: fn(&str) -> Option<u64>,
    right: fn(&str) -> Option<u64>,
) -> Option<(u64, u64)> {
    let (before, after) = word.split_once(joint)?;
    let times = if before.is_empty() { 1 } else { left(before)? };
    let after = after.strip_prefix("und").unwrap_or(after);
    let rest = if after.is_empty() { 0 } else { right(after)? };
    (times < most).then_some((times, rest))
}

fn german_hundreds(word: &str) -> Option<u64> {
    if let Some(v) = german_small(word) {
        return Some(v);
    }
    // Up to nineteen hundreds: "neunzehnhundertfunfundneunzig" is a year.
    let (hundreds, rest) = german_split(word, "hundert", 20, german_small, german_small)?;
    Some(hundreds * 100 + rest)
}

/// One German number word, compounds included, up to 999,999.
fn german(word: &str) -> Option<u64> {
    if let Some(v) = german_hundreds(word) {
        return Some(v);
    }
    let (thousands, rest) = german_split(word, "tausend", 1_000, german_hundreds, german_hundreds)?;
    Some(thousands * 1_000 + rest)
}

// ---------------------------------------------------------------- shared

/// thousand, million and their like after a number: "2,5 Millionen", "3 mil".
pub(crate) fn scale_of(lang: Lang, word: &str) -> Option<u64> {
    let table: Values = match lang {
        Lang::Es => &[
            ("mil", 1_000),
            ("millon", 1_000_000),
            ("millones", 1_000_000),
        ],
        Lang::Pt => &[
            ("mil", 1_000),
            ("milhao", 1_000_000),
            ("milhoes", 1_000_000),
            ("bilhao", 1_000_000_000),
            ("bilhoes", 1_000_000_000),
        ],
        Lang::Fr => &[
            ("mille", 1_000),
            ("million", 1_000_000),
            ("millions", 1_000_000),
            ("milliard", 1_000_000_000),
            ("milliards", 1_000_000_000),
        ],
        Lang::De => &[
            ("tausend", 1_000),
            ("million", 1_000_000),
            ("millionen", 1_000_000),
            ("mio", 1_000_000),
            ("milliarde", 1_000_000_000),
            ("milliarden", 1_000_000_000),
            ("mrd", 1_000_000_000),
        ],
        Lang::En | Lang::El => return None,
    };
    lookup(table, word)
}

fn below_hundred(value: u64) -> Word {
    match value {
        0..=9 => Word::Unit(value),
        20 | 30 | 40 | 50 | 60 | 70 | 80 | 90 => Word::Tens(value),
        _ => Word::Teen(value),
    }
}

/// The number word at the start of `words` and how many words it takes: `quatre vingt dix sept`
/// is one value of four words. `scales` are left to the caller's composition.
pub(crate) fn word_at(lang: Lang, words: &[&str]) -> Option<(Word, usize)> {
    let first = *words.first()?;
    let at = |i: usize| words.get(i).copied().unwrap_or_default();
    match lang {
        Lang::Es | Lang::Pt => {
            let (small, tens, hundreds, and, hundred, hundred_and): (
                Values,
                Values,
                Values,
                &str,
                &str,
                &str,
            ) = if lang == Lang::Es {
                (ES, ES_TENS, ES_HUNDREDS, "y", "cien", "ciento")
            } else {
                (PT, PT_TENS, PT_HUNDREDS, "e", "cem", "cento")
            };
            if first == "mil" {
                return Some((Word::OneThousand, 1));
            }
            if first == hundred || first == hundred_and {
                return Some((Word::Hundreds(100), 1));
            }
            let stem = first.strip_suffix("os").or(first.strip_suffix("as"));
            if let Some(v) = stem.and_then(|stem| lookup(hundreds, stem)) {
                return Some((Word::Hundreds(v), 1));
            }
            if let Some(ten) = lookup(tens, first) {
                // treinta y cinco, vinte e dois
                if at(1) == and {
                    if let Some(unit) = lookup(small, at(2)).filter(|v| (1..10).contains(v)) {
                        return Some((Word::Teen(ten + unit), 3));
                    }
                }
                return Some((Word::Tens(ten), 1));
            }
            if let Some(v) = lookup(small, first) {
                return Some((below_hundred(v), 1));
            }
        }
        Lang::Fr => {
            match first {
                "cent" | "cents" => return Some((Word::Hundred, 1)),
                "mille" => return Some((Word::OneThousand, 1)),
                _ => {}
            }
            // 80 is "quatre-vingts"; 81 to 99 add to it.
            let (base, mut used) = if first == "quatre" && matches!(at(1), "vingt" | "vingts") {
                (80, 2)
            } else if let Some(ten) = lookup(FR_TENS, first) {
                (ten, 1)
            } else if first == "dix" {
                // dix-sept, dix-huit, dix-neuf
                return match lookup(FR, at(1)).filter(|v| (7..10).contains(v)) {
                    Some(v) => Some((Word::Teen(10 + v), 2)),
                    None => Some((Word::Teen(10), 1)),
                };
            } else {
                return lookup(FR, first)
                    .map(|v| (below_hundred(v), 1))
                    .or_else(|| scale_of(lang, first).map(|s| (Word::Scale(s), 1)));
            };
            let joined = usize::from(at(used) == "et");
            // soixante-dix to -dix-neuf and quatre-vingt-dix to -dix-neuf count on from ten.
            let from_ten = matches!(base, 60 | 80);
            let rest = if from_ten && at(used + joined) == "dix" {
                match lookup(FR, at(used + joined + 1)).filter(|v| (7..10).contains(v)) {
                    Some(v) => Some((10 + v, 2)),
                    None => Some((10, 1)),
                }
            } else {
                lookup(FR, at(used + joined))
                    .filter(|v| (1..10).contains(v) || (from_ten && (11..17).contains(v)))
                    .map(|v| (v, 1))
            };
            return Some(match rest {
                Some((more, words)) => {
                    used += joined + words;
                    (Word::Teen(base + more), used)
                }
                None => (below_hundred(base), used),
            });
        }
        Lang::De => {
            if matches!(first, "hundert" | "tausend") {
                // "zwei hundert" written apart
                return Some((
                    if first == "hundert" {
                        Word::Hundred
                    } else {
                        Word::OneThousand
                    },
                    1,
                ));
            }
            if let Some(v) = german(first) {
                let word = if v < 100 {
                    below_hundred(v)
                } else {
                    Word::Hundreds(v)
                };
                return Some((word, 1));
            }
        }
        Lang::En | Lang::El => return None,
    }
    scale_of(lang, first).map(|s| (Word::Scale(s), 1))
}

/// The word that joins the parts of a number: "cento e vinte", "dois mil e vinte".
pub(crate) fn joins(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Pt => word == "e",
        Lang::Fr => word == "et",
        _ => false,
    }
}

/// The word for the decimal mark, read aloud: "drei Komma fünf".
pub(crate) fn is_decimal_mark(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Es => matches!(word, "coma" | "punto"),
        Lang::Pt => matches!(word, "virgula" | "ponto"),
        Lang::Fr => word == "virgule",
        Lang::De => word == "komma",
        Lang::En | Lang::El => false,
    }
}

/// "por ciento", "pour cent": two words that mean `%`.
pub(crate) fn is_percent(lang: Lang, word: &str, next: &str) -> bool {
    match lang {
        Lang::Es => word == "por" && matches!(next, "ciento" | "cien"),
        Lang::Pt => word == "por" && next == "cento",
        Lang::Fr => word == "pour" && next == "cent",
        _ => false,
    }
}

/// Units by their English name in [`crate::numbers`], so `°C`, `grados` and `Grad` compare.
pub(crate) fn unit(lang: Lang, word: &str) -> Option<&'static str> {
    let table: &[(&str, &[&str])] = match lang {
        Lang::Es => &[
            ("degree", &["grado", "grados"]),
            ("minute", &["minuto", "minutos"]),
            ("hour", &["hora", "horas"]),
            ("second", &["segundos"]),
            ("day", &["dia", "dias"]),
            ("week", &["semana", "semanas"]),
            ("month", &["mes", "meses"]),
            ("year", &["ano", "anos"]),
            ("decade", &["decada", "decadas"]),
            ("century", &["siglo", "siglos"]),
            ("percent", &["porciento"]),
            ("dollar", &["dolar", "dolares"]),
            ("pound", &["libra", "libras"]),
            ("cent", &["centimo", "centimos", "centavo", "centavos"]),
            ("gram", &["gramo", "gramos"]),
            ("kilogram", &["kilogramo", "kilogramos"]),
            ("ton", &["tonelada", "toneladas"]),
            ("liter", &["litro", "litros"]),
            ("meter", &["metro", "metros"]),
            ("kilometer", &["kilometro", "kilometros"]),
            ("centimeter", &["centimetro", "centimetros"]),
            ("millimeter", &["milimetro", "milimetros"]),
            ("mile", &["milla", "millas"]),
            ("cup", &["taza", "tazas"]),
            ("tablespoon", &["cucharada", "cucharadas"]),
            ("teaspoon", &["cucharadita", "cucharaditas"]),
            ("calorie", &["caloria", "calorias"]),
        ],
        Lang::Pt => &[
            ("degree", &["grau", "graus"]),
            ("minute", &["minuto", "minutos"]),
            ("hour", &["hora", "horas"]),
            ("second", &["segundos"]),
            ("day", &["dia", "dias"]),
            ("week", &["semana", "semanas"]),
            ("month", &["mes", "meses"]),
            ("year", &["ano", "anos"]),
            ("decade", &["decada", "decadas"]),
            ("century", &["seculo", "seculos"]),
            ("dollar", &["dolar", "dolares"]),
            ("pound", &["libra", "libras"]),
            ("cent", &["centavo", "centavos", "centimo", "centimos"]),
            ("gram", &["grama", "gramas"]),
            (
                "kilogram",
                &["quilo", "quilos", "quilograma", "quilogramas"],
            ),
            ("ton", &["tonelada", "toneladas"]),
            ("liter", &["litro", "litros"]),
            ("meter", &["metro", "metros"]),
            ("kilometer", &["quilometro", "quilometros"]),
            ("centimeter", &["centimetro", "centimetros"]),
            ("millimeter", &["milimetro", "milimetros"]),
            ("mile", &["milha", "milhas"]),
            ("cup", &["xicara", "xicaras", "chavena", "chavenas"]),
            ("brl", &["real", "reais"]),
            ("calorie", &["caloria", "calorias"]),
        ],
        Lang::Fr => &[
            ("degree", &["degre", "degres"]),
            ("minute", &["minute", "minutes"]),
            ("hour", &["heure", "heures"]),
            ("second", &["seconde", "secondes"]),
            ("day", &["jour", "jours"]),
            ("week", &["semaine", "semaines"]),
            ("month", &["mois"]),
            ("year", &["an", "ans", "annee", "annees"]),
            ("decade", &["decennie", "decennies"]),
            ("century", &["siecle", "siecles"]),
            ("dollar", &["dollar", "dollars"]),
            ("pound", &["livre", "livres"]),
            ("cent", &["centime", "centimes"]),
            ("ton", &["tonne", "tonnes"]),
            ("mile", &["mille", "milles"]),
            ("cup", &["tasse", "tasses"]),
            ("calorie", &["calorie", "calories"]),
        ],
        Lang::De => &[
            ("degree", &["grad"]),
            ("minute", &["minute", "minuten"]),
            ("hour", &["stunde", "stunden"]),
            ("second", &["sekunde", "sekunden"]),
            ("day", &["tag", "tage", "tagen"]),
            ("week", &["woche", "wochen"]),
            ("month", &["monat", "monate", "monaten"]),
            ("year", &["jahr", "jahre", "jahren"]),
            ("decade", &["jahrzehnt", "jahrzehnte", "jahrzehnten"]),
            ("century", &["jahrhundert", "jahrhunderte", "jahrhunderten"]),
            ("percent", &["prozent"]),
            ("dollar", &["dollar"]),
            ("pound", &["pfund"]),
            ("cent", &["cent"]),
            ("gram", &["gramm"]),
            ("kilogram", &["kilogramm"]),
            ("ton", &["tonne", "tonnen"]),
            ("meter", &["metern"]),
            ("kilometer", &["kilometern"]),
            ("centimeter", &["zentimeter", "zentimetern"]),
            ("mile", &["meile", "meilen"]),
            ("cup", &["tasse", "tassen"]),
            ("tablespoon", &["essloffel"]),
            ("teaspoon", &["teeloffel"]),
            ("calorie", &["kalorie", "kalorien"]),
        ],
        Lang::En | Lang::El => return None,
    };
    table
        .iter()
        .find(|(_, words)| words.contains(&word))
        .map(|(unit, _)| *unit)
}

type Bounds = &'static [(&'static str, Qualifier)];

/// Bounds the answer may not add to a number; with `loose`, also the looser words a passage may
/// use for the same bound.
pub(crate) fn bounds(lang: Lang, loose: bool) -> Vec<&'static (&'static str, Qualifier)> {
    use Qualifier::{Less, More};
    let (strong, soft): (Bounds, Bounds) = match lang {
        Lang::Es => (
            &[
                ("no mas de", Less),
                ("mas de", More),
                ("al menos", More),
                ("por lo menos", More),
                ("como minimo", More),
                ("superior a", More),
                ("menos de", Less),
                ("como maximo", Less),
                ("inferior a", Less),
                ("hasta", Less),
            ],
            &[
                ("un minimo de", More),
                ("por encima de", More),
                ("un maximo de", Less),
                ("por debajo de", Less),
            ],
        ),
        Lang::Pt => (
            &[
                ("nao mais de", Less),
                ("mais de", More),
                ("pelo menos", More),
                ("ao menos", More),
                ("no minimo", More),
                ("superior a", More),
                ("menos de", Less),
                ("no maximo", Less),
                ("inferior a", Less),
                ("ate", Less),
            ],
            &[
                ("um minimo de", More),
                ("acima de", More),
                ("um maximo de", Less),
                ("abaixo de", Less),
            ],
        ),
        Lang::Fr => (
            &[
                ("pas plus de", Less),
                ("plus de", More),
                ("au moins", More),
                ("au minimum", More),
                ("superieur a", More),
                ("moins de", Less),
                ("au plus", Less),
                ("au maximum", Less),
                ("inferieur a", Less),
                ("jusqua", Less),
            ],
            &[
                ("un minimum de", More),
                ("au dessus de", More),
                ("un maximum de", Less),
                ("en dessous de", Less),
            ],
        ),
        Lang::De => (
            &[
                ("nicht mehr als", Less),
                ("mehr als", More),
                ("mindestens", More),
                ("wenigstens", More),
                ("weniger als", Less),
                ("hochstens", Less),
                ("maximal", Less),
                ("bis zu", Less),
                ("minus", Qualifier::Negative),
            ],
            &[("uber", More), ("minimal", More), ("unter", Less)],
        ),
        Lang::En | Lang::El => (&[], &[]),
    };
    let mut out: Vec<&(&str, Qualifier)> = strong.iter().collect();
    if loose {
        out.extend(soft);
    }
    out
}
