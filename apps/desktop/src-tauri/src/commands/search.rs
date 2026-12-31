//! `search_query`: hybrid search (BM25 + vectors when the embedding model is ready) with filters.

use msd_types::api::{SearchQuery, SearchResponse};

use crate::setup::engine;

/// Search every library, or one (`library`: id or name), one transcript, a creator or a
/// language. Unknown libraries, transcripts or creators return an error naming the valid ones.
#[allow(clippy::too_many_arguments)]
#[tauri::command(async, rename_all = "snake_case")]
pub fn search_query(
    query: String,
    library: Option<String>,
    libraries: Option<Vec<String>>,
    transcript_id: Option<String>,
    creator: Option<String>,
    language: Option<String>,
    limit: Option<u32>,
    max_per_transcript: Option<u32>,
    rerank: Option<bool>,
) -> Result<SearchResponse, String> {
    let request = SearchQuery {
        query,
        library,
        libraries,
        transcript_id,
        creator,
        language,
        limit,
        max_per_transcript,
        shared_only: false,
        rerank,
    };
    let lock = || {
        engine()
            .lock()
            .map_err(|_| "Search is busy. Try again.".to_string())
    };
    // The models read without the lock, so the rest of the app goes on meanwhile. The first
    // results on the screen (`rerank: false`) do not wait long for the question's vector; the
    // second reading, which replaces them, does.
    let question = lock()?.question_job(&request, request.rerank != Some(false));
    if let Some(question) = question {
        question.run();
    }
    let job = lock()?.rerank_job(&request);
    if let Some(job) = job {
        job.run();
    }
    lock()?.search_with(&request)
}
