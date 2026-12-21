# Recovery engine

## Problem

After a failure, something has to decide whether to retry, reassign, or leave the task with the requester, in a
way that is the same every time given the same inputs, bounded so it can never loop (by attempt count, by wall-
clock age, and by recorded cost), and configurable by whoever runs the harness. A failed verification needs its
own, separate bounded loop, since it is not a failure report at all.

## Why it matters

A recovery policy that is hardcoded and unbounded can resend a broken task forever, or silently retry an attempt
that already changed something it cannot safely change again, or keep paying for model turns on a task that
stopped being worth recovering long ago.

## Current behavior

### Policy (`src/hub/recovery.rs:25-35`)

```rust
pub struct Policy {
    pub enabled: bool,              // A2A_RECOVERY, default on
    pub max_retries: u32,           // A2A_MAX_RETRIES, default 3
    pub max_reassignments: u32,     // A2A_MAX_REASSIGNMENTS, default 2
    pub backoff_secs: u64,          // A2A_RETRY_BACKOFF_SECS, default 30
    pub max_age_secs: u64,          // A2A_RECOVERY_MAX_AGE_SECS, default 86400, 0 = off
    pub max_cost_microusd: u64,     // A2A_RECOVERY_MAX_COST_USD, default 0 = off
}
```

| Variable                    | Default | Cap                      | Meaning                                                                           |
| --------------------------- | ------- | ------------------------ | --------------------------------------------------------------------------------- |
| `A2A_RECOVERY`              | on      | —                        | `0`/`off`/`false` switches every automatic action off; failures are only reported |
| `A2A_MAX_RETRIES`           | 3       | 20 (`BUDGET_CEILING`)    | retries one task may spend                                                        |
| `A2A_MAX_REASSIGNMENTS`     | 2       | 20                       | reassignments one task may spend                                                  |
| `A2A_RETRY_BACKOFF_SECS`    | 30      | 900 (`MAX_BACKOFF_SECS`) | base wait before the first automatic retry                                        |
| `A2A_RECOVERY_MAX_AGE_SECS` | 86400   | — (`0` = off)            | no automatic recovery once the task is this old                                   |
| `A2A_RECOVERY_MAX_COST_USD` | 0 (off) | —                        | no automatic recovery once the task's recorded model cost reaches this            |

Backoff doubles per retry already made, capped at 900 s: `backoff_for(n) = min(base * 2^min(n,10), 900)`. An
unreadable or out-of-range value falls back to the default or is clamped, never rejected outright. The cost
budget reads the task's recorded cost from `model_usage` (billed cost if known, else estimated); a backend that
reports no cost at all contributes nothing toward the budget, so it can never trip it on its own.

`decide` (`recovery.rs:147-189`) is pure: it takes the policy and a `Failure` and returns a `Decision`. Its exact
logic, including the new age/cost checks, is shown as the diagram below.

### Observed vs reported failures (`recovery.rs:103-113`, `recover_ops.rs::recover_observed`)

`Failure.observed` is `true` when the hub itself derived the code from a runtime event (a delivery that never
reached anybody, a missing agent) rather than from the agent's own claim. An attempt that never started cannot
have changed anything, so `observed && side_effects == Unknown` is treated as safe to retry even though the agent
never said `sideEffects.occurred: false`. `recover_observed` only marks a failure `observed` when no turn ever
started at all: `SESSION_DISCONNECTED` or a message starting with `no_agent`.

### What is never automatic

- Only `Retry` and `Reassign` handlings are ever chosen automatically; `Escalate`, `AskRequester`, `Wait`,
  `Inspect` and `Notify` always leave the task with the requester.
- A reporter's `recoverable: false` stops automatic recovery outright; `recoverable: true` grants nothing beyond
  what the handling and budgets already allow.
- `Reassign` requires a non-empty required-capability list and an agent known to have every one of them
  (`recover_ops::reassign_to_compatible`); without both, the requester is notified instead.
- Manual `retry_task`/`reassign_task` are requester-only, spend the same budgets as automatic recovery, and are
  refused after reported side effects until `inspected=true`.

### Verification failure and repair: a separate bounded loop

A task that fails `verify_task` is NOT a `Failure` the recovery engine ever sees, and repair is NOT a retry or a
reassignment: it has its own budget, `A2A_MAX_REPAIRS` (default 2, max 10, `domain::verification::MAX_REPAIRS_VAR`,
`src/domain/verification.rs:12-22`), counted on `tasks.repairs` (`store::contracts::count_repair`), separate from
`tasks_used`'s retry/reassignment counts. While a criterion fails and the repair budget is not spent, `conclude`
sends the SAME assignee a new attempt (reason `repair`) with a hub note listing exactly what failed. Once the
repair budget is spent, the task fails with `VALIDATION_FAILED` (`verification.rs:204-220`) — and from that point
on, a `retry_task`/`reassign_task` call (or automatic recovery, since `VALIDATION_FAILED`'s default handling is
`Notify`, never automatic) is what the requester uses, going through the ordinary retry/reassignment budgets
described above, now as a fresh problem rather than a continuation of the repair loop.

### Question expiry as a failure code

