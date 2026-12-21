# Concurrency and execution safety

## Problem

Several hub processes (one per MCP connection), one dispatcher and several agent sessions all read and write one
SQLite file. A stale worker — one that kept running after its task was retried, reassigned, or taken by another
claimant — must never be able to change a task it no longer owns, two writers must never silently overwrite each
other, and a check command or a bounded wait must never hold a lock the whole system needs.

## Why it matters

Without fencing, a worker whose lease expired and was re-dispatched could still call `report_task_result` after the
new attempt already finished, overwriting a correct result with a stale one. Without atomic claims, two agents
racing for the same `submitted` task could both believe they own it. Without single-writer discipline, two
concurrent writers could corrupt the file instead of one of them waiting; and a transaction held open while the
hub waits on a model, a person, or a minutes-long shell command would starve every other caller.

## Current behavior

**`store::transaction` and busy handling.** The one place every write goes through is `store::transaction`
(`src/store/mod.rs:135-160`): it issues `BEGIN IMMEDIATE` itself, so the write lock is taken up front instead of
being discovered mid-way; a database reported `SQLITE_BUSY`/`SQLITE_LOCKED` is retried up to `BUSY_RETRIES` (3)
times with an increasing sleep (`BUSY_WAIT * attempt`, `is_busy`, lines 123-129, 139-149), then reported as an
error — never retried forever. `work`'s `Ok` commits, its `Err` rolls back. `Hub::tx` (`src/hub/server.rs:151-153`)
is a thin wrapper that delegates straight to `store::transaction`, so every MCP tool handler that mutates state
gets the same busy handling for free.

**Atomic claim.** `claim_task` (`src/hub/server_tasks.rs:295-324`) runs inside `Hub::tx` and updates the row only
`WHERE id=? AND state='submitted' AND claimed_by IS NULL AND (to_agent=? OR to_agent='any')`. Of any number of
concurrent claimants, the `UPDATE` affects exactly one row for exactly one caller; everyone else's `n != 1` turns
into a named refusal.

