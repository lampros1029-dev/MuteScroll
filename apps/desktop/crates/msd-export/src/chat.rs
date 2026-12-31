//! Chat export with the AI footer.

use crate::cited::copy_cited;
use msd_llm::label::export_footer;
use msd_types::RetrieveHit;

pub fn export_chat(answer: &str, hits: &[RetrieveHit], model: &str, version: &str) -> String {
    format!(
        "{answer}\n\n{}\n\n{}",
        copy_cited(hits),
        export_footer(model, version, msd_llm::Lang::En)
    )
}
