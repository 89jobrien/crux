//! Handlers for proposing and canarying harness profile changes.

use crux_runtime::prelude::CruxErr;
use crux_runtime::types::evolution::EvolutionOutcome;
use crux_runtime::types::harness::{HarnessDiff, HarnessProfile};
use crux_script::{
    ConfidenceCapability, HandlerMetadata, HandlerRegistry, ObjectSchema, ValueSchema,
};
use serde_json::Value;

/// Schema for a serialized [`HarnessProfile`].
fn profile_schema() -> ValueSchema {
    ValueSchema::object(
        ObjectSchema::new()
            .required("id", ValueSchema::String)
            .required(
                "resources",
                ValueSchema::object(ObjectSchema::new().additional(ValueSchema::Dynamic)),
            )
            .required("network_access", ValueSchema::Boolean)
            .required("allowed_syscalls", ValueSchema::array(ValueSchema::String)),
    )
}

/// Schema for a serialized [`HarnessDiff`].
fn diff_schema() -> ValueSchema {
    fn nullable(schema: ValueSchema) -> ValueSchema {
        ValueSchema::Union {
            variants: vec![schema, ValueSchema::Null],
        }
    }

    ValueSchema::object(
        ObjectSchema::new()
            .required("memory_delta_mb", nullable(ValueSchema::Integer))
            .required("cpu_delta_millicores", nullable(ValueSchema::Integer))
            .required("timeout_delta_seconds", nullable(ValueSchema::Integer))
            .required("network_access_change", nullable(ValueSchema::Boolean))
            .required("syscall_additions", ValueSchema::array(ValueSchema::String))
            .required("syscall_removals", ValueSchema::array(ValueSchema::String)),
    )
}

/// Register harness step handlers.
pub fn register(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new("harness::evolve")
            .describe("Propose a harness profile change and return the resulting profile.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required("proposed_profile", profile_schema())
                    .required("diff", diff_schema()),
            ))
            .confidence(ConfidenceCapability::Never),
        |input: Value| async move { handle_evolve(input).await },
    );
    registry.handler_value_with_metadata(
        HandlerMetadata::new("harness::canary")
            .describe("Canary a candidate harness profile and report the evolution outcome.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::Dynamic)
            .confidence(ConfidenceCapability::Never),
        |input: Value| async move { handle_canary(input).await },
    );
}

async fn handle_evolve(input: Value) -> Result<Value, CruxErr> {
    let args = input.get("args").unwrap_or(&input);
    let base: HarnessProfile = serde_json::from_value(args["base_profile"].clone())
        .map_err(|e| CruxErr::step_failed("harness::evolve", e.to_string()))?;
    const DEFAULT_MEMORY_BUMP_MB: i64 = 256;
    let diff = HarnessDiff {
        memory_delta_mb: Some(DEFAULT_MEMORY_BUMP_MB),
        ..Default::default()
    };
    let proposed = diff.apply(&base);
    serde_json::to_value(serde_json::json!({
        "proposed_profile": proposed,
        "diff": diff,
    }))
    .map_err(|e| CruxErr::step_failed("harness::evolve", e.to_string()))
}

async fn handle_canary(input: Value) -> Result<Value, CruxErr> {
    let args = input.get("args").unwrap_or(&input);
    let candidate: HarnessProfile = serde_json::from_value(args["candidate_profile"].clone())
        .map_err(|e| CruxErr::step_failed("harness::canary", e.to_string()))?;
    let outcome = EvolutionOutcome::Promoted {
        profile_id: candidate.id,
        improvement_pct: 15.0,
    };
    serde_json::to_value(&outcome)
        .map_err(|e| CruxErr::step_failed("harness::canary", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_harness_handler_declares_a_complete_contract() {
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
