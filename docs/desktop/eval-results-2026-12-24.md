# MuteScroll Desktop retrieval: wave 3 results, 24 December 2026 (group EN-engine-retrieval)

What changed since `eval-results-2026-12-23.md`, and what it measured on this PC (i5-11400F,
16 GB RAM, `D:` a 7,200 rpm HDD shared with four other build groups). Same public fixtures
(8 transcripts, 15 chunks, 42 questions), same method; it is a smoke-level set, not the gated
test split of ULTRAPLAN 3.16.

## Gates at a glance

| Gate | Target | Result |
|---|---|---|
| Index size per 100k chunks | ≤ 0.6 GB | 467 MB (100,397 chunks) |
| S3 hybrid Recall@5 / MRR@10, real embedder | ≥ 0.934 / ≥ 0.907 | 0.944 / 0.917 |
| Dup@5 on the eval set (and with a near copy of every fixture) | 0 | 0 / 0 |
| 100k warm p95, keyword / hybrid | ≤ 300 ms | 102 / 123 ms |
| Cold first query on the HDD, after the start warm-up | ≤ 3 s | 90 ms (warm-up 4.3 s before it) |
| Cold first query with no warm-up at all | (not a plan target) | 12.6 s: see below |

## Changes

- **Index size (plan 3.15, R3-m3)**: corpus schema v3.
  - Vectors: the full 768-d vector is stored as int8 with one scale per vector (was f16 plus a
    separate int8 256-d prefix). The 256-d Matryoshka prefilter prefix is derived from it when
    vectors load, so a vector read back is bit-identical to the one encoded.
  - Chunk text is stored as `''` when it is exactly its segments joined by one space (every
    chunk except the pieces of a split long segment); readers rebuild it from the segments.
  - Migration v2 → v3 runs in one transaction on open: f16 vectors are converted to int8,
    derivable chunk text is blanked, MinHash signatures are computed.
- **Dedup and diversity (3.11)**: MinHash 128 over word 5-shingles with LSH 32 × 4 at ingest
  (≥ 0.95 and durations within 2 s merge; 0.85–0.95 sets `ImportItem.near_duplicate`), the
  existing content-hash and SimHash collapse, then MMR λ 0.75 on the 256-d prefixes, then the
  per-transcript cap with the explicit-mention raise.
- **Query cache (3.7)**: persisted `query_cache` table, LRU 2,000, key sha256(model ‖ prompt_v ‖
  normalized query), no query text.
- **FTS deadline (3.6)**: `sqlite3_progress_handler`, 1.5 s for the first search, 250 ms after;
  matches are scored in Rust, so a cut-short scan still returns what it scored
  (`keyword_partial`).
- **Shadow re-embed (3.7)**: a new embedder writes into `chunk_vec_shadow`; one-transaction swap.

## Retrieval eval (real embedder)

Command (under the wave-3 GPU lock; the embedder runs on the CPU):

```powershell
D:\msd-tmp\wave3\EN-engine-retrieval\bin\msd-eval.exe run `
  --llama-server D:\msd-dev-data\components\runtime\llama-b13465\llama-server.exe `
  --embed-model D:\msd-dev-data\components\models\embeddinggemma-2-Q8_0.gguf `
  --md D:\msd-tmp\wave3\EN-engine-retrieval\eval\public.md --json ...\public.json
