use std::collections::BTreeSet;

use super::*;

fn placeholders(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let tail = &rest[open + 1..];
        let Some(close) = tail.find('}') else { break };
        found.insert(tail[..close].to_string());
        rest = &tail[close + 1..];
    }
    found
}

#[test]
fn every_language_has_every_sentence_with_the_same_placeholders() {
    let english = texts(Lang::En);
    for lang in Lang::ALL {
        let own = texts(lang);
        for ((name, text), (_, en)) in own.sentences().iter().zip(english.sentences()) {
            assert!(!text.trim().is_empty(), "{lang:?}: {name} is empty");
            assert_eq!(
                placeholders(text),
                placeholders(en),
                "{lang:?}: placeholders of {name}"
            );
        }
        for (own, en) in [
            (own.import_reasons, english.import_reasons),
            (own.library_errors, english.library_errors),
        ] {
            let kinds = |table: KindTexts| table.iter().map(|(kind, _)| *kind).collect::<Vec<_>>();
            assert_eq!(kinds(own), kinds(en), "{lang:?}");
            assert!(own.iter().all(|(_, text)| !text.trim().is_empty()));
        }
        assert!(own.months.iter().all(|month| !month.is_empty()), "{lang:?}");
        assert!(
            own.refusal.starts_with(own.refusal_start),
            "{lang:?}: the refusal starts with refusal_start"
        );
    }
}

#[test]
fn no_language_is_left_in_english() {
    // Words that are the same in both languages.
    let same = |lang: Lang, name: &str| matches!((lang, name), (Lang::Fr, "pack_source"));
    let english = texts(Lang::En);
    for lang in Lang::ALL.into_iter().filter(|lang| *lang != Lang::En) {
        let own = texts(lang);
        for ((name, text), (_, en)) in own.sentences().iter().zip(english.sentences()) {
            assert!(
                *text != en || same(lang, name),
                "{lang:?}: {name} is still English"
            );
        }
        for (own, en) in [
            (own.import_reasons, english.import_reasons),
            (own.library_errors, english.library_errors),
        ] {
            for ((kind, text), (_, en)) in own.iter().zip(en) {
                assert_ne!(text, en, "{lang:?}: {kind} is still English");
            }
        }
    }
}

#[test]
fn file_name_parts_are_safe_in_a_windows_file_name() {
    for lang in Lang::ALL {
        for text in [texts(lang).pack_part, texts(lang).all_transcripts] {
            assert!(!text.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']));
        }
    }
}

#[test]
fn values_are_filled_once() {
    assert_eq!(
        fill(
            "{title} (part {n} of {count})",
            &[("title", "The {n} rule"), ("n", "2"), ("count", "3"),]
        ),
        "The {n} rule (part 2 of 3)"
    );
    assert_eq!(fill("a {unknown} {", &[("n", "1")]), "a {unknown} {");
}

#[test]
fn an_unknown_kind_gets_the_general_sentence() {
    let table = texts(Lang::En).library_errors;
    assert_eq!(kind_text(table, "name_empty"), "Give the library a name.");
    assert_eq!(kind_text(table, "nope"), "That did not work. Try again.");
}
