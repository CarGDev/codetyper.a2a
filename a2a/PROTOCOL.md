# A2A between agents (the `a2a` hub)

Every agent works in its own opencode session, shown as a tab in the opencode you already have
open (switch tabs with Ctrl+Tab), so agents cannot call each other directly. They talk through a
shared hub: an MCP server registered as `a2a` in `opencode.jsonc` (`codetypera2a hub`).
Its semantics follow the A2A spec (AgentCard, Task lifecycle, Message + Parts, Artifact,
contextId). State is one SQLite file (`~/.codetypera2a/hub.db`), shared by every
opencode window.

## Tools (shown to you as `a2a_<name>`)

| Tool                                 | Use                                                                                                                                                                                                                                                        |
| ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `register_agent`                     | publish/update your AgentCard (all `agents/*.md` are auto-registered)                                                                                                                                                                                      |
| `list_agents`                        | every agent opencode has (built-in, yours, project, plugin) + registered; filter by text. Any listed agent can be an assignee                                                                                                                              |
| `send_message`                       | no `taskId`: create a Task for `to` (or `any`). With `taskId`: reply on it                                                                                                                                                                                 |
| `inbox`                              | `as:"assignee"` (default): work waiting for you. `as:"requester"`: updates on tasks you sent                                                                                                                                                               |
| `get_task` / `list_tasks`            | read a task (status, history, artifacts) / filter by contextId, state, from, to                                                                                                                                                                            |
| `claim_task`                         | take a task before working on it; atomic (one winner). Required for tasks sent to `any`                                                                                                                                                                    |
| `heartbeat_task`                     | claiming owner only: renew the lease of a working task (about every 15 s); nothing else changes, not even `version` or `updated_at`                                                                                                                        |
| `update_task`                        | assignee only: ask a question, finish, attach an artifact; optional `expectedVersion`; while the task stays `submitted`/`working` it also renews the lease, and it clears it when the task waits or ends                                                   |
| `cancel_task`                        | requester or assignee                                                                                                                                                                                                                                      |
| `get_current_task`                   | lost track? returns your open task, its execution, the requester, the whole brief, added requirements, any open question, and the tasks you delegated                                                                                                      |
| `report_task_result`                 | assignee only: finish or block with a typed result (`outcome`, `summary`, `files`, `evidence`, `blockers` with a failure `code`, `artifacts`, `sideEffects`); the hub routes it and decides any recovery. `taskId` is optional when you have one open task |
| `ask_question`                       | assignee only: a structured question (`options`, `recommendedOptionId`, `category`); parks the task; the answer arrives as a new prompt                                                                                                                    |
| `answer_question`                    | requester only: `answer` and/or `optionId`; `action: escalate \| cancel`; a question whose authority is `human` needs `userConfirmed: true`                                                                                                                |
| `get_questions`                      | questions whole, by `questionId` or filter (`agent` = requester, `taskId`, `contextId`, `state`)                                                                                                                                                           |
| `retry_task` / `reassign_task`       | requester only: reopen a failed or stuck task as a new execution attempt (same task, brief, requirements, history). Budgeted; after reported side effects pass `inspected: true`                                                                           |
| `ack_event`                          | requester only: confirm a notification (`eventId` of an inbox notice, or `taskId`); optional `resolution`                                                                                                                                                  |
| `verify_task`                        | requester only: settle the acceptance criteria of a task in `verifying` (`results: [{criterionId, status: passed \| failed \| waived, evidence}]`); the assignee can never verify its own work                                                             |
| `create_checkpoint`                  | requester or assignee: save `summary`, `completedSteps`, `remainingSteps`, `evidence`; `get_current_task` returns the newest                                                                                                                               |
| `publish_artifact` / `get_artifact`  | assignee: publish a version of a named artifact (earlier versions stay) / read the list, the current version or a given `version`                                                                                                                          |
| `wait_for_answer` / `wait_for_tasks` | wait, bounded (`timeoutSecs`, default 20, at most 50), for an answer / for tasks you sent; a timeout is a normal reply and loses nothing                                                                                                                   |

The tool list grows over time (for example `heartbeat_task`): do not assume a fixed number of tools.

### Task lease

