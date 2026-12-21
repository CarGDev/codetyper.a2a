# Task contracts and verification

## Problem

An assignee reporting `completed` is, by itself, only that agent's own claim. For a task where that is not
enough, the requester needs a way to say in advance what must be true for the work to count as done, and a way to
record whether it actually is — without the assignee being the one who gets to decide that its own work passed.

## Why it matters

Without a contract, "completed" means "the agent said so" and nothing more; `evidence[].verified` on a report is
always `false` for exactly this reason (document 14). Acceptance criteria turn a subset of tasks into ones where
"done" is checked against a stated condition by someone other than the worker, or by a command the harness itself
runs and whose exit code cannot be talked around.

## Current behavior

**Setting criteria.** `send_message {acceptanceCriteria: [...]}` on a new task (`domain::verification::
parse_criteria`, `src/domain/verification.rs:39-75`) accepts a list of plain text, or of
`{text, kind: "acceptance"|"deliverable"|"constraint", check: "<shell command>"}` objects, at most 50 entries.
Each becomes one row of `task_criteria` (`src/store/contracts.rs:19-32`), in the order given, `status: "pending"`.

**The `verifying` state.** When an assignee reports `outcome: "completed"` (via `report_task_result` or the
legacy `update_task`) on a task that has criteria, `domain::verification::state_after_report`
(`src/domain/verification.rs:27-35`) sends it to `verifying` instead of `completed` directly
(`contracts::has_contract` checks whether any row exists). A task with no criteria behaves exactly as before. The
legacy `update_task` path cannot skip this: `tests/unit/hub/server_contract_tests.rs:117`
(`the_legacy_update_path_cannot_skip_verification_and_a_task_without_criteria_completes_at_once`) proves both
halves of that in one test.

**Verifying: the assignee can never verify its own work.** `verify_task {from, id, results: [{criterionId,
status: "passed"|"failed"|"waived", evidence}]}` is requester-only at the transport
(`src/hub/server_exec.rs:101-132`) and, inside `domain::verification::verify` (`src/domain/verification.rs:
86-139`), refuses outright when `by == row.to_agent` — "nobody verifies their own work" (lines 99-104) — a second,
independent check. A `waived` verdict is accepted only when `how == "review"` (lines 112-114): the harness's own
command check (below) can only `passed`/`failed`, never waive. While a task is `verifying`, the assignee cannot
change it: `complete_execution` and `register_question` both refuse with "task {id} waits for verification; it
cannot change until that is settled" (`src/domain/commands.rs:100-103`).

**Concluding.** `domain::verification::conclude` (`src/domain/verification.rs:143-251`) is called after every
settled verdict: all criteria `passed`/`waived` and none `failed` completes the task with a hub note; any
criterion still `pending` and none `failed` leaves it `verifying`; a `failed` criterion either sends the task back
for **repair** (same assignee, a new execution attempt with reason `"repair"`, every criterion reset to
`pending` via `contracts::reset`, a hub note listing exactly which criteria failed and why) or, once the repair
budget is spent, fails the task with code `VALIDATION_FAILED`. `contracts::reset` (`src/store/contracts.rs:
86-95`) never resets a `waived` criterion — a waiver, once given, stands across repairs.

**The repair budget.** `A2A_MAX_REPAIRS` (default 2, max 10, `src/domain/verification.rs:11-22`) bounds how many
times one task is sent back for repair before it fails instead; `contracts::count_repair`
(`src/store/contracts.rs:114-124`) increments `tasks.repairs` and returns the new count each time, so the budget
is enforced per task, durably, not per process.

**Harness-run checks, opt-in.** With `A2A_VERIFY_COMMANDS=1`, the dispatcher's "verification" stage
(`Dispatcher::verify_results`, `src/dispatcher/followup.rs:157-171`) calls `domain::verification::run_checks`
(`src/domain/verification.rs:259-277`), which lists every pending criterion with a `check` command on a
`verifying` task (`contracts::pending_commands`, `src/store/contracts.rs:102-111`) and runs each one with
`dispatcher::verify_run::run` (`sh -c`, in the task's own directory, bounded by `A2A_VERIFY_TIMEOUT_SECS`, default
600 s, max 3600 s) **outside any transaction** — a command may take minutes — then writes the verdict
(`by: "harness"`, `how: "command"`) inside one short `store::transaction`. The command's exit code decides
`passed`/`failed`; the cleaned (`sanitize::clean`) last 600 characters of its combined stdout/stderr become the
evidence (`dispatcher::verify_run::tail`, `src/dispatcher/verify_run.rs:10-17`). Without the flag, the dispatcher
runs nothing and a command criterion simply waits for `verify_task`.

