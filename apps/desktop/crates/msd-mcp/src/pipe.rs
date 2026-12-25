//! Per-user named-pipe host for the desktop MCP server (ULTRAPLAN §5.2–5.3).
//!
//! - Name: `\\.\pipe\mutescroll-library-<user SID>` (tests and dev runs may set
//!   `MSD_PIPE_NAME`).
//! - DACL: the current user's SID and SYSTEM only; `FILE_FLAG_FIRST_PIPE_INSTANCE` on the first
//!   instance (a second app process, or a squatter, makes `start` fail); remote clients
//!   rejected; unlimited instances, each connection its own MCP session over one engine.
//! - Framing: one JSON-RPC message per line, 1 MiB per line.

use std::io;
use std::sync::mpsc;
use std::thread::JoinHandle;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::watch;

use rmcp::transport::async_rw::AsyncRwTransport;
use rmcp::ServiceExt;

use crate::server::DesktopServer;

pub const PIPE_PREFIX: &str = r"\\.\pipe\mutescroll-library-";
pub const PIPE_NAME_ENV: &str = "MSD_PIPE_NAME";
/// Message cap per line (ULTRAPLAN §5.3).
pub const MAX_LINE_BYTES: usize = 1_048_576;

pub fn pipe_name_for_sid(sid: &str) -> String {
    format!("{PIPE_PREFIX}{sid}")
}

/// The pipe this user's app serves: `MSD_PIPE_NAME` when set, else the SID-based name.
pub fn default_pipe_name() -> Result<String, String> {
    if let Some(name) = std::env::var_os(PIPE_NAME_ENV) {
        let name = name.to_string_lossy().trim().to_string();
        if !name.is_empty() {
            return Ok(name);
        }
    }
    Ok(pipe_name_for_sid(&current_user_sid()?))
}

/// Serves one MCP session over any byte stream (pipe instance, stdio, in-memory duplex) until
/// the peer closes it.
pub async fn serve_stream<R, W>(server: DesktopServer, read: R, write: W)
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let transport = AsyncRwTransport::new_server(read, write).with_max_line_length(MAX_LINE_BYTES);
    match server.serve(transport).await {
        Ok(running) => {
            let _ = running.waiting().await;
        }
        Err(error) => tracing::debug!(%error, "MCP session ended during startup"),
    }
}

/// Called when an assistant connects; the returned guard is dropped when it disconnects (the
/// app keeps itself alive while a guard lives).
pub type SessionHook = std::sync::Arc<dyn Fn() -> Box<dyn Send> + Send + Sync>;

/// A running pipe host. Dropping it stops the host.
pub struct PipeHost {
    name: String,
    shutdown: Option<watch::Sender<bool>>,
    thread: Option<JoinHandle<()>>,
}

impl PipeHost {
    /// Creates the first pipe instance and serves connections on a dedicated thread with its
    /// own runtime. Returns an error when the pipe already exists (another app process, or a
    /// program squatting the name).
    pub fn start(name: impl Into<String>, server: DesktopServer) -> Result<Self, String> {
        Self::start_with(name, server, None)
    }

