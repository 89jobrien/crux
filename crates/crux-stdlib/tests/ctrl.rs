//! Integration tests for control handler pass-through and assertion behavior.

use crux_script::HandlerRegistry;
use crux_stdlib::ctrl;
use serde_json::json;

fn registry() -> HandlerRegistry {
    let mut r = HandlerRegistry::new();
    ctrl::register(&mut r);
    r
}

#[tokio::test]
async fn noop_passes_input_through() {
    let reg = registry();
    let input = json!({"data": 42});
    let result = reg
        .execute("ctrl::noop", input.clone())
        .await
        .outcome
        .unwrap();
    assert_eq!(result.value, input);
}

#[tokio::test]
async fn log_passes_input_through() {
    let reg = registry();
    let input = json!({"msg": "hello"});
    let result = reg
        .execute("ctrl::log", input.clone())
        .await
        .outcome
        .unwrap();
    assert_eq!(result.value, input);
}

#[tokio::test]
async fn assert_passes_when_condition_true() {
    let reg = registry();
    let input = json!({"args": {"condition": true, "message": "ok"}, "value": 1});
    let result = reg.execute("ctrl::assert", input).await.outcome;
    assert!(result.is_ok());
}

#[tokio::test]
async fn assert_fails_when_condition_false() {
    let reg = registry();
    let input = json!({"args": {"condition": false, "message": "expected failure"}});
    let result = reg.execute("ctrl::assert", input).await.outcome;
    assert!(result.is_err());
}
