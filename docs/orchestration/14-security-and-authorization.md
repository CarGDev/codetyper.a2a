# Security and authorization

## Problem

Several agents share one hub: an assignee must not be able to act as a requester, a requester must not read or
change another agent's task, an assignee must never be able to verify its own work, a decision that needs a human
must not be settled by a model's own say-so, and a harness that runs shell commands on the user's behalf must do
so only when explicitly turned on and only with its output cleaned.

## Why it matters

The hub is the only place operational trust decisions can live, because prompts are deliberately kept free of
agent-written text (see "prompt-injection boundary" below). If authorization lived in the agent's own reasoning
instead of in the hub's tool handlers, a prompt-injected or confused agent could grant itself permissions no rule
ever gave it; if the harness ran commands by default, a task description could turn into an executed shell command
nobody asked for.

## Current behavior

**Assignee-only and requester-only rules, per tool.**

Each entry: tool — who may call it — enforced at.

- `claim_task` — any agent addressed by `to_agent` or `to_agent='any'` — `src/hub/server_tasks.rs:295-319`.
- `report_task_result`, `ask_question`, `publish_artifact` — the task's current assignee —
  `domain::commands::as_assignee` (`src/domain/commands.rs:52-66`).
- `answer_question`, `retry_task`, `reassign_task`, `ack_event` — the task's requester —
  `domain::commands_questions::answer_question` / `commands_recovery::reopen_task`/`acknowledge_event`.
- `verify_task` — the requester, never the assignee of the same task — `domain::verification::verify` (below).
- `send_message {requirement:true}` — the requester only (task/context scope); `context_requirement` for
  workspace/agent scope — `src/hub/server_send.rs:73-75, 278-320`.
- A reply on an existing task (`send_message {taskId}`) — anyone, but only a reply **from the requester**
  re-opens the task for the assignee — `src/hub/server_send.rs:50-65`.

**Verification: the assignee cannot verify its own work.** `domain::verification::verify`
(`src/domain/verification.rs:86-139`) is called only from `verify_task`, which is requester-only at the transport
(`src/hub/server_exec.rs:101-132`); inside the domain layer it additionally checks `by == row.to_agent` and
refuses outright: `"'{by}' is the assignee of task {}: nobody verifies their own work"` (lines 99-104) — a second,
independent check that holds even if a future caller tried to bind `from` to the assignee's own name. A `waived`
verdict may only come from a human reviewer, never from the harness's own command check: `how != "review"` refuses
it (lines 112-114).

**The tool-call audit stores no text.** Every hub tool call except `list_agents`/`inbox`/`list_tasks`/
`heartbeat_task` (`NOT_RECORDED`, `src/hub/server_audit.rs:27`) becomes one row of `tool_executions`
(`server_audit::record`, lines 30-76). Only a fixed list of **identifying** argument fields is kept
(`KEPT_ARGUMENTS`, lines 8-25: `id`, `taskId`, `contextId`, `agent`, `from`, `to`, `state`, `outcome`, `view`,
`action`, `questionId`, `executionId`, `name`, `eventId`, `as`, `capabilityPolicy`) — never `text`, `data`,
`parts`, `summary`, or any other free-text argument. The stored `error`, when a call failed, is run through
`sanitize::line` and capped at `ERROR_MAX_CHARS` (300, line 28). The audit trail cannot hold a secret or a prompt
because it is never given one to store.

