//! Sequential ingest helper. Parallel queues land with the Tauri runtime.

use msd_types::IngestReport;

use crate::engine::Engine;

pub fn ingest_now(
    engine: &mut Engine,
    file_name: &str,
    bytes: &[u8],
) -> Result<IngestReport, String> {
    engine.import_bytes(file_name, bytes)
}
