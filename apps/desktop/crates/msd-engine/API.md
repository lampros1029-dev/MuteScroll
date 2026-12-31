# msd-engine API (lane L1, 23 Dec 2026)

The engine owns one library: `corpus.sqlite` (transcripts, segments, chunks, word FTS5, vectors),
`catalog.sqlite` (chatbots, chats, settings) and `sources\<id>.json` (canonical copies, the rebuild
source). Types come from `msd_types::api` unless noted. Every method takes `&self` (the store sits
behind an internal mutex), except the older `import_bytes`, which keeps `&mut self` so existing
callers compile.

## Open

| Call | Notes |
|---|---|
| `Engine::open(data_root)` | File library under `data_root` (`msd_types::paths`: `corpus.sqlite`, `catalog.sqlite`, `sources\`). Starts the background embed worker. Uses `models().embedder()` / `models().reranker()`. |
| `Engine::open_with(data_root, EngineOptions)` | Same, with injected model sources, worker on/off and floor parameters (tests, eval). |
| `Engine::new()` / `Engine::new_with(options)` | In-memory library; nothing touches the disk. |
| `warm_up()` | Cold-start warm-up (ULTRAPLAN 3.15): reads `corpus.sqlite` (and its WAL) once, front to back in 1 MiB blocks (up to 2 GiB), so the OS file cache holds it; searches keep working meanwhile (24 Dec: a b-tree walk was thousands of seeks on the HDD). `open_with` already runs it on a background thread when `embed_worker` is on (the app, `--headless`); call it directly only in benches or tools. Returns bytes read. |

`EngineOptions { embedder: EmbedderSource, reranker: RerankerSource, embed_worker: bool, floor: FloorParams }`.
`EmbedderSource` is `Arc<dyn Fn() -> Option<Arc<dyn Embedder>> + Send + Sync>`; the default reads
`msd_types::models()` on every call, so a model published by L2 later is picked up without a restart.

## Search

| Call | Returns |
|---|---|
| `search_with(&SearchQuery)` | `Result<SearchResponse, String>`. Filters: `library` / `libraries` (id or name, case- and accent-insensitive), `transcript_id`, `creator` (normalized equality or prefix), `language`; `limit` (default 10, max 50); `max_per_transcript` (default 3, MCP should pass 2); `shared_only` (MCP must pass `true`); `rerank: Some(false)` skips the reranker. Unknown library, transcript or creator → `Err("Unknown library \"x\". Available: A, B.")` (≤ 20 names, sanitized). |
| `search(&str)` | Simple search over everything; errors become an empty response with `note`. |
| `search_hits(&str, limit)` | Older shape (`Vec<RetrieveHit>`, full chunk text) kept for chat and copy. |

Pipeline: query normalized (NFKC, case fold incl. final sigma, marks dropped, acronyms, numbers) →
BM25 top 100 over `{title body}` and the Snowball-style `stem` column (stopwords pruned when ≥ 3
content words remain; quoted phrases are required) → dense top 100 (int8 256-d Matryoshka prefilter
top 300, f16 full-vector rescoring) when the current embedder's vectors are loaded → RRF k = 60,
w = 1 → optional rerank of the top 30 (σ(ce); on error RRF order is kept and `rerank_mode` is
`fast mode`) → per-hit floor and calibrated answerability → dedup (normalized-content hash and
SimHash Hamming ≤ 3, folded duplicates listed in `also_in`) → per-transcript cap (lifted for a
transcript filter, raised to 4 when the query names a transcript's title or creator) → snippet
(≤ 1,200 chars, starts at the matching sentence) and citation.

`SearchResponse`: `results`, `confidence` (`high` / `medium` / `low` / `none`), `search_mode`
(`hybrid`, `partial_hybrid` while vectors are pending, `keyword_only`), `rerank_mode` (`on`, `none`,
`fast mode`), `answerability` (0–1), `note` (the "no confident match" text when `confidence` is
`none`; `results` is then empty), `took_ms`.

`SearchHit`: `id` (chunk `public_id`), `transcript_id`, `title`, `timestamp` / `end_timestamp`
(`[12:34]`, `[01:02:03]` past an hour, `¶ 3, no timestamp` for untimed imports), `start_ms` /
`end_ms` (tightened to the segments the snippet covers), `text` (snippet, verbatim), `citation`
(`Title @ [12:34]–[13:10]`), `link` + `link_kind` (`source`: the source page at that second, same
host rules as `apps/web/src/lib/seek-url.ts`; `reader`: `mutescroll-desktop://open?transcript=…&t=…`),
`open_url` (always the reader link), `speakers`, `language`, `score`, `term_coverage`, `bm25_rank`,
`dense_rank`, `dense_cosine`, `rerank_score`, `also_in`, `has_uncertain`, `injection_flag`.

## Passages and answers

| Call | Returns |
|---|---|
| `get_passage(chunk_id, PassageWindow)` | `Result<Passage, String>`: whole segments around the chunk, ±`context_seconds` (default 45) within `token_budget` (default 600 estimated tokens). Stale id → `Err("This passage id is no longer valid. Run search again.")`. A paragraph longer than a chunk is cut to the sentences around the hit. |
| `retrieve_for_answer(question, &AnswerScope)` | `Result<AnswerContext, String>`: numbered `AnswerSource`s (windows of one transcript merged when they overlap or sit within 30 s, at most 3 hits each; best hit first), `confidence`, `refuse` (true at `none`: refuse without calling the model), `closest` (up to 3, for "Show closest passages anyway"; never send them to the model). A short follow-up (≤ 6 content words, or a deictic word) is searched with `previous_question` prepended (`retrieval_query`). |
| `all_chunks(transcript_id)` | `Result<Vec<Passage>, String>`: every chunk in order with its own lines (summaries, D34). |
| `pause_embedding(reason)` | `PauseReason::{Answer, SafeMode, Battery, User}`; `pause_embedding(true/false)` still works and means `Answer`. Embedding runs only when no reason is left (`resume_embedding(reason)`, `embedding_pause_reasons()`, `embedding_paused()`, `EngineStats.pause_reasons`). |

`AnswerScope { libraries, transcript_id, shared_only, previous_question, max_sources (6), window: PassageWindow, max_per_transcript (Some(3)) }`.
`Passage.text` and `AnswerSource.text` are `[mm:ss] Speaker N: text` lines, verbatim; `quote` holds
the hit lines only; `source_url` on `AnswerSource` is the seek link when the host has one.

## Libraries

| Call | Returns |
|---|---|
| `list_libraries()` | `Vec<Library>`: "All transcripts" (`lib_all`, `is_default`) first, then by name; `transcript_count`. |
| `create_library(name, description, shared)` | Names are unique ignoring case and accents, ≤ 80 chars. |
| `rename_library(id, name)`, `set_library_shared(id, shared)` | Sharing on `lib_all` is the master switch for assistants. |
| `delete_library(id, delete_transcripts)` | `lib_all` cannot be deleted. With `true`, transcripts in no other user library are deleted (returned ids). |
| `add_to_library(lib, transcript)`, `remove_from_library(lib, transcript)` | Every transcript always stays in `lib_all`. |
| `list_shared_transcripts()` | What an assistant may read. |

Assistant visibility: nothing when `lib_all` is not shared; otherwise a transcript is visible unless
every user library it belongs to is private.

## Transcripts

| Call | Returns |
|---|---|
| `transcripts(library)` | `Result<Vec<Transcript>, String>` (brief name: `list_transcripts(library)`), by title; library by id or name. |
| `transcript(id)` | `Option<Transcript>` with `source_format`, `status` (`indexed` → `embedding` → `ready`), counts, `libraries`. |
| `read_transcript_range(id, &ReadRange)` | `Result<TranscriptText, String>` (brief name: `read_transcript(id, range)`): by time (`from_ms`/`to_ms`), by index, or whole; `max_chars` stops early with `truncated` + `next_idx`. MCP `read_transcript` should pass 8,000. |
| `set_transcript_title(id, Some(title) / None)` | Title override; search uses it at once. |
| `delete_transcript(id)` | Removes FTS rows, chunks, vectors (DB and memory), segments, memberships and `sources\<id>.json`. |
| `stats()` | `EngineStats`: counts, vectors of the current model, pending embeddings, `search_mode`, `embedding_state`. |
| `list_transcripts()`, `read_transcript(id)` | Older shapes kept for existing callers (`(id, title, language)` tuples; `Option<Vec<CanonicalSegment>>`). Prefer the calls above: they honour libraries. |

## Import

| Call | Returns |
|---|---|
| `import_paths(&[PathBuf], library)` | `Vec<ImportItem>`, one per file: files, folders (4 levels, 5,000 files), `.zip` archives of exports (zip-slip safe, 500 MB). |
| `import_file_bytes(name, bytes, library)` | `ImportItem`. |
| `import_paste(text, title, library)` | `ImportItem`: timestamped lines become TXT, anything else untimed paragraphs. |
| `import_bytes(name, bytes)` | Older: `Result<IngestReport, String>`. |
| `rebuild_from_sources()` | Re-index from `sources\` (repair). |
| `checkpoint(truncate)` | WAL checkpoint (`true` before a backup). |

Formats (content first, extension second): REST job JSON (`{status, job_id, transcription}`),
export JSON (`Transcription`), API Markdown, website "Copy as Markdown", TXT (`[mm:ss] (Speaker N: )text`),
DOCX, SRT and VTT (cues re-merged), untimed text. UTF-8 with or without BOM, UTF-16 by BOM,
Windows-1253 / 1252 fallback. `job_id` from the JSON or the file name `transcript-job_<uuid>.ext`.

`ImportItem.verdict`: `imported`; `duplicate` (same content already there; missing job id or link
filled in); `upgraded` (same content in a richer format: metadata upgraded, and JSON replaces the
segments of a text format so exact times and uncertain spans arrive); `updated` (same job or link,
new text: re-indexed in place, memberships kept); `rejected` with `reason`. Identity is
`job:<id>` → `url:<canonical link>` → `hash:<normalized text sha256>`, and a different identity with
the same text hash is the same transcript (a renamed TXT and the JSON of one job).

## Wave 3 additions (24 Dec 2026)

- **Index size**: corpus schema v3 stores the full vector as int8 with one scale (the 256-d
  prefilter prefix is derived when vectors load) and stores chunk text as `''` when it equals
  its segments joined by one space (`msd_index::sqlite::CHUNK_TEXT_SQL` rebuilds it). v1/v2
  files migrate in one transaction on open (f16 → int8, MinHash filled).
- **Near-duplicates** (3.11): MinHash 128 over word 5-shingles, LSH 32 × 4 (`minhash_band`).
  Jaccard ≥ 0.95 with durations within 2 s merges automatically (no merge across different job
  ids or links); 0.85–0.95 imports and sets `ImportItem.near_duplicate`. `merge_duplicate(keep,
  drop)` and `keep_both(a, b)` answer the prompt. `rebuild_from_sources` never merges.
- **Diversity**: SimHash/content-key collapse, then MMR λ 0.75 on the 256-d prefixes (score =
  cross-encoder when it ran, else RRF; hits without vectors are never penalized), then the
  per-transcript cap with the explicit-mention raise.
- **Query cache** (3.7): memory LRU plus the persisted `query_cache` table (LRU 2,000, key
  sha256(model ‖ prompt_v ‖ normalized query), value the vector; no query text). Cleared on
  import, delete, rebuild and shadow swap. `query_cache_len()` → (memory, disk).
- **FTS deadline** (3.6): 1.5 s for the first search after start, 250 ms after; the keyword
  list is what was scanned and `SearchResponse.keyword_partial` says so.
- **Shadow re-embed** (3.7): a new embedder id writes into `chunk_vec_shadow` while the old
  vectors stay live; when the shadow covers every chunk it swaps in one transaction. If the two
  ids share a vector space (`embed_queue::same_vector_space`: same model, other quantization or
  file hash) searches stay `hybrid` on the old vectors meanwhile; otherwise they use the
  shadow as it fills. `EngineStats.reembedding/reembed_done/reembed_total`,
  `SearchResponse.reembedding`.
- **Integrity** (7.7): `integrity::{mark_running, mark_clean_exit, quick_check, recover,
  finish_recovery}`; see the module docs.
- **Kinds** (R3-M3): `kinds::{IMPORT_REASON_KINDS, LIBRARY_ERROR_KINDS, import_reason_kind,
  library_error_kind, kind_text, localize_import_reason, localize_library_error}`;
  `ImportItem.reason_kind`.
- **Restore** (R1-05): `backup::read_backup_staged` streams entries to files; restores use it.

## Contract notes for other lanes

- The engine passes chunk text to `Embedder::embed_documents` and the raw query to `embed_query`;
  the implementation adds the model's prompt prefixes (contract in `msd_types::backend`).
- Vectors are keyed by `Embedder::model_id()`. A new id makes every chunk pending; search stays
  `keyword_only` / `partial_hybrid` until the worker catches up.
- `msd_index::DEFAULT_LIBRARY_ID` is `lib_all` (`msd_mcp::engine_backend` mirrors it).
- The default `EngineOptions` read `msd_types::models()` on every call: an embedder or reranker
  that L2 publishes after `Engine::open` is used without a restart (the worker polls every 2 s,
  `wake_embedder()` starts it at once), and removing them degrades search to `keyword_only`
  (`tests/registry.rs`).
