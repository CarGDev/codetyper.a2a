# Operational runbook

## Problem

An operator (or an orchestrator agent acting as one) needs a concrete set of commands to start the system,
delegate work with capability requirements and acceptance criteria, see and answer pending questions, verify a
result, recover a stuck task, inspect what happened, and back up or restore the database — without guessing at
flags that do not exist.

## Why it matters

Every command below was checked against `src/main.rs` and `src/launcher/oc.rs`; none is invented. A runbook that
names a flag the binary does not accept is worse than no runbook, because it fails silently as "unknown command"
or is simply ignored.

## Current behavior

**Start the harness.** `codetypera2a hub` starts one MCP stdio hub process (`src/main.rs:53`); `oc` (the
`codetypera2a` binary invoked through its `oc` symlink) starts opencode and, when the invocation needs tmux,
ensures the dispatcher is running first. To ensure the dispatcher without starting opencode: `oc ensure`. To stop
every dispatcher of the database: `oc stop`.

**Register agents and report tools.** An agent calls the `register_agent` MCP tool with `availableTools` to report
what it can actually call right now; this is what moves a capability from `declared` to `verified` (no session
reports tools automatically, this call is required).

**Inspect capabilities.** `list_agents {requiredCapabilities: [...], compatibleOnly: true}` names only agents
known to have every one of them. `get_task {id, view: "requirements"}` includes a `capabilityCheck` for the
task's current assignee against its `required_capabilities`.

**Delegate with required capabilities and acceptance criteria.** `send_message {from, to, text,
requiredCapabilities: [...], capabilityPolicy: "strict"|"auto"|"prefer", acceptanceCriteria: [...]}` — `strict`
(the default) refuses an agent known not to have them; `auto` lets the hub pick a compatible agent (`to` may be
omitted); `prefer` only reports the check. `acceptanceCriteria` may be plain text or `{text, kind, check}`; a task
created with criteria goes to `verifying` instead of `completed` on a completed report (document 22). A new task
may also carry `idempotencyKey` (a repeated call with the same key returns the existing task),
`deadlineAt` (recorded only, nothing is canceled by it), and `optionalBlockedBy` (a dependency that only has to
end, not succeed).

**See pending questions.** `codetypera2a questions` (text) or `codetypera2a questions --json` lists open
questions, who asked, on which task, and who may decide; `--all` includes answered and closed ones; `--task <id>`
adds that task's execution history. The `get_questions` tool gives the same data to an agent, filterable by
`taskId`, `contextId`, `askedBy`, `agent`, `state`.

**Answer.** `answer_question {from, questionId|taskId, action: "answer", answer|optionId, userConfirmed?}` — the
tool path. `oc answer <task-prefix> <text>` is the CLI path.

**Verify a result against its acceptance criteria.** `get_task {id, view: "criteria"}` lists each criterion and
its status; `verify_task {from, id, results: [{criterionId, status: "passed"|"failed"|"waived", evidence}]}`
(requester only, never the assignee) records the verdicts. All passed/waived completes the task; a failed
criterion sends it back to the same assignee as a new, bounded repair attempt (`A2A_MAX_REPAIRS`, below). With
`A2A_VERIFY_COMMANDS=1` the dispatcher itself runs every pending criterion's `check` command and records the
verdict; this is off by default (document 14).

**Checkpoint and resume.** `create_checkpoint {agent, taskId?, summary, completedSteps[], remainingSteps[],
evidence[]}` by the assignee or requester saves where a task stands; `get_current_task` returns the newest
checkpoint, the context's decisions, artifacts and acceptance criteria, so a new attempt or a session after
compaction resumes from it instead of starting over.

**Recover a session.** `get_current_task {agent, directory?, taskId?}` rebuilds everything from the hub's own
records (document 11); it is the one call an agent should make after any gap in its own memory.

**Inspect a failed, verifying, or blocked task.** `get_task {id, view: "summary"}` includes the failure code,
blockers, verification counts and `availableActions` computed from state, caller role and remaining budgets.
`get_task {id, view: "trace"}` gives the full workflow trace (events, causation, tool calls, usage); `get_task
{id, view: "tree"}` gives the whole context nested under its parent tasks. `oc trace <task-id-or-prefix>` prints
the chronological event history in the terminal.

**Retry or reassign.** `retry_task {id, agent, reason?, inspected?}` sends the task to the same agent again as a
new execution attempt; `reassign_task {id, agent, to, reason?, inspected?}` moves it to another agent. Both are
requester-only and refuse once the per-task budget is spent, or once uninspected side effects exist, until
`inspected=true` is passed.

**See what the harness recorded.** `codetypera2a metrics [--hours N] [--json]` (default 24 h) reports: tasks by
state; executions by state/opened-as/failures-by-code/average run time; recovery decisions and "silent turn"
counts; notification delivery and acknowledgment latency; questions by state/mechanism/closed-as, escalations,
average answer latency; verification criteria by status and how they were settled; tool calls by name and
failures; usage (tokens, estimated vs. billed cost, how many rows carry no cost); and per-agent attempt/success
numbers (explicitly not comparable agent to agent — the underlying tasks differ).

**Back up and restore the database.** `codetypera2a backup [--to <dir>]` writes a checked snapshot
(`hub-<UTC time>-v<schema>.db`) next to the live database, or into `<dir>`; a snapshot that fails its own
integrity check is removed and the live file is never touched. `codetypera2a restore <file> [--yes]` is a **dry
run unless `--yes`** is given; it refuses while any dispatcher of the home is registered (stop everything with
`oc stop` first), and it keeps the file it replaces as `<db>.replaced-<time>` rather than deleting it. See
document 12 for the full procedure, including the separate, automatic pre-migration snapshot.

## Diagram

