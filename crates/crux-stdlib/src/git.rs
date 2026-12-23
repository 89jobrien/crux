//! Read-only Git status, diff, log, and staged-file handlers.

use crux_runtime::prelude::CruxErr;
use crux_script::{
    ArgSchema, ArgType, Capability, ConfidenceCapability, HandlerMetadata, HandlerRegistry,
    ObjectSchema, RiskLevel, SideEffect, ValueSchema,
};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::error::opt_str;

const DEFAULT_LOG_COUNT: u64 = 10;

/// Registers Git inspection handlers backed by the `git` subprocess.
pub fn register(registry: &mut HandlerRegistry) {
    registry.handler_value_with_metadata(
        HandlerMetadata::new("git::staged_files")
            .describe("List files staged for commit in the git index.")
            .args(ArgSchema::new().optional("cwd", ArgType::String))
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required("files", ValueSchema::array(ValueSchema::String)),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .side_effects(vec![SideEffect::Shell])
            .capabilities(vec![Capability::Shell])
            .deterministic(false),
        |input: Value| async move {
            let cwd = opt_str(&input, "cwd").map(str::to_string);
            let out = git_cmd(&["diff", "--cached", "--name-only"], cwd.as_deref()).await?;
            let files: Vec<Value> = out
                .lines()
                .filter(|l| !l.is_empty())
                .map(|l| Value::String(l.to_string()))
                .collect();
            Ok(json!({ "files": files }))
        },
    );

    registry.handler_value_with_metadata(
        HandlerMetadata::new("git::diff")
            .describe("Show the git diff, optionally against a specific revision.")
            .args(
                ArgSchema::new()
                    .optional("cwd", ArgType::String)
                    .optional("revision", ArgType::String),
            )
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required("diff", ValueSchema::String),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .side_effects(vec![SideEffect::Shell])
            .capabilities(vec![Capability::Shell])
            .deterministic(false),
        |input: Value| async move {
            let cwd = opt_str(&input, "cwd").map(str::to_string);
            let git_ref = input
                .get("args")
                .and_then(|a| a.get("revision"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let args: Vec<&str> = match git_ref.as_deref() {
                Some(r) => vec!["diff", r],
                None => vec!["diff"],
            };
            let out = git_cmd(&args, cwd.as_deref()).await?;
            Ok(json!({ "diff": out }))
        },
    );

    registry.handler_value_with_metadata(
        HandlerMetadata::new("git::log")
            .describe("Return recent git commits as an array of {hash, subject} objects.")
            .args(
                ArgSchema::new()
                    .optional("cwd", ArgType::String)
                    .optional("n", ArgType::Integer),
            )
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new().required(
                    "commits",
                    ValueSchema::array(ValueSchema::object(
                        ObjectSchema::new()
                            .required("hash", ValueSchema::String)
                            .required("subject", ValueSchema::String),
                    )),
                ),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .side_effects(vec![SideEffect::Shell])
            .capabilities(vec![Capability::Shell])
            .deterministic(false),
        |input: Value| async move {
            let cwd = opt_str(&input, "cwd").map(str::to_string);
            let n = input
                .get("args")
                .and_then(|a| a.get("n"))
                .and_then(|v| v.as_u64())
                .unwrap_or(DEFAULT_LOG_COUNT);
            let n_str = format!("-{n}");
            let out = git_cmd(&["log", &n_str, "--format=%H\t%s"], cwd.as_deref()).await?;
            let commits: Vec<Value> = out
                .lines()
                .filter(|l| !l.is_empty())
                .map(|l| {
                    let mut parts = l.splitn(2, '\t');
                    let hash = parts.next().unwrap_or("").to_string();
                    let subject = parts.next().unwrap_or("").to_string();
                    json!({ "hash": hash, "subject": subject })
                })
                .collect();
            Ok(json!({ "commits": commits }))
        },
    );

    registry.handler_value_with_metadata(
        HandlerMetadata::new("git::status")
            .describe("Return the porcelain git status and a boolean clean flag.")
            .args(ArgSchema::new().optional("cwd", ArgType::String))
            .input_schema(ValueSchema::Dynamic)
            .output_schema(ValueSchema::object(
                ObjectSchema::new()
                    .required("porcelain", ValueSchema::String)
                    .required("clean", ValueSchema::Boolean),
            ))
            .confidence(ConfidenceCapability::Never)
            .risk(RiskLevel::Low)
            .side_effects(vec![SideEffect::Shell])
            .capabilities(vec![Capability::Shell])
            .deterministic(false),
        |input: Value| async move {
            let cwd = opt_str(&input, "cwd").map(str::to_string);
            let out = git_cmd(&["status", "--porcelain"], cwd.as_deref()).await?;
            let clean = out.trim().is_empty();
            Ok(json!({ "porcelain": out, "clean": clean }))
        },
    );
}

async fn git_cmd(args: &[&str], cwd: Option<&str>) -> Result<String, CruxErr> {
    let mut cmd = Command::new("git");
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd
        .output()
        .await
        .map_err(|e| CruxErr::step_failed("git", format!("spawn failed: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(CruxErr::step_failed(
            "git",
            format!("exit {}: {stderr}", out.status),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_git_handler_declares_a_complete_contract() {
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
