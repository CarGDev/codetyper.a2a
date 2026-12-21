# Observability

## Problem

Every state change, recovery decision, question, tool call and model-usage event this engine produces needs to be
visible after the fact — to an operator inspecting a task, to the recovery policy's own idempotency check, and to
an aggregate view of how the whole system is behaving, without guessing from scattered timestamps.

## Why it matters

Recovery decisions (document 13) and failure classification both depend on being able to tell, from the database
alone, what already happened to a task: was it already recovered once? did the requester already see this result?
The `events` table is append-only and best-effort by design, so it is also the one place every component can
safely write to without risking a task update; `tool_executions` and `model_usage` extend that to "what did the
system itself do" and "what did it cost".

## Current behavior

**Event identity and causation.** Every event row now carries (`src/hub/migrations_v10_model.rs:350-354`, filled
by `trg_events_ai`, `src/hub/migrations_v10_sync.rs:152-158`): `event_uuid` (a stable id, not just the row's
integer `id`), `recorded_at`, `correlation_id` (defaults to the task's `context_id`), `causation_event_id` — the
id of the previous event of the _same task_ (excluding `usage` events), found with
`SELECT MAX(id) FROM events WHERE task_id = NEW.task_id AND id < NEW.id AND kind != 'usage'`. This is how
`store::events::workflow_trace` (below) reconstructs a causal chain without the caller tracking it itself.
`record_once` (`src/store/events.rs:23-38`) additionally takes an `idempotency_key`, enforced by the unique index
`uq_events_idempotency`, so a retried write of the same logical event is a no-op rather than a duplicate row.

**Event kinds this engine added**, each verified at the cited line:

| Kind                                                    | Where it is recorded                                                    |
| ------------------------------------------------------- | ----------------------------------------------------------------------- |
| `task_result`                                           | `src/domain/commands.rs:204-212` (via `record_once`)                    |
| `recovery_decision`                                     | `src/hub/recover_ops.rs:218-225`                                        |
| `task_retried` / `task_reassigned`                      | `src/hub/recover_ops.rs:137-149`                                        |
| `requirement_added`                                     | `src/hub/server_send.rs:83` / `:311-318`                                |
| `question_created`/`answered`/`escalated`/`canceled`    | `src/domain/commands_questions.rs:75-89, 222-226, 174, 157`             |
| `question_detected` / `question_resolved`               | `src/dispatcher/turn_inspect.rs:193` / `src/dispatcher/followup.rs:106` |
| `question_expired`                                      | `src/dispatcher/followup.rs:149`                                        |
| `turn_inspected`                                        | `src/dispatcher/turn_inspect.rs:149-159`                                |
| `context_recovered`                                     | `src/hub/server_exec.rs:62-69`                                          |
| `notification_acknowledged` / `notification_resolved`   | `src/domain/commands_recovery.rs:106-118`                               |
| `notification_reminder` / `notification_unacknowledged` | `src/dispatcher/followup.rs:214-219` / `:204-210`                       |
| `checkpoint_created`                                    | `src/domain/commands.rs:365-372`                                        |
| `artifact_published`                                    | `src/domain/commands.rs:302-309`                                        |
| `repair_required`                                       | `src/domain/verification.rs:243-250`                                    |
| `task_verified`                                         | `src/domain/verification.rs:130-137`                                    |

**`tool_executions`.** `server_audit::record` (`src/hub/server_audit.rs:30-76`) writes one row per hub tool call
(except the four reads in `NOT_RECORDED`): `tool_name`, `state` (`completed`/`failed`), `agent`, `task_id`,
`execution_id` (resolved from the task), `session_id`, `duration_ms`, a short list of identifying argument fields
(never free text, document 14), and a sanitized, capped `error` on failure. This is what `store::events::
workflow_trace` reports as `toolCalls`, and what `codetypera2a metrics`' `toolCalls.byTool`/`failedByTool` count.

**`model_usage`: estimated vs. billed.** `trg_events_usage` (`src/hub/migrations_v10_sync.rs:159-170`) turns every
`usage`-kind event with a `model` into one `model_usage` row, splitting the cost by `detail.cost_source`: when the
source is `"opencode"` the figure is treated as billed (`actual_cost_microusd`); otherwise it is
`estimated_cost_microusd`. The two columns are never both set for the same row, and a backend that reports no
cost leaves both `NULL` — "unknown" is never coerced to zero (`src/store/metrics.rs` comment, line 2; proven by
`tests/unit/store/tests.rs`'s `an_event_that_must_exist_once...` test, which asserts `estimatedCostMicroUsd` is JSON
`null`, not `0`). The pre-existing marker `cost_source: cost.map(|(_, est)| if est { "estimate" } else {
"opencode" })` (`src/dispatcher/nudges.rs:366`) is what sets this per delivered nudge.

**`get_task view=trace`.** Backed by `domain::queries::workflow_trace` -> `store::events::workflow_trace`
(`src/store/events.rs:42-78`): every lifecycle event of the task, oldest first, with `causedBy` (the
`causation_event_id`), every tool call, and a `usage` summary (`rows`, `estimatedCostMicroUsd`,
`actualCostMicroUsd`, both summed across the task's `model_usage` rows joined through `events.id`). This is the
one view that gives a single JSON document covering state changes, tool calls and cost together for one task.

**`get_task view=tree`.** Backed by `domain::queries::context_tree` -> `store::tasks::context_tree`
(`src/store/tasks.rs:165-211`): every task of the same context, nested under its parent (`nest`, lines 187-210,
depth-capped at 64), each annotated with its own attempt count and open-question count. This is the operator's
view of a whole delegation tree, not just one task.

**`oc trace`.** `src/launcher/oc.rs` reads the task and its events and formats them chronologically; this is the
pre-existing, terminal-facing counterpart to `get_task view=trace`, but it does not include tool calls or usage
totals the way the MCP view does.

**`codetypera2a metrics [--hours N] [--json]`** (`hub::operator_view::run_metrics`,
`src/hub/operator_view.rs:135-178`, computed by `store::metrics::collect`, `src/store/metrics.rs:35-89`) reports,
for the window (default 24 h):

- **tasks**: count by state.
- **executions**: count by state, by how they were opened (`reason`: initial/retry/reassign), failures by code,
  average run time in seconds.
- **recovery**: decisions by action (`notify_requester`/`retry`/`reassign`), and counts of "silent turn" event
  kinds (`lease_retry`, `lease_failed`, `turn_inspected`, `question_detected`).
- **notifications**: counts by status, how many are delivered-not-acknowledged, total reminders sent, average
  delivery and acknowledgment latency in seconds.
- **questions**: counts by state and by mechanism, how they closed, how many were escalated, average answer
  latency.
- **verification**: criteria counts by status, how they were settled (`verified_how`), total repairs.
- **toolCalls**: counts by tool, and failures by tool.
- **usage**: row count, total tokens in/out, total estimated and billed cost (kept apart), and how many usage rows
  carry no cost at all (`rowsWithoutAnyCost`).
- **agents**: per-agent attempt count, completed/failed counts, first-attempt success rate, average run time,
  questions asked, criteria passed — explicitly noted as not comparable agent to agent, since the tasks behind two
  agents' numbers are not the same tasks (`src/store/metrics.rs:92-93`).

`operator_view::open_read_only` opens the database `SQLITE_OPEN_READ_ONLY` for both `questions` and `metrics`, so
neither can write anything; `render_metrics` (`src/hub/operator_view.rs:181-214`) is the text form, every value
run through `sanitize::line`.

## Diagram

```mermaid
flowchart LR
    subgraph Writers
        Hub[Hub tool handlers / domain commands]
        Dispatcher[Dispatcher stages]
    end
    Hub -- store::events::record / record_once --> Events[(events table)]
    Dispatcher -- record_event --> Events
    Hub -- server_audit::record --> Tools[(tool_executions)]
    Events -- trg_events_usage --> Usage[(model_usage)]
    Events --> Trace["get_task view=trace: events + causedBy + toolCalls + usage"]
    Events --> Tree["get_task view=tree: the whole context, nested"]
    Events --> Questions[codetypera2a questions: open decisions]
    Events --> Metrics[codetypera2a metrics: aggregated over a window]
    Events --> Recovery[recover_ops::decide: reads prior recovery_decision events]
```

## Implementation details

- `events` carries no foreign keys on purpose (append-only, best-effort), so tracing can never fail a call that
  otherwise succeeded.
- `recover_ops::recover_observed` uses the absence of a recent `recovery_decision` event as its own idempotency
  check, so a dispatcher restart never re-decides a failure twice.
- `operator_view::collect` is the single function both the text and `--json` output paths of `codetypera2a
questions` go through, and `store::metrics::collect` is the equivalent single source for `metrics`, so the two
  output forms of each command can never drift apart.

## Failure scenarios

| Scenario                                                   | Behavior                                                  |
| ---------------------------------------------------------- | --------------------------------------------------------- |
| `codetypera2a questions`/`metrics` run while mid-write     | Read-only connection; sees whatever the last commit left. |
| The hub database does not exist yet                        | Both commands print an empty/zero result and exit 0.      |
| `--hours` outside 1-8760                                   | `metrics` refuses with a usage message and exit code 2.   |
| The database is a schema version this binary does not read | Refused with a named version mismatch, not a crash.       |

## Verification

- `tests/unit/hub/operator_view_tests.rs` —
  `the_view_lists_open_questions_whole_and_a_tasks_attempts_and_cleans_agent_text` (also exercises
  `metrics::collect` and `render_metrics` against the same fixture, proving `estimatedCostMicroUsd` renders as
  `unavailable`, not `0`).
- `tests/unit/store/tests.rs` — `an_event_that_must_exist_once_exists_once_and_a_trace_reads_as_a_chain` (causation chain,
  `record_once` idempotency, null-not-zero cost).
- `tests/unit/store/tests.rs` — `a_context_reads_as_a_tree_of_its_tasks` (covers `view=tree`'s nesting).
- `tests/unit/dispatcher/turn_inspect_tests.rs:55` — `a_detected_question_parks_the_task_once_and_is_marked_as_detected`
  (covers `question_detected`/`turn_inspected`).
- `tests/unit/dispatcher/followup_tests.rs:29` — `an_unacknowledged_result_is_sent_again_a_bounded_number_of_times`
  (`notification_reminder`/`notification_unacknowledged`).
- `tests/unit/dispatcher/followup_tests.rs:100` — `a_handover_binds_the_execution_and_settles_an_answered_question`
  (`question_resolved`).
- `tests/unit/hub/server_orchestration_tests.rs:371` — `acknowledging_a_notification_is_recorded_once_with_what_was_done`
  (`notification_acknowledged`/`notification_resolved`).
- `tests/unit/hub/server_contract_tests.rs:242` —
  `a_checkpoint_survives_into_the_next_attempt_and_a_context_reads_as_a_tree_and_a_trace` (covers `view=trace`
  and `view=tree` together with checkpoints).
- Not covered by an automated test: `oc trace`'s rendering of every new event kind in one combined run against a
  real multi-step task; cost estimation accuracy (`cost_source: "estimate"`) against a real opencode session;
  `codetypera2a metrics` against a database with real multi-day history (fixtures are small and synthetic).

## Known limitations

- There is no dashboard; the consumers of `events`/`tool_executions`/`model_usage` are `oc trace`,
  `codetypera2a questions`, `codetypera2a metrics`, `get_task view=trace`/`view=tree`, and the recovery policy's
  own idempotency check — all point-in-time or per-task/per-window reads, not a live aggregate view.
- There is no consumer framework: anything that wants to react to an event kind must poll `events` itself; the
  idempotency key and causation id make that safe to do with its own cursor, but nothing provides the cursor for
  it.
- `codetypera2a metrics`' per-agent comparison is explicitly not apples-to-apples: the note in its own output says
  so, because the tasks behind two agents' numbers differ.
