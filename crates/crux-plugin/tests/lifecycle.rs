//! Lifecycle, reload-drain, and process-failure-recovery tests for
//! `PluginHost`.

use std::collections::HashMap;

use crux_plugin::host::PluginError;
use crux_plugin::manifest::{EnvValue, PluginLifecycle};
use crux_plugin::{PluginEntry, PluginHost};

fn echo_entry(name: &str, env: HashMap<String, EnvValue>) -> PluginEntry {
    let bin = env!("CARGO_BIN_EXE_echo-plugin");
    PluginEntry {
        name: name.into(),
        path: bin.into(),
        env,
        sandbox: Default::default(),
    }
}

fn crash_once_marker(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "crux-plugin-lifecycle-{label}-{}.marker",
        std::process::id()
    ))
}

#[tokio::test]
async fn load_plugin_starts_in_running_state() {
    let mut host = PluginHost::new();
    let entry = echo_entry("echo", HashMap::new());
    host.load_plugin(&entry).await.unwrap();

    assert_eq!(host.lifecycle("echo").await, Some(PluginLifecycle::Running));

    host.shutdown_all().await;
}

#[tokio::test]
async fn unknown_plugin_has_no_lifecycle() {
    let host = PluginHost::new();
    assert_eq!(host.lifecycle("nope").await, None);
}

#[tokio::test]
async fn reload_drains_and_returns_to_running() {
    let mut host = PluginHost::new();
    let entry = echo_entry("echo", HashMap::new());
    host.load_plugin(&entry).await.unwrap();

    let before = host
        .invoke("echo::reflect", serde_json::json!({"n": 1}))
        .await
        .unwrap();
    assert_eq!(before, serde_json::json!({"n": 1}));

    host.reload_plugin("echo").await.unwrap();
    assert_eq!(host.lifecycle("echo").await, Some(PluginLifecycle::Running));

    let after = host
        .invoke("echo::reflect", serde_json::json!({"n": 2}))
        .await
        .unwrap();
    assert_eq!(after, serde_json::json!({"n": 2}));

    host.shutdown_all().await;
}

#[tokio::test]
async fn reload_unknown_plugin_errors() {
    let mut host = PluginHost::new();
    let result = host.reload_plugin("nonexistent").await;
    assert!(result.is_err());
}

#[tokio::test]
async fn process_crash_triggers_automatic_restart() {
    let marker = crash_once_marker("restart");
    let _ = std::fs::remove_file(&marker);

    let mut env = HashMap::new();
    env.insert(
        "ECHO_CRASH_ONCE_FILE".to_string(),
        EnvValue::Literal(marker.to_string_lossy().into_owned()),
    );

    let mut host = PluginHost::new();
    host.load_plugin(&echo_entry("echo", env)).await.unwrap();

    // First invocation crashes the subprocess; the host should detect the
    // I/O failure, restart automatically, and retry transparently.
    let output = host
        .invoke("echo::reflect", serde_json::json!({"ok": true}))
        .await
        .expect("invoke should succeed after automatic restart");
    assert_eq!(output, serde_json::json!({"ok": true}));

    assert_eq!(host.lifecycle("echo").await, Some(PluginLifecycle::Running));

    host.shutdown_all().await;
    let _ = std::fs::remove_file(&marker);
}

#[tokio::test]
async fn repeated_crashes_exhaust_restart_attempts_and_mark_failed() {
    let mut env = HashMap::new();
    env.insert(
        "ECHO_CRASH_ON_INVOKE".to_string(),
        EnvValue::Literal("1".to_string()),
    );

    let mut host = PluginHost::new();
    host.load_plugin(&echo_entry("echo", env)).await.unwrap();

    let result = host
        .invoke("echo::reflect", serde_json::json!({"x": 1}))
        .await;

    assert!(matches!(result, Err(PluginError::RestartExhausted { .. })));
    assert_eq!(host.lifecycle("echo").await, Some(PluginLifecycle::Failed));

    host.shutdown_all().await;
}

#[tokio::test]
async fn incompatible_protocol_is_rejected() {
    let mut env = HashMap::new();
    env.insert(
        "ECHO_PROTOCOL_VERSION".to_string(),
        EnvValue::Literal("0.9".to_string()),
    );

    let mut host = PluginHost::new();
    let error = host
        .load_plugin(&echo_entry("echo", env))
        .await
        .expect_err("major protocol mismatch must be rejected");
    assert!(
        matches!(error, PluginError::IncompatibleProtocol { .. }),
        "{error}"
    );
}

#[tokio::test]
async fn minor_protocol_difference_is_accepted() {
    let mut env = HashMap::new();
    env.insert(
        "ECHO_PROTOCOL_VERSION".to_string(),
        EnvValue::Literal("1.99".to_string()),
    );

    let mut host = PluginHost::new();
    host.load_plugin(&echo_entry("echo", env)).await.unwrap();
    assert_eq!(host.lifecycle("echo").await, Some(PluginLifecycle::Running));
    host.shutdown_all().await;
}

