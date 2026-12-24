//! `mutescroll-desktop-mcp.exe`. Built for the GUI subsystem so no console window flashes when
//! an assistant starts it; `--self-test`, `--version` and `--unregister-assistants` attach to
//! the parent console to print. stdout carries only MCP bytes in relay mode.
#![windows_subsystem = "windows"]

use msd_bridge::config::{data_root, BridgeConfig};
use msd_bridge::{help_text, parse_mode, selftest, version_line, BridgeMode};

fn attach_console() {
    #[cfg(windows)]
    msd_bridge::win::attach_parent_console();
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match parse_mode(&args) {
        BridgeMode::Version => {
            attach_console();
            println!("{}", version_line());
            0
        }
        BridgeMode::Help => {
            attach_console();
            println!("{}", help_text());
            0
        }
        BridgeMode::SelfTest => {
            attach_console();
            match BridgeConfig::from_env() {
                Ok(config) => {
                    let report = runtime().block_on(selftest::run(&config));
                    println!("{}", report.render());
                    if report.passed() {
                        0
                    } else {
                        1
                    }
                }
                Err(reason) => {
                    println!("FAIL {reason}");
                    1
                }
            }
        }
        BridgeMode::Unregister => {
            attach_console();
            let report = msd_clientcfg::unregister_all(
                &data_root(),
                &msd_clientcfg::UserDirs::from_system(),
            );
            println!("{}", report.render());
            if report.failed.is_empty() {
                0
            } else {
                1
            }
        }
        BridgeMode::Relay => match BridgeConfig::from_env() {
            Ok(config) => runtime().block_on(msd_bridge::relay::relay(config)),
            Err(reason) => {
                eprintln!("mutescroll-desktop-mcp: {reason}");
                // Still answer requests so the assistant shows the reason.
                runtime().block_on(standalone(reason))
            }
        },
    };
    std::process::exit(code);
}

/// Answers every request with the reason until stdin closes.
async fn standalone(reason: String) -> i32 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut splitter = msd_bridge::relay::LineSplitter::default();
    let mut buffer = vec![0u8; 65_536];
    loop {
        match stdin.read(&mut buffer).await {
            Ok(0) | Err(_) => return 0,
            Ok(n) => {
                for line in splitter.push(&buffer[..n]) {
                    let msd_bridge::relay::Line::Text(bytes) = line else {
                        continue;
                    };
                    let Ok(message) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                        continue;
                    };
                    if let (Some(id), Some(_)) = msd_bridge::relay::id_and_method(&message) {
                        let reply = msd_bridge::relay::error_line(Some(&id), -32000, &reason);
                        if stdout.write_all(&reply).await.is_err() || stdout.flush().await.is_err()
                        {
                            return 0;
                        }
                    }
                }
            }
        }
    }
}
