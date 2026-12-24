//! Host-PC protection (plan 4.3): the person's PC must stay responsive while MuteScroll Desktop
//! works in the background.
//!
//! - Background servers (embed, embed-bulk, rerank) start at below-normal priority with EcoQoS
//!   (`SetProcessInformation(ProcessPowerThrottling)`, execution-speed throttling), and drop to
//!   idle priority while the person is typing (input in the last 2 s, `GetLastInputInfo`).
//!   In-app answers keep normal priority.
//! - On battery the thread count of a server that starts is capped at max(2, cores / 2), and
//!   background embedding pauses unless Settings allows it ([`set_embed_on_battery`]). The pause
//!   goes through a hook the app sets ([`set_battery_pause_hook`]), so the engine's own
//!   reason-aware pause is used.
//! - After a GPU crash or a lost device, display driver resets (Event 4101 from `Display` in the
//!   System log, readable without admin rights) of the last few minutes are recorded with the
//!   adapter's vendor, device and driver in `logs\gpu-incidents.json` (local only; it goes into
//!   the diagnostics zip the person chooses to send).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Input this recent counts as typing.
pub const TYPING_WINDOW: Duration = Duration::from_secs(2);

/// How far back a GPU incident looks for display driver resets.
pub const RESET_LOOKBACK: Duration = Duration::from_secs(5 * 60);

/// Incidents kept in `gpu-incidents.json`.
const INCIDENTS_KEPT: usize = 20;

// ---------------------------------------------------------------------------------------------
// Priority and EcoQoS.
// ---------------------------------------------------------------------------------------------

/// Priority classes the runtime uses for its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Normal,
    BelowNormal,
    Idle,
}

impl Priority {
    #[cfg(windows)]
    fn class(self) -> u32 {
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
        };
        match self {
            Priority::Normal => NORMAL_PRIORITY_CLASS,
            Priority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            Priority::Idle => IDLE_PRIORITY_CLASS,
        }
    }
}

/// Set the priority class of a process (a child's raw handle).
#[cfg(windows)]
pub fn set_priority(process: std::os::windows::io::RawHandle, priority: Priority) -> bool {
    use windows_sys::Win32::System::Threading::SetPriorityClass;
    // SAFETY: a live process handle owned by the caller's `Child`.
    unsafe { SetPriorityClass(process as _, priority.class()) != 0 }
}

/// The priority class of a process, `None` when Windows does not say.
#[cfg(windows)]
pub fn priority_of(process: std::os::windows::io::RawHandle) -> Option<Priority> {
    use windows_sys::Win32::System::Threading::{
        GetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    };
    // SAFETY: a live process handle owned by the caller's `Child`.
    match unsafe { GetPriorityClass(process as _) } {
        c if c == NORMAL_PRIORITY_CLASS => Some(Priority::Normal),
        c if c == BELOW_NORMAL_PRIORITY_CLASS => Some(Priority::BelowNormal),
        c if c == IDLE_PRIORITY_CLASS => Some(Priority::Idle),
        _ => None,
    }
}

