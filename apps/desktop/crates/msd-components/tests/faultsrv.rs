//! Fault-injection HTTP server (plan 7.6 / 9.1) and the downloader and manager tests that use it.
//! Dropped connections, ignored ranges, changed ETags, corrupt bytes, 404 and 503 sources,
//! refused redirects, pause / resume / cancel, preflight, offline mode and bandwidth caps. Also
//! the manager with the installer's runtime copy next to the app, and a models move that tells
//! the uninstaller (marker file and a test-only `HKCU` key).

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use msd_components::datafolder::{self, TestKey, DATA_MARKER};
use msd_components::download::{fetch, Control, DownloadError, PartMeta, Target};
use msd_components::manager::Manager;
use msd_components::manifest::Manifest;
use msd_components::net::{build_client, NetConfig, ProxySetting};
use msd_components::verify::sha256_hex;

// ---------------------------------------------------------------------------------------------
// Server.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct FileSpec {
    data: Vec<u8>,
    etag: String,
    /// Body bytes to send before dropping the connection, one entry per request (then normal).
    drop_after: Vec<usize>,
    /// Status codes for the first requests (then normal).
    statuses: Vec<u16>,
    ignore_range: bool,
    /// Serve these bytes instead of `data` (same length, wrong content).
    corrupt: bool,
    /// ETag to use from the second request on (the file "changed").
    etag_after_first: Option<String>,
    redirect_to: Option<String>,
    /// Sleep between 16 KiB body pieces.
    delay_ms: u64,
}

#[derive(Debug, Clone)]
struct Logged {
    path: String,
    range: Option<String>,
    if_range: Option<String>,
}

#[derive(Default)]
struct State {
    files: HashMap<String, FileSpec>,
    hits: HashMap<String, usize>,
    log: Vec<Logged>,
}

struct FaultServer {
    port: u16,
    state: Arc<Mutex<State>>,
}

impl FaultServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let st = Arc::clone(&shared);
                thread::spawn(move || {
                    let _ = serve(stream, st);
                });
            }
        });
        Self { port, state }
    }

    fn add(&self, path: &str, spec: FileSpec) -> String {
        self.state
            .lock()
            .unwrap()
            .files
            .insert(path.to_string(), spec);
        format!("http://127.0.0.1:{}{}", self.port, path)
    }

    fn log(&self) -> Vec<Logged> {
        self.state.lock().unwrap().log.clone()
    }
}

