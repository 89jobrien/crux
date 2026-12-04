# BAML handlers

Read this before bumping the baml version, regenerating the BAML client, or building or running BAML-backed pipelines.

## BAML (crux-agentic)

- `just check-baml` — validates `generators.baml` version matches `Cargo.toml` baml dep;
  auto-downloads native lib if missing. Run after any baml version bump.
- `baml_client/` is gitignored (generated). Run `mise exec -- baml-cli generate` after cloning
  or bumping the baml version. The `baml` crate version in `Cargo.toml` must match `version` in
  `generators.baml` exactly. When bumping baml, update both files together.
- `baml-cli` is managed via `.mise.toml` — always use `mise exec -- baml-cli generate` from
  `crates/crux-agentic/`. Never run bare `baml-cli generate`; the global shim may be stale.
- Build `crux` with `cargo build -p crux-dsl-cli --bin crux`. `crux-baml` is a plain
  dependency, so no feature flag is needed.
- Run pipeline examples: `dotenvx run --env-file=$HOME/dev/.env -- ./target/debug/crux
examples/<pipeline>.crux examples/input_<name>.json`
- BAML integration tests and examples require API keys from `~/dev/.env` — see `CLAUDE.local.md`
  for the exact injection commands (machine-local, gitignored).