A claimed task carries a lease (`leaseExpiresAt` on the task, `null` when none). The lease is **advisory until the
dispatcher's sweep acts**: a heartbeat on an already expired lease still renews it, as long as the sweep has not yet
re-dispatched or failed the task; once the task is finished, `heartbeat_task` is an error. A heartbeat changes
neither `version` nor `updated_at`, so a watcher keyed on those does not see a renewal (read `leaseExpiresAt`).

## Task lifecycle

`submitted` -> `working` -> `completed` | `failed` | `rejected` | `canceled`; a task with acceptance criteria
passes through `verifying` before `completed`.
Paused: `input-required`, `auth-required`. `completed` and `canceled` are final; to continue, create a
new task with `referenceTaskIds`. A `failed` or `rejected` task can be reopened by its requester with
`retry_task` or `reassign_task`, and by the hub's recovery policy. A requester reply on an `input-required`
task sets it back to `submitted`.

### Executions

A task is the logical unit and keeps its id; each attempt at it is an execution (`get_task view=execution`).
A retry or a reassignment opens a new attempt. Only the current attempt may change the task: an `executionId`
that is no longer current is refused (`stale execution`), so a replaced worker cannot overwrite newer work.
You never have to remember an id: `get_current_task {agent}` returns them.

### Reporting a result

`report_task_result` is the way to finish. `outcome` is `completed`, `failed`, `blocked`, `input_required` or
`canceled`. A `failed` or `blocked` result needs at least one blocker with a `code`:
`REQUIRED_CAPABILITY_UNAVAILABLE`, `SESSION_DISCONNECTED`, `LEASE_EXPIRED`, `MODEL_RATE_LIMITED`,
`MODEL_CONTEXT_EXHAUSTED`, `TOOL_TEMPORARILY_UNAVAILABLE`, `PERMISSION_DENIED`, `REQUIREMENTS_AMBIGUOUS`,
`DEPENDENCY_NOT_READY`, `VALIDATION_FAILED`, `USER_DECISION_REQUIRED`, `UNKNOWN_SIDE_EFFECTS`,
`UNRECOVERABLE_ERROR`. The code decides what the hub does next; say `sideEffects: {occurred: false}` when the
attempt changed nothing, or nothing is retried automatically. Evidence is recorded as your claim. `update_task`
with a text report still works.

### Acceptance criteria and verification

A task created with `acceptanceCriteria` (texts, or `{text, kind, check}`) is not done because its assignee says
so. When it is reported completed it goes to `verifying`; the requester checks each criterion (itself, or through a
reviewer it delegates to) and records the verdicts with `verify_task`. All passed or waived: `completed`. A failed
one: the task comes back to the assignee as a new attempt with the failed criteria spelled out (`repair_required`),
a bounded number of times, then it fails. While a task is `verifying` its assignee cannot change it.

### Checkpoints

On long work, save where you are with `create_checkpoint` (what is done, what is left, the evidence). After a
compaction, a retry or a reassignment, `get_current_task` gives the next session that checkpoint, so it resumes
instead of starting over. A checkpoint is your own account; the brief and the requirements stay authoritative.

### Requirements and capabilities

The brief is the first message of the task and is never cut in `get_task view=requirements`. The requester adds
a requirement with `send_message {taskId, requirement: true}` (or `{contextId, requirement: true}` for every task
of a context); it survives retries and reassignment. A new task may carry `requiredCapabilities` (for example
`browser.navigate`, or a tool id); the hub refuses an assignee known not to have one (`capabilityPolicy`:
`strict`, `prefer`, `auto`). Report what your session can call with `register_agent {availableTools}`.

### Reading a task

`get_task {id, view}`: `summary` (state, routing, execution, result, pending questions and the actions you may
take), `requirements`, `result`, `questions`, `execution`, `history` (paged with `cursor`), `message` (one message
whole), `artifacts`, `dependencies`, `criteria`, `tree` (the tasks of the context), `trace` (what happened, in
order), `full`. Pass `agent` with your name: a requester that reads its own task has received its
notification.

## Dependencies (`blockedBy`)

