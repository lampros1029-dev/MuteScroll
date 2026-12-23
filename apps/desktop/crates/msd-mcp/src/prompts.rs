//! Static prompt definitions. The host answers; MuteScroll returns passages.

use serde_json::{json, Value};

pub fn prompts_list() -> Value {
    json!([
        {
            "name": "cite_answer",
            "description": "Answer a question from the user's transcripts. Call search first, quote only returned text, and cite timestamps."
        },
        {
            "name": "transcript_brief",
            "description": "Read one transcript and write a brief from the returned lines. Call read_transcript first."
        },
        {
            "name": "compare_views",
            "description": "Compare what the transcripts say about a topic. Call search first and cite timestamps."
        }
    ])
}
