# MCP tool reference

## Problem

An agent needs to know exactly which of the hub's 24 tools to call, with which arguments, who may call it, and
what happens if it calls the wrong one, is not the right caller, or calls it twice.

## Why it matters

The tool catalog (`src/hub/server_catalog.rs:18-29`, combining `base_tools()`, `server_catalog_orchestration::tools()`
and `server_catalog_model::tools()`) is the only contract between an agent and the hub's operational state. A tool
description that is wrong, or a caller that does not know who may call what, produces either a refused call or —
worse — a call that silently does something other than intended.

## Current behavior: all 24 tools

Source of the exact id list: `src/targets/allow.rs:9-34` (`A2A_TOOLS`), cross-checked against the catalog by
`tests/unit/targets/allow_tests.rs`.

Each entry: purpose, required args, who may call, idempotent?

- **`register_agent`** — publish/update an AgentCard, report live tools. Req: `name`. Any agent, about itself.
  Yes (upsert).
- **`list_agents`** — discover agents, filterable by capability. No required args. Any agent. Yes (read). Each
  card's `skills` come from the `skills:` list of the agent's file (else from what it registered or opencode
  reports), at most 16 plain names of up to 64 characters.
- **`send_message`** — create a task, reply, or add a requirement. Req: `from`. Any agent; `requirement=true`
  only the requester. A new task with `idempotencyKey` returns the existing one, `duplicate: true`, on repeat.
- **`inbox`** — check assignee/requester notices. Req: `agent`. Any agent, about itself. Yes (marks seen unless
  `peek`).
- **`get_task`** — read a task by view. Req: `id`. Any agent with project access. Yes (read).
- **`list_tasks`** — list tasks with filters. No required args. Any agent. Yes (read).
- **`update_task`** — legacy claim/ask/finish path. Req: `id`, `agent`. Assignee. Legacy; superseded by
  `report_task_result` for finishing.
- **`claim_task`** — atomically take a `to:'any'` task. Req: `id`, `agent`. Any agent addressed by the task. No
  (first claimant wins).
- **`heartbeat_task`** — renew a claimed task's lease (schema in `server_lease::heartbeat_tool()`). Current
  assignee. Yes.
- **`cancel_task`** — cancel a non-terminal task. Req: `id`, `agent`. Requester or assignee. Yes once canceled.
- **`get_current_task`** — reconstruct an agent's own state. Req: `agent`. Any agent, about itself. Yes (read).
- **`report_task_result`** — finish or block a task with a typed result. Req: `agent`, `outcome`, `summary`.
  Assignee. Yes: same outcome twice is `duplicate: true`.
- **`ask_question`** — ask a decision; parks the task. Req: `agent`, `question`. Assignee. Yes: the same open
  question returns unchanged.
- **`answer_question`** — answer, escalate or cancel a question. Req: `from`. Requester (cancel: asker or
  requester). Yes: same answer twice is a no-op; a different one is refused.
- **`get_questions`** — read questions whole, by filter. No required args. Any agent with project access. Yes.
- **`retry_task`** — send a failed/stuck task to the same agent again. Req: `id`, `agent`. Requester. Yes
  (budget-bounded; refused once spent).
- **`reassign_task`** — move a task to another agent, new attempt. Req: `id`, `agent`, `to`. Requester. Yes
  (budget-bounded).
- **`ack_event`** — confirm receipt of a notification, optionally its resolution. Req: `agent`. Requester. Yes.
- **`publish_artifact`** — publish a named deliverable, versioned. Req: `agent`, `name`. Assignee. Yes: same name
  adds a version, never overwrites.
- **`get_artifact`** — read an artifact (list, or one version whole). Req: `taskId`. Any agent with project
  access. Yes (read).
- **`wait_for_answer`** — bounded wait for a question's answer (`timeoutSecs`, default 20, max 50). Req:
  `questionId`. Any agent with project access. Yes; a timeout is `timedOut: true`, never an error.
- **`wait_for_tasks`** — bounded wait until sent tasks need the requester. Req: `agent`. Requester (checked:
  only its own sent tasks). Yes.
