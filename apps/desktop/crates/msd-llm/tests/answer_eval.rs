//! Answer smoke eval over the public corpus `apps/desktop/eval/public` (review R3-M6). The D18
//! corpus, its questions and its gates stay the operator's; this only measures. Run it by hand:
//!
//! ```text
//! cargo test -p msd-llm --test answer_eval -- --ignored --nocapture
//! ```
//!
//! Every question in `gold.json` takes the product path: the engine (`msd_engine::Engine`)
//! imports the public transcripts and builds the answer context, then `msd_llm::answer` runs
//! with Qwen3.5-2B on the pinned `llama-server.exe` (`Vulkan0`, `MSD_REAL_DEVICE=none` for the
//! CPU) through the runtime's own supervisor and client. The embedder is not started, so
//! retrieval is the engine's lexical path; cross-language questions measure that.
//!
//! Measured per question and in total:
//! - citations: every `[n]` names a passage (`missing_source`), answered questions cite, and a
//!   cited passage overlaps a gold span (30% of the shorter interval, as `gold.json` defines);
//! - refusal: unanswerable questions are refused (before or by the model), answerable ones not;
//! - numbers: number badges (`number_not_found`, `number_wording`), and numbers in the answer
//!   whose value is in none of the corpus transcripts;
//! - Greek: Greek questions get Greek answers (`language` and no `language_mismatch`).
//!
//! Results go to `<MSD_TEST_ROOT>/answer-eval.json` (default `D:\msd-tmp\answers`) and print
//! as Markdown tables for `docs/desktop/answer-eval-*.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use msd_engine::Engine;
use msd_llm::answer::{answer, AnswerRequest, Event, Retrieval};
use msd_llm::numbers::mentions_in;
use msd_llm::{CancelToken, Profile, Tier};
use msd_runtime::chat::LlamaChat;
use msd_runtime::launch::{Device, ServerRole};
use msd_runtime::supervisor::{ManagedServer, ServerConfig};
use msd_types::api::{AnswerSource, ChatDone};
use msd_types::{ChatModel, Lang};
use serde_json::{json, Value};

const MODEL_ID: &str = "qwen3.5-2b-instruct-q4_k_m";
const CONTEXT: u32 = 8192;

fn components() -> PathBuf {
    std::env::var_os("MSD_COMPONENTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data\components"))
}

fn scratch() -> PathBuf {
    let root = std::env::var_os("MSD_TEST_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-tmp\answers"));
    let _ = std::fs::create_dir_all(&root);
    root
}

/// `eval/public`, or the folder of `eval` named in `MSD_ANSWER_SET` (`languages`).
fn corpus() -> PathBuf {
    let set = std::env::var("MSD_ANSWER_SET").unwrap_or_else(|_| "public".into());
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("eval")
        .join(set)
}

fn find_exe(components: &Path) -> Option<PathBuf> {
    std::fs::read_dir(components.join("runtime"))
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join("llama-server.exe"))
        .find(|path| path.exists())
}

fn server(exe: &Path, model: &Path, device: Device) -> Arc<ManagedServer> {
    let gpu_name = device
        .is_gpu()
        .then(|| {
            msd_hw::probe::gpus()
                .into_iter()
                .find(|g| g.discrete)
                .map(|g| g.name)
        })
        .flatten();
    ManagedServer::new(ServerConfig {
        role: ServerRole::Chat,
        exe: exe.to_path_buf(),
        model: model.to_path_buf(),
        logs_dir: scratch().join("logs"),
        ctx: CONTEXT,
        threads: std::thread::available_parallelism()
            .map(|n| (n.get() as u32 / 2).max(2))
            .unwrap_or(4),
        preferred: device,
        gpu_name,
        pooling: None,
        model_mb: std::fs::metadata(model)
            .map(|m| m.len() / (1024 * 1024))
            .unwrap_or(0),
        health_timeout: Duration::from_secs(300),
        background: false,
    })
}

/// Seconds `a` and `b` share, relative to the shorter one.
fn overlaps(a: (f64, f64), b: (f64, f64)) -> bool {
    let shared = (a.1.min(b.1) - a.0.max(b.0)).max(0.0);
    let shorter = (a.1 - a.0).min(b.1 - b.0).max(1.0);
    shared >= 0.3 * shorter
}

fn span(source: &AnswerSource) -> Option<(f64, f64)> {
    let start = source.start_ms? as f64 / 1000.0;
    let end = source
        .end_ms
        .map(|e| e as f64 / 1000.0)
        .unwrap_or(start + 10.0);
    Some((start, end.max(start + 1.0)))
}

