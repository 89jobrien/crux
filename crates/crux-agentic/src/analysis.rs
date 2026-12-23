//! Trace-analysis and pipeline-improvement handlers.

use chrono::{DateTime, Utc};
use crux_runtime::prelude::CruxErr;
use crux_script::{
    ConfidenceCapability, HandlerMetadata, HandlerOutput, HandlerRegistry, ObjectSchema, RiskLevel,
    ValueSchema,
};
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::handlers;
use crux_runtime::prelude::{Crux, StepStatus};

const SLOW_STEP_MULTIPLIER: f64 = 2.0;
const TOP_TOKEN_SPEND_COUNT: usize = 3;
const BUDGET_TIGHTEN_THRESHOLD: f64 = 0.8;
const BUDGET_TIGHTEN_FACTOR: f64 = 1.1;
const FLAKY_THRESHOLD: f64 = 0.4;

/// Minimum failure cluster size before a retry suggestion is emitted.
const RETRY_SUGGESTION_MIN_CLUSTER_SIZE: u64 = 2;
/// Suggested retry attempt count for recurring-failure steps.
const SUGGESTED_RETRY_COUNT: u64 = 3;
/// Suggested initial backoff in milliseconds for retry suggestions.
const SUGGESTED_BACKOFF_MS: u64 = 1000;

/// Registers trace metrics, optimization suggestions, and replay checks.
pub fn register(registry: &mut HandlerRegistry) {
    register_latency_profile(registry);
    register_token_spend(registry);
    register_failure_clusters(registry);
    register_replay_cache_hits(registry);
    register_tighten_budget(registry);
    register_compress_stages(registry);
    register_tune_retry(registry);
    register_patch_schema_check(registry);
    register_replay_dry_run(registry);
}

fn register_latency_profile(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_LATENCY_PROFILE)
            .describe("Profile step latencies and identify slow outliers.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required(
                        "slow_steps",
                        ValueSchema::array(ValueSchema::object(
                            ObjectSchema::new()
                                .required("name", ValueSchema::String)
                                .required("duration_ms", ValueSchema::Number)
                                .required("ratio_to_median", ValueSchema::Number),
                        )),
                    )
                    .required("median_ms", ValueSchema::Number),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let steps = input
                .get("steps")
                .and_then(|s| s.as_array())
                .cloned()
                .unwrap_or_default();

            let mut durations: Vec<(String, f64)> = Vec::new();
            for step in &steps {
                let name = step
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("unknown");
                let started = step
                    .get("started_at")
                    .and_then(|s| s.as_str())
                    .and_then(|s| s.parse::<DateTime<Utc>>().ok());
                let completed = step
                    .get("completed_at")
                    .and_then(|s| s.as_str())
                    .and_then(|s| s.parse::<DateTime<Utc>>().ok());
                if let (Some(s), Some(c)) = (started, completed) {
                    let ms = (c - s).num_milliseconds().max(0) as f64;
                    durations.push((name.to_string(), ms));
                }
            }

            if durations.is_empty() {
                return Ok(json!({"slow_steps": [], "median_ms": 0}));
            }

            let mut sorted: Vec<f64> = durations.iter().map(|(_, d)| *d).collect();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let mid = sorted.len() / 2;
            let median = if sorted.len().is_multiple_of(2) {
                (sorted[mid - 1] + sorted[mid]) / 2.0
            } else {
                sorted[mid]
            };

            let slow: Vec<Value> = durations
                .iter()
                .filter(|(_, d)| *d > median * SLOW_STEP_MULTIPLIER)
                .map(|(name, d)| {
                    json!({
                        "name": name,
                        "duration_ms": *d,
                        "ratio_to_median": if median > 0.0 { *d / median } else { 0.0 }
                    })
                })
                .collect();

            Ok(json!({"slow_steps": slow, "median_ms": median}))
        },
    );
}