- **`create_checkpoint`** — save progress for the next attempt or session. Req: `agent`, `summary`. Requester or
  assignee. Yes (each call adds a new, numbered checkpoint).
- **`verify_task`** — record verdicts on a task's acceptance criteria. Req: `from`, `id`, `results`. Requester,
  never the assignee of the same task. Yes: a criterion already settled is just settled again.

Full optional-argument lists for each tool are in the catalog source (`src/hub/server_catalog.rs`,
`server_catalog_orchestration.rs`, `server_catalog_model.rs`), not repeated here to keep this table readable.

## Diagram

```mermaid
stateDiagram-v2
    [*] --> submitted: send_message (no taskId)
    submitted --> working: claim_task / addressed by name
    working --> input_required: ask_question / report_task_result(outcome=input_required)
    input_required --> working: answer_question (reopens for the assignee)
    working --> verifying: report_task_result(outcome=completed) on a task with acceptanceCriteria
    verifying --> completed: verify_task (all passed/waived)
    verifying --> working: verify_task (a criterion failed; repair, bounded)
    verifying --> failed: verify_task (repair budget spent)
    working --> completed: report_task_result(outcome=completed), no criteria
    working --> failed: report_task_result(outcome=failed/blocked)
    failed --> working: retry_task / reassign_task (new execution attempt)
    submitted --> working: retry_task / reassign_task
    completed --> [*]
    failed --> [*]: budgets spent, left with requester
```

## Implementation details

- `extend` in `server_catalog_orchestration.rs:12-85` and in `server_catalog_model.rs:11-65` adds parameters to
  five and three pre-existing tools respectively, without changing their names: `send_message` gains
  `requiredCapabilities`, `capabilityPolicy`, `requirement`, `supersedes`, `scope`, `expiresAt`,
  `idempotencyKey`, `deadlineAt`, `optionalBlockedBy`, `acceptanceCriteria`; `get_task` gains `view`, `agent`,
  `cursor`, `limit`, `messageId`; `list_agents` gains `requiredCapabilities`, `compatibleOnly`; `register_agent`
  gains `availableTools`; `update_task` gains `executionId`; `ask_question` gains `expiresInSecs`.
- `report_task_result`'s `outcome` is one of `results::OUTCOMES` (`completed`, `failed`, `blocked`,
  `input_required`, `canceled`); each `blockers[].code` must be one of the 13 failure codes in
  `failure::TAXONOMY` — an unlisted code is refused, never coerced to a known one.
- `ask_question`'s `category` is one of `broker::CATEGORIES`; `permission`, `scope_change` and
  `business_decision` are decided as needing a human by the hub, never by the caller.
- `send_message`'s `acceptanceCriteria` accepts a list of plain text or of `{text, kind, check}` objects
  (`domain::verification::parse_criteria`); with criteria present, a completed result goes to `verifying`
  instead of `completed` directly (document 22).
- Tools that reply with routing information never echo back raw text: the catalog descriptions for `send_message`,
  `update_task` and `claim_task` all say explicitly "Replies with the task id, state and version, not its text".

## `get_task` views

`src/hub/server_views.rs:8-22` (`VIEWS`, 13 named views): `summary` (routing, callerRole, execution, result,
verification counts, pending questions, dependencies, `availableActions`), `execution` (every attempt),
`requirements` (the whole brief, every added requirement, `acceptanceCriteria`, `capabilityCheck`), `result`
(latest typed report + status message), `questions`, `history` (paged from the normalized `messages` table,
real SQL paging, `cursor`/`limit`), `message` (one message whole by `messageId`), `artifacts` (versioned list,
paged), `dependencies` (blockedBy, dependents, children, parent), `criteria` (the task's acceptance criteria and
their state), `tree` (the whole context, nested under parents), `trace` (the workflow trace: events with
`causedBy`, tool calls, usage totals), `full`. Reading a task under the requester's own `agent` name (without
`peek`) acknowledges the notification as read (`src/hub/server_views.rs:49-51`). Default `get_task` without
`view` is unchanged (4 KB cap with `truncated` marker, `page`, `full`).

