# Architecture ports

Read this before changing the RegistryBackend port, the Context boundary, or how CruxCtx delegates to its collaborators.

## Architecture

### Hexagonal / Ports-and-Adapters

The `RegistryBackend` trait is the persistence port. Two adapters exist:
`InMemoryBackend` (default) and `RedbBackend` (behind `redb` feature).

`Context` trait (`context.rs`) is the DIP abstraction over `CruxCtx` for testability.
`Agent::run` takes `&mut CruxCtx` directly -- use the `Context` trait boundary to inject mocks.

### SOLID Decomposition

`CruxCtx` delegates to collaborators, each independently testable:

- `HookRegistry` (`hooks.rs`) -- lifecycle hook dispatch
- `StepRecorder` (`recorder.rs`) -- appends steps to the trace
- `ReplayCache` (`replay.rs`) -- step output cache with strict/lenient modes
