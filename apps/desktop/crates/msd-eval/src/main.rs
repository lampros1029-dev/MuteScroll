//! `msd-eval` — retrieval eval and latency bench for MuteScroll Desktop.
//!
//! ```text
//! msd-eval run   [--fixtures DIR] [--embed-url http://127.0.0.1:PORT | --llama-server EXE --embed-model GGUF]
//!                [--model-id NAME] [--md OUT.md] [--json OUT.json]
//! msd-eval run   ... --pool POOL.json   (top-5 files of every system per question, for judging)
//! msd-eval run   ... --ranks RANKS.json (keyword and dense ranks of each hybrid hit)
//! msd-eval bench [--dir DIR] [--chunks 100000] [--queries 300] [--json OUT.json]
//! ```

use std::path::PathBuf;
use std::process;
use std::sync::Arc;

use msd_eval::http_embedder::{HttpEmbedder, LocalServer};
use msd_eval::{bench, default_fixture_root, load_gold, markdown, run_all};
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
        let response = engine.engine.search_with(&msd_types::api::SearchQuery {
            query,
            limit: Some(10),
            ..Default::default()
        })?;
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
        for row in msd_eval::features(&root, embedder.clone())? {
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
    if let Some(out) = arg(args, "--ranks") {
        let embedder = embedder.ok_or("--ranks needs an embedding model")?;
        let json =
            serde_json::to_string(&msd_eval::ranks(&root, embedder)?).map_err(|e| e.to_string())?;
        return std::fs::write(&out, json).map_err(|e| e.to_string());
    }
    if let Some(out) = arg(args, "--pool") {
        let pooled = msd_eval::pool(&root, embedder)?;
        let files: usize = pooled.iter().map(|q| q.files.len()).sum();
        println!(
            "{} questions, {files} question-file pairs to judge",
            pooled.len()
        );
        let json = serde_json::to_string_pretty(&pooled).map_err(|e| e.to_string())?;
        return std::fs::write(&out, json).map_err(|e| e.to_string());
    }
    let gold = load_gold(&root)?;
    let reports = run_all(&root, embedder)?;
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