**The permission hook approves nothing.** `oc statusline --hook permission` (`src/launcher/permission_hook.rs`)
is Claude Code's documented `PermissionRequest` hook, installed by `init --claude` (`src/targets/settings.rs`). It
records the request as a `permission`-mechanism, human-authority question on the task the session is working on
(`handle`, lines 45-80: matched by the execution's bound session, or by the task's headless conversation id via
`task_of_session`, lines 21-41), with the tool's input cleaned by `sanitize::line` before it is stored (line 51).
**It prints no decision** (the file's own header, lines 6-7): Claude Code does whatever it would have done anyway
— an interactive session still shows its own prompt, a headless turn still denies the call — so nothing is ever
approved from this code path. The same request repeated (a retry, a second hook run) is deduplicated to the same
question by a native id of `session:tool:input` (line 63).

**Opt-in command execution by the dispatcher.** By default (`A2A_VERIFY_COMMANDS` unset or not `"1"`), the
dispatcher's "verification" stage runs nothing (`Dispatcher::verify_results`, `src/dispatcher/followup.rs:
157-171`): acceptance criteria with a `check` command simply wait for the requester's `verify_task`. Setting
`A2A_VERIFY_COMMANDS=1` makes the dispatcher itself run every pending criterion's `check` command with `sh -c` in
the task's own folder (`dispatcher::verify_run::run`, `src/dispatcher/verify_run.rs:21-79`), bounded by
`A2A_VERIFY_TIMEOUT_SECS` (default 600 s, clamped to at most 3600 s). **What this implies**: a task's
`acceptanceCriteria[].check` field, set by whoever created the task, becomes an arbitrary shell command the
harness executes unattended, in the task's directory, with the exit code deciding a criterion and the command's
own output (cleaned, see below) recorded as evidence. This is why it defaults to **off**: turning it on means
trusting every `check` string that reaches a task, from whichever caller was allowed to set `acceptanceCriteria`
on `send_message`. The verdict either way is `by: "harness"`, `how: "command"`, distinct from a human reviewer's
`how: "review"`.

**Decision authority.** `question_broker::authority_for` (`src/hub/question_broker.rs:24-29`) decides, not the
asker: categories `permission`, `scope_change`, `business_decision` need a human; every other category needs the
requester. `answer_question` refuses a human-authority question unless the caller passes `userConfirmed=true`,
and that flag is recorded verbatim on the `question_answered` event (`src/domain/commands_questions.rs:222-225`).

**The optional credential gate.** `Gate` (`src/hub/auth/gate.rs:44-49`) is either `Open` (no trusted-keys file:
legacy behavior, every agent name in an argument is trusted as given) or `Enforced(Option<AuthenticatedCaller>)`
(a `auth/trusted-keys` file exists, so every orchestrator-role action needs a valid signed credential). Under
`Enforced`, `Gate::current` (lines 55-80) re-checks on every call that the credential has not expired, is not
revoked, and that its primary session is still live; `may_touch_project` (lines 238-259) then refuses any task
whose project does not match the credential's own. **This gate is not enabled in this release line**: it needs a
credential minter, which does not exist yet.

**Prompts contain only harness facts.** `src/dispatcher/prompts.rs` builds every wake message from `Facts`
(execution id, attempt, a failure code from the closed taxonomy, a question id and its authority, which recovery
tools still have budget) — never from text an agent wrote. The receiver reads any actual content via
`get_current_task` or `get_task`, not from the prompt itself.

**Secret redaction, every point it runs.** `src/launcher/sanitize::clean` strips ANSI/control sequences and
redacts credential-looking strings (named keys like `token=`/`secret=`, `bearer`/`basic` schemes, and high-entropy
blobs 32+ characters long) before text is stored or rendered. It runs on: report text (`src/hub/results.rs:41-47`,
the `text()` helper used by every field of a report); question text, context and answers
(`src/hub/question_broker.rs:48`); the permission hook's rendering of a tool's input
(`src/launcher/permission_hook.rs:51`); the output of a `verify_task` check command, as its _evidence_
(`dispatcher::verify_run::tail`, `src/dispatcher/verify_run.rs:10-17`); `codetypera2a questions`' and
`codetypera2a metrics`' terminal output (`src/hub/operator_view.rs:97, 113, 200, 207`); and the audit trail's
stored `error` text (`src/hub/server_audit.rs:62`).

**Capability denial precedence.** `capabilities::evaluate` always returns `Denied` when the agent file's
frontmatter forbids a capability, even if a session later reports having the tool.

**Path validation in reports.** A `files[].path` or `artifacts[].uri` in `report_task_result` is checked for
control characters and `..` path segments before being stored, never opened by the hub.

## Diagram

```mermaid
flowchart TD
    A[Tool call arrives] --> B{Gate mode}
    B -- Open --> C[agent argument trusted as given]
    B -- Enforced --> D{credential valid, not expired, not revoked, session live}
    D -- no --> E[denied]
    D -- yes --> F{project matches credential}
    F -- no --> E
    F -- yes --> G[role check: assignee-only / requester-only / not-the-assignee for verify_task]
    C --> G
    G -- fails --> E
    G -- passes --> H{question needs human authority}
    H -- yes, no userConfirmed --> E
    H -- no, or confirmed --> I[tool handler runs inside store::transaction]
    I --> J{report has a check command and A2A_VERIFY_COMMANDS=1}
    J -- yes --> K[dispatcher runs sh -c in the task folder, output cleaned, becomes evidence]
    J -- no --> L[waits for verify_task]
```

## Implementation details

- `Gate::may_act_as_requester` additionally requires, under `Enforced`, that the authenticated caller _is_ the
  requester it claims to act as — a second check beyond the plain `from == requester` comparison every tool
  already makes.
- `Gate::bind_agent` is what lets a credentialed caller's `agent` argument be checked against the credential
  rather than trusted outright; under `Gate::Open` it is a no-op.
- The trusted-keys file itself is read defensively: `read_trusted_keys` opens with `O_NOFOLLOW|O_NONBLOCK`,
  refuses a symlink, a non-regular file, a file not owned by the runtime home's owner, a group/world-writable
  file, or one over 16 KiB.
- `run_checks`' command execution happens outside any transaction (document 13); only the verdict write is
  transactional, so a long or hanging check cannot hold the database's write lock.

## Failure scenarios

| Scenario                                                                   | Behavior                                                                |
| -------------------------------------------------------------------------- | ----------------------------------------------------------------------- |
| Assignee tries `answer_question` on its own task                           | Refused: only the requester may answer.                                 |
| The assignee calls `verify_task` on its own task                           | Refused: "nobody verifies their own work" (`verification.rs`).          |
| `answer_question` on a `human`-authority question, no `userConfirmed=true` | Refused: "put it to the user first".                                    |
| Agent file denies a capability a session later reports having              | `Status::Denied` wins regardless.                                       |
| A report's `files[].path` contains `../etc/passwd`                         | Refused before storage.                                                 |
| `A2A_VERIFY_COMMANDS` unset, criterion has a `check`                       | Dispatcher runs nothing; waits for `verify_task`.                       |
| A credential's primary session has ended                                   | `Gate::current` fails closed: "primary session could not be validated". |

## Verification

- `tests/unit/hub/server_ask_tests.rs:122` — `a_decision_that_belongs_to_a_person_cannot_be_settled_by_an_agent`.
- `tests/unit/hub/server_ask_tests.rs:233` — `a_question_is_cleaned_before_it_is_stored_and_its_events_name_the_execution`.
- `tests/unit/hub/server_orchestration_tests.rs:188` —
  `an_agent_cannot_read_or_report_another_agents_task_through_these_tools`.
- `tests/unit/hub/server_orchestration_tests.rs:428` — `a_secret_in_a_result_never_reaches_a_task_read`.
- `tests/unit/hub/results_tests.rs:105` — `a_secret_in_a_report_is_redacted_before_it_is_stored_or_rendered`.
- `tests/unit/hub/server_contract_tests.rs:35,205` — `a_completed_result_is_verified_before_the_task_counts_as_done`,
  `a_waiver_is_a_reviewers_decision_and_the_harness_can_settle_a_command_check_itself` (covers the assignee-cannot-
  verify-itself rule and the `review`-only waiver rule).
- `tests/unit/dispatcher/verify_run_tests.rs` — the exit code decides and the evidence is the cleaned tail of the
  command's output; a hanging or missing-folder check fails with the reason, never runs unbounded.
- `tests/unit/launcher/permission_hook_tests.rs` —
  `a_permission_request_of_a_working_session_becomes_one_question_for_a_person`,
  `a_headless_task_conversation_is_found_and_an_unknown_session_records_nothing`.
- `tests/unit/hub/auth/tests.rs:52` — `invalid_credentials_are_each_denied_with_their_own_category`; `:117` —
  `replay_revocation_and_dead_sessions_are_denied`.
- Not covered by an automated test: the credential gate exercised end to end with a real minted credential in this
  release line (no minter exists to produce one outside tests' own signing helpers); a live prompt-injection
  attempt against a real backend session; `A2A_VERIFY_COMMANDS=1` exercised against a real, adversarial `check`
  string in a live dispatcher tick (the command runner itself is unit-tested, not the opt-in flag's end-to-end
  path); the permission hook against a live, interactive Claude Code session.

## Known limitations

- The signed-credential gate is implemented and tested but not enabled in this release line: there is no
  credential minter, so every deployment runs as `Gate::Open` today.
- `A2A_VERIFY_COMMANDS=1` runs a task-supplied shell command unattended in the task's folder; it is off by default
  for exactly that reason, and turning it on means trusting whoever may set `acceptanceCriteria[].check` on a task.
- `userConfirmed=true` is the orchestrator model's own attestation that a person decided, not independent proof a
  person actually did.
- Native backend permission requests are implemented for Claude Code via the documented hook, but the hook decides
  nothing and is not verified against a live Claude Code session; opencode's equivalent plugin does not exist yet
  (document 20).
