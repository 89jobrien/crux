# Scaffolding a project

`crux init` writes a working starter project: a runnable pipeline, a Rust
application embedding the engine, or an agent built with the `#[crux::agent]`
macro.

```console
crux init demo --template pipeline
crux init demo --template rust-app
crux init demo --template agent
```

| Template   | What it writes                                                                |
| ---------- | ----------------------------------------------------------------------------- |
| `pipeline` | `pipelines/hello.crux`, a `crux test` fixture, and `.crux/policy.json`        |
| `rust-app` | `Cargo.toml`, `src/main.rs`, a pipeline, and an integration test in `tests/`  |
| `agent`    | `Cargo.toml`, `src/lib.rs` with a `#[crux::agent]`, `src/main.rs`, and a test |

Every template also writes `README.md`, `.gitignore`, and -- unless
`--no-editor` -- a `.vscode` schema registration for `.crux` files. `rust-app`
and `pipeline` include `tests/fixtures/` unless `--no-fixtures` is passed.

## Interactive setup

Run `crux init` on a terminal with no flags and it asks which template to use,
the package name for Rust templates, and whether to include the editor schema
and test fixtures:

```console
$ crux init demo
Template [1] pipeline, [2] rust-app, [3] agent: 1
Add editor schema and settings? [Y/n] y
Add test fixtures? [Y/n] y
```

Without a terminal (a script or CI) you must pass `--template`. `--yes` accepts
the defaults and never prompts.

## Merging into an existing directory

`crux init` never deletes anything. Existing files are handled per file:

- `--force` overwrites them.
- Interactive runs ask `overwrite <path>? [y/N/a/s]`, where the uppercase letter
  is what Enter selects, `a` overwrites all, and `s` skips the rest.
- Non-interactive runs skip them.

Files whose contents already match are reported as unchanged instead of
prompted for.

## Options

```console
crux init [PATH]
  -t, --template <pipeline|rust-app|agent>
      --name <NAME>      # package name; default: derived from the directory
      --force            # overwrite existing files, no prompts
      --no-editor        # skip .vscode schema/settings
      --no-fixtures      # skip tests/fixtures
  -y, --yes              # accept defaults, never prompt
```

`PATH` defaults to the current directory. The command finishes with a summary
of created, overwritten, skipped, and unchanged files.