/// EcoQoS for a whole process: Windows runs it on efficient cores at lower clocks when it can.
#[cfg(windows)]
pub fn set_eco_qos(process: std::os::windows::io::RawHandle, on: bool) -> bool {
    use windows_sys::Win32::System::Threading::{
        ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    // SAFETY: a live process handle (PROCESS_SET_INFORMATION comes with a child's full-access
    // handle); `state` is the struct the information class names, with its size.
    unsafe {
        SetProcessInformation(
            process as _,
            ProcessPowerThrottling,
            (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) != 0
    }
}

/// Whether EcoQoS is on for a process (`GetProcessInformation`).
#[cfg(windows)]
pub fn eco_qos_of(process: std::os::windows::io::RawHandle) -> Option<bool> {
    use windows_sys::Win32::System::Threading::{
        GetProcessInformation, ProcessPowerThrottling, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    };
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ..Default::default()
    };
    // SAFETY: a live process handle and an out struct of the size passed.
    let ok = unsafe {
        GetProcessInformation(
            process as _,
            ProcessPowerThrottling,
            (&mut state as *mut PROCESS_POWER_THROTTLING_STATE).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    (ok != 0).then_some(
        state.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0
            && state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0,
    )
}

/// For the engine's background embedding thread: below-normal priority and EcoQoS on the
/// calling thread only. Call it once at the start of that thread. Returns false when Windows
/// refused (the thread then keeps running at its normal settings).
#[cfg(windows)]
pub fn lower_current_thread() -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, ThreadPowerThrottling,
        THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_BELOW_NORMAL,
    };
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
    };
    // SAFETY: the pseudo-handle of the calling thread; `state` matches the information class.
    unsafe {
        let thread = GetCurrentThread();
        let priority = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL) != 0;
        let eco = SetThreadInformation(
            thread,
            ThreadPowerThrottling,
            (&state as *const THREAD_POWER_THROTTLING_STATE).cast(),
            std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        ) != 0;
        priority && eco
    }
}

#[cfg(not(windows))]
pub fn lower_current_thread() -> bool {
    false
}

/// How long ago the person last pressed a key or moved the mouse (any app), `None` when Windows
/// does not say (a service session, for example).
#[cfg(windows)]
pub fn since_last_input() -> Option<Duration> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: a sized LASTINPUTINFO out struct.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    // Both are 32-bit tick counts; the wrapping difference is right across the 49-day wrap.
    // SAFETY: plain read of the tick counter.
    let now = unsafe { GetTickCount() };
    Some(Duration::from_millis(u64::from(
        now.wrapping_sub(info.dwTime),
    )))
}

#[cfg(not(windows))]
pub fn since_last_input() -> Option<Duration> {
    None
}

/// The person is typing (or moving the mouse) right now.
pub fn user_active(since_input: Option<Duration>) -> bool {
    since_input.is_some_and(|d| d < TYPING_WINDOW)
}

/// The priority a background server should have now.
pub fn background_priority(since_input: Option<Duration>) -> Priority {
    if user_active(since_input) {
        Priority::Idle
    } else {
        Priority::BelowNormal
    }
}

// ---------------------------------------------------------------------------------------------
// Battery.
// ---------------------------------------------------------------------------------------------

/// `Some(true)` on AC power, `Some(false)` on battery, `None` when unknown (a desktop reports AC).
pub type PowerProbe = Arc<dyn Fn() -> Option<bool> + Send + Sync>;

static POWER_PROBE: Mutex<Option<PowerProbe>> = Mutex::new(None);

/// Read the power source with `probe` instead of Windows (the app's debug-build test seam for
/// the native E2E harness); `None` goes back to Windows.
pub fn set_power_probe(probe: Option<PowerProbe>) {
    if let Ok(mut slot) = POWER_PROBE.lock() {
        *slot = probe;
    }
}

/// The power source: Windows, unless [`set_power_probe`] replaced it.
pub fn on_ac_power() -> Option<bool> {
    let probe = POWER_PROBE.lock().ok().and_then(|p| p.clone());
    match probe {
        Some(probe) => probe(),
        None => msd_components::power::on_ac_power(),
    }
}

/// Threads for a server that starts on battery: max(2, threads / 2), never more than asked.
pub fn battery_threads(threads: u32) -> u32 {
    (threads / 2).max(2).min(threads.max(1))
}

/// Threads to pass to a server that starts now.
pub fn threads_for(threads: u32, ac: Option<bool>) -> u32 {
    if ac == Some(false) {
        battery_threads(threads)
    } else {
        threads
    }
}

static EMBED_ON_BATTERY: AtomicBool = AtomicBool::new(false);

