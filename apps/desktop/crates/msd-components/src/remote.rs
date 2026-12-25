//! What the signed remote manifest (plan 7.5) asks of the components, once the app has verified
//! it: extra download addresses for components this build already pins, and components this
//! build must not use. The app sets it ([`set_policy`]); the [`crate::Manager`] and the runtime
//! read it. It can never add a component or change a hash: mirrors only add addresses for the
//! same pinned file, and a block only stops a pinned component from being used.
//!
//! Empty (nothing blocked, no mirrors) until a manifest signed with the compiled-in key exists,
//! which is the case in every build while that key is the operator's pending step (D16).

use std::collections::BTreeMap;
use std::sync::RwLock;

/// The policy in force for this process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    /// Component ids that must not be downloaded or used.
    pub blocked: Vec<String>,
    /// Extra `https://` addresses per component id, tried after the compiled ones.
    pub mirrors: BTreeMap<String, Vec<String>>,
}

static POLICY: RwLock<Option<Policy>> = RwLock::new(None);

/// Replace the policy (the app calls it after each verified manifest; `Policy::default()` clears).
pub fn set_policy(policy: Policy) {
    if let Ok(mut slot) = POLICY.write() {
        *slot = (policy != Policy::default()).then_some(policy);
    }
}

/// The policy in force.
pub fn policy() -> Policy {
    POLICY
        .read()
        .ok()
        .and_then(|p| p.clone())
        .unwrap_or_default()
}

/// The signed manifest blocks this component.
pub fn is_blocked(id: &str) -> bool {
    POLICY.read().ok().is_some_and(|p| {
        p.as_ref()
            .is_some_and(|p| p.blocked.iter().any(|b| b == id))
    })
}

/// The component's addresses: the compiled ones first, then the manifest's mirrors (https only,
/// no repeats).
pub fn urls_for(id: &str, compiled: &[String]) -> Vec<String> {
    let mut out: Vec<String> = compiled.to_vec();
    let extra = POLICY
        .read()
        .ok()
        .and_then(|p| p.as_ref().and_then(|p| p.mirrors.get(id).cloned()))
        .unwrap_or_default();
    for url in extra {
        if url.starts_with("https://") && !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// Serialises the tests in this crate that set the process-wide policy.
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_are_added_after_the_compiled_urls_and_blocks_are_by_id() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let compiled = vec!["https://huggingface.co/a.gguf".to_string()];
        set_policy(Policy::default());
        assert_eq!(urls_for("embed", &compiled), compiled);
        assert!(!is_blocked("embed"));
        let mut mirrors = BTreeMap::new();
        mirrors.insert(
            "embed".to_string(),
            vec![
                "https://github.com/x/releases/download/a.gguf".to_string(),
                "http://plain.example/a.gguf".to_string(),
                compiled[0].clone(),
            ],
        );
        set_policy(Policy {
            blocked: vec!["answers".into()],
            mirrors,
        });
        assert_eq!(
            urls_for("embed", &compiled),
            vec![
                compiled[0].clone(),
                "https://github.com/x/releases/download/a.gguf".to_string()
            ]
        );
        assert_eq!(urls_for("runtime", &compiled), compiled);
        assert!(is_blocked("answers") && !is_blocked("embed"));
        set_policy(Policy::default());
        assert!(!is_blocked("answers"));
        assert_eq!(policy(), Policy::default());
    }
}
