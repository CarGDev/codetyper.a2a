# Persistence and domain API

## Problem

The hub's tool handlers used to read arguments, check who was calling, write SQL, and reply, all in one function.
That makes a rule (an authorization check, a budget, a state transition) impossible to reuse from the dispatcher
or a future transport without copying the SQL, and impossible to test without a whole `Hub`. The user's target
architecture is `transports -> domain API -> persistence API -> SQLite`, each layer depending only on the one
below it.

## Why it matters

Without a persistence API, every new feature (checkpoints, acceptance criteria, the capability registry) has
tempted another ad hoc SQL block in a handler file; without a domain API, an authorization rule like "the assignee
cannot verify its own work" would have to be checked again, and could be forgotten, everywhere it matters. Layering
makes the rule exist exactly once, callable from any transport.

## Current behavior

**`src/store/` is the persistence API.** `store::transaction` (`src/store/mod.rs:135-160`) is the one place
`BEGIN IMMEDIATE`/`COMMIT`/`ROLLBACK` is issued for this layer and for `Hub::tx`, with bounded busy retries
(document 13). `StoreError` (`NotFound`, `Conflict{what,expected}`, `Stale`, `Invalid`, `Internal`,
`src/store/mod.rs:34-46`) is what a repository returns instead of a raw `rusqlite::Error` or a bare string, so a
caller can tell "somebody else changed it" from "it is not there" from "the database said no" without parsing a
message. Typed ids (`TaskId`, `ExecutionId`, `ContextId`, `AgentName`, `QuestionId`, lines 75-118) exist so a task
id cannot be passed where an execution id is meant, though most of today's code still passes `&str` (the typed
newtypes are defined but not yet adopted everywhere).

**The repositories.** `src/store/mod.rs:21-30` lists them: `tasks` (`find`, `open_for_agent`, `delegated_by`,
`sent_in_context`, `parent_of`, and `append` — the one way a message and a state change are written together,
guarded by the version the caller read, document 13 — plus `blocked_by`/`dependents`/`children`/`context_tree`),
`reports` (`insert`, `latest`, `already_reported`), `notifications` (`acknowledge` with `Seen::Read`/`Seen::Acted`,
`note_delivery`, `release_for_redelivery`, `unacknowledged`, `mark_unacknowledged`), `events` (`record`,
`record_once`, `workflow_trace`), `checkpoints` (`save`, `latest`, `decisions`), `contracts` (acceptance criteria:
`insert`, `list`, `settle`, `reset`, `pending_commands`, `count_repair`), `metrics` (`collect`); plus, re-exported
rather than moved, the modules that were already repositories before this layering existed: `hub::executions`,
`questions` (and `question_broker`), `requirements`, `artifacts`, `messages`, `capabilities`, and
`agent_registry` (re-exported as `store::agents`). **These files were deliberately not moved** — the user asked to
avoid restructuring — so `store::executions` and `hub::executions` are the same module under two names; callers
are meant to depend on the `store::` name going forward.

**`src/domain/` is the domain API.** `commands.rs` (plus `commands_questions.rs`, `commands_recovery.rs`,
`src/domain/mod.rs:11-17`) holds `resolve_task`, `complete_execution`, `publish_artifact`, `create_checkpoint`
(`commands.rs`); `register_question`, `answer_question` (`commands_questions.rs`); `reopen_task`,
`acknowledge_event` (`commands_recovery.rs`). `queries.rs` holds `open_tasks`, `requirements_of`,
`current_execution`, `delegated`, `latest_report`, `failure_code`, `available_actions`, `summary`, `dependencies`,
`execution_history`, `capability_check`, `context_tree`, `workflow_trace`. `verification.rs` holds the task
contract rules (document 22). Two more pieces are re-exported, not duplicated: `failure` and `results` stay under
`src/hub/` and are re-exported as `domain::failure`/`domain::results` (`src/domain/mod.rs:19`), because they are
pure rules with no persistence dependency of their own.

**Every command checks the caller, then writes.** A command takes an `Authorize` closure (`&dyn Fn(&TaskRow) ->
Result<(), String>`, `src/domain/mod.rs:35`) — the transport's own access check (project scope under a
credential) — and, for assignee actions, calls `as_assignee` (`src/domain/commands.rs:52-66`), which checks
`row.to_agent == caller.agent` and then the execution fence (`executions::check_fence`, document 13) in one place,
reused by `complete_execution`, `register_question`, `publish_artifact`, and `create_checkpoint`. A command is
meant to run inside one `store::transaction`, so its state change, its rows, and its events commit together.

