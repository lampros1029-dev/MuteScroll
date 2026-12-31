//! Local answers and whole-transcript summaries on this PC (lane L3).
//!
//! - [`answer::answer`]: answerability → refusal without a model call, or a token-budgeted prompt
//!   (rules, style notes, history, sources before the question) → streaming with Stop and limits
//!   → deterministic checks (citations, numbers, support, language) → AI label.
//! - [`summary::summarize`]: map-reduce over every part of one transcript (D34 override).
//! - [`cancel::GenerationGate`]: one generation at a time; Stop reaches running and queued ones.
//! - [`profile::Profile`]: chatbot profiles (D25); instructions are style notes only.
//! - [`fake::FakeChatModel`]: a scripted `ChatModel` for tests in this and other crates.
//!
//! Retrieval comes from the engine (`msd_engine::Engine::answer_context`, `summary_parts`);
//! the model comes from `msd_types::models().chat()`.

pub mod answer;
pub mod budget;
pub mod cancel;
pub mod cite;
pub mod confidence;
pub mod copytext;
pub mod fake;
pub mod focus;
pub mod intent;
pub mod label;
pub mod lang;
mod number_words;
pub mod numbers;
pub mod pack;
pub mod profile;
pub mod prompt;
pub mod stream;
pub mod summary;
pub mod verify;

pub use answer::{answer, AnswerRequest, Event, Retrieval, Turn};
pub use budget::Tier;
pub use cancel::{CancelToken, GenerationGate};
pub use intent::{classify_intent, is_summary_intent, match_title, retrieval_query, AskIntent};
pub use label::{ai_label, display_model_name};
pub use lang::Lang;
pub use profile::Profile;
pub use prompt::refusal;
pub use stream::Limits;
pub use summary::{summarize, SummaryRequest};
