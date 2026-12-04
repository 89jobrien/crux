# Key types

Read this before working with a core type such as Crux, Step, CruxCtx, Agent, TaskRegistry, Recovery, Budget, or the harness and evolution types.

### Key Types

- `Crux<T>` (`crates/crux-schema/src/crux_value.rs`) -- execution trace fused with result;
  runtime code imports it as `crate::types::crux_value::Crux`
- `Step` (`crates/crux-types/src/step.rs`) -- recorded unit of work (kind, status, confidence, output, children)
- `CruxCtx` (`ctx.rs`) -- runtime: `step()`, `delegate()`, `speculate()`, `pipe()`, `join_all()`,
  `route_on_confidence()`
- `Agent` trait (`agent.rs`) -- `name()`, `run(ctx, input)`, `budget()`, lifecycle hooks
- `TaskRegistry<B>` (`registry/mod.rs`) -- submit/get/update_status/checkpoint/pending with CAS
- `Recovery<T>` (`types/recovery.rs`) -- hook return: Continue, Skip, Retry, Escalate, Substitute(T)
- `Budget` (`crates/crux-types/src/budget.rs`) -- token/step/time limits, scoped per delegation
- `HarnessProfile` (`types/harness.rs`) -- resource spec for a container/process harness
- `ResourceHints` -- advisory scheduling metadata attached to a profile
- `HarnessDiff` -- incremental description of profile changes
- `EvolutionOutcome` -- result of applying a diff (accepted, rejected, or pending approval)
- `SafetyPolicy` trait -- port for diff approval logic; returns Approved/Rejected/RequiresApproval
- `ApprovalGate` trait -- hook-level port called when `SafetyPolicy` returns `RequiresApproval`