```mermaid
flowchart TD
    A[oc / codetypera2a hub] --> B[Hub process: MCP stdio]
    A --> C[oc ensure: dispatcher]
    B --> D[send_message: delegate with requiredCapabilities + acceptanceCriteria]
    D --> E[claim_task / assignee works]
    E --> F{outcome}
    F -- completed, no criteria --> G[requester notified]
    F -- completed, with criteria --> V[verifying: verify_task or A2A_VERIFY_COMMANDS]
    V -- all passed/waived --> G
    V -- a criterion failed --> E
    F -- failed/blocked --> G
    F -- input-required --> H[ask_question -> answer_question]
    G --> I[oc trace / get_task view=trace for the full history]
    G --> J[retry_task / reassign_task if recoverable]
    K[codetypera2a backup / restore] -.-> B
    L[codetypera2a metrics] -.-> B
```

## Implementation details

`oc`'s subcommand dispatch is a single match in `src/launcher/oc.rs` (`run`); every subcommand named above
(`ensure`, `stop`, `trace`, `status`, `answer`, `stats`) is a literal match arm, not a flag that happens to be
accepted. `codetypera2a`'s top-level subcommands (`hub`, `questions`, `metrics`, `backup`, `restore`, `e2e-test`)
are a single match in `src/main.rs:49-59`.

## Failure scenarios

| Scenario                                                                     | Behavior                                           |
| ---------------------------------------------------------------------------- | -------------------------------------------------- |
| `oc trace` given a task id prefix that matches no task                       | Fails with a named error.                          |
| `retry_task` called after the retry budget is spent                          | Refused: "the retry budget of task {id} is spent". |
| `retry_task`/`reassign_task` called after uninspected side effects           | Refused until `inspected=true`.                    |
| `send_message {capabilityPolicy: "strict"}` to an agent lacking a capability | Refused before any task is created.                |
| `verify_task` called by the task's own assignee                              | Refused (document 14).                             |
| `codetypera2a restore` without `--yes`                                       | Dry run; prints the plan, touches nothing.         |
| `codetypera2a restore` while a dispatcher is registered                      | Refused: stop everything with `oc stop` first.     |
| `codetypera2a metrics --hours 0` or `--hours 100000`                         | Refused with a usage message, exit code 2.         |

## Verification

Covered by the test functions already cited in documents 13, 14, 16, 17, 20 and 22 for each underlying tool; this
document adds no new behavior of its own, only the operator-facing commands that reach it.

## Environment variables for this work

All defaults below are read directly from the named constant in the source.

Each entry: variable — default — meaning — source.

- `A2A_RECOVERY` — on — `0` turns automatic recovery off — `recovery.rs:7, 27`.
- `A2A_MAX_RETRIES` — 3 — per-task automatic retry budget — `recovery.rs:8, 16`.
- `A2A_MAX_REASSIGNMENTS` — 2 — per-task automatic reassignment budget — `recovery.rs:9, 17`.
- `A2A_RETRY_BACKOFF_SECS` — 30 — base delay, doubled per retry, capped at 900s; every budget above capped at
  20 — `recovery.rs:10, 18, 21, 23`.
- `A2A_RECOVERY_MAX_AGE_SECS` — 86400 (0=off) — no auto recovery for a task older than this — `recovery.rs:12,
19`.
- `A2A_RECOVERY_MAX_COST_USD` — 0 (off) — no auto recovery once the task's model cost reached this (USD) —
  `recovery.rs:14, 90-91`.
- `A2A_ACK_TIMEOUT_SECS` — 300 (0=never) — how long a delivered, unacknowledged result waits before resend —
  `followup.rs:12, 15`.
- `A2A_ACK_REMINDERS` — 2 (max 10) — how many times one result is redelivered for lack of ack —
  `followup.rs:14, 21, 23`.
- `A2A_CAPABILITY_TTL_SECS` — 86400 (24h) — a session's capability report is "fresh" for this long —
  `capabilities.rs:14-15`.
- `A2A_REQUIRE_VERIFIED_CAPABILITIES` — off — `1`: auto routing accepts only `verified`, not `declared` —
  `capabilities.rs:18`.
- `A2A_MAX_QUESTIONS` — 2 (trivial: 1; 0=none) — how many a2a questions one task may ask —
  `questions.rs:9, 12-16`.
- `A2A_QUESTION_ESCALATE_SECS` — 1800 (0=never) — an open question older than this becomes the user's to
  decide — `questions.rs:177, 179`.
- `A2A_QUESTION_EXPIRE_SECS` — 0 (never) — past this age, or its own `expiresAt`, a question expires and fails
  its task — `questions.rs:178`.
- `A2A_MAX_REPAIRS` — 2 (max 10) — how often a verification failure sends a task back before it fails —
  `verification.rs:12-14`.
- `A2A_VERIFY_COMMANDS` — off — `1`: the dispatcher itself runs acceptance criteria's `check` commands —
  `followup.rs:17, 158`.
- `A2A_VERIFY_TIMEOUT_SECS` — 600 (max 3600) — how long one check command may run —
  `followup.rs:19-20, 161-163`.
- `DISPATCH_POLL_MS` — 3000 — how often the dispatcher polls — `dispatcher.rs:195`.

## Known limitations

- There is no dedicated CLI subcommand for listing nudges/acknowledgments directly; a read-only `sqlite3` query
  against `nudges` (schema v10 columns) remains the documented workaround.
- `oc answer` and the `answer_question` tool are two separate code paths into the same underlying logic; they were
  not independently re-verified against each other for this document beyond both calling into the same hub.
- `codetypera2a backup`/`restore` and the automatic pre-migration snapshot (document 12) are two different code
  paths that were each tested on their own, not cross-checked against each other.
