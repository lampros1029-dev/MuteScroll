//! Every sentence the core itself shows to a person, one file per language. The interface has
//! its own catalogs in `ui/src/copy`; these are the texts that come from Rust: answer notices,
//! import reasons, dialogs, the tray, safe mode, repair and the knowledge pack.
//!
//! A new text is a new field here, so a language that misses it does not compile. `{name}`
//! placeholders are filled with [`fill`]; a test checks that every language has the same ones.
//! The words the core *recognises* (stop words, number words, question words) are not texts and
//! live next to the code that uses them.

mod de;
mod el;
mod en;
mod es;
mod fr;
mod pt;

use crate::lang::Lang;

/// `(kind, sentence)`; the kinds are the same, in the same order, in every language.
pub type KindTexts = &'static [(&'static str, &'static str)];

macro_rules! texts_struct {
    ($($(#[$doc:meta])* $name:ident,)+) => {
        pub struct Texts {
            $($(#[$doc])* pub $name: &'static str,)+
            pub import_reasons: KindTexts,
            pub library_errors: KindTexts,
            /// Short months, January first.
            pub months: [&'static str; 12],
        }

        impl Texts {
            /// Every sentence with its name (tests and tools).
            pub fn sentences(&self) -> Vec<(&'static str, &'static str)> {
                vec![$((stringify!($name), self.$name),)+]
            }
        }
    };
}

texts_struct! {
    // ---- while an answer is made
    /// `{count}` passages.
    reading,
    still_reading,
    loading_model,
    queued,
    // ---- instead of an answer, or under it
    no_model,
    empty_question,
    timeout,
    load_timeout,
    failed,
    stopped,
    low_confidence,
    truncated,
    ask_busy,
    refusal,
    /// The first words of the refusal: the model stops when it writes them.
    refusal_start,
    // ---- summaries
    summary_empty,
    /// `{done}`, `{total}`.
    summary_progress,
    /// `{limit}`.
    summary_shortened,
    summary_no_transcripts,
    summary_pick,
    // ---- labels
    /// `{model}`.
    label_answer,
    /// `{model}`.
    label_summary,
    /// `{model}`, `{version}`.
    export_footer,
    first_run_notice,
    /// `{title}`.
    starter_main_points,
    long_instructions,
    // ---- checks under an answer
    /// `{n}`.
    check_missing_source,
    /// `{number}`.
    check_number,
    /// `{said}`, `{quoted}`.
    check_number_wording,
    /// `{quoted}`.
    check_sentence,
    check_unsupported,
    check_language,
    // ---- import and library operations
    /// `{day}`, `{month}`, `{year}`, `{time}`: the title of an import without one.
    untitled,
    choose_transcripts,
    transcripts_filter,
    // ---- settings
    language_unknown,
    theme_unknown,
    model_unknown,
    proxy_mode_unknown,
    speed_limit_low,
    proxy_missing,
    proxy_scheme,
    proxy_credentials,
    proxy_host,
    proxy_port,
    proxy_extra,
    // ---- folders and components
    choose_model_file,
    model_file_filter,
    choose_models_folder,
    folder_not_local,
    folder_inside_models,
    location_not_absolute,
    location_onedrive,
    location_cloud,
    location_network,
    // ---- backup
    choose_backup_folder,
    choose_backup_file,
    backup_filter,
    choose_schedule_folder,
    // ---- repair and diagnostics
    /// `{names}`.
    repair_damaged,
    engine_blocked,
    engine_missing,
    engine_needs_runtime,
    engine_not_started,
    engine_no_answer,
    library_busy,
    no_backup,
    choose_data_folder,
    /// `{file}`.
    report_saved,
    // ---- start-up
    safe_mode,
    webview_title,
    /// `{version}`.
    webview_body,
    /// `{date}`.
    settings_restored,
    settings_fresh,
    search_rebuilding,
    // ---- tray
    tray_open,
    tray_quit,
    tray_serving,
    tray_background,
    /// `{client}`.
    tray_approval,
    // ---- knowledge pack
    choose_pack_folder,
    all_transcripts,
    /// `{library}`, `{index}`, `{count}`, `{date}`. Markdown, read by an assistant.
    pack_header,
    /// `{n}`: in a file name.
    pack_part,
    /// `{title}`, `{n}`, `{count}`.
    pack_title_part,
    pack_source,
}

pub fn texts(lang: Lang) -> &'static Texts {
    match lang {
        Lang::En => &en::TEXTS,
        Lang::El => &el::TEXTS,
        Lang::Es => &es::TEXTS,
        Lang::De => &de::TEXTS,
        Lang::Fr => &fr::TEXTS,
        Lang::Pt => &pt::TEXTS,
    }
}

/// Fills `{name}` placeholders in one pass, so a value that itself contains braces (a transcript
/// title) is never filled again.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        let known = tail.find('}').and_then(|close| {
            let value = values.iter().find(|(key, _)| *key == &tail[1..close])?;
            Some((close, value.1))
        });
        match known {
            Some((close, value)) => {
                out.push_str(value);
                rest = &tail[close + 1..];
            }
            None => {
                out.push('{');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The sentence for a kind; an unknown kind gives the one for `other`.
pub fn kind_text(table: KindTexts, kind: &str) -> &'static str {
    table
        .iter()
        .find(|(k, _)| *k == kind)
        .or_else(|| table.iter().find(|(k, _)| *k == "other"))
        .map_or("", |(_, text)| text)
}

#[cfg(test)]
mod tests;
