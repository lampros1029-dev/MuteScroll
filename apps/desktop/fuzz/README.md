# Fuzz targets (cargo-fuzz)

The transcript parsers (`crates/msd-ingest`) and text normalization (`crates/msd-normalize`).
Its own cargo workspace: the main workspace never builds it.

| Target | Input |
| --- | --- |
| `ingest_bytes` | any file: detection, then the parser, under every export file name; also as pasted text |
| `txt` | timed TXT and untimed text |
| `markdown_api` | the API Markdown export layout (a fixed `# Title` and facts line, then the input) |
| `markdown_copy` | the website's "Copy as Markdown" layout (`Platform: … · Duration: …`, then the input) |
| `srt`, `vtt`, `json` | SubRip, WebVTT, the REST job and export JSON |
| `docx` | DOCX and the zip reader: bounded inflate, directory checks, document XML |
| `normalize` | normalization, tokens, stems, stopwords and language detection, in both languages |

Besides "no panic", the harnesses check dense segment indexes, starts in order and no segment
ending before it starts for the parsers that repair timestamps (TXT, Markdown, JSON), and the
zip caps. One known msd-ingest bug is kept out of the fuzz invariant and pinned by an ignored
test (`known_bug_last_segment_can_end_before_it_starts`); remove both once it is fixed.

```bash
# Linux CI (.github/workflows/desktop-linux.yml): nightly and cargo-fuzz 0.13.2
node fuzz/seed-corpus.mjs --out /tmp/corpus
cargo +nightly fuzz run --fuzz-dir fuzz txt /tmp/corpus/txt -- -max_total_time=60

# Any PC, stable, no libFuzzer: every target over the seed fixtures and edge cases
cargo test --manifest-path fuzz/Cargo.toml --lib --no-default-features
```

Seeds come from `crates/msd-ingest/tests/fixtures/exports` (`seed-corpus.mjs`), so no fixture is
copied here. `Cargo.lock` is `apps/desktop/Cargo.lock` trimmed by cargo plus libfuzzer-sys 0.4.13
(and arbitrary, jobserver); CI copies the main lock in first, so a dependency change in msd-ingest
or msd-normalize never leaves this lock behind. Do the same on a PC (copy, then `cargo fetch`).
