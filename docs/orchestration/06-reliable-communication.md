# Reliable communication: result routing, delivery, acknowledgment, waits

## Problem

A result or question has to reach its requester even across a dispatcher restart, a session that is mid-turn, or
a requester that never explicitly says "received", while never delivering the same result twice as if it were
new, and while optionally letting a caller wait a bounded time instead of polling.

## Why it matters

"The prompt was sent" is not the same as "the requester knows". Without a distinction between delivery,
acknowledgment and resolution, a result can be sent once and then forgotten by everyone, including the hub.

## Current behavior

### Routing (mostly pre-existing)

The requester is stored at task creation (`tasks.from_agent`, `from_session`, `from_directory`,
`src/hub/server_send.rs`). The dispatcher's "requester nudges" stage (`src/dispatcher/tick_stages.rs::
nudge_requesters`) wakes the requester on `input-required`, `auth-required`, `verifying`, `completed`, `failed`,
`rejected`. Routing is by stored session, then the single live session of the requester in the same project,
never by name alone. A requester with no reachable session gets its nudge parked as `pending` with backoff; the
result itself stays in the hub's inbox regardless.

### Delivery as rows, not just a status column (`src/store/notifications.rs`)

`nudges.status` (claimed/pending/delivered/dead) and the acknowledgment columns on it still exist, but delivery is
now also mirrored into its own table by trigger: `delivery_attempts` gets a row on every nudge status change
(which transport it went out on, which session it reached — `note_delivery`, `notifications.rs:42-54`), and
`message_receipts` gets a row on acknowledgment. The nudge key (`<task id>:<status message id>:<kind>`) remains
the primary identifier; `delivery_attempts.nudge_id` and `message_receipts.nudge_id` hold that key, and
`nudges.event_id` is nullable, both deliberate deviations from the supplied DBML (see `12-persistence-and-
migration.md`).

### Acknowledgment vs resolution (`store::notifications::acknowledge`, `notifications.rs:18-39`)

`Seen::Read` sets `requester_seen_at` on the task and `acknowledged_at` on its nudges, if not already set.
`Seen::Acted` only touches `acknowledged_at`/`resolved_at`/`resolution`, so a result that lands in the same
millisecond as an unrelated action is never mistaken for one already read. `resolution` records free text (for
example "answered", "retried", "escalated to the user").

### Reminders and expiry (`src/dispatcher/followup.rs`)

A delivered, unacknowledged requester nudge older than `A2A_ACK_TIMEOUT_SECS` (default 300 s, `0` = off) is
released for one more delivery, up to `A2A_ACK_REMINDERS` times (default 2, clamped to 10,
`remind_unacknowledged`, `followup.rs:183-222`). After the last reminder, the nudge is marked spent
(`store::notifications::mark_unacknowledged`) and a `notification_unacknowledged` event is recorded; the result
stays in the inbox either way. A separate rule, in the same "questions" tick stage, releases a requester nudge
once more when a question is escalated (see `07-question-broker.md`).

### Restart baseline (`src/dispatcher/stall.rs::baseline`)

On dispatcher start, every already-finished task is marked as if its nudge had already been delivered, so old
results never wake anyone again on their own. The exception: a result that is unread and changed within the last
24 hours is not treated as old, because it may have finished while no dispatcher was running at all.

### Idempotent events (`store::events::record_once`, `src/store/events.rs:23-38`)

An event that must exist at most once, however many times its caller is retried, is recorded with an idempotency
key: `INSERT OR IGNORE ... idempotency_key`. The task-result event uses the key `task_result:<report id>`
(`domain::commands::complete_execution`, `commands.rs:204-213`), so a duplicate completion never doubles the
audit trail even though the outer write is already a no-op. `events::workflow_trace` then reads a task's whole
event chain, each event naming the one that caused it (`causation_event_id`), as a connected trace rather than a
flat log.

### Bounded waits (`src/hub/server_wait.rs`)

An MCP call is answered on the caller's own connection, so a wait holds only that connection and no transaction:
the hub polls every 400 ms and gives up after a limit (`timeoutSecs`, default 20 s, clamped to at most 50 s). A
wait that times out is a normal answer (`timedOut: true`), never an error; the thing waited for still arrives as
a prompt when it happens, independent of whether anyone was waiting.

- `wait_for_answer {questionId, timeoutSecs?}`: polls until the question is no longer `open`, returning its state,
  answer and resolution.
- `wait_for_tasks {agent, taskIds[] | contextId, timeoutSecs?}`: polls until every named task (or every task the
  caller sent in a context, at most 50) has left `submitted`/`working`; returns `ready` and `pending` lists.

### Delivery guarantee

Delivery is at-least-once; consumers are idempotent: a duplicate report, a duplicate answer, a duplicate
`ack_event`, and a duplicate `wait_for_*` call are all no-ops or safe re-reads rather than errors.

## Diagram

```mermaid
sequenceDiagram
    participant W as Worker (assignee)
    participant H as Hub
    participant D as Dispatcher
    participant R as Requester session

    W->>H: report_task_result(outcome=completed, ...)
    H->>H: task state -> completed (or verifying), task_reports row, record_once event
    D->>H: tick: nudge_requesters stage
    H-->>D: task completed, nudge pending
    D->>R: prompt (delivered, delivered_at set, delivery_attempts row by trigger)
    Note over R: requester has not yet read it
    D->>D: remind_unacknowledged (after A2A_ACK_TIMEOUT_SECS)
    D->>R: reminder prompt (if still unacknowledged, up to A2A_ACK_REMINDERS times)
    R->>H: get_task view=summary (agent=requester) OR wait_for_tasks
    H->>H: acknowledge(Seen::Read) -> acknowledged_at set, message_receipts row by trigger
