//! Ignored integration test with the real reranker file from `components.toml` (run it yourself):
//!
//!   $env:MSD_COMPONENTS = "D:\msd-dev-data\components"
//!   $env:MSD_RERANKER = "D:\models\multilingual-reranker-small-v1.2-Q8_0.gguf"
//!   cargo test -p msd-runtime --test real_reranker -- --ignored --nocapture
//!
//! Starts the reranker through [`LlamaReranker`] the way the app does, and checks that nobody
//! waits for it to load, that it puts the right passage first in English and across languages,
//! that a repeated search reads nothing again, and that no process is left behind.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_runtime::launch::{Device, ServerRole};
use msd_runtime::rerank::{LlamaReranker, DEADLINE};
use msd_runtime::supervisor::{ManagedServer, ServerConfig};
use msd_types::backend::Reranker;

fn best(scores: &[f32]) -> usize {
    (0..scores.len())
        .max_by(|&a, &b| scores[a].total_cmp(&scores[b]))
        .expect("scores")
}

#[test]
#[ignore = "needs the downloaded runtime and a reranker file"]
fn a_real_reranker_reads_passages_through_the_app() {
    let components = std::env::var_os("MSD_COMPONENTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data\components"));
    let exe = components
        .join("runtime")
        .join("llama-b13465")
        .join("llama-server.exe");
    let model = std::env::var_os("MSD_RERANKER").map(PathBuf::from);
    let Some(model) = model.filter(|m| m.is_file() && exe.is_file()) else {
        eprintln!("skipped: the runtime is not on this PC or MSD_RERANKER names no file");
        return;
    };
    let hw = msd_hw::probe();
    let server = ManagedServer::new(ServerConfig {
        role: ServerRole::Rerank,
        exe,
        model_mb: std::fs::metadata(&model).map_or(0, |m| m.len() / (1024 * 1024)),
        model,
        logs_dir: msd_components::scratch_dir().join("real-reranker-logs"),
        ctx: 2048,
        threads: hw.rerank_threads(),
        preferred: Device::Cpu,
        gpu_name: None,
        pooling: None,
        health_timeout: Duration::from_secs(120),
        background: true,
    });
    let reranker = LlamaReranker::new(Arc::clone(&server), "test-reranker");

    // The answer is passage 13 of 20; the others talk about the same studio.
    let mut passages: Vec<String> = (0..20)
        .map(|i| {
            format!(
                "Remark {i} about the studio: we talked for a while about the room, the lights \
                 and who brings the coffee on day {i}. {}",
                "It was a long day and nobody wrote anything down. ".repeat(8)
            )
        })
        .collect();
    passages[13] = "The rent for the new studio is 1,850 euros a month, heating included. \
                    We signed for three years."
        .into();
    let english = "How much do we pay for the studio every month?";
    let greek = "Πόσο ενοίκιο πληρώνουμε τον μήνα για το στούντιο;";

    // Nobody waits for the model to load.
    let t = Instant::now();
    assert!(reranker.rerank(english, &passages).is_err());
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    server.ensure_running().expect("the reranker starts");
    let load_ms = t.elapsed().as_millis();

    for question in [english, greek] {
        let t = Instant::now();
        let scores = reranker.rerank(question, &passages).expect("scores");
        let read_ms = t.elapsed().as_millis();
        assert_eq!(scores.len(), passages.len());
        assert!(scores.iter().all(|s| s.is_finite()));
        let mut sorted = scores.clone();
        sorted.sort_by(|a, b| b.total_cmp(a));
        eprintln!(
            "{question} load {load_ms} ms, 20 passages {read_ms} ms on {} threads, best {:.3}, next {:.3}",
            hw.rerank_threads(),
            sorted[0],
            sorted[1]
        );
        assert_eq!(best(&scores), 13, "{scores:?}");
        assert!(t.elapsed() < DEADLINE);

        // The same search again: the same scores, from memory.
        let t = Instant::now();
        let ready = reranker.ready_scores(question, &passages).expect("ready");
        assert_eq!(ready, scores.iter().copied().map(Some).collect::<Vec<_>>());
        assert!(t.elapsed() < Duration::from_millis(50), "{:?}", t.elapsed());
    }
    eprintln!(
        "passages this PC reads in time: {}",
        reranker.max_passages()
    );

    server.stop();
    assert!(!server.is_running());
}
