# Gap analysis: the 18 reliability problems

## Problem

Before the first work stream, the hub and dispatcher already covered a large share of multi-agent orchestration
(claiming, leases, dependencies, nudges), but a defined list of 18 reliability problems had no single, deliberate
answer. This document records the state of each problem before that work, and what the current code now does
about it, including changes made after the first pass.

## Why it matters

Classifying honestly (rather than claiming everything was "missing" or everything is now "solved") is what lets a
later reviewer trust the rest of this documentation set.

## Current behavior

Status values used below: Already implemented correctly, Implemented partially, Implemented incorrectly, Missing,
Unsupported by the current backend, Requires additional investigation.

| #   | Problem                                                          | Status before           | Status now                          |
| --- | ---------------------------------------------------------------- | ----------------------- | ----------------------------------- |
| 1   | Workers finish without notifying the orchestrator                | Implemented partially   | Implemented                         |
| 2   | Agents lose the requester reference after compaction             | Missing                 | Implemented                         |
| 3   | Questions asked in plain language without the A2A mechanism      | Implemented partially   | Implemented                         |
| 4   | Native model questions and permission requests undetected        | Unsupported             | Partially addressed (Claude Code)   |
| 5   | Agents idle while tasks stay active                              | Implemented partially   | Implemented                         |
| 6   | Generic notification prompts                                     | Implemented partially   | Implemented                         |
| 7   | Task responses truncate requirements/blockers                    | Implemented incorrectly | Implemented                         |
| 8   | Tasks assigned to agents lacking tools                           | Missing                 | Implemented                         |
| 9   | Failed tasks need manual reconstruction                          | Missing                 | Implemented                         |
| 10  | Later requirements lost on reassignment                          | Missing                 | Implemented                         |
| 11  | Delivery vs acknowledgment vs resolution not distinguished       | Missing                 | Implemented                         |
| 12  | Session termination makes unresolved communications inaccessible | Implemented partially   | Implemented                         |
| 13  | Task identity and execution attempts not separated               | Missing                 | Implemented, extended with repair   |
| 14  | Structured information embedded in natural language              | Implemented incorrectly | Implemented, extended               |
| 15  | Concurrent agents create duplicate executions/deliveries         | Implemented partially   | Implemented                         |
| 16  | Sensitive information exposed through history/notifications/logs | Needs investigation     | Needs investigation                 |
| 17  | Recovery not deterministic or configurable                       | Missing                 | Implemented, with time/cost budgets |
| 18  | Parent tasks forget delegated work                               | Missing                 | Implemented                         |

Evidence, risk and what was done, per problem (unchanged items are summarized; items 4, 7, 13, 14 and 16 are
updated to the current code):

**1. Workers finish without notifying the orchestrator.** Typed `report_task_result` (`domain::commands::
complete_execution`, `src/domain/commands.rs:78-248`) forces an outcome; the turn inspector
(`src/dispatcher/turn_inspect.rs`) reads a last reply that ended without any report.

**2. Agents lose the requester reference after compaction.** `get_current_task` (`src/hub/server_exec.rs:43-81`)
returns the task, execution, requester, requirements, the newest checkpoint and context decisions from hub
records, so a compacted session resumes without guessing a task id.

**3. Questions asked in plain language without the A2A mechanism.** The turn inspector classifies a last reply and
parks an undeclared question (`mechanism: detected`, once per task).

**4. Native model questions and permission requests undetected.** NOW PARTIALLY ADDRESSED for Claude Code: the
documented `PermissionRequest` hook (`src/launcher/permission_hook.rs`, wired by `init --claude` via
`src/targets/settings.rs`) records a Claude Code session's permission request as a question of the task it works
on (mechanism `permission`, authority human, deduplicated by session+tool+input, tool input cleaned of
credentials). The hook never approves anything; Claude Code still decides the prompt itself. This is NOT verified
against a live Claude Code session. For opencode this remains unsupported: opencode's v2 plugin API documents
`ctx.permission.hook("evaluate", ...)`, but this repository ships a TUI plugin only, so capturing it needs a new
server-side plugin that does not exist yet.

**5. Agents idle while tasks stay active.** `sweep_task_hooked` (`src/dispatcher/lease_sweep.rs:136-171`) checks a
detected question, and now also whether the assignee's session is mid-turn (including an interactive Claude pane,
see problem 4's companion gap in `08-backend-lifecycle.md`), before redispatching or failing.

**6. Generic notification prompts.** `src/dispatcher/prompts.rs` builds event-specific text from `Facts` (attempt,
failure code, question authority, retry/reassign budgets, verification-required).

**7. Task responses truncate requirements/blockers.** NOW FULLY ADDRESSED and extended: the canonical
`instructions` table (`src/hub/requirements.rs`) and typed `task_reports` are read whole via
`get_task view=requirements|result` (`src/hub/server_views.rs:55-64`), bypassing the ~4 KB default cap.
Requirements now also carry a `workspace` scope (folder) and `expiresAt`, and `acceptanceCriteria` (task contracts,
see `05-control-protocol.md`) are returned alongside requirements, also uncapped.

**8. Tasks assigned to agents lacking tools.** The capability registry (`src/hub/capabilities.rs`) adds
declared/denied/reported/verified status and `strict`/`auto`/`prefer` policies on `send_message`; headless Claude
turns now also self-report the allow-list they ran with at hand-over (`Backend::granted_tools`), closing part of
the "nobody reports automatically" gap noted in `09-capability-registry.md`.

