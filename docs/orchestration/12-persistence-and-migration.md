# Persistence and migration (schema v10)

## Problem

The orchestration engine needs execution attempts, typed results, canonical requirements, capability reports,
acceptance criteria, checkpoints, and the whole normalized model the user specified (a 33-table target DBML) stored
durably, without breaking a v9 binary that might still open the same file, and without losing any row already in
it, and while every existing reader of the task's JSON columns keeps working unchanged.

## Why it matters

The hub is one SQLite WAL file shared by every hub process and the dispatcher. A migration that is not atomic, not
re-checked under concurrency, or that rebuilds data instead of adding to it, can corrupt the only copy of every
task, question and event the system has. v10 is additive-only, in three parts, so upgrade risk stays as low as a
schema change of this size can be, and the existing readers (the hub, the dispatcher, `oc graph`/`oc trace`,
`inbox`, the opencode and Claude plugins) are never forced to change on the same day as the schema.

## Current behavior

Schema v10 is built in three files, run in order by `upgrade_v9_to_v10` (`src/hub/migrations_v10.rs:159-168`):

1. **`src/hub/migrations_v10.rs`** — execution attempts, typed results, requirements, capabilities, the state
   trigger (unchanged in shape from the pre-orchestration release).
2. **`src/hub/migrations_v10_model.rs`** — 22 more tables and 50 added columns: the rest of the target model.
3. **`src/hub/migrations_v10_sync.rs`** — 18 triggers plus a decision trigger, and the one-time backfill.

v10 is still **one** schema version; it has not shipped yet (unreleased), and both parts run identically on a fresh
database and on an upgrade, so the two can never drift apart.

### What v10 part 1 adds

Four tables, no table dropped or renamed, twenty columns added to three existing tables
(`src/hub/migrations_v10.rs:26-138`): `task_executions` (one row per attempt), `task_reports` (one row per
`report_task_result` call, payload as JSON), `instructions` (requirements, four scopes), `agent_capabilities`
(declared, denied, reported); `tasks` gains `current_execution_id`, `not_before`, `required_capabilities`,
`capability_policy`; `task_questions` gains `execution_id`, `category`, `authority`, `options`, `recommended`,
`context`, `mechanism`, `native_id`, `dedup_key`, `resolution`, `delivered_at`; `nudges` gains `acknowledged_at`,
`resolved_at`, `resolution`, `reminders`; `events` gains `execution_id`. A trigger, `trg_task_state_to_execution`
(`src/hub/migrations_v10.rs:95-113`), fires `AFTER UPDATE OF state ON tasks` and maps the task's new state onto its
current execution's `state`; it only touches an execution that has not already ended, so an ended execution is
never revived.

### What v10 part 2 adds (the target model)

`migrations_v10_model.rs` brings in the rest of the supplied 33-table DBML, as 22 tables
(`TABLE_NAMES`, `src/hub/migrations_v10_model.rs:381-404`) and 50 added columns (`COLUMNS`, lines 298-357):
`workspaces`, `agent_versions`, `skills`, `agent_skills`, `context_sessions`, `messages`, `message_parts`,
`task_subscriptions`, `delivery_attempts`, `message_receipts`, `artifacts`, `artifact_versions`, `artifact_parts`,
`task_report_files`, `task_report_evidence`, `task_report_blockers`, `decisions`, `context_summaries`,
`model_usage`, `tool_executions`, plus two amendments not in the DBML: `execution_checkpoints` and `task_criteria`.
Columns added to pre-existing tables include `agents.id` (unique, nullable — the agent stays keyed by `name`),
`contexts.workspace_id`/`owner_agent_id`/routing fields, `sessions.agent_version_id`/`workspace_id`, `tasks.title`,
`idempotency_key`, `deadline_at`, `canceled_at`, `repairs`, a full lease mirror on `task_executions` (`claimed_by`,
`lease_token`, `lease_expires_at`, `heartbeat_at`, `dispatch_attempts`), `nudges.id`/`event_id`/`message_id`, and
`events.event_uuid`/`causation_event_id`/`idempotency_key`/`recorded_at`.

### How the normalized rows are kept in step (HOW IT IS KEPT IN STEP)

The JSON columns `tasks.history`, `tasks.status_message` and `tasks.artifacts` remain the write path of every
existing writer and reader. **18 triggers** (`TRIGGER_NAMES`, `src/hub/migrations_v10_sync.rs:48-67`) plus one more
installed separately mirror them into the normalized rows:

