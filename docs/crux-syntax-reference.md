# `crux::` syntax reference card

## Attribute macros

```rust
#[crux::agent]
async fn name(args) -> Crux<T> { ... }

#[crux::agent(registry = "reg", checkpoint_every_step)]
#[crux::agent(replay = "strict")]   // default
#[crux::agent(replay = "lenient")]  // re-run mismatches instead of failing
```

Injects a `&mut CruxCtx` binding called `x` into the function body. Wraps
the body so the return type `Crux<T>` is built from the steps recorded on
`x` plus the final value.

## `CruxCtx` methods

```rust
// Plain step (confidence defaults to 1.0)
x.step(name, closure).await?;

// Step with explicit confidence score
x.step_with_confidence(name, 0.82, closure).await?;

// Step with content-key for replay identity
x.step_keyed(name, &key, closure).await?;

// Retryable step (closure is FnMut, retries up to max_retries)
x.step_retryable(name, 0.9, closure).await?;

// Streaming step (consumes a Stream, records intermediate events)
x.step_stream(name, || stream).await?;

// Delegation builder
x.delegate::<Agent>(name, input)
    .with_budget(Budget::tokens(4000))
    .on_low_confidence(0.7, handler)
    .on_step_failure(handler)
    .run()
    .await?;

// Confidence branching (validates non-overlapping, gap-free [0.0, 1.0] coverage)
x.route_on_confidence(name, score, vec![
    (ConfidenceRange::inclusive(0.90, 1.00), "high", Box::pin(high_fut)),
    (ConfidenceRange::exclusive(0.70, 0.90), "mid", Box::pin(mid_fut)),
    (ConfidenceRange::exclusive(0.00, 0.70), "low", Box::pin(low_fut)),
]).await?;

// Sequential pipeline (each stage gets previous output)
x.pipe(name, input, vec![
    ("stage_a", |val| async { Ok(transform(val)) }),
    ("stage_b", |val| async { Ok(finish(val)) }),
]).await?;

// Parallel fan-out (arms run concurrently, results in input order)
x.join_all(name, vec![
    ("arm_a", async { Ok(result_a) }),
    ("arm_b", async { Ok(result_b) }),
]).await?;

// Speculation builder (parallel alternatives, pick best)
x.speculate(name, vec![
    ("cheap", Box::pin(async { Ok(result) })),
    ("fast",  Box::pin(async { Ok(result) })),
])
    .pick_best_by(|r| r.confidence)
    .await?;
    // or: .first_ok()

// Scoped lifecycle hooks
x.on_low_confidence(0.8, handler);
x.on_step_failure(handler);
x.on_budget_exceeded(handler);

// Configuration
x.set_max_retries(5);
x.set_budget(Budget::tokens(4000));
x.consume_budget(100); // deprecated; prefer typed accounting

// Inspection
x.budget();            // &Budget
x.remaining_budget();  // u64
x.step_count();        // u32 (current ordinal)
x.snapshot_steps();    // &[Step]
x.snapshot();          // Crux<Value> (mid-run checkpoint)

// Replay
x.replay_from(&previous_crux);
x.set_replay_mode(ReplayMode::Lenient);

// Task registry integration
x.checkpoint_to(&registry, &task_id).await?;
x.resume_from(&registry, &task_id).await?;

// Finalize into Crux<T> (called automatically by macro)
x.finalize(result);
```

