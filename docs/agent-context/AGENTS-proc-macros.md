# Proc macros

Read this before adding or changing a #[crux::agent], #[crux::harness], or #[crux::evolve] macro.

### Proc Macros

`#[crux::agent]` on `async fn foo(input: T) -> Crux<U>` generates:

1. Inner function with `CruxCtx` injected as `x`
2. Public wrapper that creates `CruxCtx` and calls `finalize()`
3. `FooAgent` struct implementing the `Agent` trait

`#[crux::harness]` on a struct marks it as a managed container/process harness. The struct
must have `image: String` and any additional fields mapped to `HarnessProfile`.

`#[crux::evolve]` on `async fn f(metrics: RunMetrics) -> Crux<EvolutionOutcome>` injects
an `EvolutionPlanner` (as `planner`) and a `CruxCtx` (as `x`) into the function body.