Each entry: trigger(s) — fires on — keeps in step.

- `trg_agents_ai`, `trg_agents_card` — insert/update of `agents.card` — `agents.id`, `description`, `mode`,
  `source`.
- `trg_sessions_ai` — insert on `sessions` — workspace, `agent_version_id`, `previous_session_id`.
- `trg_tasks_ai` — insert on `tasks` — workspace, context owner/root, `request_message_id`, `title`, messages
  from `history[0]`, the requester's subscription and `context_sessions` row.
- `trg_tasks_history`, `trg_tasks_status_message`, `trg_tasks_canceled`, `trg_tasks_lease` — update of
  `history`/`status_message`/`state`/lease columns on `tasks` — `messages`+`message_parts`; `status_message_id`;
  `canceled_at`; the execution's lease mirror.
- `trg_executions_ai`, `trg_executions_released`, `trg_executions_session` — insert/state/session change on
  `task_executions` — `lease_token`/`agent_version_id`; `released_at`/`release_reason`; an assignee
  `context_sessions` row.
- `trg_contexts_metadata` — update of `contexts.metadata` — routing fields.
- `trg_events_ai`, `trg_events_usage` — insert on `events` — `event_uuid`/`recorded_at`/`correlation_id`/
  `causation_event_id`; a `model_usage` row (estimated vs. billed by `cost_source`).
- `trg_nudges_ai`, `trg_nudges_attempt`, `trg_nudges_receipt` — insert/status/ack change on `nudges` —
  `id`/`message_id`/`event_id`/`target_agent_id`; a `delivery_attempts` row; a `message_receipts` row.
- `trg_reports_ai` — insert on `task_reports` — `task_report_files`/`evidence`/`blockers` child rows.
- `trg_questions_answered` (installed separately) — `task_questions.state` to `answered` — a `decisions` row.

Artifacts are versioned by `src/hub/artifacts.rs` (`sync`, `add_version`), called by every writer that publishes an
artifact (`report_task_result`, `publish_artifact`) and by the migration's one-time backfill (`sync_all`).
Nothing is dropped: a message's fields with no column of their own are kept in `messages.metadata`
(`json_remove(h.value, '$.parts')` at insert, `src/hub/migrations_v10_sync.rs:20`); a part that is not plain text
keeps its whole JSON in `message_parts.content`.

### The backfill

`backfill()` (`src/hub/migrations_v10_sync.rs:216-277`) fills every row that existed before the model did: it
derives workspaces from every `directory`/`from_directory` seen on `sessions` and `tasks`, fills `contexts`'
workspace/owner/root-task columns, derives `tasks.request_message_id`/`title`, `UPDATE tasks SET history = history`
on every task so its trigger-written messages appear once, recreates `task_subscriptions` and `context_sessions`,
backfills `events.event_uuid`/`correlation_id`, `model_usage` from every prior `usage` event, `delivery_attempts`
from every prior nudge, and one `decisions` row per already-answered question. Every statement only fills what is
still missing (`WHERE ... IS NULL`, `INSERT OR IGNORE`), so running it again changes nothing — `UPDATE x = x` is
how a row is put through its own trigger without otherwise changing it.

### What is deliberately NOT done (the staged cutover, not started)

- **Legacy columns are kept**, so every reader of them (the dispatcher, `oc graph`, `oc trace`, `inbox`, the
  opencode and Claude plugins) is not forced to change on the same day as the schema: `tasks.history`/`artifacts`/
  `status_message` stay JSON; `tasks.from_agent`/`to_agent` stay names, not ids; `agents` stays keyed by `name`
  with `id` added as a nullable, unique companion; `sessions` stays keyed by `key`. New tables that reference an
  agent use `agents.id`; old tables keep name references.
- `nudges.key` stays the primary key (`nudges.id` added, unique, nullable until the trigger fills it);
  `delivery_attempts.nudge_id`/`message_receipts.nudge_id` hold the key, not `nudges.id`; `nudges.event_id` is
  nullable, not `NOT NULL` as the target DBML wants; `context_sessions.session_id` holds the runtime's own session
  id text, not a foreign key; `ingest_offsets` keeps its `(source, path)` key with `session_id` added, not a
  re-key; `task_questions` keeps `asked_by`/`answered_by` as names, with message-id columns added alongside;
  `task_reports` keeps the whole payload as JSON **in addition to** the normalized child rows.
