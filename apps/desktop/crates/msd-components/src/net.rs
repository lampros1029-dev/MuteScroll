//! Network settings for component downloads: proxy (system or manual), offline mode,
//! bandwidth cap, and the host allowlist redirects must stay inside.

use std::time::Duration;

/// How the downloader reaches the internet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProxySetting {
    /// Environment variables (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`) and the Windows
    /// (WinINET) proxy, read by reqwest's system-proxy support.
    #[default]
    System,
    /// A proxy the user typed, for example `http://proxy.example:8080`.
    Manual(String),
    /// Direct connections only.
    Off,
}

#[derive(Debug, Clone)]
pub struct NetConfig {
    pub proxy: ProxySetting,
    /// Offline mode blocks every outbound call.
    pub offline: bool,
    /// Optional cap in bytes per second.
    pub bandwidth_limit_bps: Option<u64>,
    pub connect_timeout: Duration,
    /// A read that stalls this long counts as a dropped connection and is resumed.
    pub read_timeout: Duration,
    /// Tests serve files from 127.0.0.1 over plain HTTP. Never set in the app.
    pub allow_loopback_http: bool,
    /// Free space kept beyond the file itself. `None` uses 10% of the file plus 1 GiB.
    pub reserve_bytes: Option<u64>,
    /// Retries of the same URL after a dropped connection, before the next mirror.
    pub retries_per_url: u32,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            proxy: ProxySetting::System,
            offline: false,
            bandwidth_limit_bps: None,
            connect_timeout: Duration::from_secs(20),
            read_timeout: Duration::from_secs(60),
            allow_loopback_http: false,
            reserve_bytes: None,
            retries_per_url: 4,
        }
    }
}

/// Version-only User-Agent (D21): no install id, no machine details.
pub fn user_agent() -> String {
    format!("MuteScrollDesktop/{}", env!("CARGO_PKG_VERSION"))
}

/// Hosts the app may download from (plan 2.1). Redirects outside this list are refused.
pub fn host_allowed(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    const EXACT: [&str; 4] = [
        "github.com",
        "huggingface.co",
        "mutescroll.xyz",
        "api.mutescroll.xyz",
    ];
    const SUFFIXES: [&str; 4] = [
        ".githubusercontent.com",
        ".huggingface.co",
        ".hf.co",
        ".mutescroll.xyz",
    ];
    EXACT.contains(&host.as_str()) || SUFFIXES.iter().any(|s| host.ends_with(s))
}

pub fn url_allowed(url: &reqwest::Url, cfg: &NetConfig) -> bool {
    match url.scheme() {
        "https" => url.host_str().is_some_and(host_allowed),
        "http" if cfg.allow_loopback_http => {
            matches!(url.host_str(), Some("127.0.0.1") | Some("localhost"))
        }
        _ => false,
    }
}

/// Make sure rustls has its (ring) crypto provider before any client is built. This is the same
/// provider the updater plugin uses; aws-lc-rs would need CMake and NASM on the build PC.
#[allow(deprecated)]
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Blocking HTTP client for downloads. Call only from a plain thread, never inside an async runtime.
pub fn build_client(cfg: &NetConfig) -> Result<reqwest::blocking::Client, String> {
    install_crypto_provider();
    let policy_cfg = cfg.clone();
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > 10 {
            attempt.error("too many redirects")
        } else if url_allowed(attempt.url(), &policy_cfg) {
            attempt.follow()
        } else {
            attempt.error("redirect to a host that is not on the download list")
        }
    });
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(user_agent())
        .connect_timeout(cfg.connect_timeout)
        // Blocking reqwest applies this to the response headers and to each body read,
        // not to the whole transfer, so a stalled read is detected and resumed.
        .timeout(cfg.read_timeout)
        .redirect(policy)
        .https_only(!cfg.allow_loopback_http);
    match &cfg.proxy {
        ProxySetting::System => {}
        ProxySetting::Off => builder = builder.no_proxy(),
        ProxySetting::Manual(url) => {
            let proxy = reqwest::Proxy::all(url.as_str())
                .map_err(|e| format!("That proxy address does not work: {e}"))?;
            builder = builder.proxy(proxy);
        }
    }
    builder
        .build()
        .map_err(|e| format!("Could not prepare downloads: {e}"))
}

/// What Windows says about the user's proxy (for Settings and diagnostics).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemProxyInfo {
    pub enabled: bool,
    pub server: Option<String>,
    /// A PAC script is configured. v1 cannot evaluate it, so the UI asks for a manual proxy.
    pub auto_config_url: Option<String>,
}

#[cfg(windows)]
pub fn system_proxy_info() -> SystemProxyInfo {
    let key = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    SystemProxyInfo {
        enabled: reg::read_dword(key, "ProxyEnable").unwrap_or(0) != 0,
        server: reg::read_string(key, "ProxyServer").filter(|s| !s.is_empty()),
        auto_config_url: reg::read_string(key, "AutoConfigURL").filter(|s| !s.is_empty()),
    }
}

#[cfg(not(windows))]
pub fn system_proxy_info() -> SystemProxyInfo {
    SystemProxyInfo::default()
}

#[cfg(windows)]
mod reg {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn read_dword(key: &str, value: &str) -> Option<u32> {
        let (k, v) = (wide(key), wide(value));
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: NUL-terminated wide strings; `data` holds `size` bytes.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                v.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        (rc == ERROR_SUCCESS).then_some(data)
    }

    pub fn read_string(key: &str, value: &str) -> Option<String> {
        let (k, v) = (wide(key), wide(value));
        let mut buf = vec![0u16; 2048];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: NUL-terminated wide strings; `buf` holds `size` bytes.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                v.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let chars = (size as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..chars]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_covers_the_cdns_and_nothing_else() {
        assert!(host_allowed("huggingface.co"));
        assert!(host_allowed("us.aws.cdn.hf.co"));
        assert!(host_allowed("cdn-lfs-us-1.huggingface.co"));
        assert!(host_allowed("github.com"));
        assert!(host_allowed("release-assets.githubusercontent.com"));
        assert!(host_allowed("objects.githubusercontent.com"));
        assert!(host_allowed("mutescroll.xyz"));
        assert!(!host_allowed("evilhf.co"));
        assert!(!host_allowed("github.com.evil.example"));
        assert!(!host_allowed("example.com"));
    }

    #[test]
    fn loopback_http_only_in_tests() {
        let url = reqwest::Url::parse("http://127.0.0.1:9/x").unwrap();
        assert!(!url_allowed(&url, &NetConfig::default()));
        let cfg = NetConfig {
            allow_loopback_http: true,
            ..NetConfig::default()
        };
        assert!(url_allowed(&url, &cfg));
        let https = reqwest::Url::parse("https://huggingface.co/x").unwrap();
        assert!(url_allowed(&https, &NetConfig::default()));
        let plain = reqwest::Url::parse("http://huggingface.co/x").unwrap();
        assert!(!url_allowed(&plain, &cfg));
    }

    #[test]
    fn manual_proxy_is_validated() {
        let bad = NetConfig {
            proxy: ProxySetting::Manual("not a url".into()),
            ..NetConfig::default()
        };
        assert!(build_client(&bad).is_err());
        let good = NetConfig {
            proxy: ProxySetting::Manual("http://127.0.0.1:3128".into()),
            ..NetConfig::default()
        };
        assert!(build_client(&good).is_ok());
        assert!(user_agent().starts_with("MuteScrollDesktop/"));
        // Reading the Windows proxy never fails, even when nothing is set.
        let _ = system_proxy_info();
    }
}