**Version compare-and-swap, and `tasks::append`'s version guard.** `store::tasks::append`
(`src/store/tasks.rs:82-114`) is the one way a message and a state change are written together: its `UPDATE`
carries `WHERE id = ?10 AND version = ?11` against the `TaskRow` the caller read, and `changed != 1` is reported as
`StoreError::Conflict { what, expected }` (lines 107-113), not silently ignored. Every other state-changing write
that is not a claim conditions the same way (`ask_question`, `report_task_result`'s `expectedVersion`), so a
writer that read a stale version is refused rather than overwriting a newer one.

**The execution fence.** `check_fence` (`src/hub/executions.rs:213-237`) is the mechanism specific to this
engine. A caller may name the `executionId` it believes it is acting for; if that id is not the task's current
attempt, the call is refused: `"stale execution: {claimed} is no longer the current attempt of task {task_id}
(attempt {N} is). Stop working on it and call get_current_task."` If the caller's transport-proven session differs
from the session the current attempt was bound to, it is refused the same way. The fence is used by
`domain::commands::as_assignee` (`src/domain/commands.rs:52-66`), which every assignee command
(`complete_execution`, `register_question`, `publish_artifact`, `create_checkpoint`) calls. `open_next`
(`src/hub/executions.rs:140-154`) releases the old attempt (`state='released'`) before inserting the new one, so
an old attempt can never be mistaken for current again.

**Session binding.** The dispatcher calls `executions::bind_session` (`src/hub/executions.rs:157-170`) at
hand-over (`Dispatcher::note_handover`, `src/dispatcher/followup.rs:82-112`), recording which session the current
attempt was actually delivered to. This is what `check_fence`'s session comparison reads.

**Idempotency keys.** `send_message`'s new-task path (`src/hub/server_send.rs:99-101, 323-340`) checks
`already_sent(from, idempotencyKey)` before creating anything: a second call with the same key from the same
requester returns the existing task with `duplicate: true` instead of a second one (matched by the unique index
`uq_tasks_idempotency` on `(from_agent, idempotency_key)`, `src/hub/migrations_v10_model.rs:361`). `store::events`'
`record_once` (`src/store/events.rs:23-38`) is the general-purpose version: an `INSERT OR IGNORE` keyed by a caller
-supplied idempotency string, backed by the unique index `uq_events_idempotency`
(`src/hub/migrations_v10_model.rs:364`), so a retried write of the same event is a no-op; `complete_execution` uses
it for its own `task_result:{reportId}` key (`src/domain/commands.rs:204-212`) so a retried `report_task_result`
call records the completion event at most once even though the surrounding `already_reported` check (below) is
what actually makes the whole call idempotent.

**Idempotent completion and answers.** `report_task_result` on an already-finished task with the same outcome
checks `reports::already_reported` (`src/store/reports.rs:54-68`) and returns `duplicate: true`, writing nothing
twice (`src/domain/commands.rs:93-108`). The same holds for a repeated `answer_question` (same text twice is a
no-op, a different one is refused, `src/domain/commands_questions.rs:184-192`) and a repeated `ack_event`.

**The same-millisecond acknowledgment rule.** `store::notifications::acknowledge` (`src/store/notifications.rs:
18-39`) takes a `Seen` of `Read` or `Acted`. `Seen::Acted` — an action that itself changes the task (a reply, an
answer, a retry, a reassign) — only ever settles the _notification_ (`nudges.acknowledged_at`/`resolved_at`); it
never touches `tasks.requester_seen_at`. Only `Seen::Read` (an actual read of the task, via `inbox`, `get_task`
under the requester's own name, or `ack_event`) advances `requester_seen_at` (lines 25-29), so a brand-new result
delivered in the same millisecond as the requester's own action can never be mistaken for one already read.

**Bounded waits hold no transaction.** `wait_for_answer` and `wait_for_tasks` (`src/hub/server_wait.rs:21-94`) poll
in a loop on the caller's own MCP connection: each iteration does one short, independent read (`questions::broker
::get`, `store::tasks::sent_in_context`), checks a deadline (`deadline`, lines 13-18: default 20 s, at most 50 s),
and sleeps `POLL` (400 ms, line 10) between iterations — no `BEGIN IMMEDIATE` is ever opened across the sleep, so a
caller waiting for an answer never holds a lock the rest of the system needs. A timeout is a normal answer
(`timedOut: true`), never an error.

**Check commands run outside transactions.** `domain::verification::run_checks` (`src/domain/verification.rs:
259-277`) lists pending check commands, then runs each (`dispatcher::verify_run::run`, which may take up to
`A2A_VERIFY_TIMEOUT_SECS`, default 600 s) with an explicit comment that this happens _outside any transaction_
("a command may take minutes", line 262); only the verdict itself, once the command has returned, is written
inside a short `store::transaction` (lines 265-275).

**SQLite single-writer notes.** The hub relies on SQLite's WAL mode and `BEGIN IMMEDIATE` to serialize writers; a
second writer blocks (subject to `busy_timeout`, then `store::transaction`'s own bounded retries) rather than
racing. No transaction is held open across a call into a backend either: the lease sweep looks up whether an
assignee's session is mid-turn _before_ opening its transaction (`sweep_task_hooked`,
`src/dispatcher/lease_sweep.rs:136-171`, the `between_read_and_change()` hook at line 159, called before
`BEGIN IMMEDIATE` at line 160), because that lookup may itself call out to a backend.

## Diagram

```mermaid
sequenceDiagram
    participant StaleWorker as Stale worker (old execution)
    participant Hub
    participant DB as hub.db

    Note over Hub,DB: Task was retried: open_next released the old execution, opened a new one.
    StaleWorker->>Hub: report_task_result {taskId, executionId: OLD}
    Hub->>DB: store::transaction { check_fence(task, claimed=OLD, session) }
    DB-->>Hub: current execution is NEW, OLD != NEW
    Hub-->>StaleWorker: error: stale execution, attempt N is current. Call get_current_task.
    StaleWorker->>Hub: get_current_task {agent}
    Hub-->>StaleWorker: current task + current execution (NEW)
```

## Implementation details

- `store::transaction` (`src/store/mod.rs:135-160`) is the only place `BEGIN IMMEDIATE`/`COMMIT`/`ROLLBACK` is
  issued for the domain layer and for `Hub::tx`; every tool handler that mutates state calls it, so a failure
  partway through a handler always rolls back.
- `sweep_task` runs the same pattern for the dispatcher's own lease sweep: read outside a transaction, decide,
  then one task's `BEGIN IMMEDIATE` ... `COMMIT`/`ROLLBACK` for the change (`src/dispatcher/lease_sweep.rs:
122-171`); this predates `store::transaction` and still opens the transaction directly (counted by
  `direct_sql_does_not_spread`, document 21).
- `executions::open_next` and `check_fence` do not themselves open a transaction; they are called from inside the
  caller's own transaction, so the release of the old attempt and the insert of the new one are atomic with the
  rest of the recovery decision.

## Failure scenarios

Each entry: scenario — behavior.

- Two agents call `claim_task` on the same `submitted` task at once — exactly one `UPDATE` succeeds; the other
  is told it is already claimed.
- A re-dispatched task's old worker calls `report_task_result` with the old `executionId` — refused by
  `check_fence`; told to call `get_current_task`.
- Two callers read the same task and both try `tasks::append` — the first commits and bumps `version`; the
  second affects 0 rows and is reported as `StoreError::Conflict`.
- A database stays busy past `BUSY_RETRIES` attempts — `store::transaction` returns the SQLite error text; the
  caller is told, never left waiting indefinitely.
- A result is delivered the same millisecond the requester independently replies — `Seen::Acted` settles only
  the notification; `requester_seen_at` is untouched.
- Two completions of the same task are reported with the same outcome — the second is `duplicate: true`;
  nothing is written twice.
- A long check command is running for `verify_task`'s criteria — it runs with no transaction open; only writing
  its verdict takes a short one.

## Verification

- `tests/unit/store/tests.rs` — `a_transaction_commits_everything_or_nothing`,
  `a_busy_database_is_waited_for_a_bounded_time_and_then_reported`,
  `an_append_is_refused_when_the_task_changed_since_it_was_read`,
  `an_event_that_must_exist_once_exists_once_and_a_trace_reads_as_a_chain`.
- `tests/unit/hub/executions_tests.rs:18` — `the_first_attempt_is_opened_once_and_follows_the_task`.
- `tests/unit/hub/executions_tests.rs:39` — `a_new_attempt_releases_the_old_one_which_stays_for_auditing`.
- `tests/unit/hub/executions_tests.rs:58` — `the_fence_refuses_a_stale_attempt_and_a_foreign_session`.
- `tests/unit/hub/server_recovery_tests.rs:316` — `a_stale_execution_cannot_overwrite_the_attempt_that_replaced_it`.
- `tests/unit/hub/server_recovery_tests.rs:381` — `two_workers_claiming_one_task_and_two_completions_stay_consistent`.
- `tests/unit/hub/server_orchestration_tests.rs:89` — `reporting_the_same_completion_twice_is_one_completion`.
- `tests/unit/hub/recover_ops_tests.rs:182` — `acknowledging_marks_the_task_seen_and_its_notifications_received` (the
  `Seen::Read` vs `Seen::Acted` split).
- `tests/unit/dispatcher/verify_run_tests.rs` cover the check-command runner's timeout and output handling, not the
  transaction boundary around it directly.
- Not covered by an automated test: real multi-process contention on the actual `hub.db` file under `busy_timeout`
  pressure (tests exercise the SQL logic against one connection or injected hooks, not concurrent OS processes); a
  dispatcher crash occurring exactly between the lease sweep's pre-transaction backend lookup and its
  `BEGIN IMMEDIATE`; a real check command overlapping a real `BEGIN IMMEDIATE` from another writer for the whole
  duration of its run.

## Known limitations

- The execution fence only has effect when a caller passes `executionId`, or when the transport proves a session
  (opencode's MCP transport carries no per-call session identity, so for opencode callers identity is resolved by
  agent name and project folder unless a session is proven or an `executionId` is passed).
- Agent names in tool arguments are only cryptographically bound under the optional signed-credential gate, which
  is not enabled in this release line (document 14).
- `store::transaction`'s busy retry is bounded (3 attempts, a short fixed backoff): a database under sustained
  write pressure from many processes can still surface a busy error to a caller rather than queuing indefinitely.
