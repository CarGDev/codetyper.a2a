# The control protocol: typed results, task contracts, execution context, failure codes

## Problem

An assignee's report, the hub's prompts, and a requester's summary view need a shared, typed vocabulary instead of
prose a receiver has to parse. A result also needs a way to be checked against what the requester actually asked
for, not just taken on the assignee's word.

## Why it matters

Prose is ambiguous and easy to lose in a compaction or a summary. A closed set of fields and codes lets the hub
decide what happens next without reading anyone's writing style; acceptance criteria let the requester (or the
harness) decide whether "done" is actually done.

## Current behavior

### `report_task_result` contract (`src/hub/results.rs`)

| Field                  | Type        | Rule                                                                 |
| ---------------------- | ----------- | -------------------------------------------------------------------- |
| `outcome`              | enum        | completed, failed, blocked, input_required, canceled                 |
| `summary`              | string      | required, non-empty, sanitized                                       |
| `files`                | list ≤200   | needs `path` (no `..`, no controls) and an `operation`               |
| `evidence`             | list ≤200   | needs `description`; always stored with `verified: false`            |
| `blockers`             | list ≤200   | needs a known `code` and `description`; required when failed/blocked |
| `artifacts`            | list ≤200   | needs `name`; `uri` is path-checked like `files`                     |
| `sideEffects.occurred` | bool/absent | false→none, true→occurred, else→unknown                              |
| `question`             | string      | required for `input_required` unless a blocker needs a decision      |

Validation rules enforced together: a `completed` result may carry no blockers; a `failed` or `blocked` result
needs at least one blocker; an `input_required` result needs a question or a `requiresUserDecision` blocker. Lists
longer than 200 entries are refused outright, never silently cut.

Outcome → state mapping (`results::state_for_outcome` feeds `domain::verification::state_after_report`,
`src/domain/verification.rs:27-36`):

| Outcome                                            | Task has acceptance criteria? | State          |
| -------------------------------------------------- | ----------------------------- | -------------- |
| completed                                          | no                            | completed      |
| completed                                          | yes                           | verifying      |
| canceled                                           | —                             | canceled       |
| input_required, or blocked with a decision blocker | —                             | input-required |
| failed, or blocked without a decision blocker      | —                             | failed         |

### Task contracts and verification (`domain::verification`, `store::contracts`, workstreams 27-28)

`send_message {acceptanceCriteria: [text | {text, kind: acceptance|deliverable|constraint, check}]}` creates rows
in `task_criteria` (`store::contracts::insert`). A task with criteria whose assignee reports `completed` (via
`report_task_result` or the legacy `update_task`) goes to `verifying` instead of `completed`.