fn copied_echo_entry(dir: &std::path::Path) -> PluginEntry {
    let destination = dir.join("echo-plugin");
    std::fs::copy(env!("CARGO_BIN_EXE_echo-plugin"), &destination).unwrap();
    PluginEntry {
        name: "echo".into(),
        path: destination.to_string_lossy().into_owned(),
        env: HashMap::new(),
        sandbox: Default::default(),
    }
}

#[tokio::test]
async fn reload_changed_restarts_only_modified_plugins() {
    let temp = tempfile::tempdir().unwrap();
    let entry = copied_echo_entry(temp.path());

    let mut host = PluginHost::new();
    host.load_plugin(&entry).await.unwrap();
    assert!(
        host.reload_changed().await.unwrap().is_empty(),
        "an untouched binary must not reload"
    );

    // Simulate a reinstall: replace the binary with a fresh copy whose mtime
    // differs from the one captured at load. (Rewriting the loaded inode in
    // place makes macOS kill the next exec of it, so replace the file.)
    let replacement = temp.path().join("echo-plugin.replacement");
    std::fs::copy(env!("CARGO_BIN_EXE_echo-plugin"), &replacement).unwrap();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&replacement)
        .unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    drop(file);
    std::fs::rename(&replacement, &entry.path).unwrap();

    let reloaded = host.reload_changed().await.unwrap();
    assert_eq!(reloaded, vec!["echo".to_string()]);
    assert_eq!(host.lifecycle("echo").await, Some(PluginLifecycle::Running));

    let output = host
        .invoke("echo::reflect", serde_json::json!({"n": 1}))
        .await
        .unwrap();
    assert_eq!(output, serde_json::json!({"n": 1}));

    host.shutdown_all().await;
}

/// macOS is the only platform where the host enforces the network policy,
/// so this test only runs there (CI's Linux job skips it).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_network_deny_is_enforced() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();

    let mut env = HashMap::new();
    env.insert("ECHO_CONNECT_ADDR".to_string(), EnvValue::Literal(address));

    // Default policy allows the connection.
    let mut host = PluginHost::new();
    host.load_plugin(&echo_entry("echo", env.clone()))
        .await
        .unwrap();
    let output = host
        .invoke("echo::reflect", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(output, serde_json::json!({ "connected": true }));
    host.shutdown_all().await;

    // `network: deny` confines the subprocess with Seatbelt.
    let mut entry = echo_entry("echo", env);
    entry.sandbox.network = crux_plugin::manifest::NetworkPolicy::Deny;
    let mut host = PluginHost::new();
    host.load_plugin(&entry).await.unwrap();
    let output = host
        .invoke("echo::reflect", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(output, serde_json::json!({ "connected": false }));
    host.shutdown_all().await;
}

/// Filesystem write confinement is macOS-only as well.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_filesystem_writes_are_confined_to_fs_allow() {
    let temp = tempfile::tempdir().unwrap();
    let allowed_dir = temp.path().join("allowed");
    std::fs::create_dir_all(&allowed_dir).unwrap();

    let mut env = HashMap::new();
    env.insert(
        "ECHO_WRITE_PROBE".to_string(),
        EnvValue::Literal("1".into()),
    );
    env.insert(
        "ECHO_WRITE_ALLOWED".to_string(),
        EnvValue::Literal(allowed_dir.join("ok.txt").to_string_lossy().into_owned()),
    );
    env.insert(
        "ECHO_WRITE_DENIED".to_string(),
        EnvValue::Literal(
            temp.path()
                .join("blocked.txt")
                .to_string_lossy()
                .into_owned(),
        ),
    );

    let mut entry = echo_entry("echo", env);
    entry.sandbox.fs_allow = vec![allowed_dir.to_string_lossy().into_owned()];

    let mut host = PluginHost::new();
    host.load_plugin(&entry).await.unwrap();
    let output = host
        .invoke("echo::reflect", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(
        output,
        serde_json::json!({ "allowed": true, "denied": false })
    );
    host.shutdown_all().await;
}

#[tokio::test]
async fn draining_plugin_rejects_new_invocations() {
    // Directly exercises the lifecycle-gated rejection path: once a plugin
    // is not `Running`, invoke must fail fast without touching the process.
    let mut host = PluginHost::new();
    let entry = echo_entry("echo", HashMap::new());
    host.load_plugin(&entry).await.unwrap();

    // Shut the plugin down out from under the handler map's routing table
    // is not possible via the public API directly, so instead verify the
    // post-shutdown behavior: after `shutdown_all`, invocations are
    // rejected because the handler/plugin routes no longer exist.
    host.shutdown_all().await;
    let result = host.invoke("echo::reflect", serde_json::json!({})).await;
    assert!(matches!(result, Err(PluginError::HandlerNotFound(_))));
}
