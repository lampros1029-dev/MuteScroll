# MuteScroll Desktop retrieval: results of 25 December 2026

Follows `eval-results-2026-12-24.md`. Same two libraries: the public fixtures (8 transcripts, 42
questions) and the operator's private set of 1,079 short English talks, which stays in
`D:\MuteScroll-eval` and never enters this repo. Totals only.

## Questions

| Set | Questions | Answerable | Not | Greek | Used for |
|---|---|---|---|---|---|
| Development | 280 | 205 | 75 | 52 | every choice below |
| Held out | 240 | 200 | 40 | 40 | run once with the finished ranking, then the refusal weights were refitted on all sets |
| Public | 42 | 36 | 6 | 20 | CI gates |

Agents wrote the questions; other agents judged the results without knowing which system found what.
For the held-out set 863 new question-talk pairs were judged: the writer's own talk was confirmed
72 times out of 72, and none of the 40 "unanswerable" questions had an answer. No person has checked
the judgments. A talk nobody judged counts as wrong, so Recall and MRR are on the low side.

## Result

| Held-out questions | Recall@5 | MRR@10 | Right talk first | Wrongly refused | Unanswerable refused |
|---|---|---|---|---|---|
| Before (commit f807889) | 0.685 | 0.519 | 41% | 48 of 200 | 38 of 40 |
| **Now** | **0.790** | **0.574** | **43%** | **9 of 200** | 35 of 40 |
| **Now, with the reranker** | **0.815** | **0.666** | **56%** | 9 of 200 | 35 of 40 |

| Development questions | Recall@5 | MRR@10 | Right talk first | Wrongly refused | Unanswerable refused |
|---|---|---|---|---|---|
| Before (commit f807889) | 0.698 | 0.630 | 58% | 41 of 205 | 75 of 75 |
| **Now** | **0.780** | **0.692** | **62%** | **7 of 205** | 73 of 75 |
| **Now, with the reranker** | **0.820** | **0.743** | **69%** | 7 of 205 | 73 of 75 |

Held out, before → now with the reranker: 33 questions fixed, 7 broken (sign test p < 0.001). The
reranker alone: Recall@5 +0.025 (95% −0.020 to +0.070, not significant), MRR +0.092 (+0.051 to
+0.135). So it mostly moves the right talk up; it rarely finds one that was missing.

Public questions (S3, the CI gate): Recall@5 0.972, MRR@10 0.938, wrongly refused 1 of 36,
unanswerable refused 5 of 6 (6 of 6 before; the sixth now shows results marked as a weak match).
With the reranker MRR@10 is 0.944 and the rest is the same.

By kind of question, held out, now with the reranker: exact quote, keyword, number and misspelled
1.00, direct question 0.92, Greek over English talks 0.80 (0.53 before), paraphrase 0.64 (0.42
before). Paraphrases stay the weak spot.

## What changed

- **Refusal (`FLOOR_V = 3`).** Shared words counted too much: a Greek question over an English talk
  shares none, and 26 of 40 were refused. Such questions are now judged by meaning alone, and words
  weigh well under half of what they did. On all 562 questions 3.9% of the answerable ones are
  refused (20.6% before) and 93.4% of the unanswerable ones (98.3% before). Cross-validation gives
  6% and 94%, the figures to expect on new questions. The held-out set corrected a first fit that
  looked perfect on the development questions (75 of 75) and then refused 14.5% of the held-out
  answerable ones.
- **Closest passages.** A search without a confident match now shows up to three closest passages
  under that heading instead of an empty page. Assistants still get an empty result with the note.
- **Reranker.** A small cross-encoder reads the top 20 passages, 600
  characters each, and gets 70% of the say in the order. On four processor threads that takes 1.7 s
  and 315 MB of memory. It never holds up the rest of the app: it reads outside the library's lock,
  and a search uses only what it has already read. No search waits for it to load. Once it is loaded,
  Ask and assistants wait for the reading (8 s at most, then it rests), and the search screen shows
  quick results first and improves them when typing stops. The operator approved it on 25 December:
  it is the fourth and last download (164 MB). If it is missing, fails or is switched off by the
  signed manifest (`flags.reranker`), search keeps the order it had without it. PCs of the search-only
  tier do not load it, and it gives way when memory is short.
