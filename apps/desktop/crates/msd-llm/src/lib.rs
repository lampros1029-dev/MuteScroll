//! Local answer helpers: intent, prompt, verify, labels. Model runtime comes later.

pub mod budget;
pub mod cancel;
pub mod intent;
pub mod label;
pub mod prompt;
pub mod stream;
pub mod verify;

pub use intent::{classify_intent, is_summary_intent, AskIntent};
pub use prompt::{
    build_summary_message, build_user_message, system_prompt_for, REFUSAL_EN,
    SUMMARY_SYSTEM_PROMPT, SYSTEM_PROMPT,
};
