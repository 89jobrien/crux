# crux Plugins

Plugins extend crux pipelines with handlers for third-party
services. A plugin is any executable that speaks the crux plugin
protocol over stdin/stdout.

## Quick Start

1. Create a `~/.crux/plugins.toml`:

   ```toml
   [[plugin]]
   name = "github"
   path = "/usr/local/bin/crux-github"
   env = { GITHUB_TOKEN = "env://GITHUB_TOKEN" }
   ```

   Secret-looking keys (ending in `_TOKEN`, `_KEY`, `_SECRET`, `_PASSWORD`, or
   `_PASSPHRASE`) must use an `env://VAR` reference; a literal value is rejected
   when the manifest is loaded. Export the variable in the host environment
   before running crux.

2. Run a pipeline that uses plugin handlers:

   ```bash
   crux run my-pipeline.crux
   ```

3. Or generate a pipeline that uses plugins:

   ```bash
   crux plan --goal "create a GitHub issue for each TODO"
   ```

## Plugin Protocol

Plugins communicate via newline-delimited JSON on stdin/stdout.

### Declare (host -> plugin)

Request:

```json
{ "method": "Declare" }
```

Response:

```json
{
  "status": "Declare",
  "data": {
    "handlers": [
      {
        "name": "github::create_issue",
        "description": "Create a GitHub issue"
      }
    ]
  }
}
```

#### Declaring a result type

A handler may add an `output_schema` to describe the shape of a successful
result. The host lifts it into the step's typed contract, so the compiler can
check consumers statically instead of treating the output as `Dynamic`:

```json
{
  "status": "Declare",
  "data": {
    "handlers": [
      {
        "name": "github::list_labels",
        "description": "List labels in a repository",
        "output_schema": {
          "type": "array",
          "definition": { "items": { "type": "string" } }
        }
      }
    ]
  }
}
```

Each schema level is a `type` tag with its payload under `definition`, and a
variant that carries fields nests one level deeper:

```json
{
  "type": "array",
  "definition": {
    "items": {
      "type": "object",
      "definition": {
        "properties": {
          "name": { "schema": { "type": "string" }, "required": true }
        }
      }
    }
  }
}
```

A property's `required` flag defaults to `false`, and an object schema's
`properties` defaults to empty, so both can be omitted when you do not need
them.

The field is optional and additive, so plugins that omit it still load. An
undeclared handler keeps a `Dynamic` output: that accepts any value but cannot
be structurally validated, so a `for_each` over such a step reports a
dynamic-boundary diagnostic rather than type-checking.

A schema that is not well-formed -- an empty union, for example -- is rejected
when the plugin loads, not midway through a run. Declaring a schema also makes
the host verify the plugin's actual output against it and fail the step on a
mismatch.

Handlers may also declare `input_schema` and `confidence` (`never`,
`optional`, or `always`) alongside `output_schema`:

```json
{
  "status": "Declare",
  "data": {
    "handlers": [
      {
        "name": "github::list_labels",
        "description": "List labels in a repository",
        "input_schema": { "type": "object", "definition": {} },
        "output_schema": {
          "type": "array",
          "definition": { "items": { "type": "string" } }
        },
        "confidence": "never"
      }
    ]
  }
}
```

With all three fields a plugin step satisfies the same complete-contract gate
as a built-in handler under `--strict`. Omitting them keeps the permissive
behavior: the step is `Dynamic` and strict mode reports an incomplete contract.

#### Protocol version

A `Declare` response may report the protocol version and capabilities:

```json
{
  "status": "Declare",
  "data": {
    "version": { "major": 1, "minor": 1 },
    "capabilities": ["streaming"],
    "handlers": [{ "name": "echo::reflect", "description": "Returns input" }]
  }
}
```

Both fields are optional and additive: a plugin that omits them is treated as
protocol 1.0. The host rejects a plugin whose **major** version differs from its
own; minor versions are compatible. The current version is `PROTOCOL_VERSION` in
`crates/crux-plugin/src/protocol.rs`.

### Invoke (host -> plugin)

Request:

```json
{
  "method": "Invoke",
  "params": {
    "handler": "github::create_issue",
    "input": { "title": "Bug report", "body": "..." }
  }
}
```

Success response:

```json
{
  "status": "InvokeOk",
  "data": { "output": { "id": 42, "url": "..." } }
}
```

Error response:

```json
{
  "status": "InvokeErr",
  "data": { "error": "authentication failed" }
}
```

### Shutdown (host -> plugin)

Request:

```json
{ "method": "Shutdown" }
```

Response:

```json
{ "status": "ShutdownAck" }
```

## Lifecycle and restarts

A loaded plugin moves through these states (readable via `PluginHost::lifecycle`):

| State      | Meaning                                                            |
| ---------- | ------------------------------------------------------------------ |
| `Startup`  | Spawned, handshake/declare not finished                            |
| `Running`  | Declared and accepting invocations                                 |
| `Draining` | Reload in progress: in-flight calls finish, new calls are rejected |
| `Failed`   | Process died or restart attempts were exhausted                    |
| `Shutdown` | Terminal: the plugin was shut down                                 |

If a subprocess dies during an invocation, the host restarts it and retries
transparently, up to three restart attempts per plugin. After that the plugin
stays `Failed` and calls return `PluginError::RestartExhausted`.

## Reloading

- `PluginHost::reload_plugin(name)` drains in-flight calls, restarts the
  subprocess, and re-reads its declarations (a reload may change a plugin's
  handler set).
- `PluginHost::reload_changed()` compares each plugin binary's length and
  modification time with the values captured at load, and reloads the ones that
  changed -- an in-place rebuild or reinstall is picked up without restarting
  the host.

## Sandbox policy

A plugin entry may declare a sandbox policy:

```toml
[[plugin]]
name = "github"
path = "crux-github"
sandbox = { env_allow = ["HTTPS_PROXY"], network = "deny", fs_allow = ["/tmp/work"] }
```

| Field           | Enforcement                                                                                                       |
| --------------- | ----------------------------------------------------------------------------------------------------------------- |
| `env_allow`     | Enforced by the host: the child environment is cleared and only manifest `env` plus allowlisted variables are set |
| `network`       | `deny` is enforced on macOS via `sandbox-exec` (Seatbelt); advisory on other platforms                            |
| `fs_allow`      | When non-empty, writes are confined to these paths on macOS; reads stay unrestricted. Advisory elsewhere          |
| `max_memory_mb` | Advisory -- forwarded to the plugin for self-enforcement                                                          |

The resolved policy is always passed to the plugin as `CRUX_SANDBOX_POLICY`
(JSON), so a plugin can tighten its own behavior even where the host cannot.

## Writing a Plugin

A plugin is any binary that:

1. Reads newline-delimited JSON from stdin
2. Writes newline-delimited JSON to stdout
3. Handles `Declare`, `Invoke`, and `Shutdown` methods

See `crates/crux-plugin/tests/host.rs` and `crates/crux-plugin/tests/bridge.rs`
for working examples.

## Handler Naming

Plugin handlers use `namespace::action` format:

- `github::create_issue`
- `slack::post_message`
- `linear::create_ticket`
- `jira::transition_issue`

The namespace comes from the `name` field in `plugins.toml`.
