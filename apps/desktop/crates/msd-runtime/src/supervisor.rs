//! Restart policy for the chat runtime. Search stays available if chat fails.
//! Process spawn lands with the Tauri build; this module decides the next mode.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatBackend {
    Gpu,
    Cpu,
    SearchOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorAction {
    Restart {
        after_secs: u64,
        backend: ChatBackend,
    },
    SearchOnly,
}

#[derive(Debug, Clone)]
pub struct Supervisor {
    pub gpu_crashes_in_10_min: u32,
    pub cpu_crashes: u32,
    pub attempt: u32,
    pub backend: ChatBackend,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self {
            gpu_crashes_in_10_min: 0,
            cpu_crashes: 0,
            attempt: 0,
            backend: ChatBackend::Gpu,
        }
    }
}

impl Supervisor {
    pub fn on_crash(&mut self) -> SupervisorAction {
        match self.backend {
            ChatBackend::Gpu => {
                self.gpu_crashes_in_10_min = self.gpu_crashes_in_10_min.saturating_add(1);
                if force_cpu_after_gpu_crashes(self.gpu_crashes_in_10_min) {
                    self.backend = ChatBackend::Cpu;
                    self.attempt = 0;
                    SupervisorAction::Restart {
                        after_secs: restart_backoff_secs(0),
                        backend: ChatBackend::Cpu,
                    }
                } else {
                    let wait = restart_backoff_secs(self.attempt);
                    self.attempt = self.attempt.saturating_add(1);
                    SupervisorAction::Restart {
                        after_secs: wait,
                        backend: ChatBackend::Gpu,
                    }
                }
            }
            ChatBackend::Cpu => {
                self.cpu_crashes = self.cpu_crashes.saturating_add(1);
                if search_only_after_cpu_crashes(self.cpu_crashes) {
                    self.backend = ChatBackend::SearchOnly;
                    SupervisorAction::SearchOnly
                } else {
                    let wait = restart_backoff_secs(self.attempt);
                    self.attempt = self.attempt.saturating_add(1);
                    SupervisorAction::Restart {
                        after_secs: wait,
                        backend: ChatBackend::Cpu,
                    }
                }
            }
            ChatBackend::SearchOnly => SupervisorAction::SearchOnly,
        }
    }

    pub fn search_available(&self) -> bool {
        true
    }
}

pub fn restart_backoff_secs(attempt: u32) -> u64 {
    match attempt {
        0 => 1,
        1 => 2,
        _ => 4,
    }
}

pub fn force_cpu_after_gpu_crashes(crashes_in_10_min: u32) -> bool {
    crashes_in_10_min >= 2
}

pub fn search_only_after_cpu_crashes(crashes: u32) -> bool {
    crashes >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_crashes_fall_back_to_cpu_then_search() {
        let mut supervisor = Supervisor::default();
        assert_eq!(
            supervisor.on_crash(),
            SupervisorAction::Restart {
                after_secs: 1,
                backend: ChatBackend::Gpu
            }
        );
        assert_eq!(
            supervisor.on_crash(),
            SupervisorAction::Restart {
                after_secs: 1,
                backend: ChatBackend::Cpu
            }
        );
        supervisor.backend = ChatBackend::Cpu;
        supervisor.cpu_crashes = 2;
        assert_eq!(supervisor.on_crash(), SupervisorAction::SearchOnly);
        assert!(supervisor.search_available());
    }
}
