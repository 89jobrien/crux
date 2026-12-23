# crux-task

Project task management for crux: dependency-aware task tracking shared by
agents at runtime and by developers from the `crux-task` CLI.

## Features

| Feature  | Default | Effect                                    |
| -------- | ------- | ----------------------------------------- |
| `redb`   | yes     | Redb-backed storage (`crux-runtime/redb`) |
| `sqlite` | no      | SQLite-backed storage via `rusqlite`      |

## API

`TaskManager` is the entry point, operating on `ProjectTask` values:

- `TaskSpec` -- what to create
- `TaskPatch` -- partial updates
- `TaskFilter` -- query predicates
- `TaskStats` -- aggregate counts
- `Dependency` -- edges between tasks
- `ProjectTaskStatus` -- lifecycle state
- `TaskErr` -- error type

The crate also ships the `crux-task` binary for managing tasks from a terminal.