/// Settings: keep embedding in the background on battery (off by default).
pub fn set_embed_on_battery(allowed: bool) {
    EMBED_ON_BATTERY.store(allowed, Ordering::SeqCst);
    // Apply at once: the next tick would, but the person just changed it.
    BATTERY.tick(BATTERY.last_ac(), allowed);
}

pub fn embed_on_battery() -> bool {
    EMBED_ON_BATTERY.load(Ordering::SeqCst)
}

/// Called with `true` to pause background embedding for the battery and `false` to resume it.
/// The app wires it to `Engine::pause_embedding(PauseReason::Battery)` /
/// `Engine::resume_embedding(PauseReason::Battery)`.
pub type PauseHook = Arc<dyn Fn(bool) + Send + Sync>;

/// Remembers what was last told to the hook, so it is called only on a change.
pub struct BatteryPolicy {
    hook: Mutex<Option<PauseHook>>,
    /// `Some(paused)` once the hook was told.
    told: Mutex<Option<bool>>,
    ac: Mutex<Option<bool>>,
}

impl BatteryPolicy {
    const fn new() -> Self {
        Self {
            hook: Mutex::new(None),
            told: Mutex::new(None),
            ac: Mutex::new(None),
        }
    }

    fn last_ac(&self) -> Option<bool> {
        self.ac.lock().map(|a| *a).unwrap_or(None)
    }

    /// Whether background embedding should pause now.
    pub fn should_pause(ac: Option<bool>, embed_on_battery: bool) -> bool {
        ac == Some(false) && !embed_on_battery
    }

    /// Apply the power source: tell the hook when the answer changed. Returns the answer.
    pub fn tick(&self, ac: Option<bool>, embed_on_battery: bool) -> bool {
        if let Ok(mut slot) = self.ac.lock() {
            *slot = ac;
        }
        let pause = Self::should_pause(ac, embed_on_battery);
        let hook = self.hook.lock().ok().and_then(|h| h.clone());
        let Some(hook) = hook else {
            return pause;
        };
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        // Nothing to undo before the first pause: only a pause, or a change, is told.
        let changed = match *told {
            Some(before) => before != pause,
            None => pause,
        };
        if changed {
            hook(pause);
            *told = Some(pause);
        }
        pause
    }

    fn set_hook(&self, hook: Option<PauseHook>) {
        let previous = {
            let mut slot = self.hook.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *slot, hook)
        };
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        // A hook that is replaced while it holds a pause gets the resume first.
        if let (Some(old), Some(true)) = (previous, *told) {
            old(false);
        }
        *told = None;
    }
}

static BATTERY: BatteryPolicy = BatteryPolicy::new();

/// Set (or clear) the hook that pauses background embedding on battery. It is called from the
/// runtime's host thread, never while a runtime lock is held.
pub fn set_battery_pause_hook(hook: Option<PauseHook>) {
    BATTERY.set_hook(hook);
    BATTERY.tick(on_ac_power(), embed_on_battery());
}

/// One battery check (the host thread calls it every few seconds).
pub fn battery_tick(ac: Option<bool>) -> bool {
    BATTERY.tick(ac, embed_on_battery())
}

/// Background embedding is paused for the battery right now.
pub fn paused_for_battery() -> bool {
    BatteryPolicy::should_pause(BATTERY.last_ac(), embed_on_battery())
}

// ---------------------------------------------------------------------------------------------
// GPU incidents and display driver resets.
// ---------------------------------------------------------------------------------------------

/// One display driver reset (Event 4101, source `Display`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayReset {
    /// `SystemTime` of the event as Windows writes it (UTC, ISO 8601).
    pub time: String,
    /// The event text's driver name (for example `nvlddmkm`), when the event has it.
    #[serde(default)]
    pub driver: Option<String>,
}