    /// Like [`PipeHost::start`], with a hook that runs for each connected assistant.
    pub fn start_with(
        name: impl Into<String>,
        server: DesktopServer,
        on_session: Option<SessionHook>,
    ) -> Result<Self, String> {
        let name = name.into();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let thread_name = name.clone();
        let thread = std::thread::Builder::new()
            .name("msd-mcp-pipe".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .max_blocking_threads(8)
                    .thread_name("msd-mcp")
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error.to_string()));
                        return;
                    }
                };
                runtime.block_on(accept_loop(
                    thread_name,
                    server,
                    on_session,
                    ready_tx,
                    shutdown_rx,
                ));
                runtime.shutdown_timeout(std::time::Duration::from_secs(2));
            })
            .map_err(|error| error.to_string())?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                name,
                shutdown: Some(shutdown_tx),
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err("The MCP pipe host stopped while starting.".to_string())
            }
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Stops accepting connections and ends open sessions.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(true);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for PipeHost {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(windows)]
async fn accept_loop(
    name: String,
    server: DesktopServer,
    on_session: Option<SessionHook>,
    ready: mpsc::Sender<Result<(), String>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let security = match win::PipeSecurity::current_user() {
        Ok(security) => security,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut instance = match security.create(&name, true) {
        Ok(instance) => instance,
        Err(error) => {
            let message = if error.raw_os_error() == Some(5) || error.raw_os_error() == Some(231) {
                format!("The MuteScroll Desktop pipe is already in use ({error}).")
            } else {
                format!("Could not create the MuteScroll Desktop pipe: {error}")
            };
            let _ = ready.send(Err(message));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let mut sessions = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            connected = instance.connect() => {
                let next = match security.create(&name, false) {
                    Ok(next) => next,
                    Err(error) => {
                        tracing::warn!(%error, "could not create the next pipe instance");
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        continue;
                    }
                };
                let current = std::mem::replace(&mut instance, next);
                match connected {
                    Ok(()) => {
                        let session = server.clone();
                        let guard = on_session.as_ref().map(|hook| hook());
                        let (read, write) = tokio::io::split(current);
                        sessions.spawn(async move {
                            serve_stream(session, read, write).await;
                            drop(guard);
                        });
                    }
                    Err(error) => tracing::debug!(%error, "pipe client failed to connect"),
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            Some(_) = sessions.join_next(), if !sessions.is_empty() => {}
        }
    }
    sessions.abort_all();
}

#[cfg(not(windows))]
async fn accept_loop(
    _name: String,
    _server: DesktopServer,
    _on_session: Option<SessionHook>,
    ready: mpsc::Sender<Result<(), String>>,
    _shutdown: watch::Receiver<bool>,
) {
    let _ = ready.send(Err("Named pipes need Windows.".to_string()));
}

#[cfg(windows)]
pub fn current_user_sid() -> Result<String, String> {
    win::current_user_sid().map_err(|error| format!("Could not read the user SID: {error}"))
}

#[cfg(not(windows))]
pub fn current_user_sid() -> Result<String, String> {
    Err("Named pipes need Windows.".to_string())
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io;
    use std::ptr::null_mut;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn current_user_sid() -> io::Result<String> {
        // SAFETY: plain Win32 calls with buffers sized by the API; every handle and
        // LocalAlloc'd string is released before returning.
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
            let mut buffer = vec![0u8; needed.max(64) as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr() as *mut c_void,
                buffer.len() as u32,
                &mut needed,
            );
            let error = io::Error::last_os_error();
            CloseHandle(token);
            if ok == 0 {
                return Err(error);
            }
            let user = &*(buffer.as_ptr() as *const TOKEN_USER);
            let mut text: *mut u16 = null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut len = 0usize;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text as *mut c_void);
            Ok(sid)
        }
    }

    /// Security descriptor granting the current user and SYSTEM full access, nobody else.
    pub struct PipeSecurity {
        descriptor: PSECURITY_DESCRIPTOR,
    }

    // SAFETY: the descriptor is immutable after creation and only read by CreateNamedPipeW.
    unsafe impl Send for PipeSecurity {}
    unsafe impl Sync for PipeSecurity {}

    impl PipeSecurity {
        pub fn current_user() -> Result<Self, String> {
            let sid =
                current_user_sid().map_err(|e| format!("Could not read the user SID: {e}"))?;
            let sddl = wide(&format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)"));
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            // SAFETY: valid NUL-terminated SDDL; the descriptor is freed in Drop.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    null_mut(),
                )
            };
            if ok == 0 {
                return Err(format!(
                    "Could not build the pipe permissions: {}",
                    io::Error::last_os_error()
                ));
            }
            Ok(Self { descriptor })
        }

        pub fn create(&self, name: &str, first: bool) -> io::Result<NamedPipeServer> {
            let mut attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.descriptor,
                bInheritHandle: 0,
            };
            let mut options = ServerOptions::new();
            options
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .in_buffer_size(65_536)
                .out_buffer_size(65_536);
            // SAFETY: `attributes` points at a valid SECURITY_ATTRIBUTES for the call.
            unsafe {
                options.create_with_security_attributes_raw(
                    name,
                    &mut attributes as *mut SECURITY_ATTRIBUTES as *mut c_void,
                )
            }
        }
    }

    impl Drop for PipeSecurity {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe {
                LocalFree(self.descriptor);
            }
        }
    }
}

/// Opens a client connection to a pipe, waiting while every instance is busy.
#[cfg(windows)]
pub async fn connect_client(
    name: &str,
    wait: std::time::Duration,
) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    let deadline = std::time::Instant::now() + wait;
    loop {
        match ClientOptions::new().open(name) {
            Ok(client) => return Ok(client),
            Err(error)
                if error.raw_os_error() == Some(231) && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn pipe_name_uses_the_server_key_and_sid() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
        assert_eq!(
            pipe_name_for_sid(&sid),
            format!(r"\\.\pipe\mutescroll-library-{sid}")
        );
    }
}
