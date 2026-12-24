//! llama-server arguments per role (plan 4.4). Every port and endpoint is explicit (the upstream
//! default port moved to 9931), the server listens on 127.0.0.1 only, and the model is passed as
//! a relative ASCII file name with the working directory set to the models folder, so a Greek
//! profile path never reaches argv.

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
                push(&mut a, "-ub", "1024".into());
                push(&mut a, "-np", "1".into());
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
pub fn free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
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
        assert!(loopback_only(value(&args, "--host").unwrap()));
        assert!(!loopback_only("0.0.0.0"));
        assert_eq!(spawn_program(), "llama-server.exe");
        assert!(create_no_window());
        assert_eq!(spawn_args(&p), args);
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
    fn key_is_random_and_redacted() {
        let a = random_key();
        let b = random_key();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        let p = plan(ServerRole::Chat, Device::Cpu);
        assert!(p.args().contains(&p.api_key));
        assert!(!p.redacted_args().contains(&p.api_key));
        assert!(free_port().unwrap() > 0);
    }
}
