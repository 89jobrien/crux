# Crate map

Read this before adding a crate, moving code between crates, or finding which crate owns a type or handler.

## Workspace Structure

Crates in `crates/`:

- **`crux`** -- Facade crate. Re-exports `crux-domain`, `crux-derive`, `crux-runtime` (optional
  `crux-script`). Integration tests live here (`tests/agent_macro.rs`, `checkpoint.rs`,
  `combinators.rs`, `conformance.rs`, `delegation.rs`, `evolve_macro.rs`, `harness_macro.rs`,
  `research_pipeline.rs`, `speculation.rs`, `streaming.rs`, `substrate_integration.rs`,
  `task_registry.rs`).
- **`crux-runtime`** -- All domain logic: types, traits, runtime. Includes orchestrator types
  (`HarnessProfile`, `ResourceHints`, `HarnessDiff`, `EvolutionOutcome`) and ports
  (`SafetyPolicy`, `ApprovalGate`).
- **`crux-macros`** (package name `crux-derive`, renamed for crates.io publishing) --
  `#[crux::agent]`, `#[crux::harness]`, `#[crux::evolve]` proc macros.
- **`crux-agentic`** -- Step handlers: llm, container, harness, sqlite, rx, task, ci, review.
  Adapters: `AutoApproveGate`, `TerminalApprovalGate`.
- **`crux-dsl-cli`** -- `crux` CLI binary (`list`/`run`/`plan` subcommands), depends on `crux-agentic`
  for handlers/registry.
- **`crux-planner`** -- `EvolutionPlanner`: deterministic, metrics-driven
  harness profile evolution. Accepts `RunMetrics`, emits `HarnessDiff`.
- **`crux-script`** -- YAML-driven pipeline scripting.
- **`crux-types`** -- Wire-format types (`Step`, `Budget`, `CruxId`, `CruxErr`, `RecoveryKind`,
  `RunMetrics`) with minimal deps (serde, chrono, ulid). `crux-runtime` re-exports everything — no
  breaking change. External consumers (minibox) depend on this to avoid pulling the full runtime.
  `RecoveryKind` is the serializable subset of `Recovery<T>` (closure variants stay in core).
- **`crux-schema`** -- Home of `Crux<T>` (the trace-fused result value) plus `Delegation`,
  `FinalPhase`, and `StepRecord`. `crux-runtime` re-exports it as `types::crux_value`.
- **`crux-model`** -- Canonical model ID types and provider-specific parsers.
- **`crux-plugin`** -- Subprocess plugin host for pipelines.
- **`crux-domain`** -- Pure domain types for the crux agentic DSL -- no async, no LLM deps.
- **`crux-baml`** -- BAML-powered LLM handlers for crux-script pipelines (extract, decompose, plan).
- **`crux-stdlib`** -- Standard library handlers for crux-script pipelines (fs, git, json, text, ctrl).
- **`crux-task`** -- Project task management for crux.
- **`crux-improve`** -- Improvement protocol for the crux agent runtime: strategies, diffs,
  comparisons, and policies, built on `crux-types` trace types.
