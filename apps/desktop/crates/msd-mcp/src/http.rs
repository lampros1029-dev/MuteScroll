//! Optional local Streamable HTTP stays off by default. This module records the bind rules.

pub fn http_enabled_by_default() -> bool {
    false
}

pub fn bind_host() -> &'static str {
    "127.0.0.1"
}