`send_message` (creating a task) accepts an optional `size` (`trivial`, `small`, `medium`, `large`): for `trivial` and
`small` the message itself is the approved task, so the assignee starts at once and asks for no plan, design or tasks
document. A task may move to `input-required` twice (`A2A_MAX_QUESTIONS`), a `trivial` one once; a further question is
refused and the assignee assumes a safe default (reported as `ASSUMED:`) or fails. A requester answers with a plain
`send_message {taskId, text}` in free text.

`send_message` (creating a task) accepts an optional `blockedBy: [taskId, ...]` (also read from `data.blockedBy`): the
new task waits for those tasks. Each id must be a task you may see (created by you, or in the same `contextId`); an
unknown id and an invisible one give the same error. A dependency that is already `failed`, `canceled` or `rejected` is
refused; a `completed` one counts as done. At most 20 dependencies, no duplicates, chains at most 50 levels deep. The
task stays `submitted` (there is no new state) but is not offered in `inbox`, cannot be claimed and is not delivered to
its assignee while a dependency is unfinished. `get_task` and `list_tasks` show `blockedBy` (ids) and `dependencyState`
(`waiting` | `ready` | `none`), read-only.

The dispatcher releases and fails waiting tasks, using task states only (never message text):

- When every dependency is `completed`, the task is released once (event `dep_released`) and its assignee is woken in
  that same pass; two dispatchers cannot both release it.
- When a dependency is `failed`, `canceled` or `rejected`, the waiting task is failed with the message
  `dependency <first 8 chars of the id> <state>` (event `dep_failed`) and its requester is woken once. A task that
  waits for that one is failed the same way on the next pass, one level per pass.
- A task that is already claimed, completed or canceled is never touched; a reply or any other message on a waiting
  task does not release it; a task canceled while waiting stays canceled.
- A dependency whose delivery was dead-lettered is not propagated yet (only the three states above).
- A waiting task whose dependency rows are all gone is released (`dep_released`, `no dependencies left`); a task that
  lists itself is failed as `invalid dependency`. Only unclaimed tasks are ever released or failed by the dispatcher.
- `oc status` shows `BLOCKED: n task(s) waiting for dependencies, oldest ...` (and a `blocked` count in `--json`).

### Trust and visibility of dependencies

(The same single-user trust applies to the dispatch budget: a requester's reply renews it, and with the hub in its
legacy open mode, i.e. without a keys file, the `from` of a message is not authenticated, so any local agent that sends a
reply with `from=<the requester>` can renew a task's budget. With keys enforced, only the authenticated requester passes.)

The hub is a single-user local trust domain: `get_task`, `list_tasks` and `inbox` take no caller identity and show every
task to every agent, including `blockedBy` and `dependencyState`. The rule "a dependency must be yours or in the same
`contextId`" is therefore a rule about **who may create a dependent**, not a read boundary: it keeps a task from being
tied to work it has no relation to, but it hides nothing. Real read scoping needs the identity hardening unit.

Writes are guarded: while a task waits, `update_task` and `claim_task` refuse it (`task <id> is waiting for its
dependencies`), a requester reply does not release it, and `blockedBy` on a reply is an error (it can only be set when a
task is created). The requester may still `cancel_task` it. `blockedBy` precedence: the top-level field when present and
not null (an empty list counts), else `data.blockedBy`.

### Caller binding (identity hardening, opt-in)

When the hub runs with a trusted-keys file and the connection carries a valid credential, `claim_task`,
`update_task`, `heartbeat_task`, `cancel_task` and the `from` of a `send_message` reply accept only an agent equal to the
credential's agent (an absent `agent` acts as that agent); any other value is refused with `denied: argument does not
match the authenticated caller`. Expiry and session liveness are re-checked on each of those calls (`denied: credential
expired`, `denied: primary session could not be validated`).

Known limits, stated plainly:

- A connection without a credential, and a hub without a keys file, behave exactly as before. Assignees hold no
  credential yet (per-agent credentials are planned), so for them `agent`/`from` is an **unauthenticated** argument: any
  local process can claim, update, heartbeat, reply or cancel as any agent. Nothing here prevents assignee
  impersonation.
- Revocation is live: `auth/revoked-jti` and `auth/revoked-kid` (one id per line, blank lines and `#` comments ignored,
  at most 64 KiB and 4096 lines) are re-checked on every gated call, so an id added while the hub runs is refused on the
  next call (`denied: credential revoked`). A list that cannot be trusted (unreadable, a symlink, not a regular file,
  owned by someone else, group/world-writable, too big) fails closed for credentials
  (`denied: primary session could not be validated`); a missing list is an empty one. Connections without a credential
  are not affected. The replay memory is in-process (1024 entries, entries dropped only after `exp` plus the 60 s skew,
  a full registry refuses new credentials) and is lost on restart; a restarted hub cannot reuse a consumed credential
  file (it is unlinked when read) and any credential is bounded by its 15 minute lifetime.
