//! llama-server arguments per role (plan 4.4). Every port and endpoint is explicit (the upstream
//! default port moved to 9931), the server listens on 127.0.0.1 only, and the model is passed as
//! a relative ASCII file name with the working directory set to the models folder, so a Greek
//! profile path never reaches argv.

use std::collections::VecDeque;

/// Ports given out lately that [`free_port`] does not give again.
const PORTS_REMEMBERED: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerRole {
    Embed,
    Chat,
    Rerank,
    EmbedBulk,
}

impl ServerRole {
    pub fn key(self) -> &'static str {
        match self {
            ServerRole::Embed => "embed",
            ServerRole::Chat => "chat",
            ServerRole::Rerank => "rerank",
            ServerRole::EmbedBulk => "embed-bulk",
        }
    }
}

/// Where a server runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    Cpu,
    /// A runtime device id from `--list-devices`, for example `Vulkan0`.
    Gpu(String),
}

impl Device {
    pub fn arg(&self) -> &str {
        match self {
            Device::Cpu => "none",
            Device::Gpu(id) => id,
        }
    }

    pub fn is_gpu(&self) -> bool {
        matches!(self, Device::Gpu(_))
    }

    pub fn label(&self) -> &'static str {
        match self {
            Device::Cpu => "cpu",
            Device::Gpu(_) => "gpu",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LaunchPlan {
    pub role: ServerRole,
    /// Absolute path of the model file (the working directory is the runtime folder).
    pub model_file: String,
    pub ctx: u32,
    pub threads: u32,
    pub device: Device,
    pub port: u16,
    pub api_key: String,
    /// Pooling for embedding models (from the model card), for example `mean`.
    pub pooling: Option<String>,
    /// Physical batch override (small on integrated GPUs so a submission stays under the TDR limit).
    pub ubatch: Option<u32>,
    /// Logical batch (`-b`) for chat; `None` keeps llama-server's 2048. llama-server notices a
    /// Stop only between logical batches, so the processor uses a smaller one (see
    /// [`CPU_CHAT_BATCH`]).
    pub batch: Option<u32>,
}

/// llama-server's default logical batch (`-b`).
pub const DEFAULT_BATCH: u32 = 2048;

/// Logical batch for chat on the processor before its prompt speed is known. A Stop before the
/// first token frees the slot only after the batch being read; at a laptop CPU's prompt speed a
/// 2,048-token batch can pass the 30 s limit after which the server is restarted (and the model
/// reloaded), and even 512 tokens took 2.9 s at 177 tokens/s (R3-N6). 256 keeps one batch near
/// the 1.5 s step at that speed.
pub const CPU_CHAT_BATCH: u32 = 256;

/// How long one prompt batch may take on the processor, so a Stop returns within the plan's 2 s.
pub const CPU_BATCH_TARGET_SECS: f64 = 1.5;

/// The logical batch a role uses on a device (`None`: llama-server's default).
pub fn chat_batch(role: ServerRole, device: &Device) -> Option<u32> {
    (role == ServerRole::Chat && !device.is_gpu()).then_some(CPU_CHAT_BATCH)
}

/// The processor's chat batch sized from its measured prompt speed (tokens/s): the most tokens
/// one batch reads in [`CPU_BATCH_TARGET_SECS`], in steps of 64, from 128 to 512 (larger batches
/// gain nothing on a CPU and slow a Stop down). Unknown speed: [`CPU_CHAT_BATCH`].
pub fn cpu_chat_batch_for(prompt_tps: f64) -> u32 {
    if !prompt_tps.is_finite() || prompt_tps <= 1.0 {
        return CPU_CHAT_BATCH;
    }
    let tokens = (prompt_tps * CPU_BATCH_TARGET_SECS / 64.0).floor() as u32 * 64;
    tokens.clamp(128, 512)
}

impl LaunchPlan {
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["-m".into(), self.model_file.clone()];
        let push = |a: &mut Vec<String>, k: &str, v: String| {
            a.push(k.into());
            a.push(v);
        };
        match self.role {
            ServerRole::Chat => {
                push(&mut a, "-c", self.ctx.to_string());
                push(&mut a, "--fit", "on".into());
                push(&mut a, "--fit-target", "1024".into());
                push(&mut a, "-np", "1".into());
                a.push("--jinja".into());
                push(&mut a, "--reasoning-budget", "0".into());
                a.push("--no-mmproj".into());
                a.push("--cache-prompt".into());
                // The slot itself keeps the last conversation, so a follow-up question stays fast.
                // Without this limit the server also keeps every earlier prompt in memory: about
                // 130 MB per question, up to 8 GB (measured on b13465, 25 Dec 2026).
                push(&mut a, "--cache-ram", "0".into());
                if let Some(b) = self.batch {
                    push(&mut a, "-b", b.to_string());
                }
            }
            ServerRole::Embed | ServerRole::EmbedBulk => {
                a.push("--embeddings".into());
                push(
                    &mut a,
                    "--pooling",
                    self.pooling.clone().unwrap_or_else(|| "mean".into()),
                );
                push(&mut a, "-c", self.ctx.to_string());
                push(&mut a, "-b", self.ctx.to_string());
                push(&mut a, "-ub", self.ctx.to_string());
                push(&mut a, "-np", "1".into());
                a.push("--no-mmproj".into());
            }
            ServerRole::Rerank => {
                a.push("--rerank".into());
                push(&mut a, "-c", self.ctx.to_string());
                // One question with one passage must fit one physical batch.
                push(&mut a, "-b", self.ctx.to_string());
                push(&mut a, "-ub", self.ctx.to_string());
                push(&mut a, "-np", "1".into());
                // Nothing to reuse between passages; without these it keeps up to 8 GB of states.
                a.push("--no-cache-prompt".into());
                push(&mut a, "--cache-ram", "0".into());
            }
        }
        if let Some(ub) = self.ubatch {
            if self.role == ServerRole::Chat {
                push(&mut a, "-ub", ub.to_string());
            }
        }
        push(&mut a, "-t", self.threads.max(1).to_string());
        push(&mut a, "-dev", self.device.arg().to_string());
        push(&mut a, "--host", "127.0.0.1".into());
        push(&mut a, "--port", self.port.to_string());
        push(&mut a, "--api-key", self.api_key.clone());
        a.push("--no-webui".into());
        a
    }

    /// The same arguments with the key hidden, safe for logs.
    pub fn redacted_args(&self) -> Vec<String> {
        self.args()
            .into_iter()
            .map(|arg| {
                if arg == self.api_key {
                    "<key>".into()
                } else {
                    arg
                }
            })
            .collect()
    }
}

pub fn loopback_only(host: &str) -> bool {
    host == "127.0.0.1"
}

pub fn spawn_program() -> &'static str {
    "llama-server.exe"
}