- Dropping the JSON columns and re-keying `agents`/`sessions` by id is the remaining cutover, and it is **not
  done** in this release: it is a later, separate schema version with its own backup and shape tests.

## Diagram

```mermaid
erDiagram
    tasks ||--o{ task_executions : current_execution_id
    tasks ||--o{ task_reports : task_id
    tasks ||--o{ task_criteria : task_id
    tasks ||--o{ instructions : task_id
    tasks ||--o{ task_questions : task_id
    tasks ||--o{ messages : task_id
    tasks ||--o{ artifacts : task_id
    tasks ||--o{ execution_checkpoints : task_id
    tasks }o--|| contexts : context_id
    tasks }o--|| workspaces : "directory (by trigger)"
    task_executions ||--o{ task_reports : execution_id
    task_executions ||--o{ task_questions : execution_id
    task_executions ||--o{ events : execution_id
    messages ||--o{ message_parts : message_id
    artifacts ||--o{ artifact_versions : artifact_id
    artifact_versions ||--o{ artifact_parts : artifact_version_id
    task_reports ||--o{ task_report_files : report_id
    task_reports ||--o{ task_report_evidence : report_id
    task_reports ||--o{ task_report_blockers : report_id
    nudges ||--o{ delivery_attempts : "key = nudge_id"
    nudges ||--o{ message_receipts : "key = nudge_id"
    task_questions ||--o{ decisions : question_id
    events ||--o{ model_usage : event_id
    agents ||--o{ agent_versions : agent_id
    agent_versions ||--o{ agent_skills : agent_version_id
    agent_capabilities }o--|| agents : agent

    task_executions {
        text id PK
        text task_id FK
        int attempt
        text state
        text failure_code
    }
    task_criteria {
        text id PK
        text task_id FK
        text kind
        text status
    }
    instructions {
        text id PK
        text scope
        text content
        int active
    }
```

## Implementation details

The migration procedure that carries v10 (`src/hub/migrations.rs:326-412`, unchanged in shape since v2, now also
running `upgrade_v9_to_v10`): read `user_version` (refuse a newer file outright, lines 346-351; a file already at
10 does nothing); sweep stale temporary snapshot files left by a crashed process; take a backup of the pre-upgrade
version (below); `PRAGMA foreign_keys = OFF`, `BEGIN IMMEDIATE`; re-read `user_version` **inside** the transaction
so a second process that already migrated it commits a no-op (lines 374-378) — this is what lets several hub
processes start at once safely; run every pending step, finishing with `upgrade_v9_to_v10`, set
`PRAGMA user_version = 10`; `COMMIT`, or on any error `ROLLBACK` and return `"database migration failed: ..."`.

**Backup.** Before the transaction, `backup::backup` snapshots the file at its pre-upgrade version with
`VACUUM INTO` (`snapshot_into`, which also flushes the target), writes it under a unique temporary name, re-checks
the snapshot's own `user_version` to detect a concurrent migration, and publishes it with a hard link (falling
back to rename) so a crash never leaves a truncated file mistaken for a backup. The published name is
`<db>.bak-v<from>`, for example `hub.db.bak-v9`. An existing backup of that version is never overwritten.

**Manual rollback, step by step:** the migration already wrote `hub.db.bak-v9` automatically (above), so: (1) stop
every hub and dispatcher process of the home (`oc stop`); (2) move `hub.db`, `hub.db-wal` and `hub.db-shm` aside
together; (3) copy `hub.db.bak-v9` to `hub.db` (copy, so the backup survives); (4) check
`sqlite3 -readonly hub.db 'PRAGMA integrity_check; PRAGMA user_version'`; (5) start the binary matching that
version — a newer binary migrates the restored file again on start.

**The new `backup`/`restore` commands (`src/hub/recovery_cli.rs`).** Independent of the automatic pre-migration
snapshot, an operator can take and restore a checked snapshot at any time:

- `codetypera2a backup [--to <dir>]` (`run_backup`, `src/hub/recovery_cli.rs:115-135`) opens the live database
  read-write, snapshots it with `VACUUM INTO` into `hub-<UTC time>-v<schema>.db` next to it (or in `<dir>`), then
  re-opens the snapshot read-only and runs `PRAGMA integrity_check`; a snapshot that fails is deleted and the
  live database is never touched (`backup_to`, lines 35-60).
