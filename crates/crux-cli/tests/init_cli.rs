use std::path::Path;
use std::process::{Command, Output};

fn crux() -> Command {
    Command::new(env!("CARGO_BIN_EXE_crux"))
}

fn init(directory: &Path, args: &[&str]) -> Output {
    crux()
        .arg("init")
        .arg(directory)
        .args(args)
        .output()
        .expect("crux init must execute")
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn init_scaffolds_a_pipeline_project() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("demo");
    let output = init(&project, &["--template", "pipeline"]);
    assert_success(&output);

    for relative in [
        "pipelines/hello.crux",
        ".crux/policy.json",
        "tests/fixtures/hello.json",
        "README.md",
        ".gitignore",
        ".vscode/crux-schema.json",
        ".vscode/settings.json",
    ] {
        assert!(project.join(relative).is_file(), "missing {relative}");
    }

    let pipeline = std::fs::read_to_string(project.join("pipelines/hello.crux")).unwrap();
    crux_script::load(&pipeline).expect("scaffolded pipeline parses");

    // The generated fixture is a real test: `crux test` must pass it.
    let fixture = project.join("tests/fixtures/hello.json");
    let test = crux().arg("test").arg(&fixture).output().unwrap();
    assert_success(&test);

    // The scaffolded pipeline also runs against the built-in handlers.
    let run = crux()
        .args(["run", "pipelines/hello.crux", "--json"])
        .current_dir(&project)
        .output()
        .unwrap();
    assert_success(&run);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("hello from Crux"), "{stdout}");
}

#[test]
fn init_scaffolds_a_rust_app_with_a_real_test() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("my-app");
    let output = init(&project, &["--template", "rust-app"]);
    assert_success(&output);

    for relative in [
        "Cargo.toml",
        "src/main.rs",
        "pipelines/main.crux",
        "tests/smoke.rs",
        "tests/fixtures/input.json",
        "README.md",
        ".gitignore",
    ] {
        assert!(project.join(relative).is_file(), "missing {relative}");
    }

    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("name = \"my-app\""), "{manifest}");
    let pipeline = std::fs::read_to_string(project.join("pipelines/main.crux")).unwrap();
    crux_script::load(&pipeline).expect("scaffolded pipeline parses");
}

#[test]
fn init_scaffolds_an_agent_project() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("my-agent");
    let output = init(&project, &["--template", "agent"]);
    assert_success(&output);

    for relative in [
        "Cargo.toml",
        "src/lib.rs",
        "src/main.rs",
        "tests/agent.rs",
        "README.md",
        ".gitignore",
    ] {
        assert!(project.join(relative).is_file(), "missing {relative}");
    }

    let main = std::fs::read_to_string(project.join("src/main.rs")).unwrap();
    assert!(main.contains("use my_agent::hello;"), "{main}");
}

#[test]
fn init_requires_a_template_without_a_terminal() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("demo");
    let output = init(&project, &[]);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--template"), "{stderr}");
    assert!(!project.exists(), "nothing should be written");
}

#[test]
fn init_keeps_existing_files_unless_forced() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("demo");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("README.md"), "keep me").unwrap();

    let output = init(&project, &["--template", "pipeline"]);
    assert_success(&output);
    assert_eq!(
        std::fs::read_to_string(project.join("README.md")).unwrap(),
        "keep me"
    );
    assert!(project.join("pipelines/hello.crux").is_file());

    let output = init(&project, &["--template", "pipeline", "--force"]);
    assert_success(&output);
    assert_ne!(
        std::fs::read_to_string(project.join("README.md")).unwrap(),
        "keep me"
    );
}

#[test]
fn init_flags_skip_editor_and_fixtures() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("demo");
    let output = init(
        &project,
        &["--template", "pipeline", "--no-editor", "--no-fixtures"],
    );
    assert_success(&output);

    assert!(project.join("pipelines/hello.crux").is_file());
    assert!(!project.join(".vscode").exists());
    assert!(!project.join("tests/fixtures/hello.json").exists());
}

#[test]
fn init_rejects_an_unknown_template() {
    let temp = tempfile::tempdir().unwrap();
    let output = init(&temp.path().join("demo"), &["--template", "nope"]);
    assert!(!output.status.success());
}
