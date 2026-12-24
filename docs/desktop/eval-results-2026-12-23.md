# MuteScroll Desktop retrieval eval, 23 December 2026 (lane L1)

What this is: the first measured run of the desktop retrieval engine (`crates/msd-engine`) on the
public fixtures in `apps/desktop/eval/public/`, against a BabylonMax-style lexical baseline, plus
the 100k-chunk latency benchmark. It is a smoke-level public set, not the plan's gated test split
(ULTRAPLAN 3.16): the private corpus and the 300-question gold set do not exist yet (D18 export not
started), so no number here gates a release.

## Set and method

- Fixtures: 8 transcripts (4 EN, 4 EL; 15 chunks in total), agent-written synthetic text with no
  third-party speech, standing in for the 12 operator-authored transcripts of D32 until the
  operator replaces them. `gold.json`: 42 questions (36 answerable, 6 unanswerable) across exact
  quotes, numbers, acronyms (AI, EQ), paraphrases, unaccented and uppercase Greek, and 3
  cross-lingual questions (EN→EL, EL→EN).
- Relevance (ULTRAPLAN 3.16): a hit is relevant when its time span overlaps a gold span of the same
  file by at least 30% of the shorter interval. Recall@5 and MRR@10 over answerable questions;
  refusal = share of unanswerable questions answered with `confidence: none`; false refusal = the
  same on answerable questions.
- Systems:
  - **S1**: BM25 only (word FTS5 over normalized text and the stem column), calibrated floor on.
  - **S3**: hybrid, BM25 + dense via RRF k = 60, floor on. Dense vectors from **EmbeddingGemma-2
    Q8_0** (the file lane L2 downloaded to `D:\msd-dev-data\components\models`) served by
    llama.cpp `b13465` `llama-server --embeddings` on the CPU, with the plan's prompts
    (`title: none | text: …`, `task: search result | query: …`).
  - **S1-raw / S3-raw**: the same with the floor off (ranking quality only).
  - **B0-lite**: BabylonMax-style baseline rebuilt over the same files: FTS5 `trigram` cascade
    (whole query as a phrase, then AND, then OR; first non-empty step wins), `max(50, top_k·10)`
    candidates by bm25, 1,400-character greedy chunks, at most 2 hits per transcript, no dense.
    The faithful B0 replica's FlashRank cross-encoder is a Python eval-only dependency and is not
    included, hence "lite"; the replica check against the live BabylonMax MCP (L2g) was not run.
- No reranker was loaded (none is published in `models()` yet), so `rerank_mode` was `none`.

Command (PowerShell, xwin dev env, target `D:\msd-targets\engine`):

```powershell
cargo run -p msd-eval --release -- run `
  --llama-server D:\msd-dev-data\components\runtime\llama-b13465\llama-server.exe `
  --embed-model D:\msd-dev-data\components\models\embeddinggemma-2-Q8_0.gguf `
  --md D:\msd-tmp\engine\eval\public.md --json D:\msd-tmp\engine\eval\public.json
