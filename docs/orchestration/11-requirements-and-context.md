# Requirements and context recovery

## Problem

An agent that loses track of a task (a long session, a context compaction, a process restart) must be able to find
out again, from the hub's own records, what the task is, who asked for it, what the original brief said, what has
been added to it since, what was already decided, where a previous attempt left off, and whether anything is
blocking it. None of that may depend on a model remembering it.

## Why it matters

The project's stated principle is that the harness owns operational state and models reason over it. If a worker's
only source of truth for "what am I supposed to do" were its own conversation history, a compaction or a restart
would silently drop a requirement the requester added later, lose the one checkpoint the previous attempt left,
or make the agent re-ask a question it already answered. `get_current_task` exists so that recovery is a database
read, not a guess.

## Current behavior

The original brief is never rebuilt or summarized: it is the first message of the task's `history` JSON column, read
back whole by `domain::queries::requirements_of` (`src/domain/queries.rs:72-91`), which `current_execution`
(`src/domain/queries.rs:95-117`) calls for `get_current_task`'s `current.requirements.original`.

Anything the requester adds afterward is a row in `instructions` (schema v10, `src/hub/migrations_v10.rs:62-84`),
written only through `requirements::add` (`src/hub/requirements.rs:39-91`). There are **four scopes**, from widest
to narrowest (`requirements::SCOPES`, `src/hub/requirements.rs:15`): `workspace` (every task of the requester in a
project folder), `context` (every task of a context), `agent` (every task the requester gives one agent), and
`task`. The requester sets a `task` or `context` requirement with `send_message {taskId, requirement:true}` (task
scope, also wakes the assignee) or `send_message {contextId, requirement:true}` (context scope, no task created) —
`src/hub/server_send.rs:72-94`. A `workspace` or `agent`-scope requirement needs no task at all and goes through
`Hub::context_requirement` (`src/hub/server_send.rs:278-320`), which also accepts `scope: "context"` explicitly. A
worker's own message is never written to `instructions`: `send_message` only adds a requirement when the caller
matches `row.from_agent` (`src/hub/server_send.rs:73-75`).

`requirements::for_task` (`src/hub/requirements.rs:104-142`) returns every row that holds for one task: its own
(`scope='task'`), its context's (`scope='context'`), its assignee's (`scope='agent'`, matched by the agent's row in
`agents`), and its workspace's (`scope='workspace'`, matched by `directory`) — all filtered to the same
`created_by`. **Order of application**: `ORDER BY CASE scope WHEN 'workspace' THEN 0 WHEN 'context' THEN 1 WHEN
'agent' THEN 2 ELSE 3 END, priority, created_at, rowid` (`src/hub/requirements.rs:120-121`) — workspace is listed
first, task last, and a later entry in the list outranks an earlier one: "listed in the order they apply: workspace,
context, agent, task; within a scope by priority, then time. A later entry outranks an earlier one"
(`src/domain/queries.rs:89`).

**Expiry.** A requirement may carry `expiresAt` (ISO-8601); `for_task`'s default call excludes a row once
`expires_at <= now` as well as an inactive one (`src/hub/requirements.rs:119`, the `expired` computed column at
line 112). `include_inactive=true` (used by `get_task view=requirements`) lists superseded and expired rows too,
each still marked `active` accordingly (`src/hub/requirements.rs:131`).

`supersedes` lets a requester replace a requirement it wrote earlier: `requirements::add` checks that the named id
belongs to the same author, then marks it `active = 0` instead of deleting it (`src/hub/requirements.rs:60-77`). A
superseded row is omitted by the default `for_task` call unless `include_inactive` is passed.

`get_current_task` (`src/hub/server_exec.rs:43-81`) calls `domain::queries::current_execution`
(`src/domain/queries.rs:95-117`), which assembles the full recovery picture for one task: the task's identity,
revision and objective; its current `execution` (`executions::ensure_current`); `requester`; `requirements`
(original brief, added requirements, and `acceptanceCriteria` from `contracts::list`, with `superseded` stripped
for this view); the one open `pendingQuestion`; **`decisions`** — the context's answered questions for this
requester, newest first (`checkpoints::decisions`, `src/store/checkpoints.rs:75-93`); **`checkpoint`** — the newest
checkpoint the assignee (or requester) saved for this task, if any (`checkpoints::latest`,
`src/store/checkpoints.rs:54-72`), explicitly marked `"the agent's own account of its progress; verify what matters
before building on it"`; and **`artifacts`** — every deliverable published on the task (`artifacts::list`). When
several tasks are open for the agent, `get_current_task` (`src/hub/server_exec.rs:59-79`) returns
`selectionRequired` and the list instead of guessing which one the caller means; a call naming no task and finding
none returns `current: null`. Every successful single-task read also records a `context_recovered` event
(`src/hub/server_exec.rs:62-71`).