**9. Failed tasks need manual reconstruction.** `recover_ops::reopen` (`src/hub/recover_ops.rs:73-151`) reopens
the same task id with a new execution attempt; the same mechanism now also drives the repair loop after a failed
verification (problem 13/14's extension).

**10. Later requirements lost on reassignment.** The `instructions` table with task/context/agent/workspace scope
and `supersedes` survives retry/reassign/repair because the task is never rebuilt.

**11. Delivery vs acknowledgment vs resolution not distinguished.** `nudges.acknowledged_at`/`resolved_at`/
`resolution` are set by `store::notifications::acknowledge` (`src/store/notifications.rs:18-39`); delivery
attempts and receipts are now also mirrored into their own rows by trigger (see `06-reliable-communication.md`).

**12. Session termination makes unresolved communications inaccessible.** `baseline` (`src/dispatcher/stall.rs`)
exempts anything unread and changed within the last 24 hours from being marked "already handled" on restart.

**13. Task identity and execution attempts not separated.** NOW EXTENDED: `task_executions` and
`src/hub/executions.rs` provide open, fence and per-attempt history as before (reasons `initial`, `retry`,
`reassign`), plus a new reason `repair` (`src/domain/verification.rs:230`, opened by the verification engine when
an acceptance criterion fails). The attempt row also mirrors the task's lease fields by trigger
(`lease_expires_at`, `claimed_by`, `dispatch_attempts`, `heartbeat_at`, `claimed_at`,
`src/hub/migrations_v10_sync.rs:120-128`), so an attempt's own lease history can be read without joining `tasks`.

**14. Structured information embedded in natural language.** NOW EXTENDED: `report_task_result` still stores a
typed JSON payload (`src/hub/results.rs`) alongside rendered text, but the JSON history/status columns are now
also mirrored into normalized `messages`/`message_parts` rows by trigger on every insert/update
(`src/hub/migrations_v10_sync.rs`), so a reader that wants structure no longer has to parse the JSON column itself
for history (`get_task view=history` reads the normalized rows with real cursor paging).

**15. Concurrent agents create duplicate executions/deliveries.** `check_fence` and `repeated_report`'s
`duplicate: true` are unchanged; `events::record_once` (`src/store/events.rs:23-38`) now gives every idempotency-
sensitive write (for example a task result) a stable key so a retried write is a no-op at the event level too.

**16. Sensitive information exposed through history/notifications/logs.** STILL THE SOFTEST CLASSIFICATION:
`launcher::sanitize::clean` is applied to question and report text, to the `questions`/`metrics` operator views,
and to the permission hook's rendered tool input, but no systematic re-audit of every free-text history surface
was done in either work stream. `tool_executions` audit rows (problem-adjacent, new: `src/hub/server_audit.rs`)
reduce arguments to identifying fields and never store free text, which narrows but does not close this gap.

**17. Recovery not deterministic or configurable.** NOW EXTENDED: `hub::recovery::decide` (pure) plus
`A2A_RECOVERY`/`A2A_MAX_RETRIES`/`A2A_MAX_REASSIGNMENTS`/`A2A_RETRY_BACKOFF_SECS` as before, plus two new budgets,
`A2A_RECOVERY_MAX_AGE_SECS` and `A2A_RECOVERY_MAX_COST_USD` (`src/hub/recovery.rs:25-35,171-176`), so automatic
recovery can also be bounded by wall-clock age and by recorded model cost, not only by attempt counts.

**18. Parent tasks forget delegated work.** `get_current_task`'s `delegated` field lists open or unread tasks the
agent itself sent (`src/domain/queries.rs:120-126`).

## Diagram

```mermaid
flowchart LR
    P[18 problems] --> C{Status now}
    C -->|14| IMP[Implemented]
    C -->|2| EXT[Implemented and extended: 13, 17]
    C -->|1| PART[Partially addressed: 4]
    C -->|1| INV[Still needs investigation: 16]
```

## Implementation details

Every item's action names a module documented in depth elsewhere in this set: execution identity and fencing in
`04-task-and-execution-lifecycle.md`, the typed result and verification contract in `05-control-protocol.md`,
delivery and acknowledgment in `06-reliable-communication.md`, the question broker (including the permission hook)
in `07-question-broker.md`, backend capability reporting in `08-backend-lifecycle.md` and `09-capability-registry.md`,
and the recovery policy (including the new budgets) in `10-recovery-engine.md`.

## Failure scenarios

Not applicable in the usual sense: this document records classification evidence, not a runtime path.

## Verification

Each item's module is covered by the tests listed in `01-current-architecture.md`'s verification section and in
the per-topic documents (03-10). Problem 4's permission hook specifically is covered by
`src/launcher/permission_hook.rs`'s own inline tests.

## Known limitations

- Problem 4 (native questions/permission requests) is only partially addressed: Claude Code gets a hook that
  records the request as a question; opencode has no equivalent, and the Claude Code path is not verified against
  a live session. See `08-backend-lifecycle.md`.
- Problem 16's classification is intentionally still the softest in this list: structured surfaces (questions,
  reports, the permission hook, the audit log) redact or avoid free text, but older plain chat-history surfaces
  were not re-audited.