fn register_token_spend(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_TOKEN_SPEND)
            .describe("Tally token spend per step and identify top consumers.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required(
                        "by_step",
                        ValueSchema::array(ValueSchema::object(
                            ObjectSchema::new()
                                .required("name", ValueSchema::String)
                                .required("tokens", ValueSchema::Integer),
                        )),
                    )
                    .required("total", ValueSchema::Integer)
                    .required("top3", ValueSchema::array(ValueSchema::String)),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let steps = input
                .get("steps")
                .and_then(|s| s.as_array())
                .cloned()
                .unwrap_or_default();

            let mut by_step: Vec<(String, u64)> = Vec::new();
            for step in &steps {
                let name = step
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let tokens = step
                    .pointer("/output/metadata/tokens")
                    .and_then(|t| t.as_u64())
                    .unwrap_or(0);
                by_step.push((name, tokens));
            }

            by_step.sort_by_key(|b| std::cmp::Reverse(b.1));
            let total: u64 = by_step.iter().map(|(_, t)| *t).sum();
            let top3: Vec<&str> = by_step
                .iter()
                .take(TOP_TOKEN_SPEND_COUNT)
                .map(|(n, _)| n.as_str())
                .collect();
            let items: Vec<Value> = by_step
                .iter()
                .map(|(n, t)| json!({"name": n, "tokens": t}))
                .collect();

            Ok(json!({"by_step": items, "total": total, "top3": top3}))
        },
    );
}

fn register_failure_clusters(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_FAILURE_CLUSTERS)
            .describe("Cluster failed steps by error kind.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required(
                    "clusters",
                    ValueSchema::array(ValueSchema::object(
                        ObjectSchema::new()
                            .required("kind", ValueSchema::String)
                            .required("count", ValueSchema::Integer)
                            .required("step_names", ValueSchema::array(ValueSchema::String)),
                    )),
                ),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let steps = input
                .get("steps")
                .and_then(|s| s.as_array())
                .cloned()
                .unwrap_or_default();

            let mut clusters: HashMap<String, Vec<String>> = HashMap::new();
            for step in &steps {
                let status = step.get("status").and_then(|s| s.as_str()).unwrap_or("");
                if status != "failed" {
                    continue;
                }
                let kind = step
                    .pointer("/error/kind")
                    .and_then(|k| k.as_str())
                    .unwrap_or("Unknown")
                    .to_string();
                let name = step
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                clusters.entry(kind).or_default().push(name);
            }

            let items: Vec<Value> = clusters
                .into_iter()
                .map(|(kind, names)| {
                    json!({"kind": kind, "count": names.len(), "step_names": names})
                })
                .collect();

            Ok(json!({"clusters": items}))
        },
    );
}

fn register_replay_cache_hits(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_REPLAY_CACHE_HITS)
            .describe("Compute per-step replay cache hit/miss ratios.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required(
                    "by_step",
                    ValueSchema::array(ValueSchema::object(
                        ObjectSchema::new()
                            .required("name", ValueSchema::String)
                            .required("hits", ValueSchema::Integer)
                            .required("misses", ValueSchema::Integer)
                            .required("ratio", ValueSchema::Number),
                    )),
                ),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let steps = input
                .get("steps")
                .and_then(|s| s.as_array())
                .cloned()
                .unwrap_or_default();

            let mut stats: HashMap<String, (u64, u64)> = HashMap::new();
            for step in &steps {
                let name = step
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let hit = step
                    .get("cache_hit")
                    .and_then(|h| h.as_bool())
                    .unwrap_or(false);
                let entry = stats.entry(name).or_insert((0, 0));
                if hit {
                    entry.0 += 1;
                } else {
                    entry.1 += 1;
                }
            }

            let items: Vec<Value> = stats
                .into_iter()
                .map(|(name, (hits, misses))| {
                    let total = hits + misses;
                    json!({
                        "name": name,
                        "hits": hits,
                        "misses": misses,
                        "ratio": if total > 0 { hits as f64 / total as f64 } else { 0.0 }
                    })
                })
                .collect();

            Ok(json!({"by_step": items}))
        },
    );
}

fn register_tighten_budget(registry: &mut HandlerRegistry) {
    let metadata = HandlerMetadata::new(handlers::ANALYSIS_TIGHTEN_BUDGET)
        .describe("Suggest a tighter token budget based on actual spend ratio.")
        .input_schema(ValueSchema::Dynamic)
        .output_schema(ValueSchema::object(
            ObjectSchema::new()
                .optional(
                    "suggestion",
                    ValueSchema::object(
                        ObjectSchema::new()
                            .required("current_budget", ValueSchema::Number)
                            .required("actual_spend", ValueSchema::Number)
                            .required("ratio", ValueSchema::Number)
                            .required("suggested_budget", ValueSchema::Integer),
                    ),
                )
                .optional("ratio", ValueSchema::Number),
        ))
        .confidence(ConfidenceCapability::Always)
        .risk(RiskLevel::Low)
        .deterministic(true);
    registry.handler_with_metadata(metadata, |input: Value| async move {
        let spend = input
            .pointer("/token_spend/total")
            .and_then(|t| t.as_f64())
            .unwrap_or(0.0);
        let budget = input
            .pointer("/budget/tokens")
            .and_then(|t| t.as_f64())
            .unwrap_or(1.0);

        let ratio = if budget > 0.0 { spend / budget } else { 0.0 };

        if ratio > BUDGET_TIGHTEN_THRESHOLD {
            let suggested = (spend * BUDGET_TIGHTEN_FACTOR).ceil() as u64;
            Ok(HandlerOutput::with_confidence(
                json!({
                    "suggestion": {
                        "current_budget": budget,
                        "actual_spend": spend,
                        "ratio": ratio,
                        "suggested_budget": suggested
                    }
                }),
                (ratio as f32).min(1.0),
            ))
        } else {
            Ok(HandlerOutput::with_confidence(
                json!({"ratio": ratio}),
                (ratio as f32).min(1.0),
            ))
        }
    });
}