- `revoked-jti` and `revoked-kid` have always been read through a no-follow, owner- and mode-checked open; `trusted-keys`
  was the unchecked one until the key-list unit, and is now read the same way (see Key files).
- A credential can claim a task it created itself (`to: any`) and complete it: the binding checks who acts, not whether
  requester and assignee are the same agent (not blocked).
- The one-shot credential file is unlinked by name after the open; the name is compared with the opened file first, but a
  window of microseconds remains in which a same-user process could swap the name and have another file in the runtime
  home deleted. It cannot read the credential.
- `Hub::call` is `Gate::Open` by design for in-process callers (the launcher panel's task creation, the hub's e2e
  harness and unit tests); they hold no connection credential.
- Reads (`get_task`, `list_tasks`, `inbox`) are unscoped (planned U3).
- Inputs that are still **not bound** to the caller, even with a credential: the `to` of a new task and `contextId` (any
  caller can attach to a shared context and rewrite its routing metadata); `register_agent` for any non-primary name
  (agent cards are global, and a lookalike name in another script is a distinct, non-primary row that `list_agents`
  shows). The `from` of a reply must be present (an absent `from` fails before the binding runs; that is stricter, not a
  bypass).
- Cross-project, with a credential (all refused with a fixed text, nothing written): replying to, cancelling, claiming,
  updating or renewing a task whose project (`fromDirectory`, else `directory`) is another project (`denied: task belongs
to another project`); creating a task whose `fromDirectory` or `directory` is another project (when only one is given
  the other is derived from it); a `blockedBy` or `referenceTaskIds` entry in another project (a dependency outside the
  project looks like a missing one; a reference is refused); registering any agent's session row with a `directory` in
  another project (`denied: directory belongs to another project`). A task row with no directory (legacy) is not
  compared. Without a credential none of this applies.

Under the same opt-in (a behaviour change for the primary name, also on a connection without a credential, which used to
pass through), `register_agent` no longer lets any connection write a session row for the primary agent: a
registration of `orchestrator` (or a spelling that differs only in case, whitespace or control characters) is accepted
only from the authenticated orchestrator, for the `sessionId` of its own credential and a `directory` in the
credential's project, with the credential's expiry and revocation re-checked and never for a session that was already
retired (a first registration of a session with no row is allowed: for an OpenCode orchestrator this tool is the only
way to write it); names with invisible format characters are refused under any enforced gate
(`denied: invalid agent name`; an explicit set of invisible characters, not a Unicode category); a retired session
cannot be revived (`denied: primary session retired; start a new session`): recovery is a new orchestrator session, with a
new session id and a new credential; every other caller gets `denied: the primary agent session is registered by the runtime`. Other
agent names are unchanged. The Claude Code start hook writes its row directly into the hub database, not through this
tool. This closes forged "live session" rows for a stolen credential; it does not defend against another process of the
same user that can read the runtime home or open the database file directly.

Key files (read side): `<runtime home>/auth/trusted-keys` is read through the descriptor of a file opened without
following links: regular, owned by the runtime home's owner, not writable by group or others (read bits are not checked,
the content is public), at most 16 KiB and 2 keys with distinct ids, inside an `auth/` folder that is a real directory of
the same owner and not group/world-writable. Any other state of an existing list makes the connection `Enforced(None)`;
an absent list is the legacy open mode whatever the folder looks like. `codetypera2a identity status` and `doctor` report
this without printing key bytes.