```

```mermaid
stateDiagram-v2
    [*] --> claimed
    claimed --> delivered: prompt sent (delivery_attempts row)
    claimed --> pending: delivery failed, retry later
    pending --> claimed: claimed again when due
    delivered --> delivered: unacknowledged, reminder released and redelivered
    delivered --> [*]: acknowledged_at set (read or acted; message_receipts row)
    claimed --> dead: budget or attempts spent
    pending --> dead: budget or attempts spent
```

## Implementation details

- The nudge key is `<task id>:<status message id>:<kind>`, so a new status message on the same task is a new,
  distinct nudge rather than a retry of the old one; `delivery_attempts`/`message_receipts` inherit that key.
- `remind_unacknowledged` only re-arms the nudge of the task's _current_ message: an older, superseded
  notification is never resent.
- A requester nudge that keeps running out of claims (not just failing delivery) is given up after
  `NUDGE_MAX_ATTEMPTS` (5); an assignee delivery instead follows the shared dispatch budget (`delivery_budget.rs`).
- `wait_for_*` deliberately holds no database transaction while sleeping between polls, so it can never block a
  writer; this is why the implementation note in `03-target-architecture.md` says these tools were built despite
  the earlier design calling a blocking MCP wait "not useful" — bounding it to seconds, not holding a lock, and
  treating a timeout as a normal reply made it safe to add.

## Failure scenarios

- Dispatcher restarts right after a task finished, before anyone read it: the 24-hour exemption in `baseline`
  keeps it deliverable instead of marking it handled.
- Requester session never comes back: the nudge is retried with backoff up to `NUDGE_MAX_ATTEMPTS`, then marked
  `dead`; the result is still readable from the hub by task id.
- A requester acknowledges by reading, then never says what it did: `acknowledged_at` is set, `resolved_at` stays
  null; the task is not re-nudged, but no resolution is recorded either.
- A `wait_for_tasks` caller names a task it did not send: refused outright, rather than silently waiting forever.

## Verification

`tests/unit/dispatcher/followup_tests.rs` (reminder logic), `tests/unit/hub/recover_ops_tests.rs` (acknowledge semantics),
`tests/unit/store/tests.rs` (`record_once`, `workflow_trace`), `tests/unit/dispatcher/lease_sweep_safety_tests.rs` and
`tick_stages.rs` tests (stage isolation that protects delivery from an unrelated failure), `tests/unit/hub/
server_bind_tests.rs` / `server_register_tests.rs` (dispatch wiring for `wait_for_answer`/`wait_for_tasks`). The
restart baseline's 24-hour exemption is covered by `stall.rs`'s own module.

## Known limitations

- "Acknowledged" records that the requester's own action touched the nudge; it is not proof a human read the
  content, only that the requester agent's tooling did.
- `A2A_ACK_TIMEOUT_SECS=0` disables reminders entirely; a requester that never reads its inbox and never waits
  then has no automatic nudge beyond the first delivery.
- `wait_for_answer`/`wait_for_tasks` poll the database every 400 ms for up to 50 s; they are not a push mechanism
  and add load proportional to how many callers wait at once, though each poll is a cheap read.