- `codetypera2a restore <file> [--yes]` (`run_restore`, lines 137-167) is a **dry run unless `--yes`** (prints
  what it would do and exits 0, line 153-156); it refuses outright while any dispatcher of the home is registered
  (`plan_restore`, lines 66-92, counts `dispatcher::registered()`); it refuses a snapshot that fails its own
  integrity check, or one from a schema newer than this binary knows. With `--yes` it moves the live `hub.db` (and
  `-wal`/`-shm`) aside as `<db>.replaced-<time>` — never deleting them — then copies the snapshot into place and
  re-checks its integrity (`restore`, lines 95-113).

**Integrity.** `migrations_v10_tests.rs` checks `PRAGMA foreign_key_check` is clean after upgrade and that invalid
rows (a `task_executions.state` outside the `CHECK` list, for example) are refused by the DDL itself rather than
silently stored.

## Failure scenarios

| Scenario                                                    | Behavior                                                                 |
| ----------------------------------------------------------- | ------------------------------------------------------------------------ |
| Two hub processes start against the same fresh v9 file      | Only one runs the DDL; the other's re-read sees 10, no-op.               |
| A backup cannot be taken (disk full, permissions)           | The migration does not start; the error is returned.                     |
| The DDL fails partway (e.g., a column add errors)           | `ROLLBACK`; the file stays at its pre-migration version.                 |
| A file from a newer binary is opened by this one            | Refused outright, no write attempted.                                    |
| `codetypera2a restore` run without `--yes`                  | Dry run: prints the plan, touches nothing, exit 0.                       |
| `codetypera2a restore` run while a dispatcher is registered | Refused: "stop them first".                                              |
| A snapshot fails `PRAGMA integrity_check`                   | `backup` deletes it; `restore` refuses it before touching the live file. |

## Verification

- `tests/unit/hub/migrations_v10_tests.rs:261` —
  `an_upgraded_database_has_the_shape_of_a_fresh_one_and_the_upgrade_can_run_again`.
- `tests/unit/hub/migrations_v10_tests.rs:273` —
  `an_old_task_gets_its_execution_on_first_use_and_the_trigger_keeps_it_in_step`.
- `tests/unit/hub/migrations_v10_tests.rs:321` — `invalid_rows_are_refused_and_new_rows_go_with_their_task`.
- `tests/hub_schema.rs:74` — `fresh_database_is_v10_with_every_table`.
- `tests/hub_schema.rs:173` — `v1_database_is_migrated_and_keeps_its_rows`.
- `tests/hub_schema.rs:239` — `v5_database_drops_derived_claude_rows_and_their_offsets_and_keeps_the_rest`.
- `tests/unit/hub/recovery_cli_tests.rs` —
  `a_backup_is_a_checked_snapshot_and_a_restore_brings_it_back_keeping_what_it_replaces`,
  `a_file_that_is_not_a_sound_database_or_is_from_a_newer_build_is_never_restored`.
- `tests/unit/hub/migrations_v10_tests.rs:133` — `what_a_v9_file_held_as_json_is_also_there_as_rows_after_the_upgrade`
  (messages including one without an id, an unknown field kept, a non-text part kept, invalid `status_message`
  JSON tolerated, workspace, context owner, subscription, artifact version and part, a decision from an old answer,
  nudge ids, a delivery attempt, an event uuid, model usage with actual vs. estimated cost, JSON columns untouched,
  re-run adds nothing).
- Not covered by an automated test: the manual restore procedure (steps 2-6 above) is not exercised by a test that
  stops real processes and swaps real files; concurrent migration under real multi-process contention is tested
  with injected, not real, concurrency.

## Known limitations

- The schema cutover is not done: `tasks.history`/`artifacts`/`status_message` stay JSON, `agents`/`sessions` stay
  keyed by name, and `nudges` has no mandatory `event_id`. Every reader of those columns would need to change on
  the same day as a cutover, which is why it is staged rather than done in one step.
- `task_reports.payload` is JSON duplicated into normalized child rows; querying across reports by a specific
  field not already pulled into a child table still needs `json_extract`.
- The automatic pre-migration backup and the new `backup`/`restore` commands are two different code paths
  (`src/hub/backup.rs` vs. `src/hub/recovery_cli.rs`) that both call `snapshot_into`; they were not
  cross-verified against each other beyond both being independently tested.
- The manual restore procedure for the automatic `.bak-v9` snapshot has not been rehearsed end to end with real
  processes stopped and real files swapped.