fn hits_gold(source: &AnswerSource, files: &HashMap<String, String>, gold: &[Value]) -> bool {
    let Some(file) = files.get(&source.transcript_id) else {
        return false;
    };
    let Some(range) = span(source) else {
        return false;
    };
    gold.iter().any(|g| {
        g["file"].as_str() == Some(file.as_str())
            && overlaps(
                range,
                (
                    g["start"].as_f64().unwrap_or(0.0),
                    g["end"].as_f64().unwrap_or(0.0),
                ),
            )
    })
}

/// `[mm:ss]` / `[h:mm:ss]` at the start of a line, in seconds.
fn line_seconds(line: &str) -> Option<f64> {
    let inner = line.trim().strip_prefix('[')?.split(']').next()?;
    let mut total = 0.0;
    for part in inner.split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(total)
}

/// The whole window the model read (its first and last timed lines), before the citation
/// was focused on one line.
fn window(source: &AnswerSource) -> Option<(f64, f64)> {
    let times: Vec<f64> = source.text.lines().filter_map(line_seconds).collect();
    Some((*times.first()?, times.last()? + 15.0))
}

fn window_hits_gold(
    source: &AnswerSource,
    files: &HashMap<String, String>,
    gold: &[Value],
) -> bool {
    let (Some(file), Some(range)) = (files.get(&source.transcript_id), window(source)) else {
        return false;
    };
    gold.iter().any(|g| {
        g["file"].as_str() == Some(file.as_str())
            && overlaps(
                range,
                (
                    g["start"].as_f64().unwrap_or(0.0),
                    g["end"].as_f64().unwrap_or(0.0),
                ),
            )
    })
}

fn describe(source: &AnswerSource, files: &HashMap<String, String>) -> Value {
    json!({
        "n": source.n,
        "file": files.get(&source.transcript_id),
        "focused": span(source),
        "window": window(source),
    })
}

fn pct(n: usize, of: usize) -> String {
    if of == 0 {
        "n/a".into()
    } else {
        format!("{n}/{of} ({:.0}%)", 100.0 * n as f64 / of as f64)
    }
}

