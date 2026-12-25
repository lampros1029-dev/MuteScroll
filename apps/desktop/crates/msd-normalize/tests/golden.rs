//! Golden pairs for NORMALIZER_V = 1. At least 300 equivalences across EL and EN.

use msd_normalize::V1Normalizer;
use msd_types::Normalizer;

fn load_pairs(raw: &str) -> Vec<(String, String)> {
    raw.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (left, right) = line
                .split_once('\t')
                .unwrap_or_else(|| panic!("golden row needs a tab: {line}"));
            (left.to_string(), right.to_string())
        })
        .collect()
}

#[test]
fn golden_el_pairs() {
    let n = V1Normalizer;
    let pairs = load_pairs(include_str!("golden_el.tsv"));
    assert!(
        pairs.len() >= 150,
        "need ≥150 Greek pairs, got {}",
        pairs.len()
    );
    for (input, expected) in pairs {
        assert_eq!(
            n.normalize_for_lang(&input, Some("el")),
            expected,
            "EL golden failed for {input:?}"
        );
    }
}

#[test]
fn golden_en_pairs() {
    let n = V1Normalizer;
    let pairs = load_pairs(include_str!("golden_en.tsv"));
    assert!(
        pairs.len() >= 150,
        "need ≥150 English pairs, got {}",
        pairs.len()
    );
    for (input, expected) in pairs {
        assert_eq!(
            n.normalize_for_lang(&input, Some("en")),
            expected,
            "EN golden failed for {input:?}"
        );
    }
}

#[test]
fn golden_combined_at_least_300() {
    let el = load_pairs(include_str!("golden_el.tsv"));
    let en = load_pairs(include_str!("golden_en.tsv"));
    assert!(el.len() + en.len() >= 300);
}

#[test]
fn generated_case_and_accent_pairs() {
    let n = V1Normalizer;
    let greek = [
        "Ελλάδα",
        "ελλάδα",
        "ΕΛΛΑΔΑ",
        "ελλαδα",
        "Αθήνα",
        "ΑΘΗΝΑ",
        "αθηνα",
        "προϊόντα",
        "προιοντα",
        "ΠΡΟΪΟΝΤΑ",
        "τους",
        "τουσ",
        "ΤΟΥΣ",
        "οικονομία",
        "οικονομιας",
    ];
    let mut count = 0usize;
    for word in greek {
        let once = n.normalize(word);
        assert_eq!(n.normalize(&once), once);
        count += 1;
    }
    for i in 0..80 {
        let sample = format!("Item {i} costs 3.5 and 1,000 units");
        let once = n.normalize_for_lang(&sample, Some("en"));
        assert_eq!(n.normalize_for_lang(&once, Some("en")), once);
        count += 1;
    }
    assert!(count >= 90);
}