**Transports are adapters with no SQL.** `src/hub/server_exec.rs`, `server_ask.rs`, `server_recover.rs`,
`server_artifacts.rs`, `server_views.rs`, `server_wait.rs` parse arguments, establish the caller (`Hub::caller`,
`src/hub/server_exec.rs:10-21`), and call one domain command or query — nothing else. `Hub::tx`
(`src/hub/server.rs:151-153`) is a one-line delegation to `store::transaction`. `tests/unit/store/tests.rs`'s
`transports_and_domain_code_hold_no_sql` proves this for 13 files by counting `.execute(`/`.execute_batch(`/
`.query_row(`/`.prepare(`/`.query_map(` occurrences and asserting zero.

**The migration is partial, and ratcheted, by design.** `send_message`, `update_task`, `claim_task`,
`cancel_task`, `heartbeat_task`, `inbox`, `list_tasks`, the session registry, and the dispatcher's delivery
stages predate the persistence API and still run SQL directly. `tests/unit/store/tests.rs`'s `direct_sql_does_not_spread`
counts those statements (currently at most 26 in hub handlers, 64 in the dispatcher) and fails the build if either
number grows — so the only way forward is down, one handler migrated at a time, never backward.

## Diagram

```mermaid
flowchart TD
    subgraph Transports
        A1[server_exec.rs / server_ask.rs / server_recover.rs]
        A2[server_artifacts.rs / server_views.rs / server_wait.rs]
        A3["Legacy: send_message, update_task, claim_task, cancel_task, heartbeat_task, inbox, list_tasks"]
        A4[Dispatcher delivery stages]
    end
    subgraph Domain["src/domain (commands + queries + verification)"]
        B1[commands.rs / commands_questions.rs / commands_recovery.rs]
        B2[queries.rs]
    end
    subgraph Persistence["src/store (persistence API)"]
        C1[store::transaction]
        C2["tasks, reports, notifications, events, checkpoints, contracts, metrics"]
        C3["re-exported: executions, questions, requirements, artifacts, messages, capabilities, agents"]
    end
    A1 --> B1
    A1 --> B2
    A2 --> B1
    A2 --> B2
    B1 --> C1
    B2 --> C2
    B2 --> C3
    A3 -. "still direct SQL (ratcheted down)" .-> D[(hub.db)]
    A4 -. "still direct SQL (ratcheted down)" .-> D
    C1 --> D
```

## Implementation details

- `Caller<'a>` (`src/domain/mod.rs:26-31`) is the one shape every command/query takes for "who is calling": the
  agent name, the session the transport proved (if any), and the directory it works in.
- `domain::ack(row)` (`src/domain/mod.rs:58-62`) is the one acknowledgment shape every command answers with:
  identity and state, never stored text — mirroring the catalog's own "replies with the task id, state and
  version, not its text" promise (document 16).
- `domain::hub_note` (`src/domain/mod.rs:51-55`) builds a harness-authored message with a marker field
  (`recover_ops::HUB_MARKER`) that no agent message can set, since an agent's message is built from its own name
  and parts only.

## Failure scenarios

Each entry: scenario — behavior.

- A new handler is written with inline SQL in one of the 13 adapter files —
  `transports_and_domain_code_hold_no_sql` fails the build.
- A legacy handler's SQL grows past its current count — `direct_sql_does_not_spread` fails the build; the
  limit may only go down.
- A command is called without going through `store::transaction` — nothing in the type system prevents this;
  discipline, not a compiler check.
- `as_assignee` is called by a caller that is not the task's assignee — refused before the execution fence is
  even checked.

## Verification

- `tests/unit/store/tests.rs` — `transports_and_domain_code_hold_no_sql`, `direct_sql_does_not_spread`.
- `tests/unit/store/tests.rs` — `a_transaction_commits_everything_or_nothing`,
  `a_busy_database_is_waited_for_a_bounded_time_and_then_reported`,
  `an_append_is_refused_when_the_task_changed_since_it_was_read`,
  `an_event_that_must_exist_once_exists_once_and_a_trace_reads_as_a_chain`,
  `a_context_reads_as_a_tree_of_its_tasks`.
- Every domain command is exercised indirectly through the hub-level tests cited in documents 13, 14, 16, 17 and
  22 (there is no test file under `src/domain/` of its own; the domain layer is tested through its callers).
- Not covered by an automated test: the typed ids (`TaskId`, `ExecutionId`, etc.) being used consistently by new
  code — they exist and compile, but most call sites still pass `&str`; nothing enforces their use.

## Known limitations

- The layering is partial by construction: legacy hub handlers and the dispatcher's delivery stages still hold
  direct SQL, tracked by a ratchet rather than eliminated.
- Re-exported repositories (`executions`, `questions`, `requirements`, `artifacts`, `messages`, `capabilities`,
  `agent_registry`) still live under `src/hub/`; "persistence API" today is partly a re-export, not a full move.
- Typed ids are defined but not required anywhere; a `&str` still works everywhere a `TaskId` would.
- There is no harness daemon, REST API, or remote-worker support on top of this layering yet (document 18, roadmap
  phases 7-11); the layering is a prerequisite for those, not a replacement for building them.