pub fn create_no_window() -> bool {
    true
}

pub fn spawn_args(plan: &LaunchPlan) -> Vec<String> {
    plan.args()
}

/// A free loopback port. The server binds it right after; a lost race shows up as a bind
/// failure and the supervisor retries with a new port.
///
/// Windows may give the same free port twice until somebody binds it, and a model server takes a
/// moment to do so. Two servers that start together would then share one address: the first to
/// bind answers the health check of both, and refuses the other's key. So a port is not given
/// again while the last [`PORTS_REMEMBERED`] are younger.
pub fn free_port() -> std::io::Result<u16> {
    static GIVEN: std::sync::Mutex<VecDeque<u16>> = std::sync::Mutex::new(VecDeque::new());
    let mut given = GIVEN.lock().unwrap_or_else(|e| e.into_inner());
    // Held until a new one is found, so the system cannot offer the same port again.
    let mut held = Vec::new();
    loop {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        if given.contains(&port) && held.len() < PORTS_REMEMBERED {
            held.push(listener);
            continue;
        }
        if given.len() >= PORTS_REMEMBERED {
            given.pop_front();
        }
        given.push_back(port);
        return Ok(port);
    }
}

/// A random 256-bit key, hex encoded. Generated per launch and never written to disk.
pub fn random_key() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random generator works");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].as_str())
    }

    fn plan(role: ServerRole, device: Device) -> LaunchPlan {
        LaunchPlan {
            role,
            model_file: "Qwen3.5-2B-Q4_K_M.gguf".into(),
            ctx: 8192,
            threads: 6,
            device,
            port: 39281,
            api_key: random_key(),
            pooling: None,
            ubatch: None,
            batch: None,
        }
    }

    #[test]
    fn chat_flags_follow_the_plan() {
        let p = plan(ServerRole::Chat, Device::Gpu("Vulkan0".into()));
        let args = p.args();
        assert_eq!(value(&args, "-m"), Some("Qwen3.5-2B-Q4_K_M.gguf"));
        assert_eq!(value(&args, "-c"), Some("8192"));
        assert_eq!(value(&args, "--fit"), Some("on"));
        assert_eq!(value(&args, "--fit-target"), Some("1024"));
        assert_eq!(value(&args, "-np"), Some("1"));
        assert_eq!(value(&args, "--reasoning-budget"), Some("0"));
        assert_eq!(value(&args, "-dev"), Some("Vulkan0"));
        assert_eq!(value(&args, "-t"), Some("6"));
        assert_eq!(value(&args, "--host"), Some("127.0.0.1"));
        assert_eq!(value(&args, "--port"), Some("39281"));
        assert!(args.contains(&"--jinja".to_string()));
        assert!(args.contains(&"--no-mmproj".to_string()));
        assert!(args.contains(&"--no-webui".to_string()));
        assert!(!args.contains(&"--embeddings".to_string()));
        assert!(args.contains(&"--cache-prompt".to_string()));
        assert_eq!(
            value(&args, "--cache-ram"),
            Some("0"),
            "old prompts must not pile up in memory"
        );
        assert_eq!(value(&args, "-b"), None, "the GPU keeps the default batch");
        assert!(loopback_only(value(&args, "--host").unwrap()));
        assert!(!loopback_only("0.0.0.0"));
        assert_eq!(spawn_program(), "llama-server.exe");
        assert!(create_no_window());
        assert_eq!(spawn_args(&p), args);
    }

    #[test]
    fn chat_on_the_processor_reads_the_prompt_in_smaller_batches() {
        let mut p = plan(ServerRole::Chat, Device::Cpu);
        p.batch = chat_batch(p.role, &p.device);
        assert_eq!(value(&p.args(), "-b"), Some("256"));
        assert_eq!(
            chat_batch(ServerRole::Chat, &Device::Gpu("Vulkan0".into())),
            None
        );
        assert_eq!(chat_batch(ServerRole::Embed, &Device::Cpu), None);
    }

    #[test]
    fn the_processor_batch_follows_its_prompt_speed_so_a_stop_returns_in_time() {
        // Measured on this PC's CPU: 177 tokens/s; 512 tokens took 2.9 s (R3-N6).
        assert_eq!(cpu_chat_batch_for(176.7), 256);
        for tps in [30.0, 80.0, 176.7, 250.0, 400.0, 1000.0] {
            let batch = cpu_chat_batch_for(tps);
            assert!((128..=512).contains(&batch), "{tps}: {batch}");
            assert_eq!(batch % 64, 0);
            if batch > 128 {
                assert!(
                    f64::from(batch) / tps <= CPU_BATCH_TARGET_SECS,
                    "{tps}: {batch}"
                );
            }
        }
        assert_eq!(
            cpu_chat_batch_for(30.0),
            128,
            "a slow CPU gets the smallest batch"
        );
        assert_eq!(cpu_chat_batch_for(1000.0), 512);
        assert_eq!(cpu_chat_batch_for(f64::NAN), CPU_CHAT_BATCH);
    }

    #[test]
    fn embed_runs_on_cpu_with_pooling_and_one_slot() {
        let mut p = plan(ServerRole::Embed, Device::Cpu);
        p.ctx = 2048;
        p.threads = 3;
        let args = p.args();
        assert!(args.contains(&"--embeddings".to_string()));
        assert_eq!(value(&args, "--pooling"), Some("mean"));
        assert_eq!(value(&args, "-c"), Some("2048"));
        assert_eq!(value(&args, "-ub"), Some("2048"));
        assert_eq!(value(&args, "-np"), Some("1"));
        assert_eq!(value(&args, "-dev"), Some("none"));
        assert!(!args.contains(&"--jinja".to_string()));
    }

    #[test]
    fn the_reranker_reads_a_pair_in_one_batch_and_keeps_no_states() {
        let mut p = plan(ServerRole::Rerank, Device::Cpu);
        p.ctx = 2048;
        let args = p.args();
        assert!(args.contains(&"--rerank".to_string()));
        assert!(args.contains(&"--no-cache-prompt".to_string()));
        assert_eq!(value(&args, "--cache-ram"), Some("0"));
        assert_eq!(value(&args, "-b"), Some("2048"));
        assert_eq!(value(&args, "-ub"), Some("2048"));
        assert_eq!(value(&args, "-dev"), Some("none"));
        assert!(!args.contains(&"--embeddings".to_string()));
    }

    #[test]
    fn key_is_random_and_redacted() {
        let a = random_key();
        let b = random_key();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        let p = plan(ServerRole::Chat, Device::Cpu);
        assert!(p.args().contains(&p.api_key));
        assert!(!p.redacted_args().contains(&p.api_key));
        assert!(free_port().unwrap() > 0);
        // Servers that start together never get the same address.
        let ports: Vec<u16> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| [(); 6].map(|()| free_port().unwrap())))
                .collect();
            threads
                .into_iter()
                .flat_map(|t| t.join().unwrap())
                .collect()
        });
        let distinct: std::collections::HashSet<_> = ports.iter().collect();
        assert_eq!(distinct.len(), ports.len(), "{ports:?}");
    }
}
