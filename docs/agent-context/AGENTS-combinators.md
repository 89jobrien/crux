# Combinators on CruxCtx

Read this before composing steps with pipe, join_all, route_on_confidence, delegation, or speculation.

### Combinators on CruxCtx

- `pipe()` -- chains sequential closures, records per-stage steps
- `join_all()` -- fans out via `futures::join_all`, records per-arm steps
- `route_on_confidence()` -- validates non-overlapping, gap-free, [0.0,1.0]-covering ranges
- `DelegationBuilder` -- fluent API with per-call-site budget/hooks, child CruxCtx
- `SpeculationBuilder` -- `pick_best_by`, `first_ok`, racing; losers marked `Rejected`
