//! llama-server argument builder. Process spawn waits for the Tauri link.
//! Search stays available if the chat process is not started.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerRole {
    Embed,
    Chat,
    Rerank,
    EmbedBulk,
}

#[derive(Debug, Clone)]
pub struct LaunchPlan {
    pub role: ServerRole,
    pub model_path: String,
    pub port: u16,
    pub cpu_only: bool,
    pub api_key_set: bool,
}

impl LaunchPlan {
    pub fn args(&self) -> Vec<String> {
        let mut args = vec![
            "--model".into(),
            self.model_path.clone(),
            "--host".into(),
            "127.0.0.1".into(),
            "--port".into(),
            self.port.to_string(),
            "--api-key".into(),
            if self.api_key_set {
                "set".into()
            } else {
                "missing".into()
            },
        ];
        if self.cpu_only || matches!(self.role, ServerRole::Embed) {
            args.push("--n-gpu-layers".into());
            args.push("0".into());
        }
        if matches!(self.role, ServerRole::Embed | ServerRole::EmbedBulk) {
            args.push("--embedding".into());
        }
        args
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_plan_stays_on_loopback() {
        let plan = LaunchPlan {
            role: ServerRole::Chat,
            model_path: "models/starter.gguf".into(),
            port: 39281,
            cpu_only: true,
            api_key_set: true,
        };
        let args = plan.args();
        assert!(args.windows(2).any(|pair| pair == ["--host", "127.0.0.1"]));
        assert!(loopback_only("127.0.0.1"));
        assert!(!loopback_only("0.0.0.0"));
        assert!(args.contains(&"--n-gpu-layers".into()));
        assert_eq!(spawn_program(), "llama-server.exe");
        assert!(create_no_window());
        assert_eq!(spawn_args(&plan), args);
    }
}