- **First start with nothing in the file cache (mechanical disk, about 3 GB of free memory).** With
  and without the reranker, the median search takes 0.17 to 0.19 s and 95% take under 0.29 s. In the
  first minute, while the answer model is read from disk for the first time, single searches took
  longer: the slowest one per run was 1.5 to 8.6 s with the reranker (6 runs) and 0.5 to 15 s
  without it (4 runs). The reranker is not the cause; the cause is not settled.
- **Transcripts pasted as one paragraph.** Answers, `get_passage` and summaries got the whole talk
  as one source (12,658 tokens in the test). They now get the sentences around the hit. Assistants
  got the first 4,000 characters whatever passage they asked for, and could not read on; `fetch` now
  returns the passage and `read_transcript` goes to the end. The tool definitions did not change.
- **Questions about one transcript.** All hits of a talk could merge into one source, which is cut
  at the token budget in the talk's order, so the best passage was lost when it was said late. A
  source now holds at most three hits and, when space is short, keeps the best one's own words.
- **Memory of the chat server.** llama-server keeps every earlier prompt in memory, up to 8 GB by
  default: about 130 MB per question with 4,000 tokens of sources (1.95 GB → 3.13 GB after ten).
  With `--cache-ram 0` it stays at 1.96 GB. Follow-up questions are as fast as before (0.3 s); going
  back to an earlier question reads its sources again (2.8 s instead of 0.4 s on the GPU). The
  embedding server does not grow (240 passages: 399 → 421 MB).

## Speed

`cargo test -p msd-eval --release --test bench -- --ignored`, 100,397 passages: hybrid search p50
103 ms, p95 119 ms; keyword search p50 88 ms, p95 103 ms (gate: p95 under 300 ms). The question's own
embedding is not included.

`cargo test -p msd-runtime --test real_reranker -- --ignored`, the small reranker through the app's
own code on this PC (i5-11400F, five threads): loads in 7.4 s in the background, reads 20 passages in
1.1 s, and puts the right one first for an English and a Greek question over English text.

Searching right after a first start from a hard disk (a throwaway profile on a 7,200 rpm disk, file
cache emptied, the 1.3 GB answer model loading from the same disk, a settings save every 0.4 s),
measured in the app's window from typing to results on screen:

| Build | Starts | Median | 95th percentile | Slowest |
|---|---|---|---|---|
| Before | 2 | 0.20 s | 5.7 s, 3.6 s | 11.6 s, 11.2 s |
| After | 3 | 0.17–0.19 s | 0.22–0.23 s | 0.4 s, 1.6 s, 4.0 s |

Before, a search saved its own query vector, and one settings save held the window's main thread, so
both waited for the disk. Now a search reads through a connection of its own, the background worker
saves query vectors, and commands that touch the disk run off the main thread. What is left is the
first search of a start; after half a second the screen says that it is searching.

## Tried and left out

| Idea | Result (Recall@5 / MRR@10, development, ranking only; app 0.795 / 0.700) | Why not |
|---|---|---|
| A 4 times larger reranker | 0.849 / 0.787–0.800 against 0.849 / 0.766 for the small one | no better at Recall@5, too slow without a graphics card |
| 60-word windows for the vectors | 0.834 / 0.724; with the reranker 0.859 / 0.765 | 4.2 times the vectors for about 0.01 on top of the reranker |
| Two embedding models together | 0.849 / 0.730 | a second model to download and run |
| Another embedding model alone | 0.820 / 0.714 and 0.824 / 0.710 | within noise, needs a new index |
| First 600 characters instead of the best 600 | 0.829 / 0.734 against 0.834 / 0.759 | loses MRR for no saving |
| Distance of the best passage to the rest, in the refusal rule | AUC 0.992 against 0.989 | the same weights refused 36% of the answerable public questions |

## Limits

One subject area, English talks without timestamps, agent-written questions and judgments. The
refusal weights have now seen every question set, so their next honest test needs new questions.
