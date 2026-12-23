# Plan: Complete handler contracts, strict examples, and legacy API retirement (#122)

Date: 2026-12-22
Issue: https://github.com/89jobrien/crux/issues/122

## Goal

Every built-in handler declares `input_schema`, `output_schema`, and
`confidence`; every checked-in example compiles under `--strict`; the unchecked
legacy execution APIs are deprecated and removed.

Current state: 95 built-in handlers, of which only the five BAML `llm::*`
handlers (`analyze`, `confidence`, `invoke`, `invoke_with_fallback`, `stream`)
have complete contracts. 90 are missing all three fields.

## Architecture

- **Crates affected:** `crux-stdlib` (24 handlers), `crux-agentic` (63),
  `crux-baml` (3), `crux-cli` (catalog/CI guard), plus `examples/` and docs.
  `crux-script` is only touched if legacy-API retirement needs it.
- **Data flow:** `HandlerRegistry` metadata -> compiler contract checks
  (`HandlerMetadata::has_complete_contract`) -> strict compilation of
  pipelines and examples.
- **Key types:** `HandlerMetadata`, `ValueSchema`, `ConfidenceCapability`,
  `CompileMode::Strict`.

Handler inventory by namespace:

| Namespace | Count | Crate                  |
| --------- | ----- | ---------------------- |
| analysis  | 9     | crux-agentic           |
| ci        | 8     | crux-agentic           |
| container | 2     | crux-agentic           |
| ctrl      | 3     | crux-stdlib            |
| fs        | 4     | crux-stdlib            |
| git       | 4     | crux-stdlib            |
| harness   | 2     | crux-agentic           |
| http      | 1     | crux-agentic           |
| json      | 5     | crux-stdlib            |
| llm       | 8     | crux-baml (5 complete) |
| process   | 1     | crux-stdlib            |
| review    | 8     | crux-agentic           |
| rx        | 3     | crux-agentic           |
| shell     | 2     | crux-stdlib            |
| sqlite    | 7     | crux-agentic           |
| task      | 4     | crux-agentic           |
| text      | 5     | crux-stdlib            |
| triage    | 19    | crux-agentic           |

## Tech Stack

Rust edition 2024, MSRV 1.89. No new dependencies expected.

## Design Decisions

1. **Truthfulness first.** Each schema is derived from the handler's
   implementation - its deserializer struct for input and its `Ok(...)`
   construction for output - never guessed.
2. **Input schema describes the upstream value only.** The compiler compares
   the previous step's output against `input_schema`; `args` are merged in at
   runtime and are not part of that type. Where a handler accepts anything,
   declare `Dynamic`: a complete contract with no false promises.
3. **Confidence is `Never`** for handlers registered via `handler_value*`
   (they cannot emit a score), and `Optional`/`Always` only for handlers that
   return a real confidence through `HandlerOutput`.
4. **Ordering:** stdlib first (small, deterministic, establishes the pattern),
   then the three BAML gaps, then agentic module by module, then examples,
   then the regression lock, then legacy retirement.
5. **Verification:** local `cargo` is blocked by repo policy. Each task is
   verified by the pre-commit gate (`taskit check quick`, which compiles and
   runs affected tests) when committing, and by CI after push.

## Tasks

### Task 1: stdlib - ctrl, shell, process

**Crate**: `crux-stdlib`
**File(s)**: `crates/crux-stdlib/src/ctrl.rs`, `crates/crux-stdlib/src/shell.rs`

Declare contracts for `ctrl::{noop,log,assert}`, `shell::{exec,capture}`, and
`process::run` (output object `{exit_code, stdout, stderr}`, confidence Never).
Add a unit test asserting each registered handler's metadata
`has_complete_contract()`.

1. Write the failing test.
2. Add `.input_schema(...)`, `.output_schema(...)`, `.confidence(...)` to each
   `HandlerMetadata` builder chain or helper (`shell_metadata`).
