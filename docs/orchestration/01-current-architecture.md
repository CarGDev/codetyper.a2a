# Current architecture

## Problem

Several agents (opencode sessions, headless or interactive Claude Code turns) need to hand work to each other,
report back, and survive restarts and context loss, without a model having to remember operational state itself.

## Why it matters

If task identity, requester, retries and questions live only in a model's context, they are lost on compaction,
on a session restart, or whenever two agents run concurrently. The harness has to own that state so the model only
has to reason about the work.

## Current behavior

The engine is now layered: transports parse arguments and establish who is calling; the domain API decides what is
allowed and changes state; the persistence API is the only code that runs SQL.

- **Transports** (`src/hub/server_exec.rs`, `server_ask.rs`, `server_recover.rs`, `server_artifacts.rs`,
  `server_views.rs`, `server_wait.rs`) are MCP adapters: they read arguments, build a `Caller`, and call one domain
  command or query. A test (`tests/unit/store/tests.rs:transports_and_domain_code_hold_no_sql`) checks these 13 files
  literally contain no SQL call.
- **Domain API** (`src/domain/`): `commands.rs` (+ `commands_questions.rs`, `commands_recovery.rs`) changes state;
  `queries.rs` reads it; `verification.rs` holds task contracts and the verification engine. Pure rules
  (`failure`, `results`) are re-exported from `src/hub/`.
- **Persistence API** (`src/store/`): `store::transaction` (`BEGIN IMMEDIATE`, 3 busy retries, `src/store/mod.rs:135`),
  `StoreError`, typed ids (`TaskId`, `ExecutionId`, `ContextId`, `AgentName`, `QuestionId`). New repositories:
  `tasks`, `reports`, `notifications`, `events`, `checkpoints`, `contracts`, `metrics`; re-exported as `store::*`:
  `executions`, `questions`, `requirements`, `artifacts`, `messages`, `capabilities`, `agents` (the files were not
  moved, on purpose, to avoid restructuring).
- **Hub**: an MCP stdio server, one process per host connection (`codetypera2a hub`), code under `src/hub/`. Every
  hub process opens the same SQLite WAL file, `~/.codetypera2a/hub.db`. Tool calls are dispatched through
  `dispatch` in `src/hub/server.rs:185-219`, which matches the tool name to a handler.
- **Dispatcher**: one background process system-wide (single instance via a lock file), polling every
  `DISPATCH_POLL_MS` (default 3000 ms). Code under `src/dispatcher/`. A tick runs 12 isolated stages, in this exact
  order (`src/dispatcher/tick_stages.rs:89-104`): continue, dependencies, assignee nudges, recovery, verification,
  questions, unacknowledged results, pending requesters, requester nudges, failed turns, lease sweep, usage feed.
  Each stage is wrapped in `guarded` (`tick_stages.rs:120-128`), which catches a panic and rolls back any open
  transaction, so one poisoned row or stage can never stop the lease sweep from running.
- **Backends**: the `Backend` trait (`src/dispatcher/backend.rs:58-148`) is the seam between the dispatcher's state
  machine and the runtime that actually runs an agent. `OpencodeBackend` talks to the running `opencode api`
  server's HTTP endpoints. `ClaudeBackend` (`src/dispatcher/claude_backend.rs`) runs headless `claude -p` turns, or
  types into a registered tmux pane for an interactive session. Both implement `last_reply` and `granted_tools`.
- **Operator views**: `oc status`, `oc trace` (`src/launcher/oc.rs`), `oc graph` (`src/graph/`), `codetypera2a inbox`
  (`src/inbox/`), `codetypera2a questions` (`src/hub/operator_view.rs:216`), `codetypera2a metrics`
  (`operator_view.rs:135`, backed by `src/store/metrics.rs`), `codetypera2a backup`/`restore`
  (`src/hub/recovery_cli.rs`). Every operator view opens the database read-only (or, for backup/restore, through a
  checked snapshot) and can never silently overwrite an in-use file.

## Diagram

```mermaid
flowchart TB
    subgraph Agents
        O[Orchestrator session]
        W[Worker session]
    end
    subgraph Hub[Hub process]
        T[Transports: server_exec, server_ask, server_recover, server_artifacts, server_views, server_wait]
        L[Legacy handlers: send_message, update_task, claim_task, cancel_task, heartbeat_task, inbox, list_tasks]
        D1[src/domain: commands, commands_questions, commands_recovery, queries, verification]
        S1[src/store: transaction, tasks, reports, notifications, events, checkpoints, contracts, metrics]
    end
    DB[(SQLite WAL hub.db)]
    DI[Dispatcher: 12 tick stages]
    subgraph Backends
        OC[OpencodeBackend HTTP API]
        CL[ClaudeBackend headless turns and tmux panes]
    end
    OV[Operator views: oc status/trace/graph, inbox, questions, metrics, backup, restore]

    O -- MCP stdio tool calls --> T
    O -- MCP stdio tool calls --> L
    W -- MCP stdio tool calls --> T
    T --> D1
    D1 --> S1
    L --> DB
    S1 --> DB
    DI -- polls every DISPATCH_POLL_MS --> DB
    DI --> OC
    DI --> CL
    OC --> W
    CL --> W
    OV -- read only --> DB
```

