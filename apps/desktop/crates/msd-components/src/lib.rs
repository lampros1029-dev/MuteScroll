//! Components: the pinned manifest, resumable verified downloads, unpacking, repair, flags.

pub mod acl;
pub mod datafolder;
pub mod disk;
pub mod download;
pub mod extract;
pub mod flags;
pub mod manager;
pub mod manifest;
pub mod net;
pub mod pe;
pub mod power;
pub mod remote;
pub mod repair;
pub mod server_files;
pub mod verify;

pub use download::{state_key, state_label, Control, DownloadError, DownloadJob, DownloadState};
pub use flags::Flags;
pub use manager::{Listener, Manager};
pub use manifest::{
    Component, Kind, Layout, Manifest, Role, EMBED_ID, RERANK_ID, RUNTIME_ID, STARTER_ID,
};
pub use net::{CostProbe, NetConfig, NetCost, ProxySetting};
pub use verify::hash_matches;

/// Scratch folder for tests: `MSD_TEST_TMP`, else `D:\msd-tmp\runtime` when it exists, else the
/// system temp folder. Large test files never go to C: on the dev PC.
#[doc(hidden)]
pub fn scratch_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("MSD_TEST_TMP") {
        return std::path::PathBuf::from(dir);
    }
    let lane = std::path::PathBuf::from(r"D:\msd-tmp\runtime");
    if lane.is_dir() {
        return lane;
    }
    std::env::temp_dir()
}