3. Verify through the commit gate, then commit.

### Task 2: stdlib - fs

**Crate**: `crux-stdlib`
**File(s)**: `crates/crux-stdlib/src/fs.rs`

`fs::{read,write,glob,exists}` with their real output objects
(`{content,path}`, `{written,path}`, `{paths}`, `{exists,path}`).

### Task 3: stdlib - git

**Crate**: `crux-stdlib`
**File(s)**: `crates/crux-stdlib/src/git.rs`

`git::{staged_files,diff,log,status}` outputs derived from their JSON
construction.

### Task 4: stdlib - json

**Crate**: `crux-stdlib`
**File(s)**: `crates/crux-stdlib/src/json.rs`

`json::{pick,merge,group_by,filter_nonempty,jq}`; input schemas object-typed
where they require an object.

### Task 5: stdlib - text

**Crate**: `crux-stdlib`
**File(s)**: `crates/crux-stdlib/src/text.rs`

`text::parse_*` with input `String` where they parse raw text and array outputs
where they emit lines.

### Task 6: baml - the three gaps

**Crate**: `crux-baml`
**File(s)**: `crates/crux-baml/src/extract.rs`, `crates/crux-baml/src/planner.rs`
(and `complete.rs` if `plan` lives there)

`llm::{decompose,extract,plan}` to match the five already-complete siblings.

### Task 7: agentic - analysis (9)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/analysis.rs`

### Task 8: agentic - ci (8)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/ci.rs`

### Task 9: agentic - review (8)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/review.rs`

### Task 10: agentic - triage, part 1 (10)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/triage/`

Classify/detect/parse handlers.

### Task 11: agentic - triage, part 2 (9)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/triage/`

Grouping/scoring/remediation handlers.

### Task 12: agentic - sqlite (7)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/sqlite.rs`

All pass through row objects/arrays; confidence Never.

### Task 13: agentic - task and rx (7)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/task.rs`, `crates/crux-agentic/src/rx.rs`

### Task 14: agentic - container, http, harness (5)

**Crate**: `crux-agentic`
**File(s)**: `crates/crux-agentic/src/container.rs`,
`crates/crux-agentic/src/http.rs`, `crates/crux-agentic/src/harness.rs`

### Task 15: strict examples

**Crate**: `crux-cli` (CI step), `examples/`

Add pipeline `input_schema:` where missing, fix broken references (e.g.
`examples/joe/sentinel_review.crux` step 3 references an unknown step
`classify`), and resolve every `crux check -S` diagnostic per example. Add a CI
step running `crux check -S` over all checked-in examples.

### Task 16: regression lock

**Crate**: `crux-cli`
**File(s)**: `crates/crux-cli/src/bin/crux/handlers.rs`

Add a test that every built-in handler `has_complete_contract()`, so a new
handler without a contract fails the suite.

### Task 17: legacy execution API retirement

**Crate**: `crux-script`, `crux-runtime`, `crux-plugin`

Inventory the unchecked APIs (`HandlerRegistry::handler_value` /
`get_handler` closure path, `Runner::run`, `register_closure`), mark them
`#[deprecated]` with the replacement named, migrate in-repo callers, and remove
them once nothing internal uses them.

## Risks

- Strict-mode type checking is transitive: a precise input schema can reject an
  upstream `Dynamic` output and break pipelines that used to pass. Mitigation:
  declare what the implementation actually consumes, and fix examples rather
  than widening schemas silently.
- Agent (delegate) contracts are a separate `AgentMetadata` gate; examples
  using `delegate:` may surface missing agent contracts that belong to their
  own task.
- Legacy API removal touches many in-repo callers; keep it last and separate.

## Done Criteria

- `crux handlers --format json` shows `has_complete_contract`-satisfying
  metadata for all 95 built-in handlers.
- Every checked-in example passes `crux check -S` in CI.
- The regression test in Task 16 passes.
- No unchecked execution API remains in the public surface.
