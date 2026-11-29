# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working
with code in this repository.

## Overview

Crux is an agentic DSL for Rust -- macros, traits, and types that make agentic control flow
explicit in the type system. Every step, delegation, speculation, and failure is a first-class
value (`Crux<T>`) that is inspectable, serializable, and replayable. Rust edition 2024, MSRV 1.89.

## Build Commands

```bash
just ci                              # Full gate: fmt + clippy + nextest
just test                            # cargo nextest run
just lint                            # cargo clippy --all-targets -- -D warnings
just fmt                             # cargo fmt --all -- --check
just fix                             # cargo fmt --all (in-place)
just build                           # cargo build --all-targets
just hooks                           # Install git hooks from .githooks/
```

## Package Names

- Facade package is `crux-dsl` (lib name `crux`); CLI package is `crux-dsl-cli` (bin `crux`). Use `-p crux-dsl` / `-p crux-dsl-cli`; `-p crux` fails.
- `taskit.toml` `pkg` and `[[workspace.propagation]]` dependents must match Cargo package names, or lint fails with "package ID specification ... did not match any packages".

## Commit Gotchas

- The pre-commit hook re-stages staged `.md` files from the working tree. Do not stage a HEAD-based blob for a file that has uncommitted edits; it will be overwritten. Stage a file only when its working copy is the content you want committed.
- `Cargo.lock` re-sorts after package renames, so expect ordering-only diffs alongside the rename.

## Detailed context

Read the file named in a row before doing the task in its right column. These files are not loaded automatically.

| File                                              | Read before                                                                                             |
| ------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `docs/agent-context/AGENTS-crate-map.md`          | adding a crate, moving code between crates, or finding which crate owns a type or handler               |
| `docs/agent-context/AGENTS-feature-flags.md`      | adding or changing a cargo feature, or building with a non-default feature                              |
| `docs/agent-context/AGENTS-architecture-ports.md` | changing the RegistryBackend port, the Context boundary, or CruxCtx collaborators                       |
| `docs/agent-context/AGENTS-key-types.md`          | working with Crux, Step, CruxCtx, Agent, TaskRegistry, Recovery, Budget, or harness and evolution types |
| `docs/agent-context/AGENTS-replay.md`             | changing step matching, the replay cache, or strict and lenient replay                                  |
| `docs/agent-context/AGENTS-proc-macros.md`        | adding or changing #[crux::agent], #[crux::harness], or #[crux::evolve]                                 |
| `docs/agent-context/AGENTS-pipelines.md`          | writing, running, or checking a .crux pipeline file or a pipeline step type                             |
| `docs/agent-context/AGENTS-baml.md`               | bumping the baml version, regenerating the BAML client, or building or running BAML-backed pipelines    |
| `docs/agent-context/AGENTS-combinators.md`        | composing steps with pipe, join_all, route_on_confidence, delegation, or speculation                    |
