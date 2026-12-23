//! Repository integration tests for read-only Git handlers.

use crux_script::HandlerRegistry;
use crux_stdlib::git;
use serde_json::json;

fn registry() -> HandlerRegistry {
    let mut r = HandlerRegistry::new();
    git::register(&mut r);
    r
}

#[tokio::test]
async fn staged_files_returns_array() {
    let reg = registry();
    let result = reg
        .execute("git::staged_files", json!({}))
        .await
        .outcome
        .unwrap();
    assert!(result["files"].is_array());
}

#[tokio::test]
async fn status_returns_clean_field() {
    let reg = registry();
    let result = reg.execute("git::status", json!({})).await.outcome.unwrap();
    assert!(result["clean"].is_boolean());
    assert!(result["porcelain"].is_string());
}

#[tokio::test]
async fn log_returns_commits() {
    let reg = registry();
    let result = reg
        .execute("git::log", json!({"args": {"n": 3}}))
        .await
        .outcome
        .unwrap();
    let commits = result["commits"].as_array().unwrap();
    assert!(!commits.is_empty());
    let first = &commits[0];
    assert!(first["hash"].is_string());
    assert!(first["subject"].is_string());
}

#[tokio::test]
async fn diff_returns_string() {
    let reg = registry();
    let result = reg.execute("git::diff", json!({})).await.outcome.unwrap();
    assert!(result["diff"].is_string());
}