**Not enabled in 4.0.x.** The write side exists and is tested, but the CLI refuses `--yes` (`CREDENTIAL_MINTER_AVAILABLE` is
false in the code) because nothing mints credentials yet: with a list and no credential every hub connection is
`Enforced(None)` and the orchestrator's own hub could not create tasks. An existing list (from an earlier build) is
reported by `identity status` and `doctor`; `identity disable --yes` removes it, which re-opens the legacy mode by design,
and an absent list is the legacy open mode, so deleting or renaming the list (a same-user attacker can) also disables
identity: out of scope. A list the reader refuses (wrong mode, owner, link, size) fails closed, which only denies. The
signing key is a `zeroize`-on-drop ed25519 key (the dalek `zeroize` feature is on); the seed buffers this code owns are
overwritten before they are dropped.

Write side (`codetypera2a init --identity [--yes] [--dir <runtime home>]`, `identity reissue <agent> [--yes]`,
`identity disable [--yes]`; all dry runs without `--yes`): signing keys are `auth/signing/<agent>.key` (64 lowercase hex
of the ed25519 seed and a newline, 0600, created with `create_new` and the mode from the start, seed from the OS
(`getentropy`, no fallback)); `auth/` and `auth/signing/` are created 0700 and must be real folders of the same owner
(`auth/` not group/world-writable, `signing/` owner-only); every writer takes the lock `auth/.lock`. `trusted-keys`
lines are `<kid> <public key hex>` with kid = the first 16 hex characters (64 bits) of the SHA-256 of the public key; a sidecar
`auth/signing/<agent>.kid` records the agent's current and previous kid. Order of a first enable: key file, sidecar, list
(so a crash leaves a key the next run completes, never a list entry without a key). Rotation (`reissue`): the new key id
is first, the previous one stays as the second key; the old key file is copied to `<agent>.key.bak-<UTC>` (0600, at most 5
kept, only names of that exact form are pruned); a slot held by another agent's key makes it refuse. `disable` renames the
list to `trusted-keys.disabled-<UTC>`; `init --identity --yes` later rebuilds the list from the key files that were kept.
There is still no credential minting in the product (planned U6), so an enabled hub with no minted credential treats every
connection as `Enforced(None)`. Keys, seeds and credentials are never printed; output is key ids and paths only.

## Conventions

- Your agent name = your agent file name (`orchestrator`, `mentor`, ...). Always pass it as `agent`/`from`.
- **While working:** a turn the dispatcher started (an `A2A:` prompt) has its lease renewed by the dispatcher: do not call `heartbeat_task`. Only when you picked the task up yourself, call `heartbeat_task {id, agent}` about every 15 s until you ask a question (`input-required`) or finish; without it the lease runs out and the dispatcher sends the task again once, then fails it.
- **Questions:** ask only when no safe, reversible default exists, and only through the task (`update_task` with `input-required`), never in your own tab. The orchestrator is woken and shows the question to the user. Anything you assumed is reported as `ASSUMED:`.
- **Start of work:** `inbox {agent, directory}`. If a task is for you: `claim_task {id, agent}`. If it fails, someone else has the task: stop, do not work on it
  (several agents may see the same `any` task; only the claim winner may update it).
- **Delegate:** `send_message {from, to, text, contextId, directory}`; keep the returned `id`, then END YOUR TURN.
  Results arrive as an `A2A:` prompt in the same session.
- **Finish:** `update_task {state:"completed"|"failed"|"input-required", text, artifact:{name, text|data|url}}`.
  Put the deliverable in the artifact, not in a long message.
- **Always report back** to the session the task came from (`fromSession`, shown on the task): finish with
  `update_task` (never answer only in your own tab). The hub wakes the requester there.
- Use one `contextId` per user goal so `list_tasks {contextId}` shows the whole thread.
- Always pass `directory:"<your cwd>"` so tasks stay scoped to your project.
- Never put secrets or tokens in messages. Keep messages short; reference file paths for large output.
- `brain` only advises on routing and writes prompts; it never executes tasks.

## Delivery attempts and dead letters

Every task has one budget of 3 dispatch attempts. A unit is one **claimed delivery** of the assignee wake-up: it is
counted when the dispatcher takes the claim (in the same transaction), a lost race or failed claim counts nothing, and
a session that is busy gives the unit back. A lease re-dispatch is **not** a unit; the delivery that follows it is (and
a re-dispatch is only allowed while one is left). A failed delivery is retried 5 s, then 30 s later; a lease that runs
out still re-dispatches at most once per task lifetime (the second expiry fails with `lease expired`, or
`lease expired (delivery budget exhausted)` when no unit is left; a requester reply renews the delivery budget but NOT this
retry, so the next expiry after a reply fails at once). So a task never gets more than 3
prompts in all.

