# Task and execution lifecycle

## Problem

A task (the logical unit of work, kept for its whole life) and an execution (one attempt at it by one agent) need
different lifecycles: a task can be retried, reassigned, or sent back for repair without losing its identity,
while an execution is attempt-scoped and never revived once it ends.

## Why it matters

Conflating the two means a retry either has to rebuild the task from text (losing history, requirements and
artifacts) or silently lets a stale attempt keep acting on a task it no longer owns.

## Current behavior

Task states (`src/hub/db.rs:11-20`; `tasks.state` has no `CHECK` constraint, `src/hub/migrations.rs:49`):
`submitted`, `working`, `input-required`, `auth-required`, `verifying`, `completed`, `failed`, `canceled`,
`rejected`. `TERMINAL` is `completed`, `failed`, `canceled`, `rejected` (`db.rs:10`, re-exported as
`domain::TERMINAL`, `src/domain/mod.rs:37`). `verifying` (`domain::VERIFYING`, `mod.rs:39`) is a non-terminal state
a task enters only when it was created with acceptance criteria and its assignee reports `completed`.

Execution states (`src/hub/migrations_v10.rs:34-35`): `queued`, `running`, `waiting_for_input`, `completed`,
`failed`, `expired`, `canceled`, `released`.

The trigger `trg_task_state_to_execution` (`migrations_v10.rs:95-113`) keeps the current execution's state in step
with the task's state on every `UPDATE OF state`, as long as the execution has not already ended:

| Task state          | Execution state   |
| ------------------- | ----------------- |
| submitted           | queued            |
| working             | running           |
| input-required      | waiting_for_input |
| auth-required       | waiting_for_input |
| verifying           | waiting_for_input |
| completed           | completed         |
| failed              | failed            |
| canceled / rejected | canceled          |

An execution already in `completed`, `failed`, `expired`, `canceled` or `released` is excluded from the trigger: an
ended execution is never revived.

`released` is set directly by `open_next` (`src/hub/executions.rs:140-154`) when a new attempt is opened: the
previous attempt's state becomes `released` unless it already ended. A second trigger,
`trg_executions_released` (`migrations_v10_sync.rs:134-139`), then stamps `released_at` and a `release_reason`
(`"lease expired"` for `expired`, `"superseded"` for `released`) once. `expired` is defined in the `CHECK`
constraint and the exclusion lists but is never written by any code read in this work; it is a reserved value.

Retry, reassign and repair all reopen the task in place via `executions::open_next` plus `tasks::append`:

- **Retry / reassign** (`recover_ops::reopen`, `src/hub/recover_ops.rs:73-151`, reason `executions::RETRY` /
  `REASSIGN`): the requester-driven path (`domain::commands_recovery::reopen_task`) or the automatic recovery path
  move the task back to `submitted`, clear `claimed_by`/lease fields, close any open question as `superseded`,
  and open a new attempt. The task id, requester, history, requirements, dependencies and artifacts are untouched.
- **Repair** (`domain::verification::conclude`, `src/domain/verification.rs:222-251`, reason `"repair"`): when a
  verifying task has a failed acceptance criterion and the repair budget is not spent, the SAME assignee gets a
  new attempt, the task returns to `submitted` with a hub note listing the failed criteria, and every criterion is
  reset to `pending` (`store::contracts::reset`). This is a separate, bounded loop from retry/reassign: it never
  changes the assignee and is driven by `verify_task` or by the harness's own check commands, not by a failure
  report.

The fence (`executions::check_fence`, `executions.rs:213-237`) refuses a caller naming an execution id that is not
the task's current one, or whose transport-proven session differs from the session bound to the current attempt
(`executions::bind_session`, `executions.rs:157-170`, called at hand-over in
`src/dispatcher/followup.rs:82::note_handover`).

Each `task_executions` row also mirrors the owning task's lease fields by trigger (`trg_tasks_lease`,
`migrations_v10_sync.rs:120-128`): `lease_expires_at`, `claimed_by`, `dispatch_attempts`, plus a derived
`heartbeat_at` (set whenever the lease deadline actually changes) and `claimed_at` (set once, on first claim). The
lease deadline and `claimed_by` themselves still live only on `tasks`; this is an intentional deviation from the
target DBML's `task_executions` shape — an attempt's own lease history can be read from the attempt row without a
join, but the one lease that matters for the sweep is still the task's.

