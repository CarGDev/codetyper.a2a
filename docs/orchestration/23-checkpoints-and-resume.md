# Checkpoints and resume

## Problem

A long task can outlast one model session: a context compaction, a retry after a lease expiry, a reassignment, or
a verification repair all start a new attempt with a fresh session. Without somewhere to leave "here is what I
did, here is what is left, here is the evidence", every new attempt has to reconstruct progress from the raw
conversation history, or redo work already done.

## Why it matters

The harness already keeps the brief and the requirements durable (document 11); a checkpoint extends the same
principle to the assignee's own account of progress, so that a new attempt or a post-compaction session can read
"where things stand" from the database instead of guessing from a long history, while still being clearly marked
as the agent's own claim, not a verified fact.

## Current behavior

**Saving a checkpoint.** `create_checkpoint {agent, taskId?, summary, completedSteps[], remainingSteps[],
evidence[], tokenCount?}` (`src/hub/server_exec.rs:134-158`) may be called by the task's assignee **or**
requester (`domain::commands::create_checkpoint`, `src/domain/commands.rs:327-374`, lines 335-339: `agent !=
row.to_agent && agent != row.from_agent` is refused). Each of `completedSteps`, `remainingSteps` and `evidence`
must be a list (lines 341-349). `summary` is cleaned with `sanitize::clean` before storage
(`src/hub/server_exec.rs:141`).

**What gets written.** `store::checkpoints::save` (`src/store/checkpoints.rs:23-51`) writes two things together:
one `execution_checkpoints` row, numbered by a per-task `sequence` (`COALESCE(MAX(sequence), 0) + 1`, so
checkpoints of the same task are ordered and never collide), tied to the task's current execution; and one
`context_summaries` row for the same context, numbered by its own per-context `version`, chained to the previous
summary via `previous_summary_id` and to the newest event via `through_event_id`. A `checkpoint_created` event is
recorded (`src/domain/commands.rs:365-372`).

**Reading a checkpoint back.** `get_current_task` (via `domain::queries::current_execution`,
`src/domain/queries.rs:95-117`) returns `checkpoint` — the newest checkpoint of the task, from whichever attempt
wrote it (`store::checkpoints::latest`, `src/store/checkpoints.rs:54-72`) — explicitly marked: `"the agent's own
account of its progress; verify what matters before building on it"` (line 66). It also returns `decisions` — the
context's answered questions for this requester, newest first (`store::checkpoints::decisions`, lines 75-93),
joined so that only tasks of the _same requester_ in the context are considered. Both ride along on the same
`get_current_task` call an agent makes to recover after any gap in its own memory, next to the brief,
requirements, acceptance criteria and published artifacts.

**Who resumes from a checkpoint, and when.** A checkpoint is not consumed or cleared by being read; it simply
stays as the newest row for the task. So every subsequent attempt — a retry, a reassignment, or a verification
repair (`executions::open_next`, document 22) — and every new session of the same assignee after a compaction, all
see the same newest checkpoint through `get_current_task`, until a later checkpoint replaces it as "newest".

## Diagram

```mermaid
sequenceDiagram
    participant Assignee
    participant Hub
    participant DB as hub.db

    Assignee->>Hub: create_checkpoint {agent, taskId, summary, completedSteps, remainingSteps, evidence}
    Hub->>DB: store::transaction { execution_checkpoints row (sequence N) + context_summaries row (version M) }
    Hub-->>Assignee: {checkpointId, taskId, sequence}
    Note over Assignee,DB: Context compaction, retry, reassignment, or repair happens here.
    Assignee->>Hub: get_current_task {agent, taskId}
    Hub->>DB: newest execution_checkpoints row + decisions for this requester in this context
    Hub-->>Assignee: current { ..., checkpoint, decisions }
```

## Implementation details

- `execution_checkpoints.completed_steps`/`remaining_steps`/`evidence` are stored as JSON with a `CHECK
(json_valid(...))` constraint (`src/hub/migrations_v10_model.rs:264-276`), so a malformed list can never be
  written, only refused.
- `UNIQUE (task_id, sequence)` on `execution_checkpoints` makes the sequence number a real, collision-free
  ordering, not just a convention.
- `store::checkpoints::decisions` filters by `t.from_agent = requester` (`src/store/checkpoints.rs:82`), so one
  context's decisions are never shown to a different requester that happens to share the context id.

## Failure scenarios

| Scenario                                                        | Behavior                                                                 |
| --------------------------------------------------------------- | ------------------------------------------------------------------------ |
| A non-requester, non-assignee calls `create_checkpoint`         | Refused: "only the requester or assignee may checkpoint".                |
| `completedSteps`/`remainingSteps`/`evidence` is not a list      | Refused by name, before any write.                                       |
| A task has no checkpoint yet                                    | `get_current_task`'s `checkpoint` field is `null`; nothing else changes. |
| Two checkpoints are saved for the same task in quick succession | Each gets its own `sequence`; newest wins.                               |

## Verification

- `tests/unit/hub/server_contract_tests.rs:242` —
  `a_checkpoint_survives_into_the_next_attempt_and_a_context_reads_as_a_tree_and_a_trace` (covers a checkpoint
  surviving a retry/reassignment and still being readable from `get_current_task`, with `view=tree`/`trace`).
- Not covered by an automated test: a checkpoint saved by the requester rather than the assignee; `tokenCount`
  being read back anywhere (it is stored on `context_summaries.token_count` but no reader surfaces it in this
  pass); more than two checkpoints of the same task in sequence.

## Known limitations

- There are no automatic checkpoints: an agent that never calls `create_checkpoint` leaves nothing behind for the
  next attempt beyond the ordinary task history.
- Nothing structural (a git commit, a worktree snapshot, a file hash) is captured as checkpoint evidence; evidence
  is whatever free text the agent supplies.
- There is no replay of steps: `completedSteps`/`remainingSteps` are read as text for a human or model to act on,
  not executed or diffed against anything.
- A checkpoint is explicitly the agent's own account, not verified by the hub; nothing cross-checks it against the
  task's actual state (its artifacts, its acceptance criteria) before showing it back.
