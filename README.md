# Crux

> **Website** &mdash; <https://89jobrien.github.io/crux/> &middot; source for the site is in [`site/`](site/)
> (landing, architecture, CLI reference, crate inventory, status, and FAQ)

Crux turns agentic execution into a typed Rust value.

Every run returns `Crux<T>`: a result or error together with the steps,
child runs, identity, and timing that produced it. That execution value is
inspectable in code, serializable as data, and replayable without
reconstructing the run from logs.

- **Start with YAML.** Define steps, fan-out, piping, and budgets in
  `.crux` files while the runtime handles execution and recovery.
- **Use Rust when you need it.** Drop into `#[crux::agent]` for custom
  logic, typed delegation, speculation, and confidence-based routing.
- **Keep execution as data.** YAML pipelines and Rust agents produce the
  same `Crux<T>` value through the same runtime.

## Why Crux?

A plain result tells you what happened. A trace helps explain why. A
checkpoint records where execution can continue. Crux keeps those concerns
connected instead of making callers correlate separate runtime systems:

```text
Crux<T> = Result<T, CruxErr> + steps + child runs + run metadata
```

The result remains typed as `T`, failures retain their causal steps,
delegations form a tree of child execution values, and snapshots can drive
replay. Observability is part of the value returned to the caller, not only
a side effect exported elsewhere.

## Quick example

A pipeline as a `.crux` file:

```yaml
pipeline: summarize
budget: { calls: 2 }

steps:
  - step: count_words
    handler: shell::capture
    args:
      cmd: "wc -w < input.txt"

  - step: log_result
    handler: ctrl::log
```

Run it with the CLI:

```bash
crux run pipeline.crux
```

The same thing in Rust:

```rust
use crux::prelude::*;

#[crux::agent]
async fn summarize(input: String) -> Crux<String> {
    let count: usize = x.step("count_words", || async {
        Ok(input.split_whitespace().count())
    }).await?;

    x.step("format", || async move {
        Ok(format!("{count} words"))
    }).await
}
```

Either way, the returned `Crux<T>` is:

- **Inspectable** -- `crux.causal_chain()`, `crux.delegations()`
- **Serializable** -- `serde_json::to_string(&crux)`
- **Replayable** -- `ctx.replay_from(&snapshot)` resumes a `CruxCtx` after a crash

## Installation

The crates.io names `crux` and `crux-cli` are owned by another publisher, so the
facade and CLI are published here as `crux-dsl` and `crux-dsl-cli`. Supporting
workspace crates such as `crux-types`, `crux-runtime`, and `crux-script` are
available on crates.io.

Install the pipeline CLI (the package is `crux-dsl-cli`, the binary is `crux`):

```bash
cargo install crux-dsl-cli
```

Add the Rust DSL to a project:

```toml
[dependencies]
crux-dsl = "0.5.0"
```

The facade still exposes the `crux` lib name, so the DSL is imported as
`use crux::prelude::*;` and agents are annotated with `#[crux::agent]`.

Requires Rust 1.89+ (edition 2024).

The `crux` CLI can discover pipelines, validate or run `.crux` files and
`Cruxfile` targets, replay saved traces, and generate pipelines from natural
language goals:

```bash
crux list .
crux run pipeline.crux --check
crux run pipeline.crux --save-trace trace.json
crux run pipeline.crux --replay trace.json
crux plan --goal "summarize the latest release notes"
```

Every executed `crux run` writes a JSON trace beneath `$HOME/.crux/traces/`, including failed
runs. Regular pipeline traces can be passed to `--replay`. Cruxfile executions save one trace per
executed target for inspection; `--replay` currently applies only to regular pipelines.
`--save-trace` overrides the automatic destination, while `--check` and `--dry-run` do not write
traces. Trace files can contain raw handler inputs and outputs; treat the trace directory as
sensitive data.

The default rule planner emits pipeline templates. Generated handlers that are not built in must
be registered through a plugin or replaced before running with `--strict`.

### `crux run` options

| Option                                                   | Effect                                                                                        |
| -------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| `[PIPELINE] [TARGET_OR_INPUT]`                           | Pipeline/Cruxfile path (`-` reads stdin; a Cruxfile is discovered) and a target or input JSON |
| `--check`                                                | Validate the pipeline without executing it                                                    |
| `--target <TARGET>` / `--input <FILE>`                   | Explicit Cruxfile target / pipeline input                                                     |
| `--plugins <PATH>`                                       | Override the plugin manifest (default `~/.crux/plugins.toml`)                                 |
| `-q, --quiet` / `--summary` / `--json` / `-v, --verbose` | Mutually exclusive output modes                                                               |
| `-n, --dry-run`                                          | Print the execution plan without running anything                                             |
| `--replay <TRACE>` / `--replay-mode <MODE>`              | Reuse steps from a prior trace (`strict` or `lenient` matching)                               |
| `-S, --strict`                                           | Strict validation: reject unregistered handlers and incomplete contracts                      |
| `--save-trace <PATH>`                                    | Override automatic trace persistence                                                          |
| `--events-jsonl <PATH>`                                  | Write ordered runtime events as JSONL                                                         |
| `--through <STEP>`                                       | Execute through one named top-level step (inclusive)                                          |
| `--checkpoint <PATH>`                                    | Write a run-state checkpoint after execution                                                  |

