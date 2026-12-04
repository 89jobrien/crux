# Feature flags

Read this before adding or changing a cargo feature, or building with a non-default feature.

## Feature Flags

| Flag            | Default | Effect                                                             |
| --------------- | ------- | ------------------------------------------------------------------ |
| `tokio-runtime` | yes     | Enables async support (tokio + futures). Required for compilation. |
| `redb`          | no      | `RedbBackend` via redb (pure-Rust embedded KV store).              |
| `tracing`       | no      | Instrument with tracing spans.                                     |
