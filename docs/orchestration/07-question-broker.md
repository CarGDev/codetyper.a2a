# Question broker

## Problem

A question an assignee needs answered can arrive through several paths (an explicit ask, a blocker in a result, a
plain-language sentence the dispatcher detected, a Claude Code permission prompt), and must be deduplicated,
routed to the right authority, answered exactly once, escalated or expired if nobody answers in time, even if the
requester is away for a long time.

## Why it matters

Without a single broker, the same question could be asked repeatedly, answered inconsistently, answered by
someone with no authority to decide it, or left open forever with no one ever told.

## Current behavior

### Mechanisms (`src/hub/question_broker.rs:18`)

| Mechanism  | Captured by                                                                                   |
| ---------- | --------------------------------------------------------------------------------------------- |
| a2a        | `ask_question`, or the legacy `update_task` state `input-required` path                       |
| blocker    | a blocker in `report_task_result` whose outcome needs a decision                              |
| detected   | the dispatcher's turn inspector, reading a last reply that was never registered as a question |
| native     | reserved for a backend that emits its own question event; no backend does                     |
| permission | the Claude Code `PermissionRequest` hook (see below); NOT implemented for opencode            |

### Deduplication (`question_broker.rs::dedup_key`)

The key is the question's `nativeQuestionId` when given (the permission hook uses `session:tool:shown-input`),
else a SHA-256 digest of the lower-cased, whitespace-collapsed question text. Asking the same open question again
on the same task returns the existing id and spends no budget.

### Authority (`question_broker.rs::authority_for`)

| Category           | Authority |
| ------------------ | --------- |
| permission         | human     |
| scope_change       | human     |
| business_decision  | human     |
| clarification      | requester |
| technical_decision | requester |
| requirements       | requester |

Decided by the hub from the category the asker gave, never by the asker itself.

### Lifecycle

`open` → `answered` (requester replied) → `closed` with `resolution`:

| Resolution | When                                                                               |
| ---------- | ---------------------------------------------------------------------------------- |
| delivered  | the dispatcher hands the reopened task back to the execution that asked            |
| canceled   | `answer_question {action: cancel}` by the asker or the requester                   |
| superseded | the task was retried, reassigned, or repaired while the question was open          |
| task-ended | the task reached a terminal state with the question still open                     |
| escalated  | NOT a closing resolution: the question stays `open`, its authority becomes `human` |
| expired    | the question passed its deadline unanswered; its task is failed in the same step   |

### Answering (`server_ask.rs::answer_question`)

Only the requester may answer or escalate; only the asker or the requester may cancel. An option id must exist on
the question. A question whose authority is `human` is refused without `userConfirmed=true`; the confirmation is
recorded on the `question_answered` event, but it is the orchestrator model's own attestation, not independent
proof a person decided. The same answer text submitted twice is a no-op (`duplicate: true`); a different answer
to an already-answered question is refused.

### Late answers

An answer to a question whose task has already reached a terminal state is refused, and the question is closed as
`task-ended` on the way out.

### Budget (`src/hub/questions.rs`)

`A2A_MAX_QUESTIONS` (default 2, `0` = no limit) caps how many times one task may move to `input-required`; a task
the requester called `trivial` may ask only once. The budget applies to `a2a`-mechanism questions only: what the
harness itself captured (`blocker`, `detected`, `permission`) is never refused for budget, because refusing would
lose the question rather than the asker's attempt to ask one.

### Escalation and expiry — NOW IMPLEMENTED (dispatcher "questions" tick stage, `src/dispatcher/followup.rs::

