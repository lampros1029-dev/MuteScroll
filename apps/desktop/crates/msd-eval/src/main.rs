//! `msd-eval` — retrieval eval and latency bench for MuteScroll Desktop.
//!
//! ```text
//! msd-eval run   [--fixtures DIR] [--embed-url http://127.0.0.1:PORT | --llama-server EXE --embed-model GGUF]
//!                [--model-id NAME] [--md OUT.md] [--json OUT.json]
//! msd-eval run   ... --pool POOL.json   (top-5 files of every system per question, for judging)
//! msd-eval run   ... --ranks RANKS.json (keyword and dense ranks of each hybrid hit)
//! msd-eval run   ... --dump-chunks CHUNKS.json (every passage as the app chunks it)
//! msd-eval run   ... --candidates OUT.json (per question: the engine's keyword, dense and fused
//!                    lists before reranking, the floors, de-duplication, MMR and the cap; the
//!                    floor features; the final answers with the floor on, off, and MMR off)
//! msd-eval run   ... --gold FILE   (questions from FILE instead of <fixtures>\gold.json; keep
//!                    FILE outside the fixture folder)
//! msd-eval run   ... --rerank-url http://127.0.0.1:PORT   (rerank with a llama-server in rerank mode)
//! msd-eval run   ... --no-mmr      (skip the MMR reordering)
//! msd-eval run   ... --cap N       (N passages per transcript instead of the app's 3)
//! msd-eval bench [--dir DIR] [--chunks 100000] [--queries 300] [--json OUT.json]
//! ```

use std::path::PathBuf;
use std::process;
use std::sync::Arc;