When the budget is spent the task goes to `input-required` with one dispatcher message
`dead_letter: could not deliver to <agent> after 3 delivery attempts (some may not have been confirmed); last reason: <class>`
and the requester decides: **reply on the task to retry** (a requester reply renews the budget; nothing an agent writes
or updates can). The reason is one of a few fixed words (`delivery error`, `session not found`, `session refused`,
`timeout`, `no folder`, `could not open a session`, `session busy`, `delivery budget exhausted`), never raw error text.
A lease that runs out with the budget spent fails with `lease expired (delivery budget exhausted)`. A requester's
wake-up and the wait for an orchestrator session never use the budget.

Known limits: (1) a dispatcher that dies between taking the claim and sending the prompt leaves a unit spent for a prompt
that may never have gone out (the claim runs out after 60 s and is taken again; that is why the text says some attempts
may be unconfirmed). (2) If the task's history is damaged the dead-letter message cannot be posted: the `dead_letter`
event is still written once, and the nudge ends through the 5-claim limit without the message. (3) A session that stays
busy is looked at again after 5 s, 10 s, ... up to 60 s, with one `busy` event per 10 minutes; after 30 minutes of it the
nudge ends as a dead letter (`session busy`). `oc status` shows `DEAD-LETTER` and `DELIVERY RETRIES` counts.

## Automatic wake-ups (dispatcher)

Agents do not poll. The dispatcher (`codetypera2a dispatcher`, a plain process with no model)
checks the hub every 3 s and talks to the OpenCode server API:

- task `submitted` (new, or reopened by a reply) -> wakes the assignee in ITS OWN session:
  `A2A: you are agent "x". Task <id> is waiting ...` (`POST /api/session/{id}/prompt`,
  `delivery: queue`). The first time an agent gets work in a project the dispatcher creates its
  session (`POST /api/session`, agent set) and registers it; later tasks reuse it.
- Tabs: the dispatcher appends a line to `tabs.jsonl` (next to `hub.db`) whenever it hands an agent
  work. The TUI plugin installed by `init` (`plugins/a2a/tui.ts`) tails that file and opens the
  session as a tab (`context.ui.tabs.open`, focus unchanged). Needs session tabs enabled
  (default; `cli.json` `tabs`).