follow_up_questions`)

An open question older than `A2A_QUESTION_ESCALATE_SECS` (default 1800 s, `0` = never) becomes the user's to
decide (authority set to `human`, `escalated_at` stamped, once per question, `questions::escalate_overdue`), with
a `question_escalated` event, and its requester nudge is released for one more delivery. A question past its own
`expires_at` (set via `ask_question {expiresInSecs}`) or older than `A2A_QUESTION_EXPIRE_SECS` (default 0 =
never, `questions::overdue_for_expiry`) is closed as `expired` and its task fails in the same step with a
`question_expired:` message, mapped to failure code `USER_DECISION_REQUIRED`
(`src/hub/failure.rs::classify_system_text`, matching the `question_expired` prefix). The question itself is kept
(readable via `get_task view=questions`); `retry_task` sends the task again.

### Native permission requests — Claude Code implemented, opencode still open

Claude Code: `init --claude` installs the documented `PermissionRequest` hook (`src/targets/settings.rs`), which
runs `oc statusline --hook permission` (`src/launcher/permission_hook.rs::handle`). When a Claude Code session
working on a task is about to call a tool, the hook records the request as a question of that task (mechanism
`permission`, authority `human`, deduplicated by `session:tool:shown-input`, the tool's input cleaned of
credential-looking strings before it is shown). The session is matched by the execution's bound session, or, for
a headless turn, by the task's own conversation id (`claude_conversation_ids`). The hook prints no decision, so
Claude Code does exactly what it would have done anyway: an interactive pane shows its own prompt, a headless turn
still denies the call; nothing is ever auto-approved from here. This is NOT verified against a live Claude Code
session.

opencode: NOT implemented. opencode's v2 plugin API documents `ctx.permission.hook("evaluate", ...)`, but this
repository ships a TUI plugin only (`plugins/a2a`); capturing a permission event needs a new server-side plugin
that does not exist yet. This remains the one open backend integration for this problem.

## Diagram

```mermaid
stateDiagram-v2
    [*] --> open: ask_question / blocker / detected / permission (Claude Code only)
    open --> answered: answer_question{action: answer}
    open --> open: escalate (authority -> human, once, after A2A_QUESTION_ESCALATE_SECS or action: escalate)
    answered --> closed_delivered: dispatcher hands answer to the asking execution
    open --> closed_canceled: answer_question{action: cancel}
    open --> closed_superseded: retry_task / reassign_task / repair
    open --> closed_task_ended: task reaches a terminal state
    open --> closed_expired: past expires_at or A2A_QUESTION_EXPIRE_SECS; task fails
    closed_delivered --> [*]
    closed_canceled --> [*]
    closed_superseded --> [*]
    closed_task_ended --> [*]
    closed_expired --> [*]
```

## Implementation details

- `render` turns a question into the task history text (question, context, every option, the recommended one
  marked), so a requester reading history sees the whole question, not a summary.
- `answer_text` combines an option's label with free text when both are given.
- `earlier_answers` surfaces the newest answered questions of the same context, same requester, same directory
  pair, so a later task in the same context does not have to ask the user again for a decision already made.
- The permission hook's `INPUT_MAX_CHARS` (400) bounds how much of a tool's rendered input is kept in the
  question's context, after sanitization.

## Failure scenarios

- An option id that does not exist on the question: refused, naming the question.
- A question asked past the task's budget: refused with the exact instruction to assume a safe default and name
  it `ASSUMED:`, or to fail the task naming what is missing.
- Escalating a question that is not open: refused.
- A permission-hook call whose session is not working on any task: nothing is recorded (`handle` returns `None`),
  so the orchestrator's own session never gets a spurious question.

## Verification

`tests/unit/hub/server_ask_tests.rs` (ask/answer/escalate/cancel paths), `tests/unit/hub/server_workflow_tests.rs` (the
question surviving an orchestrator process restart), `tests/unit/dispatcher/turn_inspect_tests.rs` (detected mechanism),
`tests/unit/dispatcher/followup_tests.rs` (escalation and expiry stage), `tests/unit/launcher/permission_hook_tests.rs`
(a working session's request becomes one question, deduplicated; an unknown session records nothing; a
credential in the tool input is never shown).

## Known limitations

- Native backend questions and permission requests are unsupported for opencode; only the Claude Code
  `PermissionRequest` hook exists, and it is not verified against a live Claude Code session.
- `userConfirmed=true` is recorded as the orchestrator's claim, not as cryptographic or otherwise independent
  proof that a human made the decision.
- `A2A_QUESTION_EXPIRE_SECS=0` (the default) means no question expires on its own unless it carries its own
  `expiresInSecs`; a question with neither stays `open` until the task ends, is answered, or is superseded.
