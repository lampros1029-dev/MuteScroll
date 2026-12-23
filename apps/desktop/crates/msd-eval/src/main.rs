//! Public fixture runner. Private eval corpora stay outside this repo.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use msd_engine::Engine;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Question {
    id: String,
    file: String,
    query: String,
    must_contain: String,
}

fn main() {
    let root = env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(default_fixture_root);
    if let Err(err) = run(&root) {
        eprintln!("{err}");
        process::exit(1);
    }
}

fn default_fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../eval/public")
}

fn run(root: &Path) -> Result<(), String> {
    let questions_path = root.join("questions.json");
    if questions_path.is_file() {
        return run_questions(root, &questions_path);
    }
    run_builtin()
}

fn run_questions(root: &Path, questions_path: &Path) -> Result<(), String> {
    let raw = fs::read_to_string(questions_path)
        .map_err(|err| format!("could not read {}: {err}", questions_path.display()))?;
    let questions: Vec<Question> =
        serde_json::from_str(&raw).map_err(|err| format!("questions.json: {err}"))?;
    let mut passed = 0usize;
    for question in questions {
        let path = root.join(&question.file);
        let bytes = fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        let mut engine = Engine::new();
        engine.import_bytes(&question.file, &bytes)?;
        let response = engine.search(&question.query);
        let needle = question.must_contain.to_lowercase();
        let ok = response
            .results
            .iter()
            .any(|hit| hit.text.to_lowercase().contains(&needle));
        if ok {
            passed += 1;
            println!("PASS {}", question.id);
        } else {
            println!("FAIL {}", question.id);
            return Err(format!("{} failed", question.id));
        }
    }
    println!("{passed} passed");
    Ok(())
}

fn run_builtin() -> Result<(), String> {
    let mut engine = Engine::new();
    engine.import_bytes(
        "public-en.txt",
        b"[00:12] We kept the words as they were said.\n[00:18] Every answer shows where it was said.\n",
    )?;
    let response = engine.search("kept the words");
    if response.results.is_empty() {
        return Err("public fixture search returned no hits".into());
    }
    println!(
        "public fixture: {} hits, confidence {}, mode {}",
        response.results.len(),
        response.confidence,
        response.search_mode
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_fixtures_exist() {
        let root = default_fixture_root();
        assert!(root.join("questions.json").is_file());
        assert!(root.join("en-interview.txt").is_file());
        assert!(root.join("el-talk.txt").is_file());
    }
}
