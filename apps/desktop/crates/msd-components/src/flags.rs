//! Feature flags. oauth_import stays off: v1 has no account sign-in or sync.

#[derive(Debug, Clone)]
pub struct Flags {
    pub oauth_import: bool,
    pub reranker: bool,
    pub gpu_backend: bool,
    pub local_http: bool,
    pub auto_update: bool,
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            oauth_import: false,
            reranker: false,
            gpu_backend: true,
            local_http: false,
            auto_update: true,
        }
    }
}