```

## Results

Reproduced on 24 December 2026 (lane L1 resume): the same command (debug build, output in
`D:\msd-tmp\engine\eval\public-rerun.md`) gave every number in the tables below unchanged, and
`msd-eval run` without an embedder gave the same S1, S1-raw and B0-lite rows.

| System | Recall@5 | MRR@10 | Refusal (unanswerable) | False refusal (answerable) |
|---|---|---|---|---|
| S1 BM25, floor on | 0.917 | 0.903 | 1.000 | 0.056 |
| S1-raw BM25, floor off | 0.917 | 0.903 | 0.167 | 0.028 |
| S3 hybrid, floor on | **0.944** | **0.917** | **1.000** | 0.056 |
| S3-raw hybrid, floor off | 0.972 | 0.944 | 0.000 | 0.000 |
| B0-lite (BabylonMax-style) | 0.722 | 0.708 | 0.333 | 0.167 |

Recall@5 by category (answerable questions):

| Category | n | S1 | S3 | S3-raw | B0-lite |
|---|---|---|---|---|---|
| acronym (AI, EQ) | 3 | 1.000 | 1.000 | 1.000 | 0.667 |
| cross-lingual | 3 | 0.000 | 0.333 | 0.667 | 0.000 |
| exact quote | 5 | 1.000 | 1.000 | 1.000 | 1.000 |
| Greek unaccented | 4 | 1.000 | 1.000 | 1.000 | 0.250 |
| Greek uppercase | 2 | 1.000 | 1.000 | 1.000 | 0.000 |
| numbers | 10 | 1.000 | 1.000 | 1.000 | 1.000 |
| paraphrase | 9 | 1.000 | 1.000 | 1.000 | 0.889 |

By language (Recall@5 / MRR@10):

| Language | S1 | S3 | S3-raw | B0-lite |
|---|---|---|---|---|
| en (19) | 0.895 / 0.868 | 0.895 / 0.868 | 1.000 / 0.939 | 0.842 / 0.816 |
| el (17) | 0.941 / 0.941 | 1.000 / 0.971 | 0.941 / 0.951 | 0.588 / 0.588 |

Misses in the top 5:

- S1: x-desal and x-legumes (declined: no shared words across languages), x-sleep-hours.
- S3: x-desal and x-legumes (declined by the floor).
- S3-raw: x-sleep-hours.
- B0-lite: en-sl-acr ("EQ", declined: trigrams need 3 characters), el-to-var, el-di-var (uppercase
  Greek), el-sc-var, legacy-el-kept (unaccented Greek), el-di-para, el-sc-para2, and all three
  cross-lingual questions.

What the numbers say, and what they do not:

- The baseline fails exactly where the plan's audit of BabylonMax said it would (3.1 rows 2 and 3):
  unaccented and uppercase Greek (0.25 and 0.00 Recall@5) and two-letter acronyms. The engine's
  normalizer (NFKC, case fold with final sigma, marks dropped, dotted acronyms, number tokens) and
  word tokens fix both (1.00).
- Dense retrieval adds what BM25 cannot reach (cross-lingual 0.67 with the floor off), but the
  floor still refuses two of the three cross-lingual questions, because EmbeddingGemma-2 cosines on
  this set overlap: answerable 0.64–0.84, unanswerable 0.60–0.72.
- 15 chunks is far too small to separate systems with confidence intervals; these are smoke
  numbers. The gated comparison (paired bootstrap, ≥ 300 questions, B0 with its cross-encoder, B1)
  waits for the private corpus.

## Floor calibration (FLOOR_V = 1)

`msd-eval run --dump` printed the floor features for every question (floor off). The fitted rule in
`crates/msd-retrieve/src/floor.rs`:

- with vectors: `p = max(σ(14·coverage + 25·cos − 24.55), σ(10·(coverage − 0.7)))`, the second term
  keeping a full keyword match answerable when the cosine is low;
- keyword only: `p = σ(6·coverage − 3)`;
- buckets: high ≥ 0.75, medium ≥ 0.5, low ≥ τ = 0.2, none below; per-hit floor drops a hit with
  coverage < 0.5 and cosine < 0.70.

On this set it gives 6/6 refusals and 2/36 false refusals (the two cross-lingual questions), the
plan's "false refusal on dev answerable ≤ 5%" target missed by one question. The weights are fitted
on the same 42 questions they are scored on, so they are optimistic; they are specific to
EmbeddingGemma-2 Q8_0 and must be refitted per embedder and reranker on the private dev split
(`eval/tools/fit_floor.py`, ULTRAPLAN 3.10).

## Latency benchmark (ULTRAPLAN 3.15)

`cargo test -p msd-eval --release --test bench -- --ignored --nocapture`
(`MSD_BENCH_DIR=D:\msd-tmp\engine\bench-100k`, file-backed library in WAL on the D: drive):

| Measure | Value |
|---|---|
| Chunks / transcripts | 100,397 / 1,840 (synthetic, 16-word segments, Zipf vocabulary) |
| Keyword-only search, 300 warm queries | p50 125.0 ms, **p95 157.5 ms**, max 203.6 ms |
| Hybrid search (768-d vectors, int8 prefilter + f16 rescoring), 300 warm queries | p50 183.5 ms, **p95 272.4 ms**, max 335.3 ms |
| Gate: p95 under 300 ms | passed for both |
| `corpus.sqlite` size | 738 MB (plan budget ≤ 0.6 GB per 100k chunks) |
| Build (bulk insert) / embed (stand-in embedder, writes) | 554 s / 823 s |

The run shared the 6-core PC with several concurrent `msd-app` builds from other lanes, so the
figures are pessimistic. Query embedding is excluded (a stand-in embedder answers instantly); the
plan budgets 20–60 ms for it on the CPU. Known costs to cut next: candidate materialization and
term-coverage stemming for 100 candidates per query, and the per-query allowed-id set when a filter
(for example `shared_only` from MCP) is active. The index is over the 0.6 GB budget mainly because
the full vector is stored as f16 (≈ 154 MB per 100k at 768-d) next to the int8 prefix and the
word + stem FTS columns.

### Re-runs on 24 December 2026 (same corpus, same 300 queries)

`D:` is a 7,200 rpm HDD (WDC WD10EZEX), so the numbers depend on whether the OS file cache holds
the 738 MB file. Four runs, in order:

| Run | Machine | Keyword p50 / p95 / max | Hybrid p50 / p95 / max | Gate |
|---|---|---|---|---|
| 1, code as on 23 Dec | ≈ 0.5 GB free RAM, other lanes linking `msd-app` | 142 / 213 / 302 ms | 424 / 9,287 / 52,697 ms | failed (hybrid) |
| 2, code as on 23 Dec | ≈ 2 GB free, builds restarted mid-run | 538 / 1,468 / 3,711 ms | 820 / 3,354 / 14,325 ms | failed (both) |
| 3, batched candidate materialization | quiet (no other cargo), ≈ 2.5 GB free | 122 / 161 / 208 ms | 194 / 347 / 1,228 ms | failed (hybrid, timed first, cold cache) |
| 4, plus the startup warm-up before timing | quiet, about 15 min after run 3 | 107 / **129** / 147 ms | 112 / **134** / 149 ms | **passed** |

Changes between runs 2 and 4 (results unchanged: both eval runs above are byte-identical before and
after): search now materializes its up-to-100 fused candidates with one SQL statement
(`SqliteStore::chunks_by_rowids`) instead of one per candidate, takes the creator for the
explicit-mention check from the same row instead of one extra query per transcript, and the
engine has the cold-start warm-up ULTRAPLAN 3.15 asks for (`Engine::warm_up`: chunk rows, FTS
index and transcripts read once on a separate read-only connection; 251 MB in 3.6 s in run 4;
`Engine::open` runs it on a background thread in the app). Run 4 is the warm figure the plan's
budget is defined for, but its OS cache was also partly warm from run 3, so it is a best case;
the cold first query (plan: ≤ 3 s on an HDD) was not measured separately, and runs 1–2 show that
memory pressure from other programs pushes the HDD tail far past the budget.