`verify_task {from, id, results: [{criterionId, status: passed|failed|waived, evidence}]}`
(`src/hub/server_exec.rs:101-132`, `domain::verification::verify`) is requester-only; the assignee can never
verify its own work. All criteria passed/waived → `completed`. A failed criterion → repair: same assignee, new
execution attempt (reason `repair`), a hub note listing the failed criteria, every criterion reset to `pending`;
after `A2A_MAX_REPAIRS` (default 2, max 10) the task fails with `VALIDATION_FAILED` instead
(`domain::verification::conclude`, `verification.rs:143-251`). `waived` is only accepted when `how == "review"`
(a person judging, never the harness's own check command).

Harness-run checks: off by default. With `A2A_VERIFY_COMMANDS=1` the dispatcher's "verification" tick stage
(`src/dispatcher/followup.rs:157::verify_results`) runs each pending criterion's `check` command with `sh -c` in
the task's folder, time limit `A2A_VERIFY_TIMEOUT_SECS` (default 600 s, max 3600 s); the exit code decides, the
cleaned last 600 characters of output become the evidence, recorded as verified by `harness`/`command`
(`src/dispatcher/verify_run.rs`, `domain::verification::run_checks`). Without that flag, command criteria wait
for an explicit `verify_task`. A task without criteria behaves exactly as before this feature existed.

### Checkpoints (`domain::commands::create_checkpoint`, workstream 29)

`create_checkpoint {agent, taskId?, summary, completedSteps[], remainingSteps[], evidence[]}`
(`src/hub/server_exec.rs:134-158`) by the assignee or requester writes an `execution_checkpoints` row plus a
`context_summaries` row. `get_current_task` returns the newest checkpoint, the context's decisions, artifacts and
acceptance criteria, so a new attempt (retry, reassign, repair) or a session after compaction resumes from it. A
checkpoint is the agent's own account, marked as such; it is never generated automatically.

### Execution context envelope

Every assignee wake (`src/dispatcher/prompts.rs::assignee_text`) opens with a fixed-shape line other code parses
(`claude_task_session.rs`), followed by a bracketed envelope stating harness facts only: the task id, execution
id, attempt, context id and requester. No agent-written text (a summary, a question, a report) is ever placed in
a prompt; the receiver reads that through `get_task` or `get_current_task`.

### Failure taxonomy (`src/hub/failure.rs:39-52`)

| Code                            | Default handling |
| ------------------------------- | ---------------- |
| REQUIRED_CAPABILITY_UNAVAILABLE | Reassign         |
| SESSION_DISCONNECTED            | Retry            |
| LEASE_EXPIRED                   | Retry            |
| MODEL_RATE_LIMITED              | Retry            |
| MODEL_CONTEXT_EXHAUSTED         | Retry            |
| TOOL_TEMPORARILY_UNAVAILABLE    | Retry            |
| PERMISSION_DENIED               | Escalate         |
| REQUIREMENTS_AMBIGUOUS          | AskRequester     |
| DEPENDENCY_NOT_READY            | Wait             |
| VALIDATION_FAILED               | Notify           |
| USER_DECISION_REQUIRED          | Escalate         |
| UNKNOWN_SIDE_EFFECTS            | Inspect          |
| UNRECOVERABLE_ERROR             | Notify           |

An unknown code is never coerced to a known one: `known()` returns `None` and `handling()` falls back to `Notify`.
`classify_system_text` (`failure.rs:73-98`) maps the dispatcher's and backends' own messages (`lease expired`,
`no_session`, `dead_letter`, `no_agent`, `capability_unavailable`, `verification_failed`, `question_expired`,
`directory_missing`, `agent_error: ...` with 429/rate limit/context length/permission substrings) to a code; this
is for observed infrastructure events, never an agent's own claim.

## Diagram

```mermaid
flowchart LR
    A[Assignee calls report_task_result] --> V[results::validate]
    V -->|rejected| ER[error names the field]
    V -->|ok| TX[domain::commands::complete_execution, one transaction]
    TX --> RW[task_reports row]
    TX --> HM[history message rendered text + structured data part]
    TX --> SA{has acceptance criteria and outcome completed?}
    SA -->|yes| VFY[state = verifying, waits for verify_task]
    SA -->|no| ST[task state updated per outcome mapping]
    TX --> RC{outcome == failed?}
    RC -->|yes| REC[recover_ops::recover using failure code]
    RC -->|no| DONE[reply: routedTo, execution, recovery=null]
    VFY --> VT[verify_task: all pass/waive -> completed; a fail -> repair or VALIDATION_FAILED]
```

## Implementation details

- `results::render` builds the human-readable STATUS/SUMMARY/FILES/EVIDENCE/BLOCKERS/ARTIFACTS/SIDE EFFECTS text
  stored as the history message, so older readers that expect that shape keep working.
- The same outcome reported twice on an already-terminal (or `verifying`) task returns `duplicate: true` and
  writes nothing new (`domain::commands::complete_execution`, `commands.rs:93-109`); a different outcome on a
  terminal task is refused.
- `evidenceNote` is added to the `result` view to say plainly that evidence and side effects are the agent's own
  claims, verified by nobody.
- `get_task view=requirements` now also returns `acceptanceCriteria`; `view=criteria` returns the criteria list on
  its own, with status and who/how settled each one.

## Failure scenarios

- A report claims an unknown blocker code: refused by name, listing the known codes.
- A report's `files`/`evidence`/`blockers`/`artifacts` list exceeds 200 entries: refused, telling the caller to
  summarize and use an artifact instead.
- A path in `files`/`artifacts` contains `..` or a control character: refused.
- `verify_task` names a criterion the task does not have: refused, naming the task
  (`domain/verification.rs:124-128`).
- `verify_task` passes `waived` under `how == "command"` (the harness itself): refused, "only a reviewer may waive
  a criterion".

## Verification

`tests/unit/hub/results_tests.rs` (validation and rendering), `tests/unit/hub/failure_tests.rs` (code mapping, automatic-
handling set, `classify_system_text`), `tests/unit/dispatcher/prompts_tests.rs` (envelope and checkpoint text),
`tests/unit/hub/server_contract_tests.rs` (criteria, `verify_task`, repair loop), `src/dispatcher/verify_run.rs` inline
tests (harness-run check commands).

## Known limitations

Evidence, file claims and side-effect claims are never independently verified by the hub; they are stored exactly
as reported, with `verified: false` on every evidence entry. Harness-run check commands are the only independent
evidence the system produces, and only when `A2A_VERIFY_COMMANDS=1` is set; there is no independent reviewer agent
chosen by the harness and no git-diff inspection.