A question that passes its deadline unanswered (see `07-question-broker.md`) fails its task with a
`question_expired:`-prefixed message; `classify_system_text` maps that prefix to `USER_DECISION_REQUIRED`
(`src/hub/failure.rs:88-90`), whose default handling is `Escalate` — never automatic, since the task did not fail
because of an infrastructure problem but because nobody decided in time. `retry_task` is how the requester resumes
it once a decision exists.

### Reopen in place (`recover_ops.rs::reopen`)

Allowed from `failed`, `rejected`, `submitted`, `working`, `input-required`, `auth-required`; refused for
`completed` and `canceled`. This is an intentional deviation from an earlier rule that terminal states are
immutable: `failed` and `rejected` can be reopened by retry or reassignment. `reopen` sets state back to
`submitted`, clears claim/lease fields, resets `dispatch_attempts`, appends a hub-written note to history, and
opens a new execution attempt.

Every decision, automatic or manual, is written as a `recovery_decision` event; retry backoff is stored on
`tasks.not_before`, and the dispatcher never delivers a task before that time.

## Diagram

`decide` (`recovery.rs:147-189`), exactly as implemented:

```mermaid
flowchart TD
    Start([decide policy, failure]) --> E{policy.enabled?}
    E -->|no| N0[Notify: automatic recovery is switched off]
    E -->|yes| H{failure::handling code}
    H -->|not Retry or Reassign| N1[Notify: escalate / ask requester / inspect / wait / no automatic recovery]
    H -->|Retry or Reassign| Rec{failure.recoverable?}
    Rec -->|false| N2[Notify: reported as not recoverable]
    Rec -->|true| Safe{side effects none, or observed and unknown?}
    Safe -->|no| N3[Notify: side effects occurred or unknown, inspect first]
    Safe -->|yes| Age{max_age_secs > 0 and task age >= it?}
    Age -->|yes| N4[Notify: time budget for recovering this task is spent]
    Age -->|no| Cost{max_cost_microusd > 0 and task cost >= it?}
    Cost -->|yes| N5[Notify: cost budget for recovering this task is spent]
    Cost -->|no| Which{handling}
    Which -->|Reassign| RB{reassignments_used >= max_reassignments?}
    RB -->|yes| N6[Notify: reassignment budget spent]
    RB -->|no| DoReassign[Reassign]
    Which -->|Retry| RT{retries_used >= max_retries?}
    RT -->|yes| N7[Notify: retry budget spent]
    RT -->|no| DoRetry[Retry after backoff_for retries_used]
```

## Implementation details

- `decide` and `Policy` have no database handle; `recover_ops::recover` reads the used retry/reassignment counts
  (`executions::used`) and the task's recorded age and cost, and calls `decide`, then applies the result inside
  the caller's transaction.
- A failure's `missing_capabilities` from the report are merged into the task's stored `required_capabilities`
  list before the candidate search, so a later recovery attempt uses the same, growing list.
- The repair loop (`domain::verification::conclude`) and the recovery engine (`hub::recovery::decide`) are
  deliberately separate pure functions with separate budgets; neither calls the other, and a repair never
  consults `A2A_MAX_RETRIES`/`A2A_MAX_REASSIGNMENTS`.

## Failure scenarios

- `recover_observed` encounters an error while applying its own decision: the transaction is rolled back and a
  `recovery_decision` event is written outside it, so the same failed task is not re-examined every tick.
- A typo in `A2A_MAX_RETRIES` (for example `9999`): clamped to 20, never taken literally.
- `A2A_RECOVERY=0`: every failure, however its code would normally be handled, is left with the requester.
- A task old enough to exceed `A2A_RECOVERY_MAX_AGE_SECS`, or costly enough to exceed `A2A_RECOVERY_MAX_COST_USD`:
  notified instead of retried or reassigned, even with retry/reassignment budget still unspent.
- The repair budget (`A2A_MAX_REPAIRS`) is spent: the task fails with `VALIDATION_FAILED`, which is never
  auto-recovered; the requester must call `retry_task`/`reassign_task` to try again.

## Verification

`tests/unit/hub/recovery_tests.rs` (reassign-vs-retry choice, budget exhaustion including the new age/cost
checks, side-effect gating, decisions that are never automatic, env parsing and clamping), `tests/unit/hub/
recover_ops_tests.rs` (reopen, observed recovery), `tests/unit/hub/server_workflow_tests.rs` (the capability-mismatch
reassignment end to end), `tests/unit/hub/server_contract_tests.rs` (the repair loop and its budget), `tests/unit/dispatcher/
followup_tests.rs` (question expiry mapping to a failed task).

## Known limitations

- No separate "recovery depth" counter beyond retry/reassignment counts, backoff, age and cost; a task could in
  principle alternate retry and reassignment many times within those separate budgets before either is spent.
- No YAML or file-based configuration exists; every knob is an environment variable read at the time of the
  decision (`Policy::from_env`).
- Dispatcher-observed `LEASE_EXPIRED` and `agent_error` failures (where a turn did start) are not auto-retried: a
  turn that started may have had side effects nobody can yet vouch for, so the requester gets the code and must
  call `retry_task` itself.
- A backend that never reports cost (Claude headless and interactive, see `08-backend-lifecycle.md`) makes the
  cost budget silently inert for tasks run on it; only usage recorded from a cost-reporting backend counts.