/// What happened to the GPU, recorded locally for the diagnostics zip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuIncident {
    /// Unix milliseconds.
    pub at_ms: u64,
    /// `device_lost`, `gpu_crash` or `gpu_load_failed`.
    pub cause: String,
    #[serde(default)]
    pub gpu_name: Option<String>,
    #[serde(default)]
    pub vendor_id: Option<u32>,
    #[serde(default)]
    pub device_id: Option<u32>,
    #[serde(default)]
    pub driver_version: Option<String>,
    /// Event 4101 entries of the last few minutes (empty: none, or the log was not readable).
    #[serde(default)]
    pub display_resets: Vec<DisplayReset>,
    /// The System log could be read.
    #[serde(default)]
    pub event_log_read: bool,
}

/// The incident file in the logs folder.
pub fn incidents_path(logs_dir: &Path) -> std::path::PathBuf {
    logs_dir.join("gpu-incidents.json")
}

/// Incidents recorded so far (newest last).
pub fn read_incidents(logs_dir: &Path) -> Vec<GpuIncident> {
    std::fs::read_to_string(incidents_path(logs_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Record a GPU incident: the adapter (looked up by its DXGI name) and the display driver resets
/// of the last few minutes. Never fails the caller.
pub fn record_gpu_incident(logs_dir: &Path, cause: &str, gpu_name: Option<&str>) -> GpuIncident {
    let gpu = gpu_name.and_then(|name| msd_hw::probe::gpus().into_iter().find(|g| g.name == name));
    let resets = display_resets_within(RESET_LOOKBACK);
    let incident = GpuIncident {
        at_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        cause: cause.to_string(),
        gpu_name: gpu_name.map(str::to_string),
        vendor_id: gpu.as_ref().map(|g| g.vendor_id),
        device_id: gpu.as_ref().map(|g| g.device_id),
        driver_version: gpu.as_ref().and_then(|g| g.driver_version.clone()),
        event_log_read: resets.is_some(),
        display_resets: resets.unwrap_or_default(),
    };
    append_incident(logs_dir, &incident);
    incident
}

fn incidents_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn append_incident(logs_dir: &Path, incident: &GpuIncident) {
    let _one = incidents_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_incidents(logs_dir);
    all.push(incident.clone());
    let skip = all.len().saturating_sub(INCIDENTS_KEPT);
    let kept: Vec<_> = all.into_iter().skip(skip).collect();
    if std::fs::create_dir_all(logs_dir).is_ok() {
        if let Ok(text) = serde_json::to_string_pretty(&kept) {
            let path = incidents_path(logs_dir);
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }
}

/// The XPath query for display driver resets within `within`.
pub fn reset_query(within: Duration) -> String {
    format!(
        "*[System[Provider[@Name='Display'] and (EventID=4101) and TimeCreated[timediff(@SystemTime) <= {}]]]",
        within.as_millis()
    )
}

/// `SystemTime='…'` from an event's XML.
pub fn event_time(xml: &str) -> Option<String> {
    let at = xml.find("SystemTime=")? + "SystemTime=".len();
    let quote = xml[at..].chars().next()?;
    let rest = &xml[at + quote.len_utf8()..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_string())
}

/// The driver name in a 4101 event (`<Data>nvlddmkm</Data>`; the first data item).
pub fn event_driver(xml: &str) -> Option<String> {
    let start = xml.find("<Data")?;
    let open_end = xml[start..].find('>')? + start + 1;
    if xml[start..open_end].ends_with("/>") {
        return None;
    }
    let close = xml[open_end..].find("</Data>")? + open_end;
    let text = xml[open_end..close].trim();
    (!text.is_empty() && text.len() < 64).then(|| text.to_string())
}

/// Display driver resets (Event 4101) in the System log within `within`, newest first.
/// `None` when the log could not be read.
#[cfg(windows)]
pub fn display_resets_within(within: Duration) -> Option<Vec<DisplayReset>> {
    use windows_sys::Win32::System::EventLog::{
        EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection,
    };
    let wide = |s: &str| {
        s.encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<u16>>()
    };
    let channel = wide("System");
    let query = wide(&reset_query(within));
    // SAFETY: NUL-terminated wide strings; the local session (0).
    let results = unsafe {
        EvtQuery(
            0,
            channel.as_ptr(),
            query.as_ptr(),
            EvtQueryChannelPath | EvtQueryReverseDirection,
        )
    };
    if results == 0 {
        return None;
    }
    let mut out = Vec::new();
    'outer: loop {
        let mut events = [0isize; 16];
        let mut returned = 0u32;
        // SAFETY: a valid result set, an array of 16 handles, and an out count.
        let ok = unsafe {
            EvtNext(
                results,
                events.len() as u32,
                events.as_mut_ptr(),
                1000,
                0,
                &mut returned,
            )
        };
        if ok == 0 || returned == 0 {
            break;
        }
        for &event in &events[..returned as usize] {
            if out.len() < 32 {
                if let Some(xml) = render_xml(event) {
                    if let Some(time) = event_time(&xml) {
                        out.push(DisplayReset {
                            time,
                            driver: event_driver(&xml),
                        });
                    }
                }
            }
            // SAFETY: each returned event handle is closed once.
            unsafe { EvtClose(event) };
        }
        if out.len() >= 32 {
            break 'outer;
        }
    }
    // SAFETY: the query handle is closed once.
    unsafe { EvtClose(results) };
    Some(out)
}

/// One event as XML (`EvtRender` with `EvtRenderEventXml`).
#[cfg(windows)]
fn render_xml(event: isize) -> Option<String> {
    use windows_sys::Win32::System::EventLog::{EvtRender, EvtRenderEventXml};
    let render = EvtRender;
    let flags = EvtRenderEventXml;
    let mut used = 0u32;
    let mut count = 0u32;
    // First call: ask for the size (fails with ERROR_INSUFFICIENT_BUFFER).
    // SAFETY: a null buffer of size 0 with valid out pointers.
    unsafe {
        render(
            0,
            event,
            flags,
            0,
            std::ptr::null_mut(),
            &mut used,
            &mut count,
        )
    };
    if used == 0 || used > 1 << 20 {
        return None;
    }
    let mut buf = vec![0u16; (used as usize).div_ceil(2)];
    // SAFETY: `buf` holds `used` bytes.
    let ok = unsafe {
        render(
            0,
            event,
            flags,
            (buf.len() * 2) as u32,
            buf.as_mut_ptr().cast(),
            &mut used,
            &mut count,
        )
    };
    if ok == 0 {
        return None;
    }
    let chars = (used as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..chars]);
    Some(text.trim_end_matches('\0').to_string())
}

#[cfg(not(windows))]
pub fn display_resets_within(_within: Duration) -> Option<Vec<DisplayReset>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn typing_lowers_background_work_to_idle() {
        assert_eq!(background_priority(None), Priority::BelowNormal);
        assert_eq!(
            background_priority(Some(Duration::from_millis(300))),
            Priority::Idle
        );
        assert_eq!(
            background_priority(Some(Duration::from_secs(5))),
            Priority::BelowNormal
        );
        // Reading the last input never fails on a desktop session.
        let _ = since_last_input();
    }

    #[test]
    fn battery_caps_threads() {
        assert_eq!(battery_threads(6), 3);
        assert_eq!(battery_threads(3), 2);
        assert_eq!(battery_threads(2), 2);
        assert_eq!(battery_threads(1), 1);
        assert_eq!(threads_for(8, Some(false)), 4);
        assert_eq!(threads_for(8, Some(true)), 8);
        assert_eq!(threads_for(8, None), 8);
    }

    #[test]
    fn the_battery_hook_hears_only_changes() {
        let policy = BatteryPolicy::new();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&calls);
        policy.set_hook(Some(Arc::new(move |pause| {
            sink.lock().unwrap().push(pause)
        })));
        assert!(!policy.tick(Some(true), false));
        assert!(calls.lock().unwrap().is_empty(), "nothing to undo on AC");
        assert!(policy.tick(Some(false), false));
        assert!(policy.tick(Some(false), false));
        assert!(!policy.tick(Some(true), false));
        // Unknown power (a desktop) never pauses.
        assert!(!policy.tick(None, false));
        // Settings allows embedding on battery.
        assert!(!policy.tick(Some(false), true));
        assert_eq!(*calls.lock().unwrap(), vec![true, false]);
        // A hook replaced while paused hears the resume.
        assert!(policy.tick(Some(false), false));
        let count = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&count);
        policy.set_hook(Some(Arc::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
        })));
        assert_eq!(*calls.lock().unwrap(), vec![true, false, true, false]);
        assert!(policy.tick(Some(false), false));
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn eco_qos_and_priority_apply_to_a_child() {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use std::os::windows::process::CommandExt;
            let mut child = std::process::Command::new("ping")
                .args(["-n", "20", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .creation_flags(crate::job::creation_flags(true))
                .spawn()
                .unwrap();
            let h = child.as_raw_handle();
            assert_eq!(priority_of(h), Some(Priority::BelowNormal));
            assert_eq!(eco_qos_of(h), Some(false));
            assert!(set_eco_qos(h, true));
            assert_eq!(eco_qos_of(h), Some(true));
            assert!(set_priority(h, Priority::Idle));
            assert_eq!(priority_of(h), Some(Priority::Idle));
            assert!(set_priority(h, Priority::BelowNormal));
            assert_eq!(priority_of(h), Some(Priority::BelowNormal));
            child.kill().unwrap();
            child.wait().unwrap();
            // The calling thread can be lowered too (a fresh thread, so the test thread is not).
            assert!(std::thread::spawn(lower_current_thread).join().unwrap());
        }
    }

    #[test]
    fn display_reset_events_are_read_from_the_system_log() {
        let xml = "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Display'/><EventID Qualifiers='0'>4101</EventID><TimeCreated SystemTime='2026-12-24T09:12:03.1234567Z'/></System><EventData><Data>nvlddmkm</Data><Data></Data></EventData></Event>";
        assert_eq!(
            event_time(xml).as_deref(),
            Some("2026-12-24T09:12:03.1234567Z")
        );
        assert_eq!(event_driver(xml).as_deref(), Some("nvlddmkm"));
        assert_eq!(event_driver("<Data/>"), None);
        assert!(reset_query(Duration::from_secs(300)).contains("timediff(@SystemTime) <= 300000"));
        // The System log is readable without admin rights; this PC may have no resets.
        if cfg!(windows) {
            let resets = display_resets_within(Duration::from_secs(30 * 24 * 3600));
            println!("display resets in the last 30 days: {resets:?}");
            assert!(resets.is_some(), "the System log could not be read");
        }
    }

    #[test]
    fn incidents_are_kept_locally_and_capped() {
        let dir = msd_components::scratch_dir().join(format!("gpu-inc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = record_gpu_incident(&dir, "device_lost", Some("No Such GPU"));
        assert_eq!(first.cause, "device_lost");
        assert_eq!(first.gpu_name.as_deref(), Some("No Such GPU"));
        assert_eq!(first.vendor_id, None);
        for _ in 0..25 {
            record_gpu_incident(&dir, "gpu_crash", None);
        }
        let all = read_incidents(&dir);
        assert_eq!(all.len(), INCIDENTS_KEPT);
        assert!(all.iter().all(|i| i.cause == "gpu_crash"));
        // The adapter on this PC is found by its DXGI name.
        if let Some(gpu) = msd_hw::probe::gpus().into_iter().find(|g| g.discrete) {
            let i = record_gpu_incident(&dir, "gpu_load_failed", Some(&gpu.name));
            assert_eq!(i.vendor_id, Some(gpu.vendor_id));
            assert_eq!(i.driver_version, gpu.driver_version);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