- task `input-required | auth-required | completed | failed | rejected` -> wakes the requester
  once, in the session the task was sent from (the orchestrator's tab):
  `A2A: task <id> that you sent to "x" is now <state> ...`.
- A session that is running a turn is never interrupted; the wake-up waits until it is idle.
- One nudge per (task, status message). On start, already-finished tasks are baselined so old
  results never wake anyone. A claimed task whose lease runs out (no `heartbeat_task`, `update_task` or running turn of its session for `DISPATCH_LEASE_SECS`, 60 s by default; `0` only switches the sweep off; if tasks fail with `lease expired`, heartbeat about every 15 s or raise it, e.g. 600) is sent to its assignee once more, then marked `failed` with `lease expired`; in a context at its hop cap it fails at once (`lease expired (hop cap)`). Tasks waiting on the requester (`input-required`, `auth-required`) are never swept.
- **Requester session:** the hub detects the session a tool call comes from (the one running a
  turn in that folder) and stores it as `from_session`; else a session the requester registered;
  else the newest session open in that folder. If a session cannot be opened the task gets a
  `no_session` message (state `input-required`) and the requester is woken. A wake-up for a requester with no valid
  session (or two) is not dropped: it stays `pending` (15 s, 30 s ... capped at 300 s between tries, one dispatcher note in
  the task history) and is delivered once, when exactly one requester session of the result's backend exists. When there is none the dispatcher
  reopens an orchestrator session for the folder once (event `reopen`, argv array, no shell, fixed prompt; at most 9 per
  folder per hour; `reopen_failed` on a failed start), then delivers; if still none the row ends (`pending_gave_up`, note
  "run oc status or reopen an orchestrator tab"). A pending row ends with an event
  (`pending_superseded` when the task got a newer result, `pending_expired` after `DISPATCH_PENDING_MAX_AGE_SECS`, 7 days
  by default) and a reason in the row, never silently.
- Starting: the hub starts the dispatcher itself when opencode loads the `a2a` MCP server, and
  `oc` (or `opencode` once `codetypera2a init --shell` aliased it) does too. It is single-instance
  (pidfile `<hub.db>.dispatcher.pid`); log `<hub.db>.dispatcher.log`.

## Same project = same root

Folders match by project, not exact path: same `git rev-parse --show-toplevel`. So `/path` and
`/path/src` reach each other; two different repos never match. A folder outside git is its own
project. `send_message {directory, fromDirectory}`: `directory` is the TARGET project,
`fromDirectory` is your own cwd (pass it for cross-project tasks).

## Hop cap

Per `contextId`, `DISPATCH_MAX_HOPS` (default 40) agent-to-agent nudges. At the cap the
dispatcher posts one `hop_cap:` message on the newest open task (state `input-required`) and wakes
the requester. To go on, reply on that task with text containing `continue`, or run
`oc continue <contextId>`; each grant adds another `DISPATCH_MAX_HOPS`. To stop, cancel the task.

## Working patterns (orchestrator)

- **Verify before done:** a finished change is reviewed by `code-reviewer` and tested by `test-runner`
  (parallel, read-only, not the implementer); findings go back once, then the user decides.
- **Parallel probes:** for uncertain work, the same task with different approaches goes to 2-3
  different agents at once (separate sessions run in parallel), read-only; the orchestrator compares
  the artifacts and applies one.
- **Lessons:** at the end of a context the orchestrator saves at most one evidence-backed lesson to
  Engram (`a2a/lessons/<project>`); `brain` reads them when routing.

## Commands

- `oc` / `opencode` (aliased): run opencode here with the dispatcher; in tmux a detached
  `a2a-status` window follows the dispatcher live.
- `oc status` dispatcher + open tasks, `oc watch` live view, `oc dispatch` dispatcher in this pane,
  `oc stop`, `oc agent <name>` switch this folder's session to an agent, `oc continue <ctx>`.
- `codetypera2a check-models` lints models against `a2a/model-policy.json`; `codetypera2a e2e-test`
  runs the hub test (22 checks, two processes).
- `codetypera2a init --claude` installs the same agents and commands for Claude Code (see the README). There
  the tools are named `mcp__a2a__<name>` (for example `mcp__a2a__send_message`) instead of `a2a_<name>`; the
  hub and its semantics are the same. The dispatcher wakes an agent in Claude Code too: with
  `DISPATCH_BACKEND=claude` (or `DISPATCH_BACKEND_<AGENT>=claude` for one agent; `CLAUDE_BIN` names the binary) a
  task sent to it runs one headless turn, `claude -p --agent <name> --session-id <uuid>` the first time and
  `--resume <uuid>` after, in the project folder, with `--allowedTools` taken from the agent's `tools:` line plus
  `mcp__a2a__*`. The session is registered with `sessions.backend = 'claude'` (schema v5; NULL is opencode).
  Rules are the same (one nudge per task and status message, hop cap, retry, lease sweep); a non-zero exit or an
  `is_error` result fails the task with `agent_error:`. Usage is not recorded by the dispatcher for these turns:
  `oc stats` reads the Claude Code transcripts. An interactive Claude Code session is never woken (a headless call
  cannot inject into it): its results reach it through the `UserPromptSubmit` hook (`oc statusline --hook inbox`,
  installed by `init --claude`), which adds the finished results (`A2A_REQUESTER`, default `orchestrator`) to the
  next prompt and marks them seen, and through the footer (`N results waiting`). `oc cancel` stops a running turn.
  An opencode orchestrator keeps working with `DISPATCH_BACKEND=claude` only if you also set
  `DISPATCH_BACKEND_ORCHESTRATOR=opencode`.

## Fallback (if the `a2a_*` tools are not available)

File mailbox: `<project>/.opencode/a2a/<task_id>/NNN-<from>-to-<to>.md` with a header
(`task_id, seq, from, to, status, payload_path, created`) then SUMMARY / FILES / EVIDENCE /
OPEN ISSUES / SUGGESTED NEXT. Tell the user the fallback is in use.