### `crux plan` options

| Option                                                 | Effect                                                   |
| ------------------------------------------------------ | -------------------------------------------------------- |
| `--goal <GOAL>`                                        | Natural-language goal (required)                         |
| `-o, --output <PATH>`                                  | Write the generated pipeline to a file instead of stdout |
| `--constraints <TEXT>`                                 | Extra constraints (LLM planner only)                     |
| `--output-type <yaml\|json\|pretty\|dry-run\|handoff>` | Output format                                            |
| `--plugins <PATH>`                                     | Override the plugin manifest                             |
| `--planner <rule\|llm>`                                | Planner backend; `rule` is local and default             |

Related commands: `crux resume <CHECKPOINT>` resumes a paused or failed run from a
checkpoint, `crux version [--check]` reports build provenance, and `crux init`
scaffolds a new project (see `crux init --help`).

## Crates

| Crate                                       | Description                                             |
| ------------------------------------------- | ------------------------------------------------------- |
| [`crux-dsl`](crates/crux)                   | Facade -- re-exports runtime + macros                   |
| [`crux-dsl-cli`](crates/crux-cli)           | `crux` pipeline runner and planner                      |
| [`crux-runtime`](crates/crux-runtime)       | Core types, traits, and runtime                         |
| [`crux-types`](crates/crux-types)           | Wire-format types (`Crux<T>`, `Step`, `Budget`)         |
| [`crux-derive`](crates/crux-macros)         | `#[crux::agent]`, `#[crux::harness]`, `#[crux::evolve]` |
| [`crux-agentic`](crates/crux-agentic)       | Step handlers: shell, fs, git, llm, container           |
| [`crux-script`](crates/crux-script)         | YAML pipeline scripting                                 |
| [`crux-model`](crates/crux-model)           | Model ID types and provider parsers                     |
| [`crux-plugin`](crates/crux-plugin)         | Subprocess plugin host                                  |
| [`crux-planner`](crates/crux-planner)       | Metrics-driven harness evolution                        |
| [`crux-domain`](crates/crux-domain)         | Pure domain types -- no async, no LLM deps              |
| [`crux-baml`](crates/crux-baml)             | BAML-powered LLM handlers (extract, decompose, plan)    |
| [`crux-stdlib`](crates/crux-stdlib)         | Standard library handlers (fs, git, json, text, ctrl)   |
| [`crux-task`](crates/crux-task)             | Project task management                                 |
| [`crux-improve`](crates/crux-improve)       | Improvement protocol: strategies, diffs, comparisons    |
| [`crux-schema`](crates/crux-schema)         | Schema types and `Crux<T>` value plumbing               |
| [`crux-regression`](crates/crux-regression) | Golden trace regression storage and evaluation          |
| [`crux-typesafe`](crates/crux-typesafe)     | Typesafe projection helpers                             |

## Feature flags

The `crux-dsl` facade crate provides:

| Flag            | Default | Description                        |
| --------------- | ------- | ---------------------------------- |
| `tokio-runtime` | yes     | Async support via tokio + futures  |
| `redb`          | no      | Persistent `TaskRegistry` via redb |
| `tracing`       | no      | Instrument with `tracing` spans    |
| `script`        | no      | YAML pipeline parsing and types    |

`crux-dsl-cli` always includes the BAML handlers (`crux-baml`) for structured
extraction and the LLM planner; there is no feature flag to enable them.

## Repository Skills

Agent skills live under `.agents/skills/`:

| Skill                                                     | Purpose                                                                                                        |
| --------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| [`planning-with-crux`](.agents/skills/planning-with-crux) | Design, author, validate, or review `.crux` pipelines and Rust agents; pick combinators, expressions, handlers |
| [`run-crux`](.agents/skills/run-crux)                     | Build and drive the Crux CLI: list, validate, execute, plan, or run an uncredentialed smoke test               |
| [`using-crux`](.agents/skills/using-crux)                 | Work in the Rust workspace: runtime, wire types, macros, CLI, pipeline engine, handlers, task store            |

## Pre-Commit Validation (Hooklings)

Automated preflight checks run before commits via hooklings:

```bash
hooklings preflight
```

This validates:

- **Environment** — Shell, tools, working directory
- **Git state** — Uncommitted changes, recent commits
- **Build gates** — `cargo fmt`, `cargo clippy`, `cargo nextest`, doc tests
- **1Password** — Auth status (optional, for BAML tests)

**Configuration**: `hooklings.crux` (Crux DSL pipeline)  
**Setup**: See [`docs/HOOKLINGS_PREFLIGHT.md`](docs/HOOKLINGS_PREFLIGHT.md) for details, troubleshooting, and CI/CD integration.

## Documentation

- [Tutorial](docs/walkthrough/README.md) -- chapter-by-chapter walkthrough
- [Handlers and capabilities](docs/crux-capabilities.md) -- pipeline handlers, support matrix
- [Syntax reference](docs/crux-syntax-reference.md) -- pipeline YAML syntax
- [Plugin system](docs/crux-plugins.md) -- subprocess plugin host

## License

MIT -- see [LICENSE](LICENSE).
