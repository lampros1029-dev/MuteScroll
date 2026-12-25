//! Connection cost (plan 7.6): what Windows says the current internet connection costs, read
//! with `INetworkCostManager::GetCost` (the Network List Manager, no admin rights). Metered
//! connections (mobile data, a hotspot, a connection marked as metered in Windows Settings) make
//! downloads ask first. `msd_components::NetCost::from_nlm_flags` reads the flags.

/// `NLM_CONNECTION_COST` flags of the machine's internet connection, `None` when Windows cannot
/// tell (no connection, or the Network List Manager is unavailable).
#[cfg(windows)]
pub fn connection_cost_flags() -> Option<u32> {
    use windows::Win32::Networking::NetworkListManager::{INetworkCostManager, NetworkListManager};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    // SAFETY: per-thread COM initialisation, balanced below when it succeeded (S_OK or S_FALSE).
    // A thread that already uses another apartment gets RPC_E_CHANGED_MODE and keeps it.
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let flags = (|| {
        // SAFETY: plain in-process COM object creation; the interface is released when dropped.
        let manager: INetworkCostManager =
            unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }.ok()?;
        let mut cost = 0u32;
        // SAFETY: valid out pointer; a null destination asks for the machine-wide cost.
        unsafe { manager.GetCost(&mut cost, std::ptr::null()) }.ok()?;
        Some(cost)
    })();
    if init.is_ok() {
        // SAFETY: balances the successful CoInitializeEx above, after the interface is gone.
        unsafe { CoUninitialize() };
    }
    flags
}

#[cfg(not(windows))]
pub fn connection_cost_flags() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_the_connection_cost_never_fails() {
        // Whatever this PC's connection is; twice, so COM init and release balance.
        let first = connection_cost_flags();
        let second = connection_cost_flags();
        println!("connection cost flags: {first:?}");
        assert_eq!(first.is_some(), second.is_some());
        // From a thread that already joined the single-threaded apartment, too.
        let sta = std::thread::spawn(|| {
            #[cfg(windows)]
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                );
            }
            connection_cost_flags()
        })
        .join()
        .unwrap();
        assert_eq!(sta.is_some(), first.is_some());
    }
}