## Diagram

```mermaid
stateDiagram-v2
    [*] --> submitted
    submitted --> working: claim / assignee wake
    working --> input-required: ask_question / blocker needs decision
    working --> auth-required: permission needed
    input-required --> submitted: answer_question
    auth-required --> submitted: answer_question
    working --> verifying: report_task_result outcome=completed, task has acceptance criteria
    working --> completed: report_task_result outcome=completed, no acceptance criteria
    working --> failed: report_task_result outcome=failed / lease sweep
    verifying --> completed: verify_task, all criteria passed or waived
    verifying --> submitted: verify_task, a criterion failed, repair budget not spent (repair)
    verifying --> failed: verify_task, a criterion failed, repair budget spent
    submitted --> canceled: cancel_task
    working --> canceled: cancel_task
    failed --> submitted: retry_task / reassign_task / automatic recovery
    rejected --> submitted: retry_task / reassign_task
    completed --> [*]
    canceled --> [*]
```

```mermaid
stateDiagram-v2
    [*] --> queued
    queued --> running: task state becomes working
    running --> waiting_for_input: task state becomes input-required/auth-required/verifying
    waiting_for_input --> running: task state becomes working again
    running --> completed: task state becomes completed
    running --> failed: task state becomes failed
    queued --> canceled: task state becomes canceled/rejected
    completed --> [*]
    failed --> [*]
    canceled --> [*]
    running --> released: a new attempt is opened (retry/reassign/repair)
    released --> [*]
```

## Implementation details

- `ensure_current` (`executions.rs:124-136`) opens an attempt lazily for a task created before schema v10, or by
  any writer that does not yet know about executions; it is idempotent.
- `used` (`executions.rs:189-198`) counts how many attempts were opened for `retry` vs `reassign` (repairs are not
  counted against this budget; they have their own, see `10-recovery-engine.md`), which is what the recovery
  budgets are checked against.
- A reassigned task also gets a new `to_agent`; the pre-existing "only the assignee" rule on `update_task` and
  `report_task_result` then refuses the old agent on its own, without the fence needing to know about it.
- `store::contracts::reset` is called both on retry/reassign (`commands_recovery.rs:82`) and on repair
  (`verification.rs:242`): a new attempt must prove every acceptance criterion again.

## Failure scenarios

- A caller reports a result naming a stale `executionId`: refused with "stale execution: ... is no longer the
  current attempt ... call get_current_task" (`executions.rs:220-226`).
- A caller's session differs from the one the current attempt was bound to: refused with "task ... is now run by
  another session ... call get_current_task" (`executions.rs:227-235`).
- `reopen_task` (retry/reassign) is called on a task in `completed` or `canceled`: refused, "create a new task and
  set referenceTaskIds" (`commands_recovery.rs:45-50`).
- `verify_task` is called by the task's own assignee: refused, "nobody verifies their own work"
  (`domain/verification.rs:99-104`).
- Repair budget (`A2A_MAX_REPAIRS`, default 2) spent: the task fails with `VALIDATION_FAILED` instead of repairing
  again (`verification.rs:187-220`).

## Verification

`tests/unit/hub/executions_tests.rs` (fence, attempt history, `ensure_current`/`open_next`), `tests/unit/hub/recover_ops_tests.rs`
(reopen path), `tests/unit/hub/migrations_v10_tests.rs` (trigger behavior on upgrade and fresh databases, including the
lease mirror), `tests/unit/hub/server_contract_tests.rs` (verifying state, repair loop end to end).

## Known limitations

- `expired` is a defined execution state with no code path observed that sets it; treat it as reserved, not as a
  state a caller will currently see.
- The lease deadline and `claimed_by` themselves still live only on `tasks`, not as the source of truth on the
  execution row; the mirror on `task_executions` is a read convenience, not a second lease to reconcile.
- `verifying` is only ever entered by tasks created with acceptance criteria; a task without criteria behaves
  exactly as before this feature existed.