use msd_eval::http_embedder::{HttpEmbedder, HttpReranker, LocalServer};
use msd_eval::{bench, default_fixture_root, markdown, run_all, RunOptions};
use msd_types::Embedder;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("run");
    let result = match command {
        "run" => run(&args),
        "bench" => run_bench(&args),
        "cold" => run_cold(&args),
        _ => Err(format!("unknown command {command}; use run, bench or cold")),
    };
    if let Err(err) = result {
        eprintln!("{err}");
        process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let root = arg(args, "--fixtures")
        .map(PathBuf::from)
        .unwrap_or_else(default_fixture_root);
    let model_id = arg(args, "--model-id").unwrap_or_else(|| "embeddinggemma-2-Q8_0".to_string());
    let options = RunOptions {
        gold: arg(args, "--gold").map(PathBuf::from),
        no_mmr: args.iter().any(|a| a == "--no-mmr"),
        cap: match arg(args, "--cap") {
            Some(value) => Some(
                value
                    .parse::<u32>()
                    .ok()
                    .filter(|cap| *cap >= 1)
                    .ok_or("--cap needs a whole number, 1 or more")?,
            ),
            None => None,
        },
    };
    if let Some(gold) = &options.gold {
        let name = gold.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let inside =
            gold.parent()
                .is_some_and(|dir| match (dir.canonicalize(), root.canonicalize()) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => dir == root,
                });
        if inside && name != "gold.json" && name != "questions.json" {
            return Err(format!(
                "Keep {name} outside the fixture folder: every other .json there is read as a transcript."
            ));
        }
    }
    let mut _server: Option<LocalServer> = None;
    let mut url = arg(args, "--embed-url");
    if url.is_none() {
        if let (Some(exe), Some(model)) = (arg(args, "--llama-server"), arg(args, "--embed-model"))
        {
            let server = LocalServer::start(&exe, &model, 18_931)?;
            url = Some(server.url.clone());
            _server = Some(server);
        }
    }
    let embedder: Option<Arc<dyn Embedder>> = match url {
        Some(url) => Some(Arc::new(HttpEmbedder::connect(&url, &model_id)?)),
        None => None,
    };
    if let Some(url) = arg(args, "--rerank-url") {
        msd_types::models().set_reranker(Some(Arc::new(HttpReranker::connect(&url)?)));
    }
    if let Some(file) = arg(args, "--chunks") {
        let engine = msd_eval::FixtureEngine::build(&root, None, msd_eval::no_floor())?;
        let id = engine
            .files
            .iter()
            .find(|(_, name)| **name == file)
            .map(|(id, _)| id.clone())
            .ok_or_else(|| format!("{file} is not a fixture"))?;
        for passage in engine.engine.all_chunks(&id)? {
            println!(
                "{} {}-{} tokens={} | {} … {}",
                passage.ids[0],
                passage.start_ms.unwrap_or(0) / 1000,
                passage.end_ms.unwrap_or(0) / 1000,
                passage.est_tokens,
                passage.text.chars().take(60).collect::<String>(),
                passage
                    .text
                    .chars()
                    .rev()
                    .take(60)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            );
        }
        return Ok(());
    }
    if let Some(query) = arg(args, "--query") {
        let engine = msd_eval::FixtureEngine::build(&root, embedder.clone(), msd_eval::no_floor())?;
        if embedder.is_some() {
            engine.engine.embed_pending()?;
        }
        let response = engine.engine.eval_search(
            &msd_types::api::SearchQuery {
                query,
                limit: Some(10),
                max_per_transcript: options.cap,
                ..Default::default()
            },
            &options.switches(),
        )?;
        println!(
            "confidence={} mode={} p={:.3}",
            response.confidence, response.search_mode, response.answerability
        );
        for hit in response.results {
            println!(
                "{} {}-{} {} bm25={:?} dense={:?} cos={:?} cov={:.2} | {}",
                engine
                    .files
                    .get(&hit.transcript_id)
                    .cloned()
                    .unwrap_or_default(),
                hit.start_ms.unwrap_or(0) / 1000,
                hit.end_ms.unwrap_or(0) / 1000,
                hit.timestamp,
                hit.bm25_rank,
                hit.dense_rank,
                hit.dense_cosine,
                hit.term_coverage,
                hit.text.chars().take(90).collect::<String>()
            );
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--dump") {
        for row in msd_eval::features(&root, embedder.clone(), &options)? {
            println!(
                "{:<16} {:<16} ans={} cos={} gap={:.3} cov={:.2} agree={} hits={}",
                row.qid,
                row.category,
                row.answerable as u8,
                row.max_cos
                    .map(|c| format!("{c:.3}"))
                    .unwrap_or_else(|| "-".into()),
                row.cos_gap,
                row.coverage_top1,
                row.agree5,
                row.hits
            );
        }
        return Ok(());
    }
    if let Some(out) = arg(args, "--dump-chunks") {
        // Every passage as the app chunks it, for experiments outside the engine.
        let built = msd_eval::FixtureEngine::build(&root, None, msd_eval::no_floor())?;
        let mut rows = Vec::new();
        for (id, file) in &built.files {
            for (ord, passage) in built.engine.all_chunks(id)?.into_iter().enumerate() {
                rows.push(serde_json::json!({
                    "file": file,
                    "ord": ord,
                    "id": passage.ids.first().cloned().unwrap_or_default(),
                    "tokens": passage.est_tokens,
                    // The passage's own words, without the reader's time and speaker labels.
                    "text": passage.segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" "),
                }));
            }
        }
        println!("{} passages", rows.len());
        let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
        return std::fs::write(&out, json).map_err(|e| e.to_string());
    }
    if let Some(out) = arg(args, "--candidates") {
        // The engine's own candidate lists and final answers, for experiments outside the engine.
        let rows = msd_eval::candidates(&root, embedder, &options)?;
        let count = |pred: &dyn Fn(&msd_eval::CandidateQuestion) -> bool| {
            rows.iter().filter(|row| pred(row)).count()
        };
        println!(
            "{} questions ({} answerable): {} hybrid, {} keyword only, {} with a keyword list cut short by its deadline{}",
            rows.len(),
            count(&|row| row.answerable),
            count(&|row| row.search_mode == "hybrid"),
            count(&|row| row.search_mode == "keyword_only"),
            count(&|row| row.keyword_partial),
            options.label()
        );
        let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
        return std::fs::write(&out, json).map_err(|e| e.to_string());
    }
    if let Some(out) = arg(args, "--ranks") {
        let embedder = embedder.ok_or("--ranks needs an embedding model")?;
        let json = serde_json::to_string(&msd_eval::ranks(&root, embedder, &options)?)
            .map_err(|e| e.to_string())?;
        return std::fs::write(&out, json).map_err(|e| e.to_string());
    }
    if let Some(out) = arg(args, "--pool") {
        let pooled = msd_eval::pool(&root, embedder, &options)?;
        let files: usize = pooled.iter().map(|q| q.files.len()).sum();
        println!(
            "{} questions, {files} question-file pairs to judge",
            pooled.len()
        );
        let json = serde_json::to_string_pretty(&pooled).map_err(|e| e.to_string())?;
        return std::fs::write(&out, json).map_err(|e| e.to_string());
    }
    let gold = options.load_gold(&root)?;
    let reports = run_all(&root, embedder, &options)?;
    let md = markdown(&reports, &gold);
    println!("{md}");
    if let Some(out) = arg(args, "--md") {
        std::fs::write(&out, &md).map_err(|e| e.to_string())?;
    }
    if let Some(out) = arg(args, "--json") {
        let json = serde_json::to_string_pretty(&reports).map_err(|e| e.to_string())?;
        std::fs::write(&out, json).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn run_bench(args: &[String]) -> Result<(), String> {
    let dir = arg(args, "--dir")
        .map(PathBuf::from)
        .unwrap_or_else(bench::default_dir);
    let chunks = arg(args, "--chunks")
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000);
    let queries = arg(args, "--queries")
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let report = bench::run(&dir, chunks, queries)?;
    let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    println!("{json}");
    if let Some(out) = arg(args, "--json") {
        std::fs::write(&out, &json).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `msd-eval cold --dir DIR [--json OUT]`: first queries of a fresh process (evict the OS file
/// cache before running it).
fn run_cold(args: &[String]) -> Result<(), String> {
    let dir = arg(args, "--dir")
        .map(PathBuf::from)
        .unwrap_or_else(bench::default_dir);
    let report = bench::cold(&dir, args.iter().any(|a| a == "--warm-first"))?;
    let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    println!("{json}");
    if let Some(out) = arg(args, "--json") {
        std::fs::write(&out, &json).map_err(|e| e.to_string())?;
    }
    Ok(())
}