## Failure scenarios

See document 14 for the authorization checks each tool enforces. In addition:

| Scenario                                                                             | Behavior                                                 |
| ------------------------------------------------------------------------------------ | -------------------------------------------------------- |
| `report_task_result {outcome: "completed", blockers: [...]}`                         | Refused: "a completed result has no blockers".           |
| `report_task_result {outcome: "failed", blockers: []}`                               | Refused: needs at least one blocker with a code.         |
| `report_task_result {outcome: "input_required"}` with no `question`/decision blocker | Refused.                                                 |
| A list argument (`files`, `evidence`, `blockers`, `artifacts`) over 200 entries      | Refused, never truncated.                                |
| `ask_question` with the same question text already open on the task                  | Same `questionId`, `duplicate: true`.                    |
| `send_message` with an `idempotencyKey` already used by the same `from`              | Returns the existing task, `duplicate`.                  |
| `verify_task` called by the task's own assignee                                      | Refused: "nobody verifies their own work" (document 14). |
| `wait_for_answer`/`wait_for_tasks` with `timeoutSecs` past the maximum               | Clamped to 50 s, not refused.                            |

## Verification

- `tests/unit/targets/allow_tests.rs:4` — `the_allow_list_tracks_the_hubs_tool_catalog_both_ways` (every catalog tool has
  an allow-list id in every target format, and vice versa).
- `tests/unit/hub/results_tests.rs:38` — `outcomes_and_their_required_fields_are_checked`.
- `tests/unit/hub/server_ask_tests.rs:17` — `a_question_is_stored_whole_parks_the_task_and_its_answer_reopens_it`.
- `tests/unit/hub/server_recovery_tests.rs:48` — `a_known_incompatible_assignment_is_refused_before_anything_is_created`
  (covers `send_message {requiredCapabilities}`).
- `tests/unit/hub/server_recovery_tests.rs:142` (covers `reassign_task`) —
  `a_reported_capability_mismatch_is_reassigned_by_the_hub_with_everything_intact`.
- `tests/unit/hub/server_contract_tests.rs:35` — `a_completed_result_is_verified_before_the_task_counts_as_done` (covers
  `acceptanceCriteria` and the `verifying` state).
- `tests/unit/hub/server_orchestration_tests.rs:232` — `views_never_cut_the_brief_and_page_history_without_loss_or_repeats`.
- Not covered by an automated test: every tool's JSON Schema validated against the MCP specification by an
  external client; `heartbeat_task`'s own schema (defined in `server_lease::heartbeat_tool()`, not re-inlined in
  this document).

## Migration from the legacy flow

`update_task` with a free-text `STATUS:`/`SUMMARY:` message in its `text` field still works unchanged. The mapping
to the typed tool:

| Legacy `update_task` usage                                               | Equivalent `report_task_result`         |
| ------------------------------------------------------------------------ | --------------------------------------- |
| `state: "completed"`, `text: "STATUS: completed\nSUMMARY: ..."`          | `outcome: "completed"`, `summary`       |
| `state: "failed"`, `text: "STATUS: failed\n...\nBLOCKERS:\n- CODE: ..."` | `outcome: "failed"`, `blockers: [...]`  |
| `state: "input-required"`, `text` holding a question                     | `outcome: "input_required"`, `question` |

`report_task_result` is preferred because it is structured (a failure's code decides recovery automatically,
document 13), validated, and redacted (document 14), and it is the only path that moves a task into `verifying`
when it has acceptance criteria; `update_task` stores only unstructured text and, per the test cited above
(`tests/unit/hub/server_contract_tests.rs:117`), still cannot skip verification for a task that has criteria.

## Known limitations

- `wait_for_answer` and `wait_for_tasks` poll the database every 400 ms on the caller's own MCP connection; a very
  large number of concurrent waiters each hold one such connection open, though never a database transaction.
- `publish_artifact`/`get_artifact` are separate tools now (the earlier release kept artifacts only inside
  `update_task`/`report_task_result`); the two paths were not independently cross-checked beyond both calling into
  the same `store::artifacts` module.