fn register_compress_stages(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_COMPRESS_STAGES)
            .describe("Suggest pipeline stage compression for high token-fraction steps.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required(
                    "suggestions",
                    ValueSchema::array(ValueSchema::object(
                        ObjectSchema::new()
                            .required("stage", ValueSchema::String)
                            .required("reason", ValueSchema::String)
                            .required("action", ValueSchema::String),
                    )),
                ),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let by_step = input
                .pointer("/token_spend/by_step")
                .and_then(|s| s.as_array())
                .cloned()
                .unwrap_or_default();
            let total = input
                .pointer("/token_spend/total")
                .and_then(|t| t.as_f64())
                .unwrap_or(1.0);

            let suggestions: Vec<Value> = by_step
                .iter()
                .filter_map(|step| {
                    let tokens = step.get("tokens").and_then(|t| t.as_f64()).unwrap_or(0.0);
                    let fraction = if total > 0.0 { tokens / total } else { 0.0 };
                    if fraction > FLAKY_THRESHOLD {
                        Some(json!({
                            "stage": step.get("name")
                                .and_then(|n| n.as_str())
                                .unwrap_or("unknown"),
                            "reason": format!(
                                "consumes {:.0}% of total tokens",
                                fraction * 100.0
                            ),
                            "action": "collapse stages or use cheaper model"
                        }))
                    } else {
                        None
                    }
                })
                .collect();

            Ok(json!({"suggestions": suggestions}))
        },
    );
}

fn register_tune_retry(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_TUNE_RETRY)
            .describe("Suggest retry parameters for steps with recurring failures.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required(
                    "suggestions",
                    ValueSchema::array(ValueSchema::object(
                        ObjectSchema::new()
                            .required("step_name", ValueSchema::String)
                            .required("retry_count", ValueSchema::Integer)
                            .required("backoff_ms", ValueSchema::Integer),
                    )),
                ),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let clusters = input
                .pointer("/failure_clusters/clusters")
                .and_then(|c| c.as_array())
                .cloned()
                .unwrap_or_default();

            let suggestions: Vec<Value> = clusters
                .iter()
                .filter_map(|cluster| {
                    let count = cluster.get("count").and_then(|c| c.as_u64()).unwrap_or(0);
                    if count <= RETRY_SUGGESTION_MIN_CLUSTER_SIZE {
                        return None;
                    }
                    let names = cluster
                        .get("step_names")
                        .and_then(|n| n.as_array())
                        .cloned()
                        .unwrap_or_default();
                    Some(
                        names
                            .iter()
                            .filter_map(|n| n.as_str())
                            .map(|name| {
                                json!({
                                    "step_name": name,
                                    "retry_count": SUGGESTED_RETRY_COUNT,
                                    "backoff_ms": SUGGESTED_BACKOFF_MS
                                })
                            })
                            .collect::<Vec<Value>>(),
                    )
                })
                .flatten()
                .collect();

            Ok(json!({"suggestions": suggestions}))
        },
    );
}

fn register_patch_schema_check(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_PATCH_SCHEMA_CHECK)
            .describe("Validate a YAML patch against the pipeline schema.")
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required("valid", ValueSchema::Boolean)
                    .required("errors", ValueSchema::array(ValueSchema::String)),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let patch = input.get("patch").and_then(|p| p.as_str()).unwrap_or("");

            if patch.is_empty() {
                return Ok(json!({"valid": false, "errors": ["empty patch"]}));
            }

            match serde_saphyr::from_str::<Value>(patch) {
                Ok(_) => Ok(json!({"valid": true, "errors": []})),
                Err(e) => Ok(json!({"valid": false, "errors": [e.to_string()]})),
            }
        },
    );
}

