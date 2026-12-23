# Crux Pipeline Capabilities

Native support status for crux-script pipeline step types and handlers.

## Pipeline Combinators

| Kind                 | Pipeline key                          | Status                                                                                                                           |
| -------------------- | ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| Single step          | `step:`                               | Supported                                                                                                                        |
| Sequential pipe      | `pipe:` + `stages:`                   | Supported                                                                                                                        |
| Parallel fan-out     | `join_all:` + `arms:`                 | Supported                                                                                                                        |
| Speculate (race)     | `speculate:` + `mode: first_ok`       | Supported                                                                                                                        |
| Speculate (pick)     | `speculate:` + `mode: pick_best`      | Supported -- uses `score` field if present, else deterministic fallback by output length (#68)                                   |
| Confidence routing   | `route_on_confidence:` + `routes:`    | Supported -- handlers must use `HandlerOutput::with_confidence`                                                                  |
| Delegation           | `delegate:`                           | Supported for registered agents; scoped budget and child trace preserved                                                         |
| Post-step assertions | `step:` + `expect:`                   | Supported -- `exit_code`, `stdout_contains`, `stderr_contains`                                                                   |
| Tolerated failure    | `step:`/arm + `allow_failure: true`   | Supported -- failing step/arm output becomes an error-describing value instead of aborting                                       |
| Per-step timeout     | `step:` + `timeout_ms:`               | Supported -- wraps the handler in `tokio::time::timeout`                                                                         |
| Retry with backoff   | `step:` + `retry: {count, delay_ms}`  | Supported -- each attempt traced as `<step>::attempt<N>`                                                                         |
| Error recovery       | `step:` + `on_error: {handler, args}` | Supported -- runs after retries are exhausted, before `allow_failure`                                                            |
| Pipeline variables   | `vars:` (pipeline-level)              | Supported -- resolved once up front, referenced as `{{ vars.NAME }}`                                                             |
| Do-while loop        | `poll:` + `steps:` + `until:`         | Supported -- runs at least once; each iteration traced as `<poll>[<index>]`                                                      |
| Map over collection  | `for_each:` + `items:` + `steps:`     | Supported -- see note below on the `for_each: "<label> as <binding>"` syntax; `parallel: true` currently still runs sequentially |
| Pre-condition loop   | `while:` + `condition:` + `steps:`    | Supported -- condition checked before every iteration                                                                            |
| Fixed-count loop     | `repeat:` + `count:` + `steps:`       | Supported                                                                                                                        |

All four loop constructs (`poll`, `for_each`, `while`, `repeat`) support an optional
`break_if:` expression (evaluated after each iteration) and expose `{{ iter.index }}`
inside their `steps:` block.

**`for_each:` binding-name syntax note**: due to a confirmed parser limitation in
`serde-saphyr` 1.3.0 (untagged enum struct-variants silently fail to deserialize once
they carry more than 3 non-`#[serde(default)]` fields), the per-item binding name is
packed into the `for_each:` label instead of a separate `as:` field:

```yaml
- for_each: doubles as n # binds {{ iter.n }}; omit " as <name>" to default to {{ iter.item }}
  items: "{{ input.numbers }}"
  steps:
    - step: doubled
      handler: double_item
      args:
        value: "{{ iter.n }}"
```

Budget fields parsed: `steps`, `tokens`, `usd`, `calls`, `duration_ms`, and
`cost_cents`. Loop iterations tick the pipeline budget automatically. Delegates
reserve one parent step, enforce their node-local budget in a child context, and
charge measured child usage back to the parent.

### Handler Registration

Two registry methods exist for registering handlers:

- `registry.handler(name, f)` -- handler returns `HandlerOutput`
  (with optional confidence)
- `registry.handler_value(name, f)` -- handler returns plain `Value`
  (auto-wrapped, no confidence score; `HandlerOutput::confidence_or_default()`
  now returns a neutral `0.5` for these, not `1.0` -- see #76)

## Native Handlers

| Kind                | What it does                                                                      |
| ------------------- | --------------------------------------------------------------------------------- |
| `shell::exec`       | Run shell command, ignore exit code                                               |
| `shell::capture`    | Run shell command, fail on non-zero exit                                          |
| `fs::read`          | Read file to string                                                               |
| `fs::write`         | Write string to file (`path` + `content` args)                                    |
| `fs::glob`          | Glob pattern match (`pattern` arg)                                                |
| `fs::exists`        | Check path existence                                                              |
| `git::staged_files` | `git diff --cached --name-only`                                                   |
| `git::diff`         | `git diff [revision]`                                                             |
| `git::log`          | `git log -N --format=%H\t%s`                                                      |
| `git::status`       | `git status --porcelain`                                                          |
| `json::pick`        | Extract named fields from input object                                            |
| `json::merge`       | Merge static `with` object into input                                             |
| `json::jq`          | Dot-path, `[idx]` indexing, `\|` pipes, `select(cond)`, `map(expr)` (not full jq) |
| `ctrl::noop`        | Pass input through unchanged                                                      |
| `ctrl::log`         | Log to stderr and pass through                                                    |
| `ctrl::assert`      | Assert `args.condition` is truthy or fail                                         |
| `llm::invoke`       | Raw LLM completion (OpenAI/Anthropic/Ollama)                                      |
| `container::run`    | Start a container from a `HarnessProfile` (`image`, `env`, `limits` args)         |
| `container::wait`   | Block until container exits; emits exit code and captured logs                    |
| `harness::evolve`   | Run `EvolutionPlanner` against `RunMetrics` and apply resulting diff              |
| `harness::canary`   | Deploy a canary image alongside the current harness (`traffic_percent` arg)       |
| `rx::run`           | Run a script from the rx registry by name (`name`, optional `args`)               |
| `rx::list`          | List all commands in the rx registry (optional `registry` path override)          |

## Text Parsing Handlers

Structured parsing of common CLI and file output formats.

| Kind                      | What it does                                                        |
| ------------------------- | ------------------------------------------------------------------- |
| `text::parse_vimgrep`     | Parse `file:line:col:text` (`rg --vimgrep`) into structured array   |
| `text::parse_jsonl`       | Parse newline-delimited JSON into array (skips invalid lines)       |
| `text::parse_frontmatter` | Extract YAML frontmatter (between `---` fences) from markdown       |
| `text::parse_diff`        | Parse unified diff into `[{file, hunks: [{old_start, new_start}]}]` |
| `text::parse_branch_list` | Parse `git branch` output into `[{name, current}]`                  |

## JSON Extended Handlers

| Kind                    | What it does                                                |
| ----------------------- | ----------------------------------------------------------- |
| `json::group_by`        | Group array items by a field (`args.key`), returns map      |
| `json::filter_nonempty` | Filter array items where `args.field` is non-empty/non-null |

## Analysis Handlers

Trace analysis and optimization for completed agent runs.

| Kind                           | What it does                                               |
| ------------------------------ | ---------------------------------------------------------- |
| `analysis::latency_profile`    | Flag steps exceeding 2x median wall-clock duration         |
| `analysis::token_spend`        | Accumulate token counts per step, identify top-3 consumers |
| `analysis::failure_clusters`   | Group failed steps by CruxErr kind                         |
| `analysis::replay_cache_hits`  | Compute ReplayCache hit/miss ratio per step name           |
| `analysis::tighten_budget`     | Suggest tighter Budget if spend > 80% (emits confidence)   |
| `analysis::compress_stages`    | Flag pipe stages consuming > 40% of total tokens           |
| `analysis::tune_retry`         | Suggest Recovery::Retry config for steps with > 2 failures |
| `analysis::patch_schema_check` | Validate a YAML patch string for syntax correctness        |
| `analysis::replay_dry_run`     | Currently unusable: invokes missing `crux replay` command  |

## CI Handlers

CI log parsing and failure triage.

| Kind                    | What it does                                                   |
| ----------------------- | -------------------------------------------------------------- |
| `ci::compile_errors`    | Parse rustc error codes, messages, file locations from CI logs |
| `ci::clippy_violations` | Parse clippy warnings with lint names and file locations       |
| `ci::nextest_failures`  | Parse nextest FAIL lines and panic messages                    |
| `ci::deny_violations`   | Parse cargo-deny banned/license/advisory violations            |
| `ci::deduplicate_spans` | Collapse findings sharing the same file:line location          |
| `ci::classify_severity` | Rank findings: compile > deny > test > clippy                  |
| `ci::attach_owners`     | Map file paths to crate names via `cargo metadata`             |
| `ci::score_fixability`  | Heuristic auto-fix score as confidence (emits confidence)      |

## Review Handlers

PR review signal normalization and scoring.

| Kind                          | What it does                                             |
| ----------------------------- | -------------------------------------------------------- |
| `review::arch_boundary_check` | Detect domain->adapter/infra imports via `rg`            |
| `review::normalize_findings`  | Merge clippy, arch, and coverage findings into Finding[] |
| `review::apply_severity`      | Classify findings as blocking/suggestion/observation     |
| `review::compute_score`       | Reduce findings to 0.0-1.0 confidence score              |
| `review::approve`             | Run `gh pr review --approve`                             |

## Triage Handlers

Doob backlog processing and prioritization.

| Kind                         | What it does                                           |
| ---------------------------- | ------------------------------------------------------ |
| `triage::parse_repo_tags`    | Extract repo field from todo metadata                  |
| `triage::score_urgency`      | Score todos by age \* priority weight, sort descending |
| `triage::deduplicate_intent` | Cluster semantically similar titles via edit distance  |
| `triage::group_by_repo`      | Partition todos into per-repo buckets                  |

## LLM handlers (all BAML-routed)

Every handler that makes a model call is routed through BAML, so provider
selection, retries, and output parsing live in one place. There is no feature
flag — `crux-baml` is a required dependency of `crux-agentic`, `crux-dsl-cli`, and
the `crux` facade.

| Kind                        | What it does                                                                                                                                                                                      |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `llm::invoke`               | Completion. `{content, confidence, attempts, client, schema_valid}` plus any `schema` fields. Reports confidence.                                                                                 |
| `llm::stream`               | Same as `llm::invoke` plus `streaming:true` and `chunks`.                                                                                                                                         |
| `llm::invoke_with_fallback` | Same as `llm::invoke`, pinned to BAML's `Auto` fallback client. Legacy `tiers` arg is accepted and ignored.                                                                                       |
| `llm::extract`              | Structured extraction (9 functions: `ExtractEntities`, `Summarize`, `Classify`, `DescribeProject`, `AssessHealth`, `ClassifyProject`, `GenerateChangelog`, `SuggestRelated`, `ClassifyCIFailure`) |
| `llm::analyze`              | `subject` + `evidence` (+ optional `focus`) in; summary and severity-tagged findings out. Reports confidence.                                                                                     |
| `llm::confidence`           | `claim` + `evidence` (+ optional `criteria`) in; `0.0`–`1.0` support score out, which becomes the step confidence.                                                                                |
| `llm::decompose`            | BAML spec decomposition into task list                                                                                                                                                            |
| `llm::plan`                 | BAML pipeline generation from natural language goal                                                                                                                                               |

### Every LLM call reports a confidence score

All six handlers emit a step confidence, so any of them can feed
`route_on_confidence` directly — see `examples/invoke_confidence.crux`.

The number is not invented. Two inputs:

| Input         | Source                                                                                                                | Weight             |
| ------------- | --------------------------------------------------------------------------------------------------------------------- | ------------------ |
| Self-report   | Every BAML completion type declares a `confidence: float`; the prompt asks the model how well the answer is supported | primary            |
| Retry penalty | BAML's `FunctionLog::calls()` returns "all calls made (including retries)"                                            | `0.8^(attempts-1)` |

```text
confidence = self_report * RETRY_DECAY ^ (attempts - 1)
```

A first-try success passes the self-report through untouched; needing a second
attempt to get parseable output discounts it to 0.8. Both values appear in the
payload (`confidence`, `attempts`) so a trace shows why a step scored what it did.

**Calibration caveat:** the self-report half is only loosely calibrated — a
confident-sounding answer is not necessarily a correct one. The retry term is the
objective half. For a decision that needs real calibration, put the claim through
`llm::confidence`, which scores support against explicit evidence and criteria
rather than asking the model to grade itself.

### Caller-supplied output schema

`llm::invoke`, `llm::stream`, and `llm::invoke_with_fallback` accept an optional
`schema` arg. BAML injects those fields into the completion's output type
(`Completion` is marked `@@dynamic`), so the model is constrained to that exact
shape and the result is validated rather than prose you have to parse yourself.
Omit `schema` for free text.

```yaml
- step: review
  handler: llm::invoke
  args:
    prompt: "Review this diff:\n\n{{ steps.diff.output.stdout }}"
    schema:
      type: object
      properties:
        verdict: { type: string, enum: [approve, comment, block] }
        blockers: { type: array, items: { type: string } }
        score: { type: number }
```

Injected fields are merged alongside `content` in the handler output, so
templates read `{{ steps.review.output.verdict }}`. A bare `{field: {schema}}`
map is accepted as shorthand for a full JSON Schema; values must be schemas, not
samples, because a bare `"high"` is ambiguous between a type and an enum.
Supported mappings are in `crates/crux-baml/src/schema_bridge.rs`; anything
outside that subset is rejected with a message naming the offending field.

### Backends

The default BAML client (`Local`) tries a local Ollama first
(`http://localhost:11434/v1`, model `llama3.2`) and falls back to the hosted
providers, so `ollama serve` is enough to run any LLM handler with no API key.
Set `client:` in a pipeline to pin a specific BAML client; see
`crates/crux-baml/baml_src/clients.baml` for the client list and the
`OLLAMA_BASE_URL` / `OLLAMA_MODEL` overrides.

> Two BAML 0.221 constraints shape `clients.baml`: a fallback client nested
> inside another fallback strategy produces an empty chain ("No events in the
> chain"), and a client referencing an unset `env.*` aborts the whole chain
> rather than being skipped. The `Local` chain is therefore flat and contains
> only always-resolvable members.

## Known Gaps

<!-- TODO(docs #145): Document llm::stream, SQLite, task, remaining review, and triage handlers. Their arguments are in the generated handler catalog (docs/handler-catalog.md); the curated prose is still missing. -->

| Area                  | Gap                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rx::install`         | installs scripts in a local registry (#66)                                                                                                                                                                                                                                                                                                                                                                                            |
| `route_on_confidence` | `handler_value` handlers carry no confidence (neutral 0.5 default, not 1.0); use `handler` + `HandlerOutput` to emit a real score (resolved #75/#76)                                                                                                                                                                                                                                                                                  |
| `for_each: parallel`  | Accepted but currently still executes iterations sequentially -- `CruxCtx` is a single mutable trace recorder, and concurrent nested `ctx.step()` calls across iterations aren't sound without a `crux-runtime` change (#84)                                                                                                                                                                                                          |
| `json::jq`            | Supports dot-path, `[idx]`/`[i][j]` indexing, `\|` pipes, `select(cond)` (comparison ops `== != > < >= <=` or bare truthy test), and `map(expr)` (#70). Still no full jq: no `reduce`, `foreach`, string/math builtins beyond `keys`/`length`/`type`/`first`/`last`/`has()`, no variable bindings (`as $x`), no array/object construction literals, and `select`/`map` only operate on the current array value (no stream semantics). |
