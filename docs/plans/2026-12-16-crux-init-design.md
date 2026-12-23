# `crux init` design

## Goal

Replace the single hardcoded `crux init` scaffold with a proper project generator:
three templates, an interactive wizard, per-file merge behavior, and real tests in
every scaffolded project.

## Current state

`crux init [PATH]` writes one Rust-app template (`Cargo.toml`, `src/main.rs`,
`pipelines/main.crux`, `.crux/policy.json`, two fixture JSON files, VS Code schema),
refuses any non-empty directory, has no flags, and its only test asserts files exist.
The generated `Cargo.toml` pins `crux-script = "0.4"` while the workspace is `0.5.0`.

## CLI surface

```
crux init [PATH]
  -t, --template <pipeline|rust-app|agent>
      --name <NAME>      # package name; default: sanitized directory name
      --force            # overwrite existing files, no prompts
      --no-editor        # skip .vscode schema/settings
      --no-fixtures      # skip tests/fixtures
  -y, --yes              # accept defaults, never prompt
```

`PATH` defaults to `.`.

## Behavior

- **Interactive** (stdin is a TTY, no `--yes`): when `--template` is absent the
  wizard asks which template; Rust templates ask for a package name; extras
  (editor schema, fixtures) are asked as y/n when their flags are absent.
- **Non-interactive** with no `--template`: error listing the available templates.
- **Existing files**:
  - `--force`: overwrite.
  - Interactive: ask per file, `overwrite <path>? [y/N/a/s]` where the uppercase
    letter is the Enter default, `a` = overwrite all, `s` = skip the rest.
  - Non-interactive: skip existing files.
- Nothing is ever deleted.
- Final summary reports created / skipped / overwritten paths.

## Templates

### `pipeline`

No Rust crate; a project for the `crux` binary itself.

- `pipelines/hello.crux` -- small runnable pipeline.
- `.crux/policy.json`.
- `tests/fixtures/hello.json` -- a real fixture runnable with
  `crux test tests/fixtures/hello.json` (embeds the pipeline, mocked handlers,
  expected output).
- `README.md`, `.gitignore`, `.vscode/` schema + settings.

### `rust-app`

The current scaffold, corrected and completed.

- `Cargo.toml` on `crux-script = "0.5"` + `serde_json` + `tokio`.
- `src/main.rs`, `pipelines/main.crux`, `.crux/policy.json`.
- `tests/smoke.rs` -- loads `pipelines/main.crux`, runs it with a stub registry,
  and asserts the trace value; a proper test, not just fixture JSON.
- `tests/fixtures/input.json`.
- `README.md`, `.gitignore` (`target/`, `.crux/traces/`, checkpoints),
  `.vscode/` schema + settings.

### `agent`

- `Cargo.toml` on `crux-dsl` (the facade, lib name `crux`) + `tokio`.
- `src/main.rs` -- a `#[crux::agent]` function plus a `main` that runs it.
- `tests/agent.rs` -- asserts the agent's value and that its step is recorded.
- `README.md`, `.gitignore`, `.vscode/` schema + settings.

## Implementation shape

- `init.rs`: `InitOptions`, `Template`, `ScaffoldFile`, and a writer engine with an
  injectable `BufRead` so prompt scripting is unit-testable. Asset contents live
  under `crates/crux-cli/templates/` and are embedded with `include_str!`.
- `main.rs`: extend the `Cli::Init` variant with the new flags.
- `tests/init_cli.rs`: per-template scaffolds, non-empty merge, `--force`,
  invalid template, missing template non-interactively, and running `crux test`
  on the generated pipeline fixture.
- Update the CLI README command list.

## Verification

`cargo` is blocked locally by policy; only `taskit check fmt` runs before push.
Compile and test verification happens in CI.
