//! Triage pipeline handlers.
//!
//! Handlers are split by domain:
//! - [`todo`] — todo parsing, urgency scoring, deduplication, grouping, gate merging
//! - [`env`] — environment probe parsing, severity classification, remediation, overhead
//! - [`worktree`] — orphaned worktree detection and branch cleanup planning
//! - [`sync`] — todo-to-issue matching, untracked identification, plan-to-commit sync
//! - [`classify`] — commit categorization, true/false positive classification, allowlist generation

use crux_script::HandlerRegistry;

mod classify;
mod env;
mod sync;
mod todo;
mod util;
mod worktree;

/// Register all triage handlers with the given registry.
pub fn register(registry: &mut HandlerRegistry) {
    todo::register(registry);
    env::register(registry);
    worktree::register(registry);
    sync::register(registry);
    classify::register(registry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_triage_handler_declares_a_complete_contract() {
        let mut registry = HandlerRegistry::new();
        register(&mut registry);

        let incomplete: Vec<_> = registry
            .handler_metadata()
            .into_iter()
            .filter(|metadata| !metadata.has_complete_contract())
            .map(|metadata| metadata.name.clone())
            .collect();

        assert!(
            incomplete.is_empty(),
            "handlers missing a typed contract: {incomplete:?}"
        );
    }
}
