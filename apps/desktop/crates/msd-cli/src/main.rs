//! Developer CLI: ingest a file and search the in-memory library.

use std::env;
use std::fs;
use std::process;

use msd_engine::Engine;

fn main() {
    let mut args = env::args().skip(1);
    let Some(command) = args.next() else {
        eprintln!("usage: msd-cli ingest <file> | msd-cli search <file> <query>");
        process::exit(2);
    };
    match command.as_str() {
        "ingest" => {
            let Some(path) = args.next() else {
                eprintln!("usage: msd-cli ingest <file>");
                process::exit(2);
            };
            let bytes = fs::read(&path).unwrap_or_else(|err| {
                eprintln!("could not read {path}: {err}");
                process::exit(1);
            });
            let mut engine = Engine::new();
            match engine.import_bytes(&path, &bytes) {
                Ok(report) => {
                    println!(
                        "ingested {} segments, {} chunks, format {}",
                        report.segments, report.chunk_count, report.format
                    );
                }
                Err(err) => {
                    eprintln!("{err}");
                    process::exit(1);
                }
            }
        }
        "search" => {
            let Some(path) = args.next() else {
                eprintln!("usage: msd-cli search <file> <query>");
                process::exit(2);
            };
            let query = args.collect::<Vec<_>>().join(" ");
            if query.trim().is_empty() {
                eprintln!("usage: msd-cli search <file> <query>");
                process::exit(2);
            }
            let bytes = fs::read(&path).unwrap_or_else(|err| {
                eprintln!("could not read {path}: {err}");
                process::exit(1);
            });
            let mut engine = Engine::new();
            if let Err(err) = engine.import_bytes(&path, &bytes) {
                eprintln!("{err}");
                process::exit(1);
            }
            let response = engine.search(&query);
            println!(
                "confidence {} mode {}",
                response.confidence, response.search_mode
            );
            for hit in response.results {
                println!("{}  {}", hit.timestamp, hit.text);
            }
        }
        other => {
            eprintln!("unknown command {other}");
            process::exit(2);
        }
    }
}