## `Crux<T>`

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Crux<T> {
    pub id: CruxId,
    pub agent: String,
    pub value: Result<T, CruxErr>,
    pub steps: Vec<Step>,
    pub children: Vec<Crux<serde_json::Value>>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

// Inspection
crux.value() -> Result<&T, &CruxErr>;
crux.into_value() -> Result<T, CruxErr>;
crux.causal_chain() -> Vec<&Step>;
crux.delegations() -> Vec<Delegation<'_>>;
crux.rejected_branches() -> Vec<&Step>;
crux.duration_ms() -> Option<u64>;
crux.succeeded_count() -> usize;
crux.failed_count() -> usize;

// Checkpointing (requires T: Serialize)
crux.to_snapshot() -> Result<Crux<serde_json::Value>, serde_json::Error>;
```

## `Step`

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step<T = serde_json::Value> {
    pub stable_id: Option<String>,        // replay identity, independent of position
    pub name: String,
    pub kind: StepKind,
    pub status: StepStatus,
    pub origin: StepOrigin,              // live execution or restored from replay
    pub confidence: f32,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub input_hash: u64,
    pub content_hash: Option<u64>,
    pub output: Option<T>,
    pub error: Option<String>,
    pub cited_reason: Option<CitedReason>,
    pub attempt: u32,                    // 1 on the first live attempt, 0 when replayed
    pub events: Vec<serde_json::Value>,   // streaming step intermediates
    #[serde(skip)]
    pub event_subscribers: Arc<Mutex<Vec<mpsc::Sender<serde_json::Value>>>>,
    pub metadata: HashMap<String, serde_json::Value>,  // arbitrary per-step metadata
    pub findings: Vec<CitedFinding>,                    // structured diagnostics
}

pub enum StepKind { Plain, Delegation, Branch, Speculation }
pub enum StepStatus { Ok, Err, Rejected, Skipped }
pub enum StepOrigin { Live, Replayed }

pub struct CitedFinding { pub message: String, pub source: Option<String> }
pub struct CitedReason  { pub reason: String, pub source: SourceCitation }
pub struct SourceCitation {
    pub file: String,
    pub symbol: Option<String>,
    pub line: Option<u32>,
}
```

## `CruxErr`

```rust
pub enum CruxErr {
    StepFailed { step: String, source_msg: String },
    LowConfidence { step: String, score: f32, threshold: f32 },
    BudgetExceeded { budget_kind: BudgetKind, limit: u64, actual: u64 },
    UnreportedCost { step: String, source: Option<Box<CruxErr>> },
    StepBudgetExceeded { limit: u64, attempted: u64 },
    UsdBudgetExceeded {
        limit_micros: u64,
        actual_micros: u64,
        source: Option<Box<CruxErr>>,
    },
    Delegation { to: String, source: Box<CruxErr> },
    Cancelled { reason: String },
    ReplayMismatch { step: String, expected: u64, actual: u64 },
    Denied { step: String, reason: String },
}

CruxErr::step_failed(name, msg);
CruxErr::low_confidence(name, score, threshold);
err.failed_step() -> Option<&str>;
err.is_transient() -> bool;
```

`UnreportedCost`, `StepBudgetExceeded`, and `UsdBudgetExceeded` are
non-transient. With the `miette` feature they expose dedicated diagnostic codes
and remediation help; related handler failures are retained in the optional
`source` fields.

## `Agent` trait

```rust
pub trait Agent: Send + Sync + 'static {
    type Input: Serialize + DeserializeOwned + Send;
    type Output: Serialize + DeserializeOwned + Send;

    fn name() -> &'static str;
    fn run(
        ctx: &mut CruxCtx,
        input: Self::Input,
    ) -> impl Future<Output = Result<Self::Output, CruxErr>> + Send;

    fn budget() -> Budget { Budget::default() }
    fn on_low_confidence(_score: f32) -> Recovery<Self::Output> { Recovery::Continue }
    fn on_step_failure(_err: &CruxErr) -> Recovery<Self::Output> { Recovery::Propagate }
}
```

## `Recovery<T>`

```rust
pub enum Recovery<T> {
    Retry,
    RetryWith(Box<dyn FnOnce() -> BoxFut<T> + Send>),
    Substitute(T),
    Escalate(BoxFut<T>),
    Propagate,
    Skip,
    Continue,
}
```

## `Budget`

```rust
pub enum Budget {
    Tokens { limit: u64 },
    Steps { limit: u64 },
    Calls { limit: u64 },             // compatibility alias for steps
    Duration { limit_ms: u64 },
    Usd { limit_micros: u64 },
    CostCents { limit: u64 },         // compatibility alias for USD
    Combined { budgets: Vec<Budget> },
}

Budget::tokens(4000);
Budget::steps(20);
Budget::duration(Duration::from_secs(30));
Budget::usd(UsdAmount::from_micros(5_000_000));
Budget::combined(vec![...]);

// Compatibility constructors:
Budget::calls(20);
Budget::cost_cents(500);

budget.kind() -> BudgetKind;
budget.limit() -> u64;
```

`UsdAmount` is fixed-point USD in integer microdollars and provides `ZERO`,
`from_micros`, `micros`, and `checked_add`. `HandlerUsage` reports one
invocation tokens and optional USD through `free`, `metered`, or `unreported`.
`BudgetUsage` aggregates `steps`, `tokens`, `duration_ms`, and USD.

```rust
use crux::types::budget::BudgetTracker;

let mut tracker = BudgetTracker::new(Budget::combined(vec![
    Budget::steps(2),
    Budget::usd(UsdAmount::from_micros(500_000)),
]));
tracker.begin_step()?;
tracker.record_duration(Duration::from_millis(25))?;
tracker.record_handler_usage(
    "classify",
    HandlerUsage::metered(120, UsdAmount::from_micros(250_000)),
)?;
let totals: BudgetUsage = tracker.usage();
```

Exact limits succeed. Step limits are checked before dispatch; duration, tokens,
and USD are recorded after completion, making those dimensions soft caps. Under
a USD budget, unreported cost fails closed even when the handler fails; explicit
free usage reports zero. The compatibility `consume(amount)` method applies the
scalar to every configured counter for historical source compatibility; it does
not update typed `BudgetUsage`. Pipeline `delegate` nodes enforce their nested
budget in an isolated child context, preserve the child trace, and charge the
delegation plus measured child usage to the parent pipeline budget.

## `TaskRegistry`

```rust
// Construction
TaskRegistry::new(backend);  // takes any RegistryBackend impl

// Available backends
InMemoryBackend::new();              // always available
RedbBackend::open(path)?;            // behind --features redb

// Operations
reg.submit(kind, input).await?           -> TaskId
reg.get(&id).await?                      -> Task
reg.update_status(&id, status).await?
reg.checkpoint(&id, &crux).await?
reg.pending(kind).await?                 -> Vec<Task>
reg.load_checkpoint(&id).await?          -> Option<Crux<Value>>
```

## `Task`

```rust
pub struct Task {
    pub id: TaskId,
    pub kind: String,
    pub status: TaskStatus,
    pub input: serde_json::Value,
    pub checkpoint: Option<Crux<serde_json::Value>>,
    pub attempts: u32,
}

pub enum TaskStatus { Pending, Running, Done, Failed }
```

## Feature flags

```toml
crux-dsl = { version = "0.5", features = ["redb", "tracing", "script"] }
```

| Flag            | Turns on                                         |
| --------------- | ------------------------------------------------ |
| `tokio-runtime` | Async support (tokio + futures). On by default.  |
| `redb`          | `RedbBackend` for persistent task registry.      |
| `tracing`       | Instrument with tracing spans.                   |
| `script`        | Re-exports `crux-script` for pipeline execution. |

## Pipeline display metadata

```yaml
pipeline: ci
display:
  title: Project CI
  output: auto # auto | always | never
  steps:
    fmt_check: Formatting
    test: Tests
```

Display metadata changes human-facing output only. Stable pipeline and step identifiers remain
unchanged in saved traces and replay matching. `output` affects both default summary and verbose
output. `auto` renders useful successful shell stdout as plain text, `always` includes final output,
and `never` suppresses it; semantic values remain pretty JSON.

```text
crux run pipeline.crux          # concise human summary
crux run pipeline.crux -v       # verbose trace and humanized output
crux run pipeline.crux --summary # explicit summary alias
crux run pipeline.crux --json   # compact machine result
crux run pipeline.crux -q       # errors only
```

Every executed run saves JSON beneath `$HOME/.crux/traces/`, including failed runs. Regular
pipeline traces can be reused with `--replay trace.json`, and `--save-trace trace.json` overrides
the automatic destination. Cruxfiles save one trace per executed target for inspection; `--replay`
currently applies only to regular pipelines. `--check` and `--dry-run` do not write traces. Trace
files may contain raw handler inputs and outputs and should be treated as sensitive data.

## Prelude

```rust
use crux::prelude::*;
// brings in:
//   runtime:    Agent, Context, CruxCtx, Recovery, RecoveryChain
//   values:     Crux, CruxErr, CruxId, Step, StepKind, StepOrigin, StepStatus
//   budgets:    Budget, BudgetUsage, BudgetLedger, HandlerUsage, UsdAmount
//   registry:   TaskRegistry, Task, TaskQuery, TaskStatus, TaskId
//   compose:    BoxFut, ConfidenceRange, ConfidenceRoute, JoinArm, PipeStage,
//               PipeFailurePolicy, ReplayMode, hash_content
//   approval:   ApprovalGate, ApprovalDecision, ApprovalRequest, RiskLevel
//   safety:     SafetyPolicy, SafetyViolation, SandboxProfile, SandboxRequest
//   secrets:    SecretRedactor, SecretRef, SecretResolver, SecretValue
//   governance: GovernancePolicy, PolicyAction, PolicyDecision, compose_policies
//   trust:      TrustRegistry, TrustScore
//   audit:      AuditEntry, AuditSink, InMemoryAudit
//   planner:    Planner, PlanResult, DenyAllPlanner, PassthroughPlanner,
//               SimulatePlanner, Action, StepIntent, ExecutionPhase
//   events:     EventPipeline, EventReceiver, EventSender, EventLog,
//               Emission, EventSink, RuntimeEvent, trace_to_jsonl
//   evolution:  EvolutionOutcome, HarnessProfile, HarnessDiff, ResourceHints
//   slashcrux:  ExecutionContext, Priority, StepState, Urgency
//
// CitedFinding, CitedReason, and SourceCitation are not re-exported by the
// prelude; import them from crux::types::step.
```