fn serve(stream: TcpStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let (spec, hit) = {
        let mut st = state.lock().unwrap();
        st.log.push(Logged {
            path: path.clone(),
            range: headers.get("range").cloned(),
            if_range: headers.get("if-range").cloned(),
        });
        let hit = *st
            .hits
            .entry(path.clone())
            .and_modify(|h| *h += 1)
            .or_insert(0);
        (st.files.get(&path).cloned(), hit)
    };
    let mut out = stream;
    let Some(spec) = spec else {
        write!(
            out,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        return Ok(());
    };
    if let Some(to) = &spec.redirect_to {
        write!(
            out,
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        return Ok(());
    }
    if let Some(status) = spec.statuses.get(hit) {
        write!(
            out,
            "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        return Ok(());
    }
    let etag = match (&spec.etag_after_first, hit) {
        (Some(changed), h) if h > 0 => changed.clone(),
        _ => spec.etag.clone(),
    };
    let body: Vec<u8> = if spec.corrupt {
        spec.data.iter().map(|b| b ^ 0x5a).collect()
    } else {
        spec.data.clone()
    };
    let total = body.len();
    let mut start = 0usize;
    let mut partial = false;
    if let Some(range) = headers.get("range") {
        let validator_ok = headers.get("if-range").is_none_or(|v| *v == etag);
        if !spec.ignore_range && validator_ok {
            if let Some(n) = range
                .strip_prefix("bytes=")
                .and_then(|r| r.strip_suffix('-'))
                .and_then(|n| n.parse::<usize>().ok())
            {
                if n >= total {
                    write!(
                        out,
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )?;
                    return Ok(());
                }
                start = n;
                partial = true;
            }
        }
    }
    let slice = &body[start..];
    if partial {
        write!(
            out,
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nETag: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
            slice.len(),
            start,
            total - 1,
            total,
            etag
        )?;
    } else {
        write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
            slice.len(),
            etag
        )?;
    }
    let limit = spec.drop_after.get(hit).copied().unwrap_or(usize::MAX);
    let mut sent = 0usize;
    for piece in slice.chunks(16 * 1024) {
        if sent >= limit {
            break;
        }
        let take = piece.len().min(limit - sent);
        if out.write_all(&piece[..take]).is_err() {
            return Ok(());
        }
        sent += take;
        if spec.delay_ms > 0 {
            thread::sleep(Duration::from_millis(spec.delay_ms));
        }
    }
    out.flush().ok();
    if sent < slice.len() {
        let _ = out.shutdown(Shutdown::Both);
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Helpers.
// ---------------------------------------------------------------------------------------------

fn data(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).max(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x & 0xff) as u8
        })
        .collect()
}

fn scratch(name: &str) -> PathBuf {
    let dir = msd_components::scratch_dir().join(format!("faultsrv-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn cfg() -> NetConfig {
    NetConfig {
        allow_loopback_http: true,
        reserve_bytes: Some(0),
        retries_per_url: 3,
        read_timeout: Duration::from_secs(5),
        connect_timeout: Duration::from_secs(5),
        ..NetConfig::default()
    }
}

fn target(dir: &Path, urls: Vec<String>, body: &[u8]) -> Target {
    Target {
        id: "file".into(),
        urls,
        size: body.len() as u64,
        sha256: sha256_hex(body),
        dest: dir.join("models").join("file.gguf"),
        part: dir.join("downloads").join("file.part"),
    }
}

fn run(t: &Target, net: &NetConfig, control: &Control) -> (Result<(), DownloadError>, Vec<u64>) {
    let client = build_client(net).unwrap();
    let mut seen = Vec::new();
    let result = fetch(&client, net, t, control, &mut |p| seen.push(p.received));
    (result, seen)
}

// ---------------------------------------------------------------------------------------------
// Downloader tests.
// ---------------------------------------------------------------------------------------------

#[test]
fn downloads_verifies_and_renames() {
    let srv = FaultServer::start();
    let body = data(700_000, 1);
    let url = srv.add(
        "/a",
        FileSpec {
            data: body.clone(),
            etag: "\"a1\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("plain");
    let t = target(&dir, vec![url], &body);
    let (result, seen) = run(&t, &cfg(), &Control::default());
    assert_eq!(result, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    assert!(!t.part.exists());
    assert!(!t.meta_path().exists());
    assert_eq!(seen.last().copied(), Some(body.len() as u64));
    // A second run finds the verified file and does not download again.
    let before = srv.log().len();
    assert_eq!(run(&t, &cfg(), &Control::default()).0, Ok(()));
    assert_eq!(srv.log().len(), before);
}

#[test]
fn resumes_after_dropped_connections_with_range_and_if_range() {
    let srv = FaultServer::start();
    let body = data(900_000, 2);
    let url = srv.add(
        "/drop",
        FileSpec {
            data: body.clone(),
            etag: "\"d1\"".into(),
            drop_after: vec![200_000, 150_000],
            ..FileSpec::default()
        },
    );
    let dir = scratch("drop");
    let t = target(&dir, vec![url], &body);
    let (result, _) = run(&t, &cfg(), &Control::default());
    assert_eq!(result, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    let log = srv.log();
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[0].range, None);
    assert_eq!(log[1].range.as_deref(), Some("bytes=200000-"));
    assert_eq!(log[1].if_range.as_deref(), Some("\"d1\""));
    assert_eq!(log[2].range.as_deref(), Some("bytes=350000-"));
}

#[test]
fn restarts_when_the_server_ignores_the_range() {
    let srv = FaultServer::start();
    let body = data(500_000, 3);
    let url = srv.add(
        "/norange",
        FileSpec {
            data: body.clone(),
            etag: "\"n1\"".into(),
            drop_after: vec![100_000],
            ignore_range: true,
            ..FileSpec::default()
        },
    );
    let dir = scratch("norange");
    let t = target(&dir, vec![url], &body);
    assert_eq!(run(&t, &cfg(), &Control::default()).0, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    assert_eq!(srv.log()[1].range.as_deref(), Some("bytes=100000-"));
}

#[test]
fn restarts_when_the_file_changed_between_attempts() {
    let srv = FaultServer::start();
    let body = data(400_000, 4);
    let url = srv.add(
        "/changed",
        FileSpec {
            data: body.clone(),
            etag: "\"old\"".into(),
            etag_after_first: Some("\"new\"".into()),
            drop_after: vec![120_000],
            ..FileSpec::default()
        },
    );
    let dir = scratch("changed");
    let t = target(&dir, vec![url], &body);
    assert_eq!(run(&t, &cfg(), &Control::default()).0, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    let log = srv.log();
    assert_eq!(log[1].if_range.as_deref(), Some("\"old\""));
}

#[test]
fn falls_back_to_the_mirror_on_404_and_on_corrupt_bytes() {
    let srv = FaultServer::start();
    let body = data(300_000, 5);
    let missing = format!("http://127.0.0.1:{}/missing", srv.port);
    let corrupt = srv.add(
        "/corrupt",
        FileSpec {
            data: body.clone(),
            etag: "\"c\"".into(),
            corrupt: true,
            ..FileSpec::default()
        },
    );
    let good = srv.add(
        "/mirror",
        FileSpec {
            data: body.clone(),
            etag: "\"m\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("mirror");
    let t = target(&dir, vec![missing, corrupt, good], &body);
    let client = build_client(&cfg()).unwrap();
    let mut sources = Vec::new();
    let result = fetch(&client, &cfg(), &t, &Control::default(), &mut |p| {
        sources.push(p.url_index)
    });
    assert_eq!(result, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    assert!(sources.contains(&2));
    let paths: Vec<String> = srv.log().into_iter().map(|l| l.path).collect();
    assert_eq!(paths, vec!["/missing", "/corrupt", "/mirror"]);
}

#[test]
fn reports_every_failed_source() {
    let srv = FaultServer::start();
    let body = data(10_000, 6);
    let a = format!("http://127.0.0.1:{}/nope-a", srv.port);
    let b = srv.add(
        "/always-503",
        FileSpec {
            data: body.clone(),
            statuses: vec![503; 10],
            ..FileSpec::default()
        },
    );
    let dir = scratch("allfail");
    let t = target(&dir, vec![a, b], &body);
    let (result, _) = run(&t, &cfg(), &Control::default());
    match result {
        Err(DownloadError::AllSourcesFailed(reasons)) => {
            assert_eq!(reasons.len(), 2, "{reasons:?}");
            assert!(reasons[0].contains("404"));
            assert!(reasons[1].contains("503"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(!t.dest.exists());
}

#[test]
fn retries_a_busy_server() {
    let srv = FaultServer::start();
    let body = data(50_000, 7);
    let url = srv.add(
        "/busy",
        FileSpec {
            data: body.clone(),
            etag: "\"b\"".into(),
            statuses: vec![503, 429],
            ..FileSpec::default()
        },
    );
    let dir = scratch("busy");
    let t = target(&dir, vec![url], &body);
    assert_eq!(run(&t, &cfg(), &Control::default()).0, Ok(()));
    assert_eq!(srv.log().len(), 3);
}

#[test]
fn refuses_redirects_off_the_allowlist() {
    let srv = FaultServer::start();
    let body = data(20_000, 8);
    let bad = srv.add(
        "/redirect",
        FileSpec {
            redirect_to: Some("https://example.com/file.gguf".into()),
            ..FileSpec::default()
        },
    );
    let good = srv.add(
        "/good",
        FileSpec {
            data: body.clone(),
            etag: "\"g\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("redirect");
    let t = target(&dir, vec![bad, good], &body);
    assert_eq!(run(&t, &cfg(), &Control::default()).0, Ok(()));
    let paths: Vec<String> = srv.log().into_iter().map(|l| l.path).collect();
    assert_eq!(paths, vec!["/redirect", "/good"]);
}

#[test]
fn pause_keeps_the_part_and_resume_finishes_it() {
    let srv = FaultServer::start();
    let body = data(1_200_000, 9);
    let url = srv.add(
        "/slow",
        FileSpec {
            data: body.clone(),
            etag: "\"s\"".into(),
            delay_ms: 15,
            ..FileSpec::default()
        },
    );
    let dir = scratch("pause");
    let t = target(&dir, vec![url], &body);
    let control = Arc::new(Control::default());
    let (t2, c2, net) = (t.clone(), Arc::clone(&control), cfg());
    let handle = thread::spawn(move || {
        let client = build_client(&net).unwrap();
        fetch(&client, &net, &t2, &c2, &mut |p| {
            if p.received >= 200_000 {
                c2.pause();
            }
        })
    });
    assert_eq!(handle.join().unwrap(), Err(DownloadError::Paused));
    let kept = fs::metadata(&t.part).unwrap().len();
    assert!(kept >= 200_000 && kept < body.len() as u64, "kept {kept}");
    let meta: PartMeta = serde_json::from_str(&fs::read_to_string(t.meta_path()).unwrap()).unwrap();
    assert_eq!(meta.etag.as_deref(), Some("\"s\""));
    assert_eq!(meta.sha256, t.sha256);

    let (result, _) = run(&t, &cfg(), &Control::default());
    assert_eq!(result, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    let last = srv.log().last().cloned().unwrap();
    assert_eq!(last.range, Some(format!("bytes={kept}-")));
}

#[test]
fn cancel_deletes_the_part() {
    let srv = FaultServer::start();
    let body = data(1_000_000, 10);
    let url = srv.add(
        "/cancel",
        FileSpec {
            data: body.clone(),
            etag: "\"x\"".into(),
            delay_ms: 15,
            ..FileSpec::default()
        },
    );
    let dir = scratch("cancel");
    let t = target(&dir, vec![url], &body);
    let control = Arc::new(Control::default());
    let (t2, c2, net) = (t.clone(), Arc::clone(&control), cfg());
    let handle = thread::spawn(move || {
        let client = build_client(&net).unwrap();
        fetch(&client, &net, &t2, &c2, &mut |p| {
            if p.received >= 100_000 {
                c2.cancel();
            }
        })
    });
    assert_eq!(handle.join().unwrap(), Err(DownloadError::Cancelled));
    assert!(!t.part.exists());
    assert!(!t.meta_path().exists());
    assert!(!t.dest.exists());
}

#[test]
fn a_finished_part_is_verified_without_downloading_again() {
    let srv = FaultServer::start();
    let body = data(64_000, 11);
    let url = srv.add(
        "/done",
        FileSpec {
            data: body.clone(),
            etag: "\"d\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("416");
    let t = target(&dir, vec![url], &body);
    fs::create_dir_all(t.part.parent().unwrap()).unwrap();
    fs::write(&t.part, &body).unwrap();
    assert_eq!(run(&t, &cfg(), &Control::default()).0, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    assert!(srv.log().is_empty());
}

#[test]
fn preflight_and_offline_stop_before_any_request() {
    let srv = FaultServer::start();
    let body = data(10_000, 12);
    let url = srv.add(
        "/pre",
        FileSpec {
            data: body.clone(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("preflight");
    let t = target(&dir, vec![url], &body);
    let huge = NetConfig {
        reserve_bytes: Some(u64::MAX / 4),
        ..cfg()
    };
    assert!(matches!(
        run(&t, &huge, &Control::default()).0,
        Err(DownloadError::DiskFull { .. })
    ));
    let offline = NetConfig {
        offline: true,
        ..cfg()
    };
    assert_eq!(
        run(&t, &offline, &Control::default()).0,
        Err(DownloadError::Offline)
    );
    assert!(srv.log().is_empty());
}

#[test]
fn bandwidth_cap_slows_the_transfer() {
    let srv = FaultServer::start();
    let body = data(300_000, 13);
    let url = srv.add(
        "/cap",
        FileSpec {
            data: body.clone(),
            etag: "\"cap\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("cap");
    let t = target(&dir, vec![url], &body);
    let capped = NetConfig {
        bandwidth_limit_bps: Some(200_000),
        ..cfg()
    };
    let started = Instant::now();
    assert_eq!(run(&t, &capped, &Control::default()).0, Ok(()));
    assert!(
        started.elapsed() >= Duration::from_millis(1200),
        "{:?}",
        started.elapsed()
    );
}

/// A port on loopback where nothing listens (bound, then released).
fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

#[test]
fn a_manual_proxy_carries_the_download() {
    // The origin port has no listener, so only the proxy can answer. A forward proxy receives
    // the absolute URL in the request line; the fault server serves it under that key.
    let proxy = FaultServer::start();
    let body = data(250_000, 15);
    let origin = format!("http://127.0.0.1:{}/via-proxy", closed_port());
    proxy.state.lock().unwrap().files.insert(
        origin.clone(),
        FileSpec {
            data: body.clone(),
            etag: "\"px\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("proxy");
    let t = target(&dir, vec![origin.clone()], &body);
    let direct = NetConfig {
        proxy: ProxySetting::Off,
        retries_per_url: 0,
        ..cfg()
    };
    assert!(matches!(
        run(&t, &direct, &Control::default()).0,
        Err(DownloadError::AllSourcesFailed(_))
    ));
    assert!(proxy.log().is_empty());
    let via = NetConfig {
        proxy: ProxySetting::Manual(format!("http://127.0.0.1:{}", proxy.port)),
        ..cfg()
    };
    assert_eq!(run(&t, &via, &Control::default()).0, Ok(()));
    assert_eq!(fs::read(&t.dest).unwrap(), body);
    assert!(
        proxy.log().iter().any(|l| l.path == origin),
        "{:?}",
        proxy.log()
    );
}

#[test]
fn progress_reports_speed() {
    let srv = FaultServer::start();
    let body = data(800_000, 14);
    let url = srv.add(
        "/speed",
        FileSpec {
            data: body.clone(),
            etag: "\"sp\"".into(),
            delay_ms: 10,
            ..FileSpec::default()
        },
    );
    let dir = scratch("speed");
    let t = target(&dir, vec![url], &body);
    let client = build_client(&cfg()).unwrap();
    let mut speeds = Vec::new();
    fetch(&client, &cfg(), &t, &Control::default(), &mut |p| {
        if let Some(s) = p.speed_bps {
            speeds.push(s)
        }
    })
    .unwrap();
    assert!(speeds.iter().any(|s| *s > 0), "{speeds:?}");
}

// ---------------------------------------------------------------------------------------------
// Manager tests.
// ---------------------------------------------------------------------------------------------

fn manifest_for(model_url: &str, model: &[u8], zip_url: &str, zip: &[u8]) -> Manifest {
    let text = format!(
        r#"
schema = 1
[[component]]
id = "runtime"
role = "runtime"
name = "Answer engine"
version = "t1"
file = "rt.zip"
kind = "zip"
install_dir = "runtime/llama-t1"
size = {zsize}
sha256 = "{zsha}"
license = "MIT"
source = "127.0.0.1"
urls = ["{zip_url}"]
executable = "llama-server.exe"

[[component]]
id = "embed"
role = "embed"
name = "Meaning search"
version = "t1"
file = "embed.gguf"
kind = "model"
size = {msize}
sha256 = "{msha}"
license = "Apache-2.0"
urls = ["{model_url}"]
"#,
        zsize = zip.len(),
        zsha = sha256_hex(zip),
        msize = model.len(),
        msha = sha256_hex(model),
    );
    Manifest::parse_with(&text, true).unwrap()
}

fn zip_bytes() -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("llama-server.exe", opts).unwrap();
        zip.write_all(b"MZ not really").unwrap();
        zip.start_file("ggml.dll", opts).unwrap();
        zip.write_all(&data(5000, 99)).unwrap();
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn manager_downloads_installs_verifies_removes_and_imports() {
    let srv = FaultServer::start();
    let model = data(600_000, 20);
    let archive = zip_bytes();
    let murl = srv.add(
        "/embed.gguf",
        FileSpec {
            data: model.clone(),
            etag: "\"e\"".into(),
            drop_after: vec![250_000],
            ..FileSpec::default()
        },
    );
    let zurl = srv.add(
        "/rt.zip",
        FileSpec {
            data: archive.clone(),
            etag: "\"z\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("manager");
    let manager = Manager::new(
        manifest_for(&murl, &model, &zurl, &archive),
        dir.join("components"),
        cfg(),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    manager.set_listener(Some(Arc::new(
        move |e: &msd_types::api::ComponentProgress| {
            sink.lock().unwrap().push((e.id.clone(), e.status.clone()));
        },
    )));
    assert!(manager.list().iter().all(|r| r.status == "queued"));

    manager.start_all();
    assert!(manager.wait_idle(Duration::from_secs(30)));
    let rows = manager.list();
    assert!(rows.iter().all(|r| r.status == "ready"), "{rows:?}");
    let exe = manager.ready_path("runtime").unwrap();
    assert!(exe.ends_with(
        Path::new("runtime")
            .join("llama-t1")
            .join("llama-server.exe")
    ));
    assert!(exe.is_file());
    let model_path = manager.ready_path("embed").unwrap();
    assert_eq!(fs::read(&model_path).unwrap(), model);
    {
        let seen = events.lock().unwrap();
        assert!(seen
            .iter()
            .any(|(id, s)| id == "embed" && s == "downloading"));
        assert!(seen.iter().any(|(id, s)| id == "embed" && s == "ready"));
        assert!(seen.iter().any(|(id, s)| id == "runtime" && s == "ready"));
    }

    // A fresh manager trusts size plus the recorded hash (quick self-test).
    let again = Manager::new(
        manifest_for(&murl, &model, &zurl, &archive),
        dir.join("components"),
        cfg(),
    );
    assert!(again.is_ready("embed") && again.is_ready("runtime"));

    // Verify catches a damaged file and removes it.
    assert_eq!(manager.verify("embed").unwrap().status, "ready");
    let mut damaged = model.clone();
    damaged[10] ^= 0xff;
    fs::write(&model_path, &damaged).unwrap();
    let after = manager.verify("embed").unwrap();
    assert_eq!(after.status, "failed");
    assert!(!model_path.exists());

    // Import accepts only the pinned file.
    let wrong = dir.join("wrong.gguf");
    fs::write(&wrong, &damaged).unwrap();
    assert!(manager.import_file("embed", &wrong).is_err());
    let right = dir.join("right.gguf");
    fs::write(&right, &model).unwrap();
    assert_eq!(
        manager.import_file("embed", &right).unwrap().status,
        "ready"
    );

    // Remove frees the space.
    assert_eq!(manager.remove("embed").unwrap().status, "queued");
    assert!(!model_path.exists());
    assert_eq!(manager.remove("runtime").unwrap().status, "queued");
    assert!(!exe.exists());
}

#[test]
fn manager_pause_resume_cancel_and_move() {
    let srv = FaultServer::start();
    let model = data(1_500_000, 21);
    let archive = zip_bytes();
    let murl = srv.add(
        "/embed.gguf",
        FileSpec {
            data: model.clone(),
            etag: "\"e2\"".into(),
            delay_ms: 20,
            ..FileSpec::default()
        },
    );
    let zurl = srv.add(
        "/rt.zip",
        FileSpec {
            data: archive.clone(),
            etag: "\"z2\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("manager-pause");
    let manager = Manager::new(
        manifest_for(&murl, &model, &zurl, &archive),
        dir.join("c1"),
        cfg(),
    );
    // Never the app's own key in a test.
    let key = TestKey::new("manager-move");
    manager.set_models_root_key(Some(key.0.clone()));
    manager.start("embed").unwrap();
    wait_for(|| manager.get("embed").unwrap().received.unwrap_or(0) > 100_000);
    manager.pause("embed").unwrap();
    assert!(manager.wait_idle(Duration::from_secs(10)));
    let paused = manager.get("embed").unwrap();
    assert_eq!(paused.status, "paused");
    let kept = paused.received.unwrap();
    assert!(kept > 0 && kept < model.len() as u64);

    // A new manager sees the part as paused.
    let reopened = Manager::new(
        manifest_for(&murl, &model, &zurl, &archive),
        dir.join("c1"),
        cfg(),
    );
    assert_eq!(reopened.get("embed").unwrap().status, "paused");
    drop(reopened);

    manager.resume("embed").unwrap();
    assert!(manager.wait_idle(Duration::from_secs(60)));
    assert_eq!(manager.get("embed").unwrap().status, "ready");
    assert!(srv
        .log()
        .iter()
        .any(|l| l.range.as_deref() == Some(&format!("bytes={kept}-")) || l.range.is_some()));

    // Cancel a running download: the part is deleted and the row is queued again.
    manager.start("runtime").unwrap();
    manager.cancel("runtime").unwrap();
    assert!(manager.wait_idle(Duration::from_secs(10)));
    let rt = manager.get("runtime").unwrap();
    assert!(rt.status == "queued" || rt.status == "ready", "{rt:?}");

    // Move the ready files to another folder: the new folder gets the uninstaller's marker
    // and the registry records it.
    let rows = manager.move_to(&dir.join("c2")).unwrap();
    let embed = rows.iter().find(|r| r.id == "embed").unwrap();
    assert_eq!(embed.status, "ready");
    assert!(dir.join("c2").join("models").join("embed.gguf").is_file());
    assert!(!dir.join("c1").join("models").exists());
    assert!(dir.join("c2").join(DATA_MARKER).is_file());
    assert_eq!(
        datafolder::read_models_root(&key.0),
        Some(dir.join("c2")),
        "ModelsRoot points at the new folder"
    );
    assert!(
        dir.join("c1").exists(),
        "an unmarked old folder is left alone"
    );
    // Outside %LOCALAPPDATA% the new folder is private: protected, no other accounts. Inside it
    // (the system temp folder, as on CI without MSD_TEST_TMP) the folder is already private to
    // the user and is left as it is.
    #[cfg(windows)]
    let made_private = !msd_components::acl::under_local_app_data(&dir);
    #[cfg(windows)]
    if made_private {
        for path in [
            dir.join("c2"),
            dir.join("c2").join("models").join("embed.gguf"),
        ] {
            let sddl = msd_components::acl::dacl_sddl(&path).unwrap();
            assert!(!sddl.contains(";AU)") && !sddl.contains(";BU)"), "{sddl}");
        }
        assert!(msd_components::acl::dacl_sddl(&dir.join("c2"))
            .unwrap()
            .starts_with("D:P"));
    } else {
        eprintln!("scratch folder is under %LOCALAPPDATA%: the private-folder checks were skipped");
    }
    // A target inside the current folder (or around it) is refused before anything moves.
    let inside = dir.join("c2").join("models").join("deeper");
    let err = manager.move_to(&inside).unwrap_err();
    assert!(err.contains("outside the current models folder"), "{err}");
    assert!(!inside.exists());
    assert!(
        manager.move_to(&dir).is_err(),
        "a parent folder is refused too"
    );
    assert!(dir.join("c2").join("models").join("embed.gguf").is_file());

    // A folder that already holds the user's files: recorded, but never marked (so the
    // uninstaller cannot delete their files). The marked old folder is cleaned up.
    let theirs = dir.join("their-folder");
    fs::create_dir_all(&theirs).unwrap();
    fs::write(theirs.join("holiday.jpg"), b"photo").unwrap();
    manager.move_to(&theirs).unwrap();
    assert!(theirs.join("models").join("embed.gguf").is_file());
    assert!(!theirs.join(DATA_MARKER).exists());
    // Their folder keeps its own permissions; only our sub-folders are made private.
    #[cfg(windows)]
    if made_private {
        let own = msd_components::acl::dacl_sddl(&theirs).unwrap();
        assert!(!own.starts_with("D:P"), "{own}");
        let ours = msd_components::acl::dacl_sddl(&theirs.join("models")).unwrap();
        assert!(ours.starts_with("D:P"), "{ours}");
    }
    assert_eq!(datafolder::read_models_root(&key.0), Some(theirs.clone()));
    assert!(!dir.join("c2").exists(), "only our marker was left there");
    drop(key);
}

/// An app folder with the installer's runtime copy (`runtime\llama-t1\llama-server.exe`).
fn app_with_runtime(dir: &Path) -> PathBuf {
    let app = dir.join("app");
    let rt = app.join("runtime").join("llama-t1");
    fs::create_dir_all(&rt).unwrap();
    fs::write(rt.join("llama-server.exe"), b"MZ installed").unwrap();
    app
}

#[test]
fn manager_uses_the_installed_runtime_and_downloads_only_the_rest() {
    let srv = FaultServer::start();
    let model = data(300_000, 31);
    let archive = zip_bytes();
    let murl = srv.add(
        "/embed.gguf",
        FileSpec {
            data: model.clone(),
            etag: "\"e3\"".into(),
            ..FileSpec::default()
        },
    );
    let zurl = srv.add(
        "/rt.zip",
        FileSpec {
            data: archive.clone(),
            etag: "\"z3\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("manager-installed");
    let app = app_with_runtime(&dir);
    let manager = Manager::new(
        manifest_for(&murl, &model, &zurl, &archive),
        dir.join("components"),
        cfg(),
    );
    assert_eq!(manager.get("runtime").unwrap().status, "queued");
    manager.set_app_dir(Some(app.clone()));
    let installed = app.join("runtime").join("llama-t1");
    let row = manager.get("runtime").unwrap();
    assert_eq!(row.status, "ready", "{row:?}");
    assert_eq!(
        row.folder.as_deref(),
        Some(installed.display().to_string().as_str())
    );
    assert_eq!(
        manager.ready_path("runtime"),
        Some(installed.join("llama-server.exe"))
    );

    manager.start_all();
    assert!(manager.wait_idle(Duration::from_secs(30)));
    assert!(manager.list().iter().all(|r| r.status == "ready"));
    assert!(
        !srv.log().iter().any(|l| l.path == "/rt.zip"),
        "the runtime was not downloaded"
    );
    assert_eq!(manager.verify("runtime").unwrap().status, "ready");
    // Remove deletes downloaded files only; the installer's copy belongs to the app.
    assert_eq!(manager.remove("runtime").unwrap().status, "ready");
    assert!(installed.join("llama-server.exe").is_file());

    // Without the installer's copy the row needs a download again.
    fs::remove_file(installed.join("llama-server.exe")).unwrap();
    manager.set_app_dir(Some(app));
    assert_eq!(manager.get("runtime").unwrap().status, "queued");
    assert_eq!(manager.ready_path("runtime"), None);
    manager.start("runtime").unwrap();
    assert!(manager.wait_idle(Duration::from_secs(30)));
    let downloaded = dir
        .join("components")
        .join("runtime")
        .join("llama-t1")
        .join("llama-server.exe");
    assert_eq!(manager.ready_path("runtime"), Some(downloaded));
}

#[test]
fn manager_verify_finds_a_damaged_installed_runtime_and_never_touches_the_app_folder() {
    let manifest = Manifest::compiled();
    let runtime = manifest.get("runtime").unwrap().clone();
    let root = std::env::var_os("MSD_DATA_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\msd-dev-data"));
    let zip_path = root
        .join("components")
        .join("downloads")
        .join(&runtime.file);
    if !zip_path.is_file() {
        eprintln!("skipped: the pinned runtime zip is not on this PC");
        return;
    }
    let dir = scratch("manager-damaged");
    let app = dir.join("app");
    let installed = app.join("runtime").join("llama-b13465");
    fs::create_dir_all(&installed).unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        let name = entry
            .name()
            .map(|n| n.rsplit('/').next().unwrap_or("").to_string())
            .unwrap_or_default();
        if entry.is_dir() || !msd_components::server_files::is_kept_by_installer(&name) {
            continue;
        }
        let mut out = fs::File::create(installed.join(&name)).unwrap();
        std::io::copy(&mut entry, &mut out).unwrap();
    }
    let manager = Manager::new(manifest, dir.join("components"), cfg());
    manager.set_app_dir(Some(app.clone()));
    assert_eq!(manager.get("runtime").unwrap().status, "ready");
    assert_eq!(manager.verify("runtime").unwrap().status, "ready");

    // One byte flipped in a backend DLL (same size): Verify catches it by hash.
    let victim = installed.join("ggml-vulkan.dll");
    let good = fs::read(&victim).unwrap();
    let mut bad = good.clone();
    bad[8192] ^= 0x33;
    fs::write(&victim, &bad).unwrap();
    let row = manager.verify("runtime").unwrap();
    assert_eq!(row.status, "failed", "{row:?}");
    assert!(row.error.unwrap_or_default().contains("app folder"));
    assert!(victim.is_file(), "the app folder is never deleted from");
    assert_eq!(
        manager.ready_path("runtime"),
        None,
        "the damaged copy is not used"
    );
    // A new manager (next start) still avoids it while the bytes are the same.
    let again = Manager::new(Manifest::compiled(), dir.join("components"), cfg());
    again.set_app_dir(Some(app.clone()));
    assert_eq!(again.get("runtime").unwrap().status, "queued");

    // Repaired (for example reinstalled): the next start uses it again.
    fs::write(&victim, &good).unwrap();
    let repaired = Manager::new(Manifest::compiled(), dir.join("components"), cfg());
    repaired.set_app_dir(Some(app));
    assert_eq!(repaired.get("runtime").unwrap().status, "ready");
    assert_eq!(
        repaired.ready_path("runtime"),
        Some(installed.join("llama-server.exe"))
    );
    drop(zip);
    fs::remove_dir_all(&dir).ok();
}

fn wait_for(cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_metered_connection_holds_downloads_until_allowed_or_unmetered() {
    use msd_components::net::NetCost;
    use std::sync::atomic::{AtomicU8, Ordering};
    let srv = FaultServer::start();
    let model = data(300_000, 31);
    let archive = zip_bytes();
    let murl = srv.add(
        "/m-embed.gguf",
        FileSpec {
            data: model.clone(),
            etag: "\"m\"".into(),
            ..FileSpec::default()
        },
    );
    let zurl = srv.add(
        "/m-rt.zip",
        FileSpec {
            data: archive.clone(),
            etag: "\"mz\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("metered");
    let manager = Manager::new(
        manifest_for(&murl, &model, &zurl, &archive),
        dir.join("components"),
        cfg(),
    );
    manager.set_app_dir(None);
    // 0 unmetered, 1 metered, 2 unknown.
    let cost = Arc::new(AtomicU8::new(1));
    let probe_cost = Arc::clone(&cost);
    manager.set_cost_probe(Some(Arc::new(move || {
        match probe_cost.load(Ordering::SeqCst) {
            0 => NetCost::Unmetered,
            1 => NetCost::Metered,
            _ => NetCost::Unknown,
        }
    })));
    manager.set_metered_recheck(Duration::from_millis(150));
    let hits = |path: &str| srv.log().iter().filter(|l| l.path == path).count();
    let row = |id: &str| manager.get(id).unwrap();

    // Metered: the download waits with the "metered" kind and asks for nothing.
    manager.start("embed").unwrap();
    wait_for(|| row("embed").error_kind.as_deref() == Some("metered"));
    assert_eq!(row("embed").status, "waiting");
    thread::sleep(Duration::from_millis(400));
    assert_eq!(hits("/m-embed.gguf"), 0, "nothing was requested");
    assert_eq!(row("embed").error_kind.as_deref(), Some("metered"));

    // "Download now": it runs on the metered connection.
    manager.allow_metered();
    assert!(manager.metered_allowed());
    wait_for(|| row("embed").status == "ready");
    assert!(hits("/m-embed.gguf") > 0);

    // The connection is unmetered again: the allowance ends, downloads run without asking.
    cost.store(0, Ordering::SeqCst);
    manager.start("runtime").unwrap();
    wait_for(|| row("runtime").status == "ready");
    assert!(!manager.metered_allowed());

    // Metered again: it asks again, and starts by itself once the connection is unmetered.
    cost.store(1, Ordering::SeqCst);
    manager.remove("embed").unwrap();
    let before = hits("/m-embed.gguf");
    manager.start("embed").unwrap();
    wait_for(|| row("embed").error_kind.as_deref() == Some("metered"));
    thread::sleep(Duration::from_millis(400));
    assert_eq!(hits("/m-embed.gguf"), before);
    cost.store(0, Ordering::SeqCst);
    wait_for(|| row("embed").status == "ready");

    // A paused row stays paused when the connection check comes round.
    cost.store(1, Ordering::SeqCst);
    manager.remove("embed").unwrap();
    manager.start("embed").unwrap();
    wait_for(|| row("embed").error_kind.as_deref() == Some("metered"));
    assert_eq!(manager.pause("embed").unwrap().status, "paused");
    cost.store(0, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(row("embed").status, "paused");

    // Settings turned the question off: metered connections download at once. Unknown never
    // holds a download either.
    cost.store(1, Ordering::SeqCst);
    manager.set_net(NetConfig {
        ask_on_metered: false,
        ..cfg()
    });
    manager.start("embed").unwrap();
    wait_for(|| row("embed").status == "ready");
    manager.set_net(cfg());
    cost.store(2, Ordering::SeqCst);
    manager.remove("runtime").unwrap();
    manager.start("runtime").unwrap();
    wait_for(|| row("runtime").status == "ready");

    // Rows held while Settings still asked start when it is turned off.
    cost.store(1, Ordering::SeqCst);
    manager.remove("embed").unwrap();
    manager.start("embed").unwrap();
    wait_for(|| row("embed").error_kind.as_deref() == Some("metered"));
    manager.set_metered_recheck(Duration::from_secs(60));
    manager.set_net(NetConfig {
        ask_on_metered: false,
        ..cfg()
    });
    manager.start_metered_rows();
    wait_for(|| row("embed").status == "ready");
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_connection_that_turns_metered_mid_download_pauses_it_and_resumes_with_a_range() {
    use msd_components::net::NetCost;
    use std::sync::atomic::{AtomicBool, Ordering};
    let srv = FaultServer::start();
    // About 3 s of transfer: 1.5 MB in 16 KiB pieces, 30 ms apart.
    let model = data(1_500_000, 41);
    let archive = zip_bytes();
    let murl = srv.add(
        "/mm-embed.gguf",
        FileSpec {
            data: model.clone(),
            etag: "\"mm\"".into(),
            delay_ms: 30,
            ..FileSpec::default()
        },
    );
    let zurl = srv.add(
        "/mm-rt.zip",
        FileSpec {
            data: archive.clone(),
            etag: "\"mmz\"".into(),
            ..FileSpec::default()
        },
    );
    let dir = scratch("metered-mid");
    let manager = Manager::new(
        manifest_for(&murl, &model, &zurl, &archive),
        dir.join("components"),
        cfg(),
    );
    manager.set_app_dir(None);
    let metered = Arc::new(AtomicBool::new(false));
    let probe = Arc::clone(&metered);
    manager.set_cost_probe(Some(Arc::new(move || {
        if probe.load(Ordering::SeqCst) {
            NetCost::Metered
        } else {
            NetCost::Unmetered
        }
    })));
    manager.set_metered_recheck(Duration::from_millis(150));
    let row = |id: &str| manager.get(id).unwrap();
    manager.start("embed").unwrap();
    wait_for(|| row("embed").received.unwrap_or(0) > 100_000);
    // The PC moved to a phone hotspot.
    metered.store(true, Ordering::SeqCst);
    wait_for(|| row("embed").error_kind.as_deref() == Some("metered"));
    let held = row("embed");
    assert_eq!(held.status, "waiting");
    assert!(held.received.unwrap() < model.len() as u64, "{held:?}");
    thread::sleep(Duration::from_millis(400));
    assert_eq!(
        row("embed").status,
        "waiting",
        "it stays held while metered"
    );
    // Back on Wi-Fi: it resumes where it stopped (a Range request), and finishes verified.
    metered.store(false, Ordering::SeqCst);
    wait_for(|| row("embed").status == "ready");
    let ranged = srv
        .log()
        .iter()
        .filter(|l| l.path == "/mm-embed.gguf")
        .any(|l| l.range.is_some());
    assert!(ranged, "the part was resumed, not downloaded again");
    let path = manager.ready_path("embed").unwrap();
    assert_eq!(fs::read(path).unwrap(), model);
    fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------------------------------------
// The ranking model is extra: it never holds up a file that search or answers need.
// ---------------------------------------------------------------------------------------------

fn models_manifest(models: &[(&str, &str, &str, &[u8])]) -> Manifest {
    let mut text = String::from("schema = 1\n");
    for (id, role, url, body) in models {
        text.push_str(&format!(
            "[[component]]\nid = \"{id}\"\nrole = \"{role}\"\nname = \"{id}\"\nversion = \"t1\"\nfile = \"{id}.gguf\"\nkind = \"model\"\nsize = {}\nsha256 = \"{}\"\nlicense = \"Apache-2.0\"\nurls = [\"{url}\"]\n\n",
            body.len(),
            sha256_hex(body),
        ));
    }
    Manifest::parse_with(&text, true).unwrap()
}

/// `answers` and `rerank`, both slow (about 2 s each), in the order of the app's own manifest.
fn answers_and_ranking(srv: &FaultServer, name: &str) -> (Arc<Manager>, PathBuf, Vec<u8>) {
    let (answers, rerank) = (data(1_000_000, 51), data(900_000, 52));
    let slow = |body: &[u8], etag: &str| FileSpec {
        data: body.to_vec(),
        etag: etag.into(),
        delay_ms: 30,
        ..FileSpec::default()
    };
    let aurl = srv.add("/answers.gguf", slow(&answers, "\"a\""));
    let rurl = srv.add("/rerank.gguf", slow(&rerank, "\"r\""));
    let dir = scratch(name);
    let manager = Manager::new(
        models_manifest(&[
            ("answers", "chat", &aurl, &answers),
            ("rerank", "rerank", &rurl, &rerank),
        ]),
        dir.join("components"),
        cfg(),
    );
    (manager, dir, rerank)
}

fn requests(srv: &FaultServer, path: &str) -> usize {
    srv.log().iter().filter(|l| l.path == path).count()
}

#[test]
fn a_needed_file_overtakes_the_ranking_model() {
    let srv = FaultServer::start();
    let (manager, dir, rerank) = answers_and_ranking(&srv, "gives-way");
    let row = |id: &str| manager.get(id).unwrap();
    manager.start("rerank").unwrap();
    wait_for(|| row("rerank").received.unwrap_or(0) > 100_000);
    // The person now wants answers: the ranking model waits, and keeps what it has.
    manager.start("answers").unwrap();
    wait_for(|| row("answers").status == "ready");
    assert!(
        row("rerank").received.unwrap() < rerank.len() as u64,
        "answers did not wait for the ranking model"
    );
    assert!(row("rerank").status != "paused", "nobody paused it");
    // It goes on by itself where it stopped.
    wait_for(|| row("rerank").status == "ready");
    assert!(srv
        .log()
        .iter()
        .any(|l| l.path == "/rerank.gguf" && l.range.is_some()));
    assert_eq!(
        fs::read(manager.ready_path("rerank").unwrap()).unwrap(),
        rerank
    );
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_cancelled_ranking_model_does_not_come_back_after_the_needed_file() {
    let srv = FaultServer::start();
    let (manager, dir, _) = answers_and_ranking(&srv, "cancel-way");
    let part = manager
        .layout()
        .part_path(manager.manifest().get("rerank").unwrap());
    // Cancelled just before the needed file is asked for, and just after.
    for cancel_first in [true, false] {
        manager.start("rerank").unwrap();
        wait_for(|| manager.get("rerank").unwrap().received.unwrap_or(0) > 100_000);
        if cancel_first {
            manager.cancel("rerank").unwrap();
            manager.start("answers").unwrap();
        } else {
            manager.start("answers").unwrap();
            manager.cancel("rerank").unwrap();
        }
        assert!(manager.wait_idle(Duration::from_secs(20)));
        assert_eq!(manager.get("answers").unwrap().status, "ready");
        let rerank = manager.get("rerank").unwrap();
        assert_eq!(rerank.status, "queued", "cancel_first {cancel_first}");
        assert_eq!(rerank.received, Some(0));
        assert!(!part.exists(), "cancel_first {cancel_first}");
        manager.remove("answers").unwrap();
    }
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_ranking_model_that_made_way_for_two_files_is_queued_once() {
    let srv = FaultServer::start();
    let small = data(40_000, 61);
    let rerank = data(600_000, 62);
    let spec = |body: &[u8], delay_ms: u64| FileSpec {
        data: body.to_vec(),
        etag: "\"w\"".into(),
        delay_ms,
        ..FileSpec::default()
    };
    let eurl = srv.add("/w-embed.gguf", spec(&small, 0));
    let aurl = srv.add("/w-answers.gguf", spec(&small, 0));
    // The wrong bytes: the download fails at the fingerprint check.
    let rurl = srv.add(
        "/w-rerank.gguf",
        FileSpec {
            corrupt: true,
            ..spec(&rerank, 60)
        },
    );
    let dir = scratch("way-twice");
    let manager = Manager::new(
        models_manifest(&[
            ("embed", "embed", &eurl, &small),
            ("answers", "chat", &aurl, &small),
            ("rerank", "rerank", &rurl, &rerank),
        ]),
        dir.join("components"),
        cfg(),
    );
    manager.start("rerank").unwrap();
    wait_for(|| manager.get("rerank").unwrap().received.unwrap_or(0) > 100_000);
    manager.start("embed").unwrap();
    manager.start("answers").unwrap();
    assert!(manager.wait_idle(Duration::from_secs(30)));
    assert_eq!(manager.get("rerank").unwrap().status, "failed");
    let from_the_start = srv
        .log()
        .iter()
        .filter(|l| l.path == "/w-rerank.gguf" && l.range.is_none())
        .count();
    assert_eq!(from_the_start, 1, "not downloaded a second time by itself");
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn pause_all_stops_what_waits_in_the_queue_too() {
    let srv = FaultServer::start();
    let (manager, dir, _) = answers_and_ranking(&srv, "pause-all");
    let row = |id: &str| manager.get(id).unwrap();
    manager.start_all();
    wait_for(|| row("answers").received.unwrap_or(0) > 100_000);
    manager.pause_all();
    assert!(manager.wait_idle(Duration::from_secs(10)));
    assert_eq!(row("answers").status, "paused");
    assert_eq!(row("rerank").status, "paused");
    assert_eq!(
        requests(&srv, "/rerank.gguf"),
        0,
        "nothing else started downloading"
    );
    assert!(!manager.is_busy());
    // Resumed in any order, the needed file comes first.
    manager.resume("rerank").unwrap();
    manager.resume("answers").unwrap();
    wait_for(|| row("answers").status == "ready");
    assert!(row("rerank").status != "ready");
    wait_for(|| row("rerank").status == "ready");
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_file_that_was_never_asked_for_is_not_work() {
    let srv = FaultServer::start();
    let (manager, dir, _) = answers_and_ranking(&srv, "not-busy");
    let busy = Arc::new(Mutex::new(Vec::new()));
    let (sink, weak) = (Arc::clone(&busy), Arc::downgrade(&manager));
    manager.set_listener(Some(Arc::new(
        move |e: &msd_types::api::ComponentProgress| {
            if let Some(m) = weak.upgrade() {
                sink.lock()
                    .unwrap()
                    .push((e.id.clone(), e.status.clone(), m.is_busy()));
            }
        },
    )));
    let last = || busy.lock().unwrap().last().cloned().unwrap();
    // Its row says "queued" like one in the queue, but nothing is going on.
    assert_eq!(manager.get("rerank").unwrap().status, "queued");
    assert!(!manager.is_busy() && !manager.is_pending("rerank"));
    // "Pause all" and offline mode leave it alone.
    manager.pause_all();
    assert_eq!(manager.get("rerank").unwrap().status, "queued");

    manager.start_all();
    assert!(manager.is_busy() && manager.is_pending("rerank"));
    wait_for(|| manager.get("rerank").unwrap().status == "ready");
    assert!(manager.wait_idle(Duration::from_secs(10)));
    assert_eq!(last(), ("rerank".into(), "ready".into(), false));
    // Removing it is not a download either.
    manager.remove("rerank").unwrap();
    assert_eq!(last(), ("rerank".into(), "queued".into(), false));
    fs::remove_dir_all(&dir).ok();
}

#[cfg(windows)]
#[test]
fn remove_waits_for_a_file_that_is_still_open_and_says_so_when_it_stays_open() {
    use std::os::windows::fs::OpenOptionsExt;
    let srv = FaultServer::start();
    let (manager, dir, _) = answers_and_ranking(&srv, "remove-open");
    manager.start("rerank").unwrap();
    wait_for(|| manager.get("rerank").unwrap().status == "ready");
    let path = manager.ready_path("rerank").unwrap();
    // A model server that still has the file open: others may read it, not delete it.
    let open = || {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap()
    };
    let held = open();
    assert!(manager.remove("rerank").is_err());
    assert_eq!(
        manager.get("rerank").unwrap().status,
        "ready",
        "the file is still there, and the app says so"
    );
    drop(held);
    let held = open();
    let closing = thread::spawn(move || {
        thread::sleep(Duration::from_millis(700));
        drop(held);
    });
    assert_eq!(manager.remove("rerank").unwrap().status, "queued");
    closing.join().unwrap();
    assert!(!path.exists());
    fs::remove_dir_all(&dir).ok();
}