## Diagram

```mermaid
sequenceDiagram
    participant Agent
    participant Hub
    participant DB as hub.db

    Agent->>Hub: get_current_task {agent, taskId?}
    Hub->>DB: open task(s) assigned to agent (session or project scoped)
    alt zero open tasks
        Hub-->>Agent: current: null
    else exactly one
        Hub->>DB: ensure_current execution
        Hub->>DB: original brief (history[0]) + instructions (workspace, context, agent, task)
        Hub->>DB: open question, newest checkpoint, decisions, artifacts
        Hub-->>Agent: current { task, execution, requirements, pendingQuestion, checkpoint, decisions, artifacts }
        Hub->>DB: record_event context_recovered
    else several
        Hub-->>Agent: selectionRequired + tasks[]
    end
```

## Implementation details

- `instructions.scope` is one of `task`, `context`, `workspace`, `agent`, enforced by a `CHECK` constraint
  (`src/hub/migrations_v10.rs:68`); each scope needs its own field (`taskId`, `contextId`, `directory`, `to`
  respectively — `src/hub/requirements.rs:44-55`).
- A requirement always needs non-empty text; a blank one is refused before any write
  (`src/hub/requirements.rs:40-43`).
- `supersedes` is validated against the author so one requester cannot retire another's requirement by naming its
  id (`src/hub/requirements.rs:60-71`); it is not restricted to the same context, so a `workspace`- or
  `agent`-scope requirement can be superseded by its own author from any task.
- Requirements survive retry and reassignment because they live apart from `task_executions`: opening a new
  attempt never touches `instructions`, and the task itself is never rebuilt from text.
- A checkpoint is explicitly not authoritative: `checkpoints::latest` labels it the agent's own account
  (`src/store/checkpoints.rs:66`), never merged into the brief or a requirement.

## Failure scenarios

| Scenario                                                    | Behavior                                                         |
| ----------------------------------------------------------- | ---------------------------------------------------------------- |
| Non-requester tries `send_message {requirement:true}`       | Refused: "only the requester may add a requirement".             |
| `supersedes` names another author's requirement             | Refused: "is not a requirement of yours" (`requirements.rs:70`). |
| Two or more open tasks, `get_current_task` with no `taskId` | `selectionRequired: true`, both listed; no guess made.           |
| Empty requirement text                                      | Refused: "a requirement needs text" (`requirements.rs:41-43`).   |
| A `workspace` requirement with no `directory`               | Refused: "needs 'directory'" (`requirements.rs:47`).             |

## Verification

- `tests/unit/hub/server_orchestration_tests.rs:301` —
  `a_requirement_added_later_is_durable_and_only_the_requester_can_set_one`.
- `tests/unit/hub/server_orchestration_tests.rs:188` —
  `an_agent_cannot_read_or_report_another_agents_task_through_these_tools`.
- `tests/unit/hub/server_orchestration_tests.rs:163` — `several_open_tasks_are_never_guessed_between`.
- `tests/unit/hub/server_orchestration_tests.rs:45` —
  `a_worker_that_forgot_everything_recovers_its_task_and_its_result_reaches_the_requester`, the
  `get_current_task` recovery path end to end.
- `tests/unit/hub/server_contract_tests.rs:242` —
  `a_checkpoint_survives_into_the_next_attempt_and_a_context_reads_as_a_tree_and_a_trace`, covering
  `checkpoint` and `decisions` reaching `get_current_task` after a retry.
- No automated test covers a `workspace`- or `agent`-scope requirement applying across more than one task through
  `get_current_task` directly (as opposed to through `requirements::for_task`'s own SQL); this document's reading of
  the four-scope precedence is from the source only.

## Known limitations

- There is no "decisions" table of its own: `decisions` (schema v10, `src/hub/migrations_v10_model.rs:192-209`) is
  populated only from answered questions (by trigger and backfill, `src/hub/migrations_v10_sync.rs:281-288`), so a
  decision not routed through a question is not recorded there.
- A checkpoint is the agent's own account, not verified by the hub; `get_current_task` labels it as such but does
  not check it against anything.
- The original brief is always read whole, never condensed (no context-summary engine beyond the raw
  `context_summaries` row a checkpoint writes alongside itself), which keeps it accurate but means a very long first
  message is also read back in full on every `get_current_task` call.