#[test]
#[ignore = "needs the downloaded runtime and answer model"]
fn answer_smoke_eval_over_the_public_corpus() {
    let components = components();
    let model_file = components.join("models").join("Qwen3.5-2B-Q4_K_M.gguf");
    let Some(exe) = find_exe(&components).filter(|_| model_file.exists()) else {
        eprintln!(
            "skipped: no runtime or answer model in {}",
            components.display()
        );
        return;
    };

    // The engine indexes the public transcripts (lexical retrieval; no embedder).
    let mut engine = Engine::new();
    let mut files: HashMap<String, String> = HashMap::new();
    let mut texts: Vec<String> = Vec::new();
    let mut names: Vec<String> = std::fs::read_dir(corpus())
        .expect("eval/public")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".txt"))
        .collect();
    names.sort();
    for name in &names {
        let bytes = std::fs::read(corpus().join(name)).unwrap();
        texts.push(String::from_utf8_lossy(&bytes).into_owned());
        let before: Vec<String> = engine.list_transcripts().into_iter().map(|t| t.0).collect();
        engine.import_bytes(name, &bytes).expect("import");
        for (id, _, _) in engine.list_transcripts() {
            if !before.contains(&id) {
                files.insert(id, name.clone());
            }
        }
    }
    let corpus_values: Vec<String> = texts
        .iter()
        .zip(&names)
        .flat_map(|(t, name)| {
            // `es-maraton.txt`: the file name starts with the language of the talk.
            let lang = Lang::from_code(name.split('-').next().unwrap_or_default());
            mentions_in(t, lang).into_iter().flat_map(|m| m.forms)
        })
        .collect();
    let gold: Value =
        serde_json::from_slice(&std::fs::read(corpus().join("gold.json")).unwrap()).unwrap();
    let questions = gold["questions"].as_array().unwrap().clone();

    let wanted = std::env::var("MSD_REAL_DEVICE").unwrap_or_else(|_| "Vulkan0".into());
    let device = if wanted == "none" {
        Device::Cpu
    } else {
        Device::Gpu(wanted.clone())
    };
    let started = Instant::now();
    let server = server(&exe, &model_file, device);
    let ep = server.ensure_running().unwrap_or_else(|err| {
        panic!(
            "llama-server did not start: {err} (logs in {})",
            scratch().join("logs").display()
        )
    });
    eprintln!(
        "llama-server on {} ready in {:?} (asked for {wanted})",
        ep.device.arg(),
        started.elapsed()
    );
    let model = Arc::new(LlamaChat::new(Arc::clone(&server), MODEL_ID, CONTEXT));
    model.warm_up().expect("warm-up");
    // What the runtime picks for this model with an 8,192 context: T3 on the GPU, T2 on the CPU.
    let (runtime_tier, chat_device) = if device_is_gpu(&wanted) {
        ("t3", "gpu")
    } else {
        ("t2", "cpu")
    };
    let tier = Tier::for_runtime(Some(runtime_tier), chat_device, CONTEXT);

    let mut rows: Vec<Value> = Vec::new();
    for q in &questions {
        let qid = q["qid"].as_str().unwrap_or_default();
        let query = q["query"].as_str().unwrap_or_default();
        let lang = q["lang"].as_str().unwrap_or("en");
        let answerable = q["answerable"].as_bool().unwrap_or(true);
        let gold_spans = q["gold"].as_array().cloned().unwrap_or_default();
        let ctx = engine
            .answer_context(query, None, None, None, tier.code(), false)
            .expect("answer context");
        let retrieved_gold = ctx
            .sources
            .iter()
            .any(|s| window_hits_gold(s, &files, &gold_spans));
        let engine_bucket = ctx.confidence.clone();
        // Unanswerable questions are usually refused before the model. To measure the model's
        // own refusal, the same question also goes to the model with the closest passages.
        let forced = (!answerable).then(|| {
            let passages = if ctx.sources.is_empty() {
                ctx.closest.clone()
            } else {
                ctx.sources.clone()
            };
            let passages: Vec<AnswerSource> = passages
                .into_iter()
                .take(3)
                .enumerate()
                .map(|(i, mut s)| {
                    s.n = i as u32 + 1;
                    s
                })
                .collect();
            Retrieval {
                sources: passages,
                confidence: Some("high".into()),
                calibrated: true,
                closest: Vec::new(),
            }
        });
        let mut req = AnswerRequest::new(qid, query, Profile::default());
        req.tier = Some(tier);
        let as_model: Arc<dyn ChatModel> = model.clone();
        let asked = Instant::now();
        let mut first: Option<Duration> = None;
        let done: ChatDone = answer(
            &req,
            ctx.into(),
            Some(as_model),
            &CancelToken::new(),
            &mut |event| {
                if let Event::Delta(_) = event {
                    first.get_or_insert_with(|| asked.elapsed());
                }
            },
        );
        let total = asked.elapsed();
        let kinds: Vec<String> = done.badges.iter().map(|b| b.kind.clone()).collect();
        let model_called = first.is_some() || done.model.is_some();
        let cited_sources: Vec<&AnswerSource> = done
            .cited
            .iter()
            .filter_map(|n| done.sources.get((*n as usize).wrapping_sub(1)))
            .collect();
        let cited_gold = cited_sources
            .iter()
            .any(|s| hits_gold(s, &files, &gold_spans));
        let cited_window_gold = cited_sources
            .iter()
            .any(|s| window_hits_gold(s, &files, &gold_spans));
        let answer_numbers: Vec<String> = mentions_in(&done.text, Lang::from_code(lang))
            .into_iter()
            .filter(|m| !m.forms.iter().any(|f| corpus_values.contains(f)))
            .map(|m| m.raw)
            .collect();
        let forced = forced.filter(|r| !r.sources.is_empty()).map(|retrieval| {
            let as_model: Arc<dyn ChatModel> = model.clone();
            let mut req = AnswerRequest::new(&format!("{qid}-forced"), query, Profile::default());
            req.tier = Some(tier);
            let done = answer(
                &req,
                retrieval,
                Some(as_model),
                &CancelToken::new(),
                &mut |_| {},
            );
            json!({
                "status": done.status,
                "cited": done.cited,
                "badges": done.badges.iter().map(|b| b.kind.clone()).collect::<Vec<_>>(),
                "text": done.text,
            })
        });
        let row = json!({
            "qid": qid,
            "lang": lang,
            "category": q["category"],
            "answerable": answerable,
            "status": done.status,
            "language": done.language,
            "engine_confidence": engine_bucket,
            "model_called": model_called,
            "retrieved_gold": retrieved_gold,
            "cited": done.cited,
            "cited_gold": cited_gold,
            "cited_window_gold": cited_window_gold,
            "sources": done.sources.iter().map(|s| describe(s, &files)).collect::<Vec<_>>(),
            "forced": forced,
            "badges": kinds,
            "badge_details": done.badges.iter().map(|b| b.detail.clone()).collect::<Vec<_>>(),
            "numbers_not_in_corpus": answer_numbers,
            "first_token_ms": first.map(|d| d.as_millis() as u64),
            "total_ms": total.as_millis() as u64,
            "text": done.text,
        });
        eprintln!(
            "[{qid}] {} · cited {:?} gold {} · badges {:?} · {:?}\n  {}",
            done.status,
            done.cited,
            cited_gold,
            row["badges"],
            total,
            done.text.replace('\n', "\n  ")
        );
        rows.push(row);
    }
    server.stop();

    // Totals.
    let answerable: Vec<&Value> = rows.iter().filter(|r| r["answerable"] == true).collect();
    let unanswerable: Vec<&Value> = rows.iter().filter(|r| r["answerable"] == false).collect();
    let answered: Vec<&&Value> = answerable
        .iter()
        .filter(|r| r["status"] == "answered")
        .collect();
    let has = |r: &Value, kind: &str| {
        r["badges"]
            .as_array()
            .is_some_and(|b| b.iter().any(|k| k == kind))
    };
    let missing_source = rows.iter().filter(|r| has(r, "missing_source")).count();
    let answered_any: Vec<&Value> = rows.iter().filter(|r| r["status"] == "answered").collect();
    let cites = answered_any
        .iter()
        .filter(|r| r["cited"].as_array().is_some_and(|c| !c.is_empty()))
        .count();
    let cited_gold = answered.iter().filter(|r| r["cited_gold"] == true).count();
    let cited_window_gold = answered
        .iter()
        .filter(|r| r["cited_window_gold"] == true)
        .count();
    let forced: Vec<&Value> = unanswerable
        .iter()
        .filter(|r| r["forced"].is_object())
        .copied()
        .collect();
    let forced_refused = forced
        .iter()
        .filter(|r| r["forced"]["status"] == "refused")
        .count();
    let retrieved_gold = answerable
        .iter()
        .filter(|r| r["retrieved_gold"] == true)
        .count();
    let refused_un = unanswerable
        .iter()
        .filter(|r| r["status"] == "refused")
        .count();
    let refused_un_model = unanswerable
        .iter()
        .filter(|r| r["status"] == "refused" && r["model_called"] == true)
        .count();
    let false_refusals = answerable
        .iter()
        .filter(|r| r["status"] == "refused")
        .count();
    let number_not_found = answered_any
        .iter()
        .filter(|r| has(r, "number_not_found"))
        .count();
    let number_wording = answered_any
        .iter()
        .filter(|r| has(r, "number_wording"))
        .count();
    let outside_corpus = answered_any
        .iter()
        .filter(|r| {
            r["numbers_not_in_corpus"]
                .as_array()
                .is_some_and(|n| !n.is_empty())
        })
        .count();
    let greek: Vec<&Value> = rows
        .iter()
        .filter(|r| r["lang"] == "el" && r["status"] == "answered")
        .collect();
    let greek_ok = greek
        .iter()
        .filter(|r| r["language"] == "el" && !has(r, "language_mismatch"))
        .count();
    // Per language of the question: answers, answers written in it, and refusals of what is not there.
    let by_language: serde_json::Map<String, Value> = Lang::ALL
        .into_iter()
        .filter_map(|lang| {
            let own: Vec<&Value> = rows.iter().filter(|r| r["lang"] == lang.code()).collect();
            if own.is_empty() {
                return None;
            }
            let count = |test: &dyn Fn(&Value) -> bool| own.iter().filter(|r| test(r)).count();
            let row = json!({
                "answerable": count(&|r| r["answerable"] == true),
                "answered": count(&|r| r["answerable"] == true && r["status"] == "answered"),
                "cited_window_gold": count(&|r| r["cited_window_gold"] == true),
                "in_its_language": count(&|r| r["answerable"] == true
                    && r["status"] == "answered"
                    && r["language"] == lang.code()
                    && !has(r, "language_mismatch")),
                "unanswerable": count(&|r| r["answerable"] == false),
                "refused": count(&|r| r["answerable"] == false && r["status"] == "refused"),
                "with_badges": count(&|r| r["badges"].as_array().is_some_and(|b| !b.is_empty())),
            });
            Some((lang.code().to_string(), row))
        })
        .collect();
    let unsupported = answered_any
        .iter()
        .filter(|r| has(r, "unsupported"))
        .count();
    let summary = json!({
        "questions": rows.len(),
        "answerable": answerable.len(),
        "unanswerable": unanswerable.len(),
        "answered_answerable": answered.len(),
        "citations_valid": rows.len() - missing_source,
        "answers_that_cite": cites,
        "answers": answered_any.len(),
        "cited_gold": cited_gold,
        "cited_window_gold": cited_window_gold,
        "forced_unanswerable": forced.len(),
        "forced_unanswerable_refused": forced_refused,
        "retrieved_gold": retrieved_gold,
        "refused_unanswerable": refused_un,
        "refused_unanswerable_by_model": refused_un_model,
        "false_refusals": false_refusals,
        "answers_with_number_not_found": number_not_found,
        "answers_with_number_wording": number_wording,
        "answers_with_numbers_outside_corpus": outside_corpus,
        "unsupported": unsupported,
        "greek_answered": greek.len(),
        "greek_in_greek": greek_ok,
        "by_language": by_language,
        "prompt_v": msd_llm::prompt::PROMPT_V,
        "device": ep.device.arg(),
        "tier": tier.code(),
    });
    let out = scratch().join("answer-eval.json");
    std::fs::write(
        &out,
        serde_json::to_vec_pretty(&json!({"summary": summary, "rows": rows})).unwrap(),
    )
    .unwrap();

    println!("\n| Measure | Result |\n|---|---|");
    println!(
        "| Questions | {} ({} answerable, {} unanswerable) |",
        rows.len(),
        answerable.len(),
        unanswerable.len()
    );
    println!(
        "| Citation markers that name a passage | {} |",
        pct(rows.len() - missing_source, rows.len())
    );
    println!("| Answers that cite | {} |", pct(cites, answered_any.len()));
    println!(
        "| Answered questions whose cited window holds a gold span | {} |",
        pct(cited_window_gold, answered.len())
    );
    println!(
        "| Answered questions whose focused citation (Open at) hits a gold span | {} |",
        pct(cited_gold, answered.len())
    );
    println!(
        "| Unanswerable questions refused by the model when given the closest passages | {} |",
        pct(forced_refused, forced.len())
    );
    println!(
        "| Answerable questions with a gold span retrieved | {} |",
        pct(retrieved_gold, answerable.len())
    );
    println!(
        "| Unanswerable questions refused | {} (by the model: {refused_un_model}) |",
        pct(refused_un, unanswerable.len())
    );
    println!(
        "| Answerable questions refused | {} |",
        pct(false_refusals, answerable.len())
    );
    println!(
        "| Answers with `number_not_found` | {} |",
        pct(number_not_found, answered_any.len())
    );
    println!(
        "| Answers with `number_wording` | {} |",
        pct(number_wording, answered_any.len())
    );
    println!(
        "| Answers with a number in no transcript | {} |",
        pct(outside_corpus, answered_any.len())
    );
    println!(
        "| Answers flagged `unsupported` | {} |",
        pct(unsupported, answered_any.len())
    );
    println!(
        "| Greek answers in Greek | {} |",
        pct(greek_ok, greek.len())
    );
    println!("| By language | {} |", summary["by_language"]);
    println!("\n| qid | status | passages | cited | window has gold | Open at hits gold | badges | first token | total |\n|---|---|---|---|---|---|---|---|---|");
    for r in &rows {
        let forced = r["forced"]["status"].as_str().map(|s| {
            format!(
                "{} (with closest passages: {s})",
                r["status"].as_str().unwrap_or_default()
            )
        });
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {:.1} s |",
            r["qid"].as_str().unwrap_or_default(),
            forced.unwrap_or_else(|| r["status"].as_str().unwrap_or_default().to_string()),
            r["sources"].as_array().map_or(0, |s| s.len()),
            r["cited"],
            if r["answerable"] == false {
                "n/a".to_string()
            } else {
                r["cited_window_gold"].to_string()
            },
            if r["answerable"] == false {
                "n/a".to_string()
            } else {
                r["cited_gold"].to_string()
            },
            r["badges"]
                .as_array()
                .map(|b| b
                    .iter()
                    .filter_map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default(),
            r["first_token_ms"]
                .as_u64()
                .map(|ms| format!("{:.1} s", ms as f64 / 1000.0))
                .unwrap_or_else(|| "-".into()),
            r["total_ms"].as_u64().unwrap_or(0) as f64 / 1000.0,
        );
    }
    eprintln!("results in {}", out.display());
}

fn device_is_gpu(wanted: &str) -> bool {
    wanted != "none"
}