## Implementation details

Schema v10 now holds the whole target data model, not just the executions/reports/instructions/capabilities subset:
`src/hub/migrations_v10.rs` (those four tables plus the state-syncing trigger), `migrations_v10_model.rs` (22 more
tables and 50 added columns from the supplied DBML, plus amendments it lacked), `migrations_v10_sync.rs` (19
triggers that mirror the JSON columns into the normalized rows, plus backfill). It is still one unreleased schema
version, additive only. The 24 MCP tools below are the hub's whole tool-dispatch surface; the allow-list in
`src/targets/allow.rs:9-34` is tied to the hub's own catalog by a test, so a target can never grant more.

| Tool               | Handler file                                                    |
| ------------------ | --------------------------------------------------------------- |
| register_agent     | `src/hub/server_sessions.rs`                                    |
| list_agents        | `src/hub/server_sessions.rs`                                    |
| send_message       | `src/hub/server_send.rs`                                        |
| inbox              | `src/hub/server_tasks.rs`                                       |
| get_task           | `src/hub/server_tasks.rs` (views via `src/hub/server_views.rs`) |
| list_tasks         | `src/hub/server_tasks.rs`                                       |
| update_task        | `src/hub/server_tasks.rs`                                       |
| claim_task         | `src/hub/server_tasks.rs`                                       |
| heartbeat_task     | `src/hub/server_lease.rs`                                       |
| cancel_task        | `src/hub/server_tasks.rs`                                       |
| get_current_task   | `src/hub/server_exec.rs`                                        |
| report_task_result | `src/hub/server_exec.rs`                                        |
| ask_question       | `src/hub/server_ask.rs`                                         |
| answer_question    | `src/hub/server_ask.rs`                                         |
| get_questions      | `src/hub/server_ask.rs`                                         |
| retry_task         | `src/hub/server_recover.rs`                                     |
| reassign_task      | `src/hub/server_recover.rs`                                     |
| ack_event          | `src/hub/server_recover.rs`                                     |
| publish_artifact   | `src/hub/server_artifacts.rs`                                   |
| get_artifact       | `src/hub/server_artifacts.rs`                                   |
| wait_for_answer    | `src/hub/server_wait.rs`                                        |
| wait_for_tasks     | `src/hub/server_wait.rs`                                        |
| create_checkpoint  | `src/hub/server_exec.rs`                                        |
| verify_task        | `src/hub/server_exec.rs`                                        |

## Failure scenarios

- A single tick stage fails or panics: the error (or panic message) is logged at most once per minute per distinct
  message (`tick_stages.rs:19-54`), and the remaining 11 stages still run.
- A panic that leaves an open transaction: `recover_connection` rolls it back, and if the rollback itself fails,
  the database connection is reopened, rather than leaving every later stage stuck.
- Two hub processes racing: both share one SQLite WAL file; the fence (`src/hub/executions.rs:213-237`) and
  version compare-and-swap (`src/store/tasks.rs:82-114`) reject a stale write rather than silently overwriting one.
- A busy database under `store::transaction`: up to 3 retries with a growing wait, then a reported error, never an
  unbounded wait (`src/store/mod.rs:135-160`, tested by `tests/unit/store/tests.rs`).

## Verification

Covered indirectly by the whole test suite (49 test binaries, 1,522 tests, 0 failed at the time of this work;
`cargo fmt --check` and `cargo clippy --all-targets` clean). The layering itself is enforced by
`tests/unit/store/tests.rs::transports_and_domain_code_hold_no_sql` (the 13 transport/domain files hold zero SQL calls)
and `::direct_sql_does_not_spread` (a ratchet: the legacy hub handlers may run at most 26 SQL statements combined,
the dispatcher at most 64; the count may only go down). The tick-stage isolation has direct tests in
`tests/unit/dispatcher/tick_stages_tests.rs` (error-log rate limiting). The allow-list/catalog tie is checked by a test in
`tests/unit/targets/allow_tests.rs`.

## Known limitations

- The migration to the persistence API is PARTIAL by design: `send_message`, `update_task`, `claim_task`,
  `cancel_task`, `heartbeat_task`, `inbox`, `list_tasks`, the session registry, and the dispatcher's delivery
  stages still run SQL directly. Moving them behind `store` is future work, not done in this line.
- No harness daemon separate from the dispatcher, no REST/HTTP API, no SSE/WebSocket event stream, no remote
  workers, and no database provider other than SQLite exist. The dispatcher remains the one background process.
- The opencode message shape `src/opencode/reply.rs` reads from is UNVERIFIED against a live opencode server; an
  unexpected shape answers "cannot tell", never a wrong reply.
- No end-to-end run with real opencode and Claude Code sessions was performed; the mandatory 23-step scenario is
  exercised at the hub level only (`tests/unit/hub/server_workflow_tests.rs`).
- tmux pane behavior (`tests/unit/dispatcher/wake_tests.rs`, `wake_busy_tests.rs`) is exercised by tests that skip themselves when
  tmux is not installed, so it is not proven in every environment.