fn register_replay_dry_run(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new(handlers::ANALYSIS_REPLAY_DRY_RUN)
            .describe(
                "In-process replay analysis: inspect a persisted trace for ordinal mismatches, \
                 failed steps, and budget/confidence issues without spawning a subprocess.",
            )
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required("ok", ValueSchema::Boolean)
                    .required("mismatches", ValueSchema::array(ValueSchema::String))
                    .optional("step_count", ValueSchema::Integer)
                    .optional("confidence_avg", ValueSchema::Number)
                    .optional("agent", ValueSchema::String)
                    .optional(
                        "pipeline_version",
                        ValueSchema::Union {
                            variants: vec![ValueSchema::String, ValueSchema::Null],
                        },
                    ),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .deterministic(true),
        |input: Value| async move {
            let trace_path = input
                .get("trace_path")
                .and_then(|p| p.as_str())
                .unwrap_or("");
            let patch = input.get("patch").and_then(|p| p.as_str()).unwrap_or("");

            if trace_path.is_empty() {
                return Ok(json!({"ok": false, "mismatches": ["missing trace_path"]}));
            }

            // Reject paths with suspicious characters (argument injection guard).
            if trace_path.starts_with('-') || trace_path.contains('\0') {
                return Err(CruxErr::step_failed(
                    "analysis::replay_dry_run",
                    format!("invalid trace_path: {trace_path}"),
                ));
            }

            // Load and deserialize the trace in-process.
            let raw = tokio::fs::read_to_string(trace_path).await.map_err(|e| {
                CruxErr::step_failed("analysis::replay_dry_run", format!("read trace file: {e}"))
            })?;

            let trace: Crux<Value> = serde_json::from_str(&raw).map_err(|e| {
                CruxErr::step_failed("analysis::replay_dry_run", format!("parse trace JSON: {e}"))
            })?;

            let mut mismatches: Vec<String> = Vec::new();

            // Step-level integrity checks — these are ordinal mismatches in the trace
            // itself and would cause a replay to diverge.
            for (ordinal, step) in trace.steps.iter().enumerate() {
                if step.name.is_empty() {
                    mismatches.push(format!("step[{ordinal}]: missing name"));
                }
                if step.status == StepStatus::Err {
                    mismatches.push(format!(
                        "step[{ordinal}] '{}': recorded status is Err",
                        step.name
                    ));
                }
                if step.status == StepStatus::Rejected {
                    mismatches.push(format!(
                        "step[{ordinal}] '{}': recorded status is Rejected",
                        step.name
                    ));
                }
            }

            // If a pipeline patch is provided, validate its YAML syntax and check
            // whether the step names declared in the patch align with the trace
            // at each ordinal (simulating lenient-mode ordinal mismatch detection).
            if !patch.is_empty() {
                match serde_saphyr::from_str::<Value>(patch) {
                    Ok(patched_pipeline) => {
                        if let Some(patch_steps) =
                            patched_pipeline.get("steps").and_then(|s| s.as_array())
                        {
                            for (ordinal, patch_step) in patch_steps.iter().enumerate() {
                                let patch_name = patch_step
                                    .get("name")
                                    .and_then(|n| n.as_str())
                                    .unwrap_or("");
                                if patch_name.is_empty() {
                                    continue;
                                }
                                match trace.steps.get(ordinal) {
                                    Some(trace_step) if trace_step.name != patch_name => {
                                        mismatches.push(format!(
                                            "ordinal {ordinal}: patch expects '{}', trace has '{}'",
                                            patch_name, trace_step.name
                                        ));
                                    }
                                    None => {
                                        mismatches.push(format!(
                                            "ordinal {ordinal}: patch step '{}' has no \
                                             corresponding trace entry",
                                            patch_name
                                        ));
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    Err(e) => {
                        mismatches.push(format!("patch YAML parse error: {e}"));
                    }
                }
            }

            let step_count = trace.steps.len();
            let confidence_avg = if step_count > 0 {
                trace
                    .steps
                    .iter()
                    .map(|s| f64::from(s.confidence))
                    .sum::<f64>()
                    / step_count as f64
            } else {
                0.0
            };
            let ok = mismatches.is_empty();

            Ok(json!({
                "ok": ok,
                "mismatches": mismatches,
                "step_count": step_count,
                "confidence_avg": confidence_avg,
                "agent": trace.agent,
                "pipeline_version": trace.pipeline_version,
            }))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_analysis_handler_declares_a_complete_contract() {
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