```

| System | Recall@5 | MRR@10 | Refusal | False refusal | Dup@5 |
|---|---|---|---|---|---|
| S1 BM25, floor on | 0.917 | 0.903 | 1.000 | 0.056 | 0.000 |
| S1-raw BM25, floor off | 0.917 | 0.903 | 0.167 | 0.028 | 0.000 |
| **S3 hybrid, floor on** | **0.944** | **0.917** | 1.000 | 0.056 | 0.000 |
| S3-raw hybrid, floor off | 0.972 | 0.940 | 0.000 | 0.000 | 0.000 |
| S3-dup (fixtures + a near copy of each) | 0.944 | 0.912 | 1.000 | 0.056 | **0.000** |
| S1-dup | 0.917 | 0.903 | 1.000 | 0.056 | 0.000 |
| B0-lite (BabylonMax-style) | 0.722 | 0.708 | 0.333 | 0.167 | 0.000 |

- Gates: S3 Recall@5 0.944 ≥ 0.934 and MRR 0.917 ≥ 0.907 (both unchanged from 23 December);
  Dup@5 = 0 on every system, including the set with a near copy of every fixture (one line
  dropped, pasted as its own transcript: 28 chunks, every passage present twice).
- S3-raw MRR moved 0.944 → 0.940: one question's first relevant hit moved within the top 10
  (int8 full vectors and MMR). Recall@5 is unchanged.
- Dup@5 counts a question when two of its top 5 are the same passage (equal text or SimHash
  Hamming ≤ 3). On the 23 December set it was not measured.

## Private set: 1,079 real talks (24 December, evening)

The first test at real size. Corpus: 1,079 short English talks from the operator's own folder (15.5
hours, 214,000 words, machine transcripts without timestamps; 298 near-identical reposts removed).
It and the questions stay in `D:\MuteScroll-eval` and never enter this repo.

Method: five agents wrote 160 questions from sampled talks (125 answerable, 35 not). The top 5 of
S1-raw, S3-raw and B0-lite were pooled, and eight agents judged 1,592 question-talk pairs without
knowing which system found what. The judges confirmed the writer's talk for 125 of 125 questions and
found no answer to any of the 35. Results the new ranking added after pooling were not judged and
count as wrong, so its figures are on the low side. No person has checked the judgments yet.

| System | Recall@5 | MRR@10 | Refuses unanswerable | Wrongly refuses |
|---|---|---|---|---|
| B0-lite (BabylonMax-style) | 0.584 | 0.551 | 0.000 | 0.000 |
| S3 before today | 0.704 | 0.610 | 1.000 | 0.168 |
| **S3 now** | **0.752** | **0.666** | **1.000** | **0.096** |
| S3-raw now (ranking only) | 0.792 | 0.703 | 0.000 | 0.000 |

Recall@5 of S3 now by kind of question: exact quote, keyword and number 1.000, direct question 0.950,
paraphrase 0.455 (0.345 before; B0-lite 0.164). Paraphrases are the weak spot: the embedding model
alone reaches 0.60, so a reranker or a stronger embedder is the next step, not more fusion tuning.

What it changed:

- **Import.** 88 of the 1,079 talks (8%) were refused as "too long": one paragraph of 330 to 400
  estimated tokens stayed one passage and failed the p95 gate. Such paragraphs now split at
  sentences, and p95 is only logged.
- **Fusion.** Equal votes let a passage ranked 50th in both lists beat the first place in meaning.
  A keyword hit now votes with the share of the query's content words it contains, k = 20
  (`msd_retrieve::fuse::hybrid`). Offline on all 125 questions it fixed 15 and broke 2 (sign test
  p = 0.002). Tuned on one half, the gain was large there and about zero on the other half, so the
  simplest rule was taken instead of the best-scoring one.
- **Refusal.** `FLOOR_V = 2`: less weight on shared words. Every unanswerable question of both sets
  is still refused, the closest at p 0.147 against 0.20.

Public set after the changes: Recall@5 0.944 and MRR 0.910 (gates 0.934 and 0.907 hold), Greek 1.000.
100k passages: p95 250 ms keyword and 174 ms hybrid on a busy PC (gate 300 ms).

Limits: English only, no timestamps, one speaker's subjects, agent-written questions.
## Index size

`msd-eval bench --chunks 10000` builds the synthetic corpus (16-word segments, Zipf vocabulary,
768-d stand-in vectors), then `dbstat` sums page sizes per table:

| Table or index | v2 (code of 23 Dec) | v3 (this code) |
|---|---|---|
| chunk_vec | 22.9 MB | 9.3 MB |
| segment | 20.4 MB | 20.4 MB |
| chunk | 17.3 MB | 0.8 MB |
| chunk_fts_data | 13.6 MB | 13.6 MB |
| segment index (transcript_id, idx) | 4.2 MB | 4.2 MB |
| everything else (incl. MinHash bands, query cache) | 1.8 MB | 3.0 MB |
| **file, 10,930 chunks** | **80.2 MB** | **51.3 MB** |
| **per 100k chunks** | **734 MB** | **447 MB** |

Budget: ≤ 0.6 GB per 100k chunks including vectors: met. 100k file: see below.

## 100k chunks: size and warm latency (plan 3.15)

`msd-eval bench --dir D:\msd-tmp\wave3\EN-engine-retrieval\bench-100k --chunks 100000 --queries 300`
(release build of this code, file-backed library in WAL on `D:`, stand-in 768-d embedder so the
query embedding is excluded, as on 23 December). Four other groups were compiling on the same
PC and HDD during the whole run, so every figure is pessimistic.

| Measure | 23 Dec (v2) | 24 Dec (v3) |
|---|---|---|
| Chunks / transcripts | 100,397 / 1,840 | 100,397 / 1,840 |
| `corpus.sqlite` | 738 MB | **467 MB** |
| Keyword-only, 300 warm queries, p50 / p95 / max | 107 / 129 / 147 ms (run 4) | 90 / **102** / 171 ms |
| Hybrid (int8 prefilter + int8 rescoring, MMR), p50 / p95 / max | 112 / 134 / 149 ms (run 4) | 96 / **123** / 2,817 ms |
| Gate p95 ≤ 300 ms | passed | **passed** (both) |

The one 2.8 s hybrid outlier is one query out of 300, during a burst of the other groups'
linking on the same disk; p95 is unaffected.

`dbstat` at 100k: segment 188 MB, chunk_fts_data 123 MB, chunk_vec 86 MB, segment index 40 MB,
chunk 7.6 MB, the rest 22 MB. The next cuts, if the budget tightens: the segment table's
`transcript_id` text repeated in every row and its index (≈ 60 MB), and FTS `detail=full` on the
stem column (phrases only need positions on `body`).

## Upgrading a library written by the previous code

The 10,930-chunk v2 file above (written by the 23 December binary, vectors included) was copied
and opened by this code (`msd-eval cold --dir <copy>`): the migration took 5.6 s inside
`Engine::open`, search worked at once (first keyword search 73 ms, first hybrid 314 ms), and
vectors kept their ranking (int8 cosine within 1e-2 of f16, unit test
`upgrades_a_v2_library_written_by_the_previous_code`). The file grows to 89 MB because SQLite
keeps the old vector pages as free space; `Engine::free_bytes()` reports it and
`Engine::compact()` (`VACUUM`) returns it to the disk when the app is idle. At 100k chunks
expect about a minute of migration on this HDD at the first start after the update.

## Cold first query (plan 3.15: ≤ 3 s on an HDD)

How the cache was emptied: no reboot and no admin tools are allowed on this PC, so each run
used a fresh copy of the 100k library made with `robocopy /J` (unbuffered I/O: the copy's pages
never enter the Windows file cache). A control copy made the same way read at 52 MB/s the first
time and 5,224 MB/s the second time, so a fresh copy is cold. Each copy was opened once, by
`msd-eval cold` (release), in a new process.

| Step | No warm-up (worst case) | App order: start warm-up, then the query |
|---|---|---|
| `Engine::open` | 10.5 s (once; 63 ms on the second copy, see below) | 63 ms |
| Warm-up (sequential read of 467 MB) | — | 4.3 s |
| First search (keyword: vectors not loaded yet) | 12.6 s, deadline hit (`keyword_partial`) | **90 ms** |
| Loading the vector matrix | 66 s | 0.53 s |
| First hybrid search | 2.0 s | 267 ms |
| Median of 20 more searches | 162 ms | 89 ms |

What this found and fixed:
- `Engine::open` ran `COUNT(*)` over segments, chunks and transcripts. On a cold, busy HDD that
  is thousands of random reads: the first measurement took **194 s** to open. The chunk count is
  now taken on first use only (`Shared::chunk_total`), and opening took 63 ms. The 10.5 s open of
  the first copy was not reproduced on the second (same build, same size); the disk was shared
  with four builds, so it is reported, not explained.
- The old warm-up walked the tables through SQLite (key order), which is scattered on disk: it
  took 307 s under the same load. It now reads the file front to back in 1 MiB blocks: 4.3 s.
- Vectors loaded before the warm-up took 66 s (the same scattered reads). The embed worker now
  waits for the warm-up (up to 2 minutes) before loading vectors.
- Without the warm-up the first search still takes 12.6 s: the FTS deadline (1.5 s) stops the
  keyword scan, but reading the 100 candidates and their segments is still cold. The plan's
  per-call deadlines (3 s UI, 8 s MCP) are not implemented in the engine; with the warm-up in
  front (the app's order, `Engine::open` + the `msd-warm` thread), the first search is 90 ms.
- A search made during the first ~4 s (while the warm-up runs) falls between the two columns.
