//! Filesystem read, write, glob, and existence handlers.

/// File-system handlers: read, write, glob, exists.
use crux_runtime::prelude::CruxErr;
use crux_script::{
    ArgSchema, ArgType, Capability, ConfidenceCapability, HandlerMetadata, HandlerRegistry,
    ObjectSchema, RiskLevel, SideEffect, ValueSchema,
};
use serde_json::{Value, json};

use crate::error::require_str;

/// Registers filesystem handlers with their argument and capability metadata.
pub fn register(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new("fs::read")
            .describe("Read the contents of a file from the filesystem.")
            .args(ArgSchema::new().required("path", ArgType::String))
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required("content", ValueSchema::String)
                    .required("path", ValueSchema::String),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Medium)
            .side_effects(vec![SideEffect::ReadFs])
            .capabilities(vec![Capability::ReadFs])
            .deterministic(false),
        |input: Value| async move {
            let path = require_str(&input, "path")?.to_string();
            let content = tokio::fs::read_to_string(&path).await.map_err(|e| {
                CruxErr::step_failed("fs::read", format!("cannot read {path}: {e}"))
            })?;
            Ok(json!({ "content": content, "path": path }))
        },
    );

    registry.handler_value_with_metadata(
        HandlerMetadata::new("fs::write")
            .describe("Write content to a file on the filesystem.")
            .args(
                ArgSchema::new()
                    .required("path", ArgType::String)
                    .optional("content", ArgType::Any),
            )
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required("written", ValueSchema::Boolean)
                    .required("path", ValueSchema::String),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Medium)
            .side_effects(vec![SideEffect::WriteFs])
            .capabilities(vec![Capability::WriteFs])
            .deterministic(false),
        |input: Value| async move {
            let path = require_str(&input, "path")?.to_string();
            let content_val = input
                .get("args")
                .and_then(|a| a.get("content"))
                .ok_or_else(|| CruxErr::step_failed("fs::write", "missing arg: content"))?;
            let content = match content_val {
                Value::String(s) => s.clone(),
                other => serde_json::to_string_pretty(other)
                    .map_err(|e| CruxErr::step_failed("fs::write", format!("serialize: {e}")))?,
            };
            tokio::fs::write(&path, &content).await.map_err(|e| {
                CruxErr::step_failed("fs::write", format!("cannot write {path}: {e}"))
            })?;
            Ok(json!({ "written": true, "path": path }))
        },
    );

    registry.handler_value_with_metadata(
        HandlerMetadata::new("fs::glob")
            .describe("Expand a glob pattern and return matching filesystem paths.")
            .args(ArgSchema::new().required("pattern", ArgType::String))
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required("paths", ValueSchema::array(ValueSchema::String)),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Medium)
            .side_effects(vec![SideEffect::ReadFs])
            .capabilities(vec![Capability::ReadFs])
            .deterministic(false),
        |input: Value| async move {
            let pattern = require_str(&input, "pattern")?.to_string();
            let paths: Vec<Value> = glob::glob(&pattern)
                .map_err(|e| CruxErr::step_failed("fs::glob", format!("invalid pattern: {e}")))?
                .filter_map(|entry| entry.ok())
                .map(|p| Value::String(p.display().to_string()))
                .collect();
            Ok(json!({ "paths": paths }))
        },
    );

    registry.handler_value_with_metadata(
        HandlerMetadata::new("fs::exists")
            .describe("Check whether a path exists on the filesystem.")
            .args(ArgSchema::new().required("path", ArgType::String))
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required("exists", ValueSchema::Boolean)
                    .required("path", ValueSchema::String),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Medium)
            .side_effects(vec![SideEffect::ReadFs])
            .capabilities(vec![Capability::ReadFs])
            .deterministic(false),
        |input: Value| async move {
            let path = require_str(&input, "path")?.to_string();
            let exists = tokio::fs::metadata(&path).await.is_ok();
            Ok(json!({ "exists": exists, "path": path }))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fs_handler_declares_a_complete_contract() {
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