**The requester is told.** A `verifying` task is in the dispatcher's requester wake list: the prompt names the
event `task.verification_required` and tells the requester to call `verify_task`
(`src/dispatcher/prompts.rs:90-96`).

## Diagram

```mermaid
stateDiagram-v2
    [*] --> working: send_message {acceptanceCriteria}
    working --> verifying: report_task_result(outcome=completed)
    verifying --> completed: verify_task, all passed/waived
    verifying --> working: verify_task, a criterion failed (repair, new attempt)
    verifying --> failed: repair budget spent (VALIDATION_FAILED)
    verifying --> verifying: some criteria still pending
    note right of verifying
      A2A_VERIFY_COMMANDS=1: dispatcher runs
      each pending check command itself
      and records by=harness, how=command
    end note
```

## Implementation details

- `task_criteria.check_command` and `status` carry `CHECK` constraints at the schema level
  (`src/hub/migrations_v10_model.rs:277-291`): `kind` is one of `acceptance`/`deliverable`/`constraint`, `status`
  one of `pending`/`passed`/`failed`/`waived`.
- `contracts::open_counts` (`src/store/contracts.rs:60-67`) returns `(pending, failed)` in one query, which is
  exactly what `conclude` branches on.
- `run_checks`'s own transaction re-reads the task and skips it if it is no longer `verifying`
  (`src/domain/verification.rs:266`), so a task that was retried or answered out from under a long-running check
  is not silently re-verified against a stale state.

## Failure scenarios

| Scenario                                                           | Behavior                                                       |
| ------------------------------------------------------------------ | -------------------------------------------------------------- |
| The assignee calls `verify_task` on its own task                   | Refused: "nobody verifies their own work".                     |
| `verify_task` passes `status: "waived"`, `how` other than `review` | Refused: "only a reviewer may waive".                          |
| A criterion fails repeatedly past `A2A_MAX_REPAIRS`                | Fails with `VALIDATION_FAILED`, naming every failed criterion. |
| The assignee tries `report_task_result` while `verifying`          | Refused: "it cannot change until that is settled".             |
| A check command's folder is missing, or it hangs past the timeout  | Fails with that reason; never hangs the tick.                  |
| `acceptanceCriteria` has more than 50 entries                      | Refused outright when the task is created.                     |

## Verification

- `tests/unit/hub/server_contract_tests.rs:35` — `a_completed_result_is_verified_before_the_task_counts_as_done`.
- `tests/unit/hub/server_contract_tests.rs:117` —
  `the_legacy_update_path_cannot_skip_verification_and_a_task_without_criteria_completes_at_once`.
- `tests/unit/hub/server_contract_tests.rs:155` —
  `a_failed_criterion_sends_the_task_back_for_repair_a_bounded_number_of_times`.
- `tests/unit/hub/server_contract_tests.rs:205` —
  `a_waiver_is_a_reviewers_decision_and_the_harness_can_settle_a_command_check_itself`.
- `tests/unit/dispatcher/verify_run_tests.rs` —
  `the_exit_code_decides_and_the_evidence_is_the_cleaned_end_of_the_output`,
  `a_check_that_hangs_or_has_no_folder_fails_with_the_reason`.
- Not covered by an automated test: `A2A_VERIFY_COMMANDS=1` exercised in a live dispatcher tick end to end (the
  command runner and the domain-level `run_checks`/`verify` logic are each tested, but not the opt-in flag's full
  path through a real tick, document 14); a repair cycle that spans more than two attempts.

## Known limitations

- No independent reviewer agent is chosen by the harness: `verify_task` simply trusts whichever requester calls
  it, subject only to "not the assignee".
- No git-diff inspection or other structural evidence gathering: evidence is whatever the requester or the check
  command's own output says.
- Typed verification policies beyond "criteria plus an optional command" do not exist (for example, a policy that
  requires two independent reviewers, or that weights criteria).
- `A2A_VERIFY_COMMANDS=1` means trusting every `check` string that reaches a task; see document 14 and document 20
  for the trust-model consequence.
