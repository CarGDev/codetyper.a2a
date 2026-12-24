# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project aims to follow
[Semantic Versioning](https://semver.org/).

## [4.1.0] - 2026-12-23

### Added

- **`oc retry <task>`** (id or 8-character prefix): retry a failed, lease-expired or stuck task from the terminal,
  without an agent session. It finds every task `retry_task` can reopen (`failed`, `rejected` and the open states)
  and acts as the task's requester through the hub's `retry_task`, so the same retry budget and side-effect check
  apply. `--reason <text>` records why; in a terminal it asks to confirm unless `--yes` is given. Like `oc cancel` it
  is a local command and is not subject to the trusted-keys check of MCP connections (documented under Caller
  identity).
- **One skill per agent.** 22 skill files (`templates/skills/<agent>/SKILL.md`: what the agent is for, when to use it,
  its workflow) are installed by `codetypera2a init` next to `rdd-review`, for Claude Code (`~/.claude/skills/`) and
  opencode (`<config>/skills/`), with the same backup, symlink and uninstall rules. Each agent file names its skill
  under `skills:`, and the orchestrator registers with `skills:["orchestrator"]`.
- **Agent cards list their skills.** `a2a_list_agents` now reports each agent's skills, read from the `skills:` list
  of its agent file (else from what it registered or what opencode reports). Every source is cleaned the same way:
  at most 16 names of at most 64 plain characters (`src/hub/agent_skills.rs`). Cards an earlier release stored from an
  agent file pick up their skills on the next start.
- **opencode tabs close by themselves.** Each time the requester is woken about a task, the assignee's opencode tab is
  closed when the assignee has no open task left in that project and no open question. The orchestrator's tab is
  never closed. The TUI plugin handles `{"action":"close"}` lines in `tabs.jsonl`.
- **`DISPATCH_SHOW_TABS=0`** stops the dispatcher from opening or closing opencode TUI tabs. Delivery itself is
  unchanged. Claude's tmux follow windows keep their own switch, `DISPATCH_AUTO_OPEN=0`.

### Changed

- **opencode tabs open only for work in another project.** A task delivered to an agent in the requester's own project
  no longer opens that agent's tab (a task whose requester folder is unknown counts as the same project), so internal
  work does not clutter the TUI. Headless Claude turns still get their tmux follow window for every delivery.
- `oc retry` lives in its own module (`src/launcher/oc_retry.rs`); its unit tests now call the same lookup the
  command uses instead of a copy of its SQL.

### Fixed

- **Claude agents got no tmux window for work in their own project.** The new same-project rule for tabs was applied
  to every runtime, and for Claude it suppressed the follow window, the only place a headless turn can be watched. It
  now applies to opencode tabs only (`shows_session` in `src/dispatcher/nudges.rs`, with unit tests). This is what
  failed CI (`a_claude_turn_gets_its_own_tmux_window_and_closing_it_does_not_cancel_the_turn`).
- **`oc retry` could not find a failed or lease-expired task**, the case it was made for: it searched only the open
  states. It now searches what `retry_task` reopens (unit tests per state and an end-to-end retry of a failed task).
- **A tab could close while its agent still had work in the same project.** The auto-close looked for open tasks in
  the exact folder, while sessions and tabs are one per agent per project; it now checks the whole project.
- **Skills from opencode were read from a field opencode does not define.** opencode's agent has no `skills`; the
  value only appeared as `request.body.skills` for V1-style agent files (and a V2 file drops it). The agent file is
  now the source, and opencode's value is a cleaned fallback.
- The help text lines up `DISPATCH_SHOW_TABS` with the other variables. `docs/REFERENCE.md` lists `oc retry`, the tab
  behavior and the `orchestration` eval scenario; `docs/INSTALL.md` lists the per-agent skills.
- `.gitignore` keeps scratch harness output and Python caches (`tmp-harness-test/`, `__pycache__/`, `*.pyc`) out of
  the repository.

## [4.0.2] - 2026-12-21

### Changed

- **Claude Sonnet 5.6 and Opus 5.6 are the new defaults.** `claude-sonnet-5.6` leads the balanced tier and
  `claude-opus-5.6` leads the deep tier (prices unchanged: $2 / $10 and $4 / $20 per 1M tokens). The 16 balanced
  agent templates, `agentDefaults`, the policy `default` and the built-in fallback (`HARD_DEFAULT`) move to
  `github-copilot/claude-sonnet-5.6`. The shipped `model-policy.json` allows both 5.6 models; the 5.5 models stay
  allowed and remain the next choice, so a machine whose opencode does not list 5.6 yet still gets 5.5 from `init`
  and `models --recommended`. Claude Code transcripts that name `claude-opus-5-6` or `claude-sonnet-5-6` are priced.
  Cheap tier unchanged (`claude-haiku-5.5`). Note: Sonnet 5.6 defaults to Medium effort (5.5 defaulted to High);
  no variant is pinned, so agents follow the model's default. Existing installs keep their models until you run
  `codetypera2a init` or `codetypera2a models --recommended`.

- **Tests are out of `src/`.** Every unit test (113 test files and 57 inline `mod tests { … }` blocks) now lives in
  `tests/unit/`, mirroring `src/` (`src/hub/db.rs` → `tests/unit/hub/db_tests.rs`), and is wired in from its module
  with `#[cfg(test)] #[path = "…"] mod tests;`, so it keeps private access and runs in the same unit-test target.
  The VS Code golden files moved from `src/targets/vscode_golden/` to `tests/unit/targets/vscode_golden/`. No
  behavior changes; the fault-injection seams (`inject` in `dispatcher/release.rs` and `dispatcher/tick_stages.rs`)
  stay in `src/` because production code calls them under `cfg(test)`.
- **The rule is checked.** `tests/test_layout.rs` fails on a `#[test]` or a test file under `src/`, and on a file in
  `tests/unit/` that no module wires in. `AGENTS.md`, `CONTRIBUTING.md` and the test references in
  `docs/orchestration/` follow the new paths.

### Fixed

- **The `orchestration` eval no longer flakes on slow CI runners.** The dispatcher binds the session to the
  execution (and marks an answer delivered) right after the prompt is sent; the fake opencode logs the prompt while it
  is being sent, so the eval could ask for the bound session in between and get `null` ("session bound by the
  dispatcher: expected "ses_a1", got null"). The eval now waits up to 30 s for that state, the delivered answer and
  the recorded deliveries instead of trusting the log line and a fixed 400 ms sleep. Dispatcher behavior is
  unchanged: a session is still only bound once the prompt reached it. The eval now keeps each dispatcher's own log
  (it went to `/dev/null`), and a failed session check prints its last lines, so a CI failure shows what the
  dispatcher did.
- **Agent templates are compact again.** A repository-wide Prettier run had padded the Markdown tables, rewrapped
  code samples and changed emphasis in the 22 agent templates, `docs/engineering-rules.md` and
  `docs/report-back.md`. That pushed the templates past their byte budgets (`doctor` flagged `brain`) and made the
  VS Code agents drift from their golden files. The pre-Prettier text is back (content unchanged), and
  `.prettierignore` now also excludes the two canonical docs and points at the golden files' new path.

## [4.0.1] - 2026-12-15

The harness becomes the owner of operational state: a model no longer has to remember its task, its requester, an
open question, its progress or how to recover a failure. Hub schema v10 (additive; the v9 file is kept as
`hub.db.bak-v9`). Design, gap analysis, limits and runbook: [docs/orchestration/](docs/orchestration/README.md).

### Added

- **Three layers.** The MCP tools, the CLI and the dispatcher's follow-up stages call a domain API (`src/domain`:
  typed commands and queries), which asks a persistence API (`src/store`: repositories, one transaction manager,
  typed errors and ids) for every read and write. The new tool handlers hold no SQL, and a test keeps direct SQL
  in the older handlers and the dispatcher from growing.
- **The normalized model.** v10 holds the whole target schema: workspaces, agent versions and skills, messages and
  message parts, subscriptions, delivery attempts and receipts, versioned artifacts, report rows, decisions,
  context summaries, model usage, tool executions, execution attempts, checkpoints and task criteria. The JSON
  columns stay the write path of every existing writer; triggers mirror them into rows, so nothing can drift and
  nothing is dropped.
- **Execution attempts.** A task keeps its id, requester, history and artifacts for life; each attempt at it is a
  row of `task_executions`. A retry, a reassignment or a repair opens a new attempt and the old one can no longer
  change the task (`stale execution`).
- **`a2a_get_current_task`**: an agent that lost its context gets back its task, execution, requester, the whole
  brief, every requirement, the acceptance criteria, the decisions of the context, its last checkpoint and any
  open question, plus the tasks it delegated. Several open tasks are listed, never guessed between.
- **`a2a_report_task_result`**: a typed result (outcome, summary, files, evidence, blockers with a failure code,
  artifacts, side effects). The hub stores it, changes the state, routes it to the requester and decides any
  recovery in one transaction. The same outcome reported twice is one completion. `a2a_update_task` keeps working.
- **Task contracts and verification.** `a2a_send_message {acceptanceCriteria}` gives a task criteria. A completed
  result then goes to `verifying`, not `completed`; `a2a_verify_task` (requester only, never the assignee) settles
  each criterion as passed, failed or waived. A failed one sends the task back for repair (`A2A_MAX_REPAIRS`,
  default 2), then fails it. With `A2A_VERIFY_COMMANDS=1` the dispatcher runs a criterion's `check` command itself
  and records its exit code; off by default.
- **Checkpoints.** `a2a_create_checkpoint` saves the steps done, the steps left and the evidence; a new attempt or
  a session after compaction resumes from it.
- **Questions as records**: `a2a_ask_question`, `a2a_answer_question` (answer, escalate, cancel),
  `a2a_get_questions`, `a2a_wait_for_answer`. A question is stored whole, deduplicated and tied to the execution
  that asked. The hub decides who may answer: permission, scope and business decisions need the user. A question
  nobody answers is handed to the user after `A2A_QUESTION_ESCALATE_SECS` (1800) and can expire
  (`expiresInSecs`, `A2A_QUESTION_EXPIRE_SECS`). An answer is also a recorded decision of its context.
- **Permission requests of Claude Code** reach the hub: `init --claude` installs a `PermissionRequest` hook that
  records the request as a question for a person on the task the session works on. It decides nothing: Claude
  Code prompts or denies exactly as before.
- **`a2a_retry_task` / `a2a_reassign_task`**: a failed or stuck task is reopened in place. Budgets per task
  (`A2A_MAX_RETRIES`, `A2A_MAX_REASSIGNMENTS`); refused after reported side effects until `inspected=true`.
- **Automatic recovery** (`A2A_RECOVERY`) from a closed list of 13 failure codes, bounded by count, by age
  (`A2A_RECOVERY_MAX_AGE_SECS`) and by recorded cost (`A2A_RECOVERY_MAX_COST_USD`). Never automatic: decisions for
  people, unknown codes, side effects that occurred or are unknown.
- **Capability-aware dispatch**: `a2a_send_message {requiredCapabilities, capabilityPolicy}` (`strict`, `prefer`,
  `auto`). Sources: the agent file's `tools:` block (a `false` entry always wins), the tool list a session reports
  (`a2a_register_agent {availableTools}`), and for headless Claude turns the allow-list the turn runs with.
- **Durable requirements** in four scopes (`workspace`, `context`, `agent`, `task`) with `supersedes` and
  `expiresAt`; requester only.
- **Versioned artifacts**: `a2a_publish_artifact` adds a version of a named artifact, `a2a_get_artifact` reads any
  version with its checksum. An earlier version is never overwritten.
- **`a2a_get_task` views**: `summary`, `requirements`, `result`, `questions`, `execution`, `history` (paged from
  the message rows), `message`, `artifacts`, `dependencies`, `criteria`, `tree` (the context's tasks), `trace`
  (events with what caused each, tool calls, usage), `full`.
- `a2a_send_message` also takes `idempotencyKey` (the same request twice is one task), `deadlineAt` and
  `optionalBlockedBy` (a dependency that only has to end). `a2a_wait_for_tasks` waits, bounded, for delegated work.
- **Acknowledgment**: a delivered result is not a received one. Reading it, answering, retrying or
  `a2a_ack_event` acknowledges; an unacknowledged result is sent again after `A2A_ACK_TIMEOUT_SECS` (300), at
  most `A2A_ACK_REMINDERS` (2) times. Every delivery attempt and receipt is a row.
- **Silent questions**: when a turn ends without a report, the dispatcher reads the last reply where the backend
  shows it; a closing question for the reader parks the task on a `detected` question instead of failing it.
- **Audit**: every hub tool call is a row (tool, task, execution, outcome, duration; never message text). Events
  carry an id, the event that preceded them and an idempotency key.
- Commands: `codetypera2a questions`, `codetypera2a metrics [--hours N]` (failures by code, recovery decisions,
  delivery and answer latency, verification, per-agent first-attempt success, estimated and billed cost kept
  apart), `codetypera2a backup` and `codetypera2a restore <file> [--yes]`.

### Changed

- **Wake-up prompts are written from the event** and hold only harness text, never what an agent wrote. A second
  silent turn gets an execution checkpoint prompt instead of the same prompt again.
- `failed` and `rejected` tasks can be reopened by `retry_task` / `reassign_task`. `completed` and `canceled` stay
  final. Before, every terminal state was immutable.
- A task with acceptance criteria that is reported completed through `a2a_update_task` is verified first as well.
- On start, the dispatcher no longer marks an unread result of the last 24 hours as handled.
- A long turn in an interactive Claude Code pane counts as running while the pane shows it, so its task is not
  failed with `lease expired`.
- A prompt typed into a Claude Code pane that does not fit 600 characters ends with an explicit cut marker.
- `a2a_get_task` checks the caller's project under a signed credential, like the writing tools.
- The report-back block of every worker template names `a2a_report_task_result`, `a2a_get_current_task` and
  `a2a_ask_question`.

### Known limits

- Nothing here was run against live opencode or Claude Code sessions; it is covered by the test suite only.
- opencode gives the hub no per-call session identity, and its permission prompts are not captured yet (that needs
  a server-side plugin). Reading the last reply of an opencode session is unverified against a live opencode.
- The older tool handlers and the dispatcher's delivery stages still run SQL directly; the legacy columns (the
  JSON history and artifacts, agents keyed by name) are kept next to the normalized rows.
- Not built: a daemon apart from the dispatcher, an HTTP API, a scheduler with resource limits, workspace
  isolation, model routing, a tool gateway for non-hub tools. See docs/orchestration/20-known-limitations.md.

## [3.0.23] - 2026-12-15

Fixes from the security scan and code review of 3.0.22. Upgrade from 3.0.22 is recommended.

### Security

- The graph view cleans every label before drawing it. A session label was built from the raw `sessionId`, which a
  caller of `a2a_register_agent` chooses freely, so escape sequences in it reached the terminal (`oc graph`, and
  `--once`). Labels and states are now one cleaned line of at most 28 characters.
- `answeredBefore` only repeats answers of the same requester in the same folder. A `contextId` is free text any
  sender may reuse, and it alone let a task read the answered questions of another project.
- The check that keeps a worker's session from registering as the orchestrator only looks at the caller's own
  project. Hub-wide, a row planted under another agent name could block an orchestrator's registration elsewhere.

### Fixed

- Results reach an orchestrator that runs through opencode's Claude harness (an opencode tab whose model is Claude
  Code). Three things sent them to a headless `claude` turn nobody sees, or to `Session ID ... is already in use`:
  - the Claude Code start hook registered the nested conversation as an interactive Claude session of the tmux pane.
    Inside opencode (`OPENCODE` or `OPENCODE_SESSION_ID` set) it now registers nothing;
  - `a2a_register_agent` recorded the Claude conversation id the model passed as `sessionId` as an opencode session,
    which retired the real one. A UUID-shaped id from a caller that is not Claude Code is now replaced by the
    opencode session the hub detects for that agent and folder;
  - an interactive Claude session whose tmux pane is gone counted as usable and was resumed headless. It now counts
    as gone, and the result waits as pending instead.
- `oc open-project --prompt` never switches a new session that already reports another agent (a worker tab the
  dispatcher opened a moment before its row was written).
- `auth-required` counts against the question budget and wakes the orchestrator with the same pop-up instruction as
  `input-required`.
- A question sent without text is recorded as empty, not as the task's previous progress message.

## [3.0.22] - 2026-12-15

The harness asks less, spends less on small work and keeps every tab with the agent it was opened for.

### Fixed

- A worker's tab is no longer turned into a second orchestrator. `oc open-project <dir> --prompt` (which the
  dispatcher runs to deliver a result nobody is listening for) took the newest session of the folder, switched it to
  `orchestrator` and prompted it; the newest session was usually the worker's own tab. It now prompts only a session
  that already runs the orchestrator, or one that appeared with the tab it just opened, and never a session the hub
  knows as another agent's (`src/launcher/open_project.rs`, `opencode::pick_prompt_target`).
- The hub does not register a worker's session as the orchestrator. `a2a_register_agent {name:"orchestrator"}` from a
  session that belongs to another agent records no session row and answers with a `note`; before, such a tab became a
  second live orchestrator session, results were held as ambiguous and the next reopen took over another tab.
- A small change no longer goes through plan, design and tasks. `build`, `code-debugger` and
  `api-design-architect` returned `input-required` for every task without `plan.md`, `design.md` and `tasks.md`, and
  the orchestrator was told to satisfy that. A task sent as `trivial` or `small` is now itself the approved task.

### Added

- `send_message {size}`: `trivial`, `small`, `medium` or `large`, stored in `tasks.size`. For `trivial` and `small` the
  dispatcher tells the assignee to change it directly, with targeted checks only.
- Question budget. Each question is recorded in the new `task_questions` table. A task may move to `input-required`
  `A2A_MAX_QUESTIONS` times (default 2, `0` = no limit; a `trivial` task once). A further question is refused with
  what to do instead: assume the safest reversible default and report it as `ASSUMED:`, or fail and list what is needed.
- Answer memory. A requester inbox notice of a question carries `answeredBefore`, the last 3 answers given in the same
  `contextId`; the orchestrator marks what they already settle as the suggested default.
- Hub schema v9: `tasks.size` and `task_questions`. Additive; the v8 file is backed up as `<db>.bak-v8` first.

- `codetypera2a graph` (also `oc graph`): a live, read-only terminal view of the hub. Agents, their sessions, the
  tasks between them and the attachments (artifacts) of those tasks are dots joined by lines, laid out by a small
  force simulation, in a dark theme. The selected dot shows its details and what it links to; Enter opens an
  attachment to read. Keyboard: arrows or `hjkl` move to the nearest dot, `Tab` walks the nodes, `v` switches to a
  tree list, `/` searches (`n`, `N`), `l` labels, `a` all projects, `r` reload, `?` lists every key. Mouse: click
  selects, a second click opens, the wheel scrolls. `--all`, `--dir <folder>`, `--limit <n>`; `--once` prints the
  tree as text. It reloads every 2 s and never writes to the hub.

### Changed

- A worker's question always pops up in the orchestrator. The worker asks through its task only (`input-required`),
  never in its own tab; the dispatcher wakes the orchestrator, which shows the whole question at once with the
  interactive question tool (every option, the default, free text) and sends your reply on with its context. No task
  id, option number or command is needed. `/a2a-answer <text>`
  now takes free text (one waiting task needs no id) and the panel no longer tells you to run it.
- Workers ask only when no safe, reversible default exists; otherwise they assume and report the default as
  `ASSUMED:` (`docs/report-back.md`, carried by every reporting template).
- No heartbeat calls in a dispatched turn. The dispatcher already renews the lease of an assignee whose turn is
  running, so the 15 s `a2a_heartbeat_task` call was a model round trip that bought nothing. Templates and the task
  prompt now say never to call it there; an agent that picks a task up itself (no dispatcher wake) still does.
- `orchestrator`: a Trivial row in the stage triage (one implementer, no plan, review or test run); `oc status` and
  the requester inbox are read at startup or resume, not before every dispatch; a trivial or small brief is `GOAL`
  and `ACCEPTANCE` in at most 400 characters; the Engram ledger is kept for Level 3/4 work only. The template stays
  within its 16,000-byte budget.
- `plan` writes the phases its brief approves in one pass and asks at most once per task. `brain` asks at most 2
  questions and no longer adds review and a test run to every change.

### Known limits

- A session that was switched to `orchestrator` by an earlier version stays switched in opencode. It is no longer
  used: close that tab. The agent it was opened for gets a new session on its next task.
- The question budget counts per task, not per context. A worker that cannot ask a third time fails with its needs
  listed; the orchestrator then decides.
- A turn longer than `DISPATCH_LEASE_MAX_AGE_SECS` (1 h by default) fails as stalled; raise the variable for longer work.

## [3.0.21] - 2026-12-14

### Changed

- `brain` and `build` check the repository's own config and docs (`package.json`, `docker-compose*.yml`, `Makefile`,
  `README*`) for operational facts such as how to run a project or which project or service a task means, before they
  raise a question. A question is still raised when those sources do not settle the fact. Only the agent templates
  `agents/brain.md` and `agents/build.md` and their VS Code golden `build.agent.md` changed.
- `orchestrator` does not yet carry this rule: its template is held to a 16,000-byte budget (`tests/agents_orchestrator.rs`)
  and the rule does not fit in the remaining 27 bytes. Pending a decision on the budget.

### Fixed

- `tests/policy_review.rs` had an assertion that could never fail (`!has(..) || true`); it is removed. No test coverage
  is lost because the line never checked anything.
- The lease invariant `LEASE_SECS >= 4 * HEARTBEAT_SECS` is a compile-time `const` assertion in `src/hub/lease.rs`, so it
  is no longer a runtime test that cannot fail.
- Clippy is clean for every target (`cargo clippy --all-targets`). The fixes are behavior-preserving: collapsed `if`
  and `if let` chains, `Option` closures rewritten as `if let`, `is_none_or`, `is_multiple_of`, a `GitCache` type alias,
  and an explicit `#[allow(clippy::module_inception)]` on `dispatcher::dispatcher`, where a rename would touch 20 paths.

## [3.0.20] - 2026-12-10

### Added

- `list_agents` cards carry `live` (true or false) when the call passes `directory`: whether that agent has a live
  session in the project. Liveness is never returned without a directory, so other projects' and other users' sessions
  stay hidden.
- `oc status` gives each reopen-capped folder a pending hint that names the folder and what clears the hold (a live
  orchestrator session registered there, or the hour passing). No command is suggested, because none releases the cap.
- Regression test: an `input-required` task reaches an already live requester session without opening a new tab
  (`an_input_required_task_delivers_to_the_live_session_without_reopening`, `src/dispatcher/reopen_tests.rs`).

### Fixed

- `a2a_register_agent` no longer succeeds silently without creating or reviving a `sessions` row when `sessionId` is
  omitted. It falls back to the transport-authenticated session when one exists. When no session can be resolved at
  all, the registration still succeeds as a card-only one and its response carries a `note` saying no session row was
  recorded (the note is not stored on the card). This was the root cause of the duplicate-tab and stuck-pending-result
  symptom seen live: a session that called register without `sessionId` never became visible to the dispatcher.
- A session that is still running is revived to `live` by its own next authenticated hub call (`Hub::touch_session`,
  wired into every call). Before, `oc` set every session `ended` hub-wide when the last opencode client exited, and a
  long-lived orchestrator never came back. Results then waited for a session the hub believed was gone, and the reopen
  flow opened duplicate tabs. A call can only revive its own session id.
- The orchestrator registers its session (`a2a_register_agent`) at every startup and resume, so pending results reach a
  long-lived orchestrator without a manual step.
- Only session-ending is scoped. `oc shutdown` (manual, and automatic when the last opencode exits) retires, and
  interrupts the running turns of, only the sessions of the folder's project (`src/launcher/oc.rs`, `shutdown()`);
  other projects' sessions stay live. Task cancellation (`cancel_inner --all`, which also interrupts the turns it
  cancels) and the dispatcher stop (`stop_all()`) remain hub-wide by design and are deferred, not fixed.
- A result is delivered to a live requester session of the same agent and folder on another backend (for example a
  Claude Code pane) when the task's own backend has none. The task's frozen routing backend (`contexts.metadata`) and
  assignee dispatch are unchanged, but that one delivery is sent through the chosen session's own backend, because only
  that runtime can take a prompt for it. Ambiguity follows the task's own backend: a session on another backend never
  makes a result ambiguous.
- `fix.md` items #3 and #4 are resolved by this release. The file was removed from the repository in `0108a23`, so the
  resolution is recorded here.

### Changed

- The orchestrator always asks through the host's interactive question tool, one call with every question, label,
  description, allowed answer and default. It no longer falls back to plain chat text when that tool is missing.
- The reopen cap per folder is 9 per hour (was 3). A pending result held by the cap clears when a live session
  registers in that folder or after an hour; no command releases it.

### Known limitations

- Results pending from before this release do not recover by themselves. A session that never registered needs its
  next startup (which now registers it) before its results are delivered. Results expire after 7 days. Two results gave
  up before this fix (`dead`) and are not retried.

## [3.0.15] - 2026-12-10

### Added

- Both sidebars (the Claude Code pane and the opencode sidebar) are verbose by default: a live tail of each running
  headless Claude turn (as many lines as fit, at least 10, refreshed every second), also in `oc status --json` as `log`
  (at most 50 lines). `/a2a compact` hides the logs in the pane and `/a2a verbose` brings them back. The text is stripped
  of escape sequences, width-capped and token-like strings are redacted. opencode-backend runs write no log, so they
  show their state only. Restart the dispatcher after upgrading.

### Fixed

- A task waiting for you shows its whole question (the `BLOCKERS` text with every option and default), not only the
  first line of the report.

## [3.0.14] - 2026-12-10

### Changed

- Plain `init` now does what `init --force` did for every shipped file (agents, commands, protocol, plugins, skills,
  `CLAUDE.md`, the `a2a` MCP entry): a differing one is copied to `<file>.bak-<UTC>`, replaced and named in the output.
  This includes a `CLAUDE.md` you wrote or edited. `model-policy.json` is still replaced only by `--force`.
- Chosen models survive `init`, `--force` and `--md-only`: the one saved in `opencode.jsonc`, else the model line of the
  installed agent file. `init --diff` shows the same result.

### Fixed

- `init --claude` no longer says that the dispatcher cannot wake Claude Code sessions.

## [3.0.13] - 2026-12-10

### Changed

- Requester inbox notices now carry `contextId`.
- Contract note for external clients: since 3.0.x, `list_tasks` returns summaries with `state` at the top level and no
  `status` or `history`. Pass `full: true` for the previous shape.
- A Claude Code follow window is named `<agent>-<folder>-<tag>`, so projects that share a tmux session each get theirs.
- The `orchestrator` report footer states the valid task states, never leaving `working`, no secrets and complete
  blocking choices; Level 4 approvals and review consent are in its "ask only for" list.

### Fixed

- The dispatcher's own tmux pane is used for a follow window only when it is in the task's project.
- Finding a project pane no longer fails when tmux runs without a UTF-8 locale.
- On tmux older than 3.2 the wake notice is pasted and submitted in two calls, instead of never getting its Enter.

## [3.0.12] - 2026-12-10

### Changed

- The `orchestrator` template is about 43% smaller, with the same gates. The per-task report footer is one line, and it
  now batches related changes, answers small lookups itself, keeps briefs under 1200 characters and does not re-read
  tasks without a new event. Installed agents are not overwritten: refresh with `codetypera2a init --force`.
- Every orchestrator reply that reports or dispatches A2A tasks shows a task table and a progress bar, at any
  workflow level.

## [3.0.11] - 2026-12-10

### Changed

- Hub replies no longer echo stored text. `send_message`, `update_task`, `claim_task`, `cancel_task` and
  `heartbeat_task` answer with the task's id, state and version (heartbeat also with the new lease).
- `inbox` as requester returns notices (summary, artifact names and sizes; a blocking question comes whole). The
  assignee inbox is unchanged.
- `get_task` no longer repeats `status.message` in `history`, and is capped at about 4 KB with a `truncated` marker.
  Read everything with `page` or `full: true`. A blocking question and an open task's brief are never cut.

### Fixed

- A dispatcher replaced while it was waking a Claude pane no longer leaves the notice unsent: the paste and the
  delayed Enter are one tmux command.

## [3.0.10] - 2026-12-10

### Fixed

- The opencode that `oc` starts no longer inherits `A2A_RUNTIME`, `A2A_SESSION_ID`, `CLAUDECODE` or
  `CLAUDE_CODE_ENTRYPOINT`, so running `oc` from a Claude Code shell no longer makes opencode look like Claude.

## [3.0.9] - 2026-12-10

### Fixed

- opencode tabs open again after the opencode service was started from a Claude Code process: `opencode api` no
  longer inherits `A2A_RUNTIME`, `A2A_SESSION_ID`, `CLAUDECODE` or `CLAUDE_CODE_ENTRYPOINT`. A service that is
  already running keeps its old environment until it is restarted.
- A dispatcher started outside tmux opens the window of a Claude turn in the tmux session of a live registered
  pane working in the same project, never another project's. Without such a pane the skip is now logged.

## [3.0.8] - 2026-12-10

### Changed

- The global `CLAUDE.md` installed by `init --claude` matches the `orchestrator` template: an `orchestrator`
  session delegates all implementation through A2A (other sessions still do small work directly), and every
  session chains reversible in-scope steps and asks only for blocking decisions. An unedited installed copy
  is updated by `init --claude`; an edited one is kept unless `--force` is given.

## [3.0.7] - 2026-12-10

### Fixed

- `oc status` counts `DELIVERY RETRIES` (and `delivery_retries` in `--json`) only for tasks still `submitted`, so a
  leftover delivery row of a claimed or finished task is no longer reported as in progress.

## [3.0.6] - 2026-12-10

### Changed

- The `orchestrator` template chains reversible, in-scope steps without asking, asks only for destructive or
  irreversible actions, publishing, secrets or a blocking product decision, and asks through the host's
  interactive question tool (`question` is now listed in its tools, so Claude Code gets `AskUserQuestion`).

## [3.0.5] - 2026-12-10

### Changed

- The hub's `list_tasks` returns a summary per task (`id`, `contextId`, `from`, `to`, `state`, `updatedAt`, a
  `preview` of the status message, artifact names, `blockedBy`, `dependencyState`) instead of whole tasks, so a page
  fits inline. Pass `full: true` for the previous shape, or read one task with `get_task`.

## [3.0.4] - 2026-12-10

### Fixed

- The `orchestrator` template no longer says it runs inside OpenCode: its description and identity line are
  host-neutral, since the same text is installed into Claude Code and VS Code.

## [3.0.3] - 2026-12-07

### Fixed

- The `agent-capabilities` opencode plugin works after `init`. Its `@opentui/core`, `@opentui/solid` and `solid-js`
  are runtime `dependencies` pinned to the versions the TUI was built against (`@opencode/plugin` is pinned to
  2.4.5, no longer `latest`); the lock files resolve from registry.npmjs.org and `bun.lock` is removed.
- `init` does not write the plugin's `node_modules` out of the binary; embedded plugin files are the sources and lock
  files. A `node_modules` present under `plugins/` at build time is still compiled in (`include_dir!`), and release
  builds warn about it. Plugin registration waits until every runtime package is on disk, and `opencode.jsonc` is
  replaced atomically.
- `init` installs the plugin's dependencies with `npm ci --omit=dev` (fallback `bun install --frozen-lockfile
--production`), skips the install when they are present, and adds the absolute plugin path to the `plugins` array
  of `opencode.jsonc` (backup `opencode.jsonc.bak-a2a`). A file with comments is left untouched and the snippet is
  printed. When both package managers fail, nothing is registered and the manual command is printed.

## [3.0.2] - 2026-12-06

### Fixed

- `oc statusline` and its hooks now always read their stdin, so the process that writes the payload no longer gets a
  broken pipe when the command had nothing to do with it.
- Agent templates: restored the approval gates of `build` and `orchestrator`, the web-only browser limits of
  `code-reviewer`, the orchestrator's five report fields and the engineering-rules blocks; prose repeating those rules
  was trimmed to keep the byte budgets.

### Added

- **Identity hardening U5c: review fixes.** Enabling identity is refused in this release: `init --identity --yes` and
  `identity reissue --yes` exit 1 with `identity cannot be enabled yet: ...` and write nothing, because nothing mints the
  credential the orchestrator's hub needs (one constant, `CREDENTIAL_MINTER_AVAILABLE`, flips with per-agent credentials,
  U6); the dry runs print the plan plus that reason. `identity status` and the `doctor` `identity` check warn loudly about a
  list that already exists, and `identity disable` still works. Key ids are now 16 hex characters (64 bits). A runtime
  home that anyone can write is refused. The ed25519 signing key is zeroed on drop (dalek `zeroize` feature, no lock
  change). The kid sidecar and the backup copy no longer follow symlinks, stale `<agent>.key.new` files are cleaned under
  the lock, `disable` re-checks under the lock, a repeated or empty `--dir` is a usage error, and a cross-process test
  proves racing enables create once. Known limits stated: an absent list means the legacy open mode, and `disable` opens a
  fail-open window by design.

- **Identity hardening U5b: key files and the commands.** `codetypera2a init --identity [--yes]` (dry run by default, stands
  alone; `--dir` is the runtime home) creates the orchestrator's signing key `auth/signing/orchestrator.key` (ed25519 seed
  as 64 hex + newline, 0600 from creation, seed from the OS `getentropy`, never a fallback) and adds its public key to
  `auth/trusted-keys` (kid = first 8 hex of the SHA-256 of the public key; at most 2 keys); it is idempotent, completes a
  half-done state without regenerating, refuses a full list (`identity reissue`) and refuses symlinked or loosely
  permissioned folders. `identity reissue <agent> [--yes]` rotates a key (previous kid kept as the second key, old key
  backed up 0600, at most 5 backups) and `identity disable [--yes]` moves the list away (legacy trust; `init --identity
--yes` rebuilds it from the kept keys). All writers take `auth/.lock`; key buffers are zeroed after use; nothing but key
  ids is ever printed. New direct dependency `sha2` (already in the lock through ed25519-dalek; lock change: one line in
  the package's dependency list). Minting credentials (U6) is not part of this: with a list but no minted credential
  every connection is `Enforced(None)`.

- **Identity hardening U1d: final review fixes.** With a credential, creating a task now checks `fromDirectory` AND
  `directory` against the credential's project (the missing one is derived), `blockedBy` and `referenceTaskIds` cannot
  reach into another project, and registering any agent's session row needs a `directory` in the credential's project
  (the stale-marking and insert now run in one transaction). A retired primary session is refused with
  `denied: primary session retired; start a new session` (recovery: a new session and credential). The one-shot credential
  file is consumed before the revocation lists are evaluated; the invisible-character set is an explicit documented list;
  the git probe cache is bounded (256 entries, paths over 4096 bytes never probed); the lease deadline for a huge length is
  capped instead of overflowing. Known limits, plainly: a credential can claim and complete a task it created itself;
  `to` and `contextId` routing are not bound; the one-shot unlink has a microsecond same-user window; without a
  credential everything above is unauthenticated.

- **Identity hardening U5a: safe key list and status.** `auth/trusted-keys` is read through a no-follow, descriptor-checked
  open (regular file, same owner, not group/world-writable, at most 16 KiB) and requires a private `auth/` directory; any
  other state of an existing list fails closed, an absent list stays the legacy open mode (a FIFO used to hang the hub
  start). New read-only `codetypera2a identity status` and a `doctor` `identity` check (appended last; off is a PASS)
  report key ids, signing-key file modes and the problem class, never key bytes. Not in this unit (U5b): `init --identity`,
  `identity reissue`, `identity disable`, key generation and the signing-key reader.

- **Identity hardening U1c: re-review fixes.** `register_agent` for the primary re-checks the credential's expiry and
  revocation and refuses to revive a retired session (a first registration of a session with no row stays possible: for an
  OpenCode orchestrator it is the only writer); this is also a behaviour change for the primary name on a connection
  without a credential (denied since U2). Names with invisible format characters are refused under an enforced gate.
  With a credential, replies, cancels, claims, updates and heartbeats on a task of another project are refused
  (`denied: task belongs to another project`; rows without a directory are not compared). The one-shot credential file is
  unlinked only if the name still points at the file that was opened. Timestamp arithmetic in `auth/` is saturating
  (verified in debug and release). Known limits, plainly: the `to` of a task, `referenceTaskIds` and `contextId` routing are
  not bound to the caller; reads are unscoped; `register_agent` accepts any non-primary name (lookalike names are
  distinct, non-primary rows); without a credential `agent`/`from` stays unauthenticated.

- **Identity hardening U4: credential lifecycle.** `auth/revoked-jti` and the new `auth/revoked-kid` are re-checked on every
  gated call (cached by device, inode, size, mtime, ctime and a hash of the first 4 KiB), so a revocation written while the
  hub runs takes effect on the next call. A list that is unreadable, a symlink, not a regular file, owned by someone else,
  group/world-writable, over 64 KiB or over 4096 lines fails closed for credentials; connections without a credential are
  unchanged. Timestamp arithmetic in claim checks, the gate and the replay registry is now saturating (i64 extremes
  panicked in debug builds). Boundary, malformed-input, fuzz, concurrency and registry-bound tests pin the behaviour.
  Replay memory is still in-process and lost on restart (bounded by the 15 minute lifetime and the consumed credential
  file); no persistence was added.

- **Identity hardening U1b: review fixes.** Caller binding now re-checks credential expiry and session liveness on every
  call (`denied: credential expired` / `denied: primary session could not be validated`) and also covers `cancel_task`
  and the `from` of a `send_message` reply, so an authenticated orchestrator can no longer post or cancel as an assignee.
  Open mode and connections without a credential are unchanged (goldens). The credential file is opened with
  `O_NOFOLLOW` and checked on the descriptor; a poisoned replay-registry lock is its own error and still fails closed;
  the `auth` module doc is scoped to what is actually gated. Known limits: without a credential (every assignee today)
  `agent`/`from` is unauthenticated, so any local process can act as any agent; revocation lists are now live (U4);
  `trusted-keys` is read without mode/owner/symlink checks until the key-list unit (the revocation lists always were checked); `Hub::call` is `Gate::Open` for in-process
  callers (launcher panel, e2e harness, tests); reads are unscoped (U3).

- **Identity hardening U2: primary session rows (G6).** With keys enforced, `register_agent` for `orchestrator` (or a
  case/whitespace/control-character variant) is accepted only from the authenticated orchestrator for its own credential's
  session and project; otherwise it is refused with `denied: the primary agent session is registered by the runtime` and
  nothing is written, so a forged session row written through the hub tool can no longer make `session_live` true (a process that writes the database file directly still can). Open mode is byte-identical; other
  agent names are unchanged. Same-user processes that can read the runtime home or the database are not defended.

- **Identity hardening U1: caller binding.** With keys enforced and a credential on the connection, `claim_task`,
  `update_task` and `heartbeat_task` refuse an `agent` that differs from the credential's agent
  (`denied: argument does not match the authenticated caller`; the argument is only checked, never used as identity).
  Open mode and connections without a credential are unchanged (assignees get credentials with U6). The `auth` module
  doc no longer claims arguments never establish identity for every tool. Still opt-in; nothing is default-on.

- **Token meter review fixes (M-fix).** The feed now runs each `Backend::usage` call on a bounded helper thread too (a hung
  `opencode api` call can no longer exceed the 1.5 s budget; at most one abandoned helper lives, a new run waits for it) and
  catches a panic in a helper without using its message. The stage reads its settings, ledger folder and clock from a
  `Feed` field of the dispatcher (the `cfg!(test)` shortcut is gone; a test runs the real stage over a temp folder);
  tests moved to `usage_feed_test_support.rs`. The footer no longer recolours the a2a status: the level is a text marker
  on the meter only (` ▲` warn, ` ‼` alert), and only the whole word `credits` is rewritten. README now documents the
  first-sighting under-count, the v1 re-seed and `O_NOFOLLOW`.

- **Token meter in the opencode footer (item 2, U5/U6).** `plugins/a2a/usage-logic.ts` (pure, tested with `bun test`) parses
  `codetypera2a usage --json` defensively (odd input hides the meter, an error shows a fixed `usage: settings invalid`, a
  ledger warning adds a fixed marker, text cut to 60 chars with control characters and ANSI removed) and schedules the call:
  at most one process in flight, one call per 30 s, 3 s timeout (killed), last good value kept 5 minutes. `panels.tsx` appends
  it after the existing status with `·`. README, INSTALL and SECURITY describe it (tokens, not credits; hub-registered
  sessions only; first-sighting rule; opencode only). `tests/plugin_usage.rs` pins the wiring and that no network or auth read exists.

- **Token meter dispatcher feed (item 2, U4).** A new tick stage, `usage feed` (`src/dispatcher/usage_feed.rs`), feeds the
  ledger when `usage.json` enables the meter. It does nothing when the meter is off or the file is invalid (the file is
  re-read only when its modification time or size changes; an invalid file is logged once per change), runs at most every
  30 s and stops after 1.5 s (round-robin: the next run resumes after the last session it reached), reads each live,
  hub-registered opencode session through `Backend::usage` only (no credentials, no opencode files), and ingests the
  cumulative tokens with the provider from the answer (a session with no provider is skipped). Every first sighting is
  seeded: the data fetched carries no creation time, so usage before the meter first saw a session is not counted. The
  ledger call runs on a helper thread and is waited for at most the remaining deadline, so a busy ledger skips the run
  (logged once per minute) and can never stall or fail a tick; a failing session is logged once per hour without its id;
  at most one `usage_fed` event per 10 minutes, counts only. A restart or a second dispatcher never double counts (the
  baselines persist, the ledger lock serialises). `local_offset` in `usage/cmd.rs` became `pub(crate)` (visibility only).

- **Token meter ledger, review fixes (U2b).** Rows (version 2) now store the session's cumulative counters, and crash
  recovery and a lost baseline SET each session's baseline from the last row's cumulative instead of adding deltas, so a
  counter reset followed by a crash no longer double counts (rows from older builds are folded best effort and flagged
  `ApproximateBaseline`). A session the ledger has never seen is seeded (`FirstSeen::Seed`, the default) instead of billing
  its whole lifetime to this cycle; `FirstSeen::FromCreated(ts)` counts from zero only when the session was created at or
  after the cycle start. The lock is `try_lock` polled for 2 s (25 ms steps) and every call returns a typed `Busy` instead of
  waiting forever (the `usage` command shares that lock code and message). Rows and the baseline carry a version and ignore
  unknown fields (an older binary no longer quarantines a newer binary's rows); the baseline remembers when each session
  changed and drops sessions untouched for 90 days without rows in the cycle; `Ledger::open(dir, now, tz, config)` sets the
  rotation limit to the start of the previous cycle (the plain constructor is test-only). Files are opened with `O_NOFOLLOW`
  (macOS, Linux and FreeBSD constants), session and model ids are cut at 256 bytes and the provider at 64, the quarantine
  copy's folder is synced, and `Usage::since` / `is_zero` no longer overflow on huge or negative counters. Only tokens are
  recorded: a change of cost alone appends nothing.

- **`codetypera2a usage` (token meter, item 2, U3).** An opencode-only, read-only-by-default view of the tokens opencode
  reported for one provider in the current cycle: `usage [--json] [--set key=value]`. Text: the meter line, `level:`
  and the line "counts tokens reported by opencode for provider <p>; these are not Copilot billing credits"; `--json` is a
  stable object (`enabled, provider, budgetTokens, resetDay, warnAt, alertAt, cycleStart, nextReset, usedTokens, level, text,
hidden, warn, error`) that also answers, with `error`, when the settings file is bad (exit 1). Settings are in
  `<runtime-home>/usage.json` (read with a 64 KiB cap, strict JSON, no repeated or unknown keys, validated; a symlink is
  refused; a missing file is the defaults, the meter off). `--set budget|reset_day|enabled|provider|warn_at|alert_at=VALUE`
  (each key once) validates the whole new setting, then writes atomically with mode 0600 after a `usage.json.bak-<UTC>` copy;
  an invalid value is exit 2 and nothing is written. The read path never creates a file or folder, never quarantines
  (corrupt lines are only counted and shown as a warning) and waits at most 2 s for the ledger lock (`ledger is busy, try
again`). The local UTC offset is read once from the system (`TZ` honoured); `A2A_USAGE_NOW` replaces the clock for tests.
  `doctor` gains `usage-meter` (appended last; PASS off/on, WARN for an invalid settings file). Nothing feeds the ledger yet.

- **Policy migration, last re-check findings (U6c).** The automatic additions are now an explicit allow-list
  (`AUTO_ADDED_KEYS` = `smallDefault`), so a future release key the guard reads is only listed as "needs review" and added
  with `--accept-new-models` (a test derives the guard's keys from `model_guard::Policy` and fails if one is auto-added).
  Escaped items are cut before escaping, never inside an escape; restriction items match exactly (documented). The
  "is this the policy the hub reads" test now resolves a missing file by its folder, so a relative `--dir` or `A2A_POLICY`
  gives no false warning (`A2A_POLICY` still does not expand `~`). The backup listing stops at 10,000 entries (nothing is
  pruned then, a rollback is refused) and symlinks or folders named like backups are counted ("N unusual entries
  ignored"). `doctor` says an edited policy passes with your differences kept and points at `check-models` (it flags
  read-only agents above the cheap tier, such as a pre-2.2.1 `mentor`).

- **Token meter ledger (item 2, U2), no command yet.** `src/usage/ledger.rs` stores what opencode reported, as TOKENS
  (opencode-only, never Copilot billing credits, no credential or auth file read): an append-only
  `<runtime-home>/usage/ledger.jsonl` (one row per delta: seq, UTC timestamp, session, provider, model, the five counters,
  cost; ids and counts only), a `baseline.json` of the last cumulative totals per session, and a flock on `ledger.lock`
  held around every ingest and every read, so threads and processes never double count. A counter reset counts from zero
  (the existing `Usage::since` rule), the same totals add nothing, and totals of another provider are remembered but never
  billed. A crash between the append and the baseline write is repaired from the row's `seq` on the next call. A line
  that does not parse (or one cut short by a crash) moves to `ledger.jsonl.corrupt-<UTC>` and the good lines stay; a corrupt
  baseline is renamed `baseline.json.corrupt-<UTC>` and rebuilt from the ledger. At 5 MiB the ledger rotates to
  `ledger.jsonl.1` / `.2` (three files at most; the oldest is dropped only when all its rows are older than what a total
  still needs, otherwise rotation is skipped and flagged). Folder 0700, files 0600 from creation, a symlinked folder or
  file is refused, sums saturate, a clock that went backwards is accepted and flagged.

- **Policy migration review fixes (U6b).** The policy is a security control, so the migration no longer loosens it: an entry
  of `allow`, `agentDefaults` or `reviewBy` that the release has and the file lacks is only listed ("not added"; a deletion
  cannot be told from a new entry) and is added only with `--accept-new-models` (plus `--yes`); items of `denyPatterns`,
  `blocked` and `readOnlyAgents` the release has and the file lacks are listed (cleaned, cut at 80 characters) and appended
  only with `--accept-new-restrictions`; keys the guard does not read (such as `smallDefault`) are still added by `--yes`.
  A missing restriction is a new state: `doctor` WARNs with the exact command and the plain `init` hint names it, and it is
  never a pass; a `mentor` (or any entry) only the user has is kept and no longer hides other differences (the pre-2.2.1
  `mentor` special case is gone: it is a user-only entry, shown as a difference). Every outcome prints the full path and
  whether it is the policy the hub reads (or a WARNING that the hub reads another file). The newest backup is chosen by
  stamp then number (`-10` is newer than `-2`), names that are not exactly `model-policy.json.bak-<stamp>[-N]` are ignored
  and never deleted, at most 20 backups are kept, a rollback restores byte for byte and warns when the file is not valid JSON,
  and a second `--policy-rollback --yes` undoes the first. `--accept-new-*` with `--policy-rollback` is a usage error.

- **Token meter groundwork (item 2, U1), no command yet.** `src/usage/` holds the pure rules of an opencode-only meter
  that counts the TOKENS opencode reports for one provider (default `github-copilot`, matched exactly on the part of the
  model id before the `/`), not billing credits, and never reads credentials or auth files: the cycle window from a reset
  day (1 to 28) at local midnight for a fixed UTC offset (month ends, leap years and the December-to-January rollover
  covered), the sum of ledger rows in `[cycle start, now)` (input + output + reasoning tokens; cache reads and writes are not
  counted; saturating), the text `22,798 / 30,000 tokens · resets Dec 1` (`N tokens this cycle · resets Mon D` without a budget;
  hidden with no usage and no budget), the level (normal, warn at 80%, alert at 95%, compared in whole basis points so 95% of
  20,000 is exactly the line), and the settings with validation that names the wrong field (disabled by default). The ledger
  store, the `usage` command, the dispatcher hook and the panel come in the next units.

- **`init --diff` review fixes (U5b).** Every printed key and text line is cleaned (control characters shown as `\xNN`,
  long ones cut at 80), a key that looks like a token is shown as `(redacted key)`, and key paths are walked as segments,
  so a server named `a.b` is one name. `default_agent` is shown only when it is a shipped agent name. Models saved in
  `opencode.jsonc` are applied to the template before comparing (a `models` run is no longer a wall of edits). A file that
  cannot be read, a template that does not convert for Claude Code and a symlink (with its target class) are refusals; a
  difference only in line endings says so; `not previewed` now also lists the `oc` link, `--shell`, `--tools` and the
  `.bak-a2a` copy of legacy Claude files. Golden tests pin what plain `init` writes into `opencode.jsonc` and
  `~/.claude.json` (empty config, another server, edited or dead `a2a` entry), and a test proves `init --diff` (also
  `--vscode`, with and without `CODETYPERA2A_HOME`) leaves the whole tree identical.

- **Model policy migration (U6): `init --policy-migrate` and `init --policy-rollback`.** `src/policy_migrate.rs` tells
  a `model-policy.json` that is missing, current, older than the release (keys it lacks, or `mentor` still read-only),
  edited, invalid (not JSON, a repeated key, not an object) or unreadable, and merges the release in: new top-level keys
  and new `allow` / `agentDefaults` / `reviewBy` entries are appended, every value the user has stays, the user's key order
  is kept, differing values are listed as conflicts (names only), and merging twice equals merging once. The commands are a
  dry run unless `--yes`; a write makes `model-policy.json.bak-<UTC>` first (never over an older backup) and replaces the
  file atomically with its own mode; a symlink or symlinked folder, invalid JSON or an unreadable file is refused (exit 1);
  `--policy-rollback` restores the newest backup byte for byte after backing up the current file (no backup: exit 1); they
  take only `--dir` and `--yes` (anything else, `--diff` included: exit 2). Plain `init` still never migrates: it keeps an
  existing policy and now says "run init --policy-migrate to review new policy keys" when it is older. `doctor` shares the
  detector and names the command in its WARN. Without `--dir` the file is the one the hub reads (`A2A_POLICY` or the runtime home);
  with `--dir` it is `<dir>/a2a/model-policy.json`, where `init` installs it.

- **`codetypera2a init --diff` (U5).** A preview of what `init` would change that writes nothing (no file, no folder,
  no `oc` link, no tool setup, no `claude plugin` command, no hub). Per file: create, update, keep-edited, unchanged or
  refuse, with a compact diff (40 lines, then "... N more lines") for agent, command and plugin files and sizes for the
  rest; for `opencode.jsonc` and `~/.claude.json` only the key names that would change (the `default_agent` agent name
  is shown when it looks like one), never values. It uses the install's own rules: the Claude manifest and `stale::classify`,
  and the same MCP merge functions (`merge_registration`, `merge_servers`, extracted from `register_mcp`, which behaves as
  before). `--vscode` is the existing VS Code dry run. Exit 0, 1 on a refusal, 2 on a usage error (`--yes` included).
  Not previewed (listed in the output): skills, agent models, Ollama, `CLAUDE.md`, pane mod files, plugin registration,
  `settings.json` keys. Plain `init` is unchanged and still has no dry run.

- **VS Code command, last review findings (V4c).** `init --vscode` now exits 1 when an item is refused at WRITE time
  (it changed, or a symlink appeared, after the plan was shown), not only for a refusal in the plan. `uninstall --vscode`
  refuses a symlinked manifest (or `.github`) up front, with exit 1, before anything is read or deleted (dry run too);
  it re-reads an MCP file just before rewriting it and refuses if it changed meanwhile. The user MCP file is checked
  against the home folder at write time, so a `~/.copilot` symlink created after the plan is never written or chmodded
  through. The home-folder test compares device and inode (a differently-cased spelling on a case-insensitive
  filesystem is still the home), `--vscode` given twice is a usage error (exit 2), and the engine refuses the allowed
  folder itself as a target. Behaviour change on the Claude path: the manifest is now saved atomically (temp file, sync,
  rename), with mode 0644, and a symlinked manifest is refused instead of written through. A file that cannot be read is
  kept as it is (reported as kept or refused), never counted as "unchanged". Tests: `reinstall` honours `A2A_NO_LINK=1`
  (set by the test helper) so no `oc` link is created next to the test binary; the snapshot helper of
  `tests/init_vscode.rs` now sees folders and modes.

- **VS Code command hardened after the second review (V4b).** `init --vscode` cannot be combined with `--opencode`,
  `--claude` or `--all` (exit 2, nothing written) and rejects any other flag before doing anything; `--workspace` may be
  given once and may not be `/` or your home folder (even if it is a git repository). `uninstall --vscode` stops with
  exit 1 and removes nothing when the manifest is damaged (also in a dry run), checks for a symlink on the way before
  every write or delete (refusing that item and going on with the others), reports a manifest write failure, refuses an
  MCP file that repeats a key, and removes the `a2a` entry only when it is exactly what the current binary writes (an entry
  from an older release or another exe path is kept). The engine fails closed for a path outside its folder, refuses an
  item whose file changed between the plan and the write, never deletes a file that already sits at its temp name, and
  `mcp_merge` reports a repeated key through a typed flag instead of matching error text. The Claude install prints
  `warning: the install manifest is damaged; edited files are treated as legacy` (its behaviour is unchanged; a stricter
  rule is a follow-up decision). A second `init --vscode` writes 0 files, except that a user MCP file with a wider mode than
  0600 is tightened.

- **`codetypera2a inbox` (V5, U5).** A read-only list of what waits for an agent, for people and for poll-only hosts
  such as VS Code: `inbox [--agent <name>] [--dir <folder>] [--as assignee|requester] [--json] [--limit N]`. Assignee:
  submitted or working tasks for the agent (or `any`), not blocked on dependencies; requester: unseen questions,
  results and dead letters. Only tasks in the folder or below it (a sibling like `/proj-other` is not below `/proj`);
  tasks without a folder are not shown. It opens the hub read-only (never creates, migrates, marks seen or heartbeats;
  a missing hub is an empty list with exit 0, an unreadable or older one exits 1), prints ids, states, ages, lease and a
  title cut to 80 characters without escape or control characters, and for a question only the number of numbered
  options; never artifacts, messages or session ids. `--agent` may be left out only when exactly one agent has a live
  session in the folder (else exit 2). `--limit` is clamped to 1..200, a non-number exits 2. The VS Code agent files
  now mention the command in their poll note (their golden files were regenerated with `UPDATE_GOLDEN=1`).

- **VS Code write engine hardened after the independent review (V3b).** An existing file that cannot be read
  (permissions, not UTF-8, a folder) is now refused and left alone instead of being planned as new and replaced without
  a backup, in the VS Code engine and in the Claude installer (`stale::classify` has a new `Unreadable` outcome; only
  "not found" means absent). The manifest is written atomically (temp file, fsync, rename, mode 0644, folder synced),
  never through a symlink, and a missing manifest is told apart from a damaged one (a damaged one is reported, existing
  files are kept and it is only replaced with `--force`). A failure part-way saves the manifest for what was written and
  returns the partial report; `uninstall --vscode` ignores files below a symlinked folder; an identical user MCP file
  with a wider mode is tightened to 0600; an MCP file that repeats a key is refused (and the invalid-input message names
  comments, trailing commas and a byte-order mark); a non-UTF-8 binary path is refused. Known limits: a race between
  the symlink check and the rename is narrowed, not closed; JSON with comments (JSONC) is refused, not rewritten;
  numbers and string escapes in a merged MCP file are written in serde_json's canonical form.

- **`codetypera2a init --vscode` and `uninstall --vscode` (V4, U4b).** The command over the V3 engine: a dry run unless
  `--yes`, `--workspace <dir>` (default: the current folder), `--mcp-user` (default, `~/.copilot/mcp-config.json`) or
  `--mcp-workspace` (`<dir>/.mcp.json`, with the note that VS Code needs `chat.mcp.workspaceRootConfig.enabled`), and
  `--force`. One line per file with its action and whether it is outside the workspace; exit 0 for success or a dry
  run, 1 for a refusal (invalid MCP JSON, symlink, bad workspace), 2 for a usage error. `--vscode` runs on its own:
  combined with `--opencode`, `--claude` or `--all` it exits 2 and writes nothing (those targets are not a dry run).
  `uninstall --vscode` removes only recorded, unchanged agent files and the `a2a` entry when it is exactly what init
  wrote, and keeps everything else (other servers, edited files, non-empty folders). VS Code agents are poll-only.
  README and `docs/INSTALL.md` section 10 describe it, including what is unverified.

- **VS Code write engine (V3, U4a), library only.** `src/targets/mcp_merge.rs` merges the `a2a` hub entry
  (`type`, `command`, `args`, exact `tools`, no `env`) into a VS Code MCP config without touching other servers or keys,
  and refuses invalid JSON (comments included), a non-object root or a non-object `mcpServers`.
  `src/targets/vscode_install.rs` plans an install (create, update, unchanged, edited-kept, refused; flags files outside
  the workspace; notes that `.mcp.json` needs `chat.mcp.workspaceRootConfig.enabled`) and applies it only with `yes`:
  atomic temp-file-and-rename writes (0644 agent files, 0600 for `~/.copilot/mcp-config.json`), never through or over a
  symlink, no folders created below one, edited agent files kept (replaced after a `.bak-<UTC>` backup under `force`),
  writes recorded in `.github/.a2a-manifest.json`, a second run writes nothing, and `removable` lists the recorded files
  that are still unchanged. There is no command yet (`init --vscode` is the next step), so nothing changes for users.

- **`/a2a-answer`, `/a2a-continue` and `/a2a-cancel` are real commands now.** Before this they existed only as
  palette/keymap entries of the optional opencode panels plugin (and silently vanished when the plugin did not load);
  Claude Code had none. They are now `commands/a2a-*.md`, installed by `init` for opencode and (converted) Claude
  Code, recorded in the manifest and removed by `uninstall` only when unchanged. `/a2a-answer` lists the questions of
  your `input-required` tasks verbatim and sends only the option you name; `/a2a-continue` runs `oc continue`;
  `/a2a-cancel` cancels the task id you give (or lists open tasks). The panels plugin keeps the three palette entries but
  no longer registers the slash names, so there is no duplicate. In Claude Code, `agent: orchestrator` becomes the same
  "delegate to that subagent" form as the `plan-*` commands.

- **VS Code agent generator (V2, U3).** `src/targets/vscode_agents.rs` turns every agent template into
  `.github/agents/<name>.agent.md` (front matter `name`, `description`, `tools`; no handoffs, no `model`). Tools are
  the read-only ones the template enables (`read`, `search`) plus the exact hub ids `a2a/<tool>`, never a wildcard; the
  body is the template's, so the engineering-rules block and the one-token chat rule are unchanged (a test compares the
  blocks), with a short poll-only note in front (check the inbox, heartbeat every 15 s, hub tools are spelled
  `a2a/<tool>`). A pure function that returns the planned file; golden files cover orchestrator, build and
  code-reviewer. Companions are not mapped because the VS Code install will register only the `a2a` server. The
  `init --vscode` command (U4) is the next step; nothing is written yet.
- **Target trait and shared allow list (VS Code integration, V1).** New `src/targets/target.rs`: a `Target` trait
  (id, label, coming soon, agent-file plan, MCP entry as data, instructions file, wake kind, allowed hub tools, usage
  source, doctor hook) with opencode and Claude Code wrapping the code they already use, and a VS Code stub: agents at
  `.github/agents/<name>.agent.md` (name, description, tools; no handoffs), MCP entry for the user file
  `~/.copilot/mcp-config.json`, the workspace `.mcp.json` as an alternative that needs
  `chat.mcp.workspaceRootConfig.enabled`, wake by polling. Plans only: nothing is written and `init` does not offer
  VS Code yet. New `src/targets/allow.rs`: the exact hub tool ids per target spelling (Claude `mcp__a2a__<tool>`,
  opencode `a2a_<tool>`, VS Code `a2a/<tool>`), a validator that refuses `*`, `mcp__*`, whole-server entries and
  allow-all flags, and a test that fails when the hub's tool catalog and the list drift apart. Claude Code behaviour
  is unchanged. Unverified for VS Code (see the plan): tool-name syntax in `tools`, the `model` key, the minimum
  version, the trust prompt for an externally written MCP entry.
- **One install guide, `docs/INSTALL.md`.** Twelve short sections: what you get, requirements (Rust 1.89, from
  `Cargo.toml`), installing the binary, `init` flag by flag, a table of every MCP server (who uses it, how it is
  registered, how to check it, estimated token cost), per-tool setup for engram, codegraph, context7 and playwright, the
  first-run check (`oc status`, `codetypera2a doctor`), the default agent, leases and environment variables (lease
  default 60 s), other targets (planned only), upgrade/uninstall and troubleshooting. The README `## Install` is now a
  short summary that links to it, and its stale "Rust 1.85" is fixed. `tests/docs_install.rs` keeps it true: every
  server `init` registers is named, every `codetypera2a <command>` it mentions exists, the Rust version equals
  `Cargo.toml`, and "default 600" never appears.
- **`codetypera2a doctor [--json]` (U2, U3).** A read-only health check: hub schema version, migration backup, dispatcher
  lock (read, never taken or cleared), stale sessions, hop-capped contexts, expired task leases (WARN, FAIL past 2x the
  lease), pending and dead nudges and dead-lettered tasks, tasks blocked on dependencies, and the `DISPATCH_LEASE_SECS`
  range (30..600; 0 = sweep off). It opens the database read-only, never creates it, and prints only counts, ages and
  ids, never task text. Exit 1 only when a check FAILs. JSON: `{version, checks:[{id,name,status,detail}], summary}`.
- **Doctor file and CLI checks (U4), `doctor --workspace <dir>`.** Appended after the hub checks, in this order: `tmux`,
  `opencode-cli`, `opencode-mcp`, `claude-cli`, `claude-mcp` (program found on `PATH`, `--version` run without a shell
  with a 3 s limit, output cleaned and cut to 60 characters, and whether the `a2a` MCP entry is registered; only that
  entry is looked at), `opencode-agents`, `claude-agents` (counts of current, stale, edited, missing and unreadable files
  and a damaged manifest; opencode has no manifest, so a model chosen with `models` counts as edited), `model-policy`
  (pre-2.2.1 shape with `mentor` read-only; the `check-models` result is not available to doctor, it prints instead of
  returning), `byte-budgets`, `default-agent`, `slash-commands`, and `vscode` (skipped with "pass --workspace" unless a
  workspace is given; then `vscode-agents` and `vscode-mcp`: agent files, manifest, the `a2a` entry in
  `~/.copilot/mcp-config.json` and `<dir>/.mcp.json` against what `init --vscode` writes, a user file wider than 0600,
  symlinked folders; `chat.mcp.workspaceRootConfig.enabled` cannot be checked). All of them are at most WARN, so the exit
  code is unchanged: 1 only on a FAIL of the hub checks. Doctor still writes and creates nothing, and never prints
  config contents, environment values or tokens.

### Changed

- **Doctor groundwork (U0, U1).** `cli.rs` and `targets/claude.rs` were already split into `cli/` and `targets/claude/`
  (every file under 500 lines), so U0 needed no change. New `src/stale.rs`: one read-only `classify` that says whether
  an installed file is missing, current, stale (still as `init` wrote it, release moved on) or edited, for `doctor`
  and `init --diff` to share. No command uses it yet, so behaviour is unchanged. The multi-target plan is saved at
  `.opencode/plans/multi-target/plan.md`.
- **Review fixes for the companion trim and the send options (TK2c).** `plan` gets engram back (its template saves
  each phase artifact there first; the plan row is now codegraph + engram + context7, about 7,700 estimated tokens per
  turn, still an estimate), and the body-versus-plan test now matches any spelling (`Engram`, `mem_`, `engram_`,
  `codegraph`, `context7`, case-insensitive) and lists every conflict at once; no other agent body conflicted. The message
  of a Claude run that hits the turn limit now names the limit THAT task ran with (`SendOpts.max_turns` or the
  environment's), not always the environment's. A real run through a fake `claude` shows the task limit on the command
  line and the task id in the `claude_turn` event. Documented: a session woken by typing into a tmux pane takes neither
  option (the interactive session has its own limits), the conversation is still chosen from the prompt text, and the
  companion plan matches agent names exactly (a differently-cased name is an unknown agent and keeps all three).
- **Fewer tool schemas per turn, and a per-task send option (TK2, both parts: TK2a + TK2b in one unit).** Every
  companion MCP server (codegraph, engram, context7) loads its tool schemas into every turn of an agent that has it, and
  every agent had all three. One plan (`targets/companions.rs`) now says which agent gets which: orchestrator, brain and
  mentor keep codegraph and engram (their templates use memory); implementers, designers and debuggers get codegraph
  and context7; reviewers and scanners codegraph only; `doc-lookup` and `playwright-tester` context7 only; `pr-reviewer`,
  `pr-commenter`, `test-runner`, `git-historian` and `summarizer` none. The Claude Code converter lists only the planned
  servers in an agent's `tools` (so the per-agent MCP file of a headless turn is smaller too), and the opencode
  templates carry `"<server>_*": false` lines for the others (like `playwright_*`); a test keeps the two in step and
  another that no agent loses a companion its own text names. An agent added by the user keeps all three. Rough size
  (an estimate: engram about 5,000 tokens, codegraph about 1,800, context7 about 900 per turn): 7,700 tokens per turn
  for every agent before; now 6,800 for orchestrator/brain/mentor, 2,700 for implementers, 1,800 for reviewers, 900 for
  doc-lookup and playwright-tester, none for five agents. `Backend::send_for_task` and `SendOpts { task_id, max_turns }`
  let one send carry task settings: the default changes nothing (a backend that ignores the options is the default
  implementation, the Claude backend uses the turn limit and the task id), and the dispatcher still sends with the
  defaults. The size table of `tests/agents_slim.rs` was re-baselined for `summarizer` (3,947 to 3,970) and `doc-lookup`
  (3,566 to 3,585) because their `tools` maps gained the off lines.
- **Dependencies and dead letters are visible and explained (U6).** `oc status` already prints `BLOCKED: n task(s)
waiting for dependencies, oldest ...`, `DEAD-LETTER` and `DELIVERY RETRIES`; `help` and `oc --help` now say so, and
  `help` names `send_message`'s `blockedBy`. The orchestrator template (only that one) gains a three-bullet block: how
  to create dependent tasks with `blockedBy`, that an `input-required` task with a `dead_letter:` message means delivery
  failed 3 times and the orchestrator replies on it to retry (or cancels it), and that a lease re-dispatch is automatic.
  It sits in the hand-written scheduling section, not in a generated rules block. The orchestrator size budget in
  `tests/agents_slim.rs` went from 26,600 to 27,200 bytes (the template is 572 bytes larger, 26,922 in all).
- **Follow-ups of the delivery-budget review (U5c).** A busy REQUESTER wake now backs off like the assignee's (5 s,
  10 s, ... 60 s, timed from the row's creation) and writes one `busy` event per 10 minutes instead of claiming and
  logging on every tick (no give-up, attempt counting unchanged); the busy-event dedupe is per task AND agent, so a
  requester's event no longer hides the assignee's. A busy-streak assignee row whose dead letter keeps failing to post
  is now ended by the age of its streak (35 minutes) instead of being reclaimed for ever; a failed history note writes
  a fixed phrase into the event, not the raw error; the retry-delay comment states its real cap. Documented (and
  tested): the lease retry is one per task lifetime, a requester reply renews the delivery budget but not that retry.
- **Review fixes for the delivery budget (U5b).** _A lease re-dispatch is no longer a unit:_ before, one lease expiry
  cost two units (the re-dispatch and the delivery after it), so a task with two deliveries used could be dead-lettered
  "after 3 attempts" with the third prompt never sent. A unit is now exactly one claimed delivery; the re-dispatch only
  needs one to be left, the "retry once" rule is unchanged, and a task never gets more than 3 prompts. _Busy sessions:_
  a busy assignee session is looked at again after 5 s, 10 s, ... up to 60 s (it was every tick), writes one `busy` event
  per 10 minutes, never changes the count, and after 30 minutes of it the nudge ends as a dead letter (`session busy`).
  _No raw error text:_ events, task messages and `last_error` of both assignee and requester wake-ups now carry fixed
  reason classes only (the raw text stays in the dispatcher log). _Dead letter:_ the text says "after 3 delivery
  attempts (some may not have been confirmed)" (a dispatcher that dies between claim and send leaves a unit spent);
  the `dead_letter` event is written before the message, once per nudge, so it exists even when a damaged history
  keeps the message from being posted. `DISPATCH_RETRY_BASE_MS` is clamped to one hour and the time arithmetic cannot
  panic. `MAX_ATTEMPTS`/`REQUESTER_MAX_ATTEMPTS` is now `NUDGE_MAX_ATTEMPTS` (it also caps any nudge whose claim keeps
  running out). The Claude dispatcher tests give the child a private `TMUX_TMPDIR` and no inherited `TMUX`. Documented:
  with the hub in its legacy open mode (no keys file) any local agent can send a reply with `from=<requester>` and
  renew a budget; with keys enforced only the authenticated requester can.
- **The default lease is now 60 s (lease unit 7).** `DISPATCH_LEASE_SECS` unset, `0`, negative or unreadable gives
  60 s (it was the interim 600 s); a positive value is honoured (`DISPATCH_LEASE_SECS=600` restores the old length). The
  one function `lease_ops::lease_secs_from` still sets every lease (claim, update, hand-over, grandfathering,
  heartbeat), and `0` still only switches the dispatcher's sweep off. Agents heartbeat about every 15 s (`HEARTBEAT_SECS`).
  The mid-turn cap `DISPATCH_LEASE_MAX_AGE_SECS` now defaults to 6 lease lengths but never below 1 hour: with 60 s that
  would be 6 minutes, too short for one long build or test run by a session that is genuinely working on the task. If
  tasks fail with `lease expired`, check that the agent heartbeats or raise the lease. New end-to-end tests
  (`tests/lease_e2e.rs`, real hub and dispatcher with a fake opencode and a 2 s lease): an unrenewed claim is sent once
  more then failed with the requester woken once; a heartbeating agent is never touched across three lease lengths; a
  hop-capped context fails at expiry without a second send; a question is never swept; a mid-turn session keeps the task
  until the cap and is then failed as stalled. Earlier entries below that name 600 s describe the interim default.
- **Review fixes for the dependency release and the tick (R4).** _Hub:_ the cycle/depth walk of `blockedBy` treats every
  task the caller may not see as a leaf, so the depth, size or cycles of a hidden graph cannot be learned even through a
  visible dependency; `is_blocked` only applies to open tasks, so a finished blocked task answers "terminal". _Release
  stage:_ the SQL for waiting, ready, orphaned and self-dependent tasks lives in one place (`hub/server_deps.rs`); a
  waiting task whose dependency rows are all gone is released explicitly (`dep_released`, detail `no dependencies
left`), a stored self-dependency fails the task as `invalid dependency` (`dep_invalid`), a task somebody already
  claimed is never released or failed, and a failed context lookup is an error instead of a blank. _Tick:_ if the
  rollback after a caught panic fails, the error is reported and the connection is replaced so later stages keep
  working. _Tests:_ the spawn helpers of `trace`, `eval`, `dispatcher_once`, `claude_dispatcher` and `oc_cancel` start
  the child from an empty environment (a `CLAUDE_BIN`, `DISPATCH_BACKEND*` or credential variable in the developer's
  shell no longer reaches it; shared helper `tests/common::isolate`, checked by `tests/spawn_env.rs`); the release race
  test now makes two threads attempt every row together.
- **Delivery retries rewritten around one shared dispatch budget (U5).** _Behaviour change:_ a wake-up of an assignee
  is now tried at most 3 times, 5 s and then 30 s apart (it was 5 attempts, 5 s x3 growing to 2 min; `DISPATCH_RETRY_BASE_MS`
  still scales the schedule, default 5000). The attempt is counted in `tasks.dispatch_attempts` in the same immediate
  transaction that claims the nudge (a lost race or a failed claim counts nothing; a busy session gives the attempt
  back), and a lease re-dispatch needs a unit to be left for the delivery that follows (U5b: it spends none itself; still at most once; with no unit left the task fails
  as `lease expired (delivery budget exhausted)`), so a task never gets more than 3 attempts in all. When the budget is
  spent the nudge ends `dead` with a fixed reason class (`delivery error`, `session not found`, `session refused`,
  `timeout`; never raw error text), the task moves to `input-required` with one marked `dead_letter:` message and an
  event, and the requester decides; only a requester's reply on the task (hub reply path) resets the budget to 0.
  Requester wake-ups and the pending flow keep their own rules (`REQUESTER_MAX_ATTEMPTS`) and never touch the count.
  `oc status` adds `DEAD-LETTER` and `DELIVERY RETRIES` counts. New file `dispatcher/delivery_budget.rs`.
- **Review fixes for `blockedBy` and the tick (R3).** _Hub:_ `update_task` refuses a task that waits for its
  dependencies (it could be moved to `working` or completed before they finish); `blockedBy` on a reply is an error;
  creation now checks that every listed id exists and is visible (one identical error) BEFORE walking the stored graph,
  so the depth or size of a graph the caller may not see is never reported; a database error while reading edges or a
  task fails the creation with a generic internal error (nothing written) instead of passing the check, and the
  blocked guards fail closed; top-level `blockedBy: null` falls through to `data.blockedBy`; `annotate` is one indexed
  query of at most 20 rows. The visibility rule is documented as who may CREATE dependents, not as a read boundary
  (the hub has no caller identity on reads); real read scoping waits for the identity hardening unit. _Dispatcher:_ a
  panic in a stage or in one nudge is caught, logged (once a minute) and the rest of the tick still runs, with any open
  transaction rolled back (the release has no `panic = "abort"`); the blocked-task log memory is keyed per database.
  `retry.rs` no longer overflows for `i64::MIN` and takes its text from `MAX_DISPATCH_ATTEMPTS`; `deps.rs` messages come
  from `MAX_DEPS` and `MAX_DEPTH`. _Tests:_ one failing and one panicking test per tick stage; `tests/trace.rs` and
  `oc eval` run with a `PATH` that holds only their opencode stub (checked), so no real opencode, claude or tmux is reachable.
- **Dependency release and failure propagation (U4).** A new `dependencies` stage at the start of every tick
  (`dispatcher/release.rs`): a waiting task whose dependencies are all `completed` is released once (compare-and-set
  inside an immediate transaction, event `dep_released`, so two dispatchers cannot both release it) and its assignee is
  woken in the same tick by the normal nudge stage; a waiting task with a `failed`, `canceled` or `rejected`
  dependency is failed with `dependency <id8> <state>` (event `dep_failed`, requester woken once, guarded on state
  `submitted` and unreleased), and a chain unwinds one level per tick. Up to 100 tasks per kind per tick, oldest first;
  a bad row is logged and skipped. Decisions use task states only, never message text; a reply on a waiting task does
  not release it. `oc status` prints `BLOCKED: n task(s) waiting for dependencies, oldest ...` and `--json` gains
  `pending.blocked`. A dead-lettered dependency is not propagated yet.
- **`blockedBy` on the hub, and isolated trace/eval tests (R2).** `send_message` accepts an optional `blockedBy`
  (a list of task ids, also read from `data.blockedBy`) when it creates a task: checked in the same transaction as the
  insert with the pure rules of `hub/deps.rs` (no duplicates, at most 20, chains at most 50 levels, no cycle, well-formed
  ids) plus the hub's own (every id exists and is yours or in the same context, one identical error for a missing and
  an invisible id, no `failed`/`canceled`/`rejected` dependency). The task stays `submitted`; with an unfinished
  dependency it is created unreleased (`released_at` NULL), otherwise `released_at = created_at` exactly as before.
  `get_task` and `list_tasks` add `blockedBy` and `dependencyState` (`waiting`|`ready`|`none`). A blocked task is not
  listed in an assignee's `inbox`, cannot be claimed, and gets no assignee nudge from the dispatcher (named once in the
  log); requester nudges and the lease sweep are unchanged. Releasing a task when its dependencies finish is not
  wired yet, so for now a blocked task waits. New file `hub/server_deps.rs`. _Tests:_ `tests/trace.rs` and the `oc eval`
  scenarios no longer use a fixed `/tmp/projx` (they create a project folder inside their own temporary folder) and set
  `HOME`, `CLAUDE_CONFIG_DIR` and `OPENCODE_CONFIG_DIR` to it, so they never read the real agent files; the eval waits
  allow 30 s instead of 10 s under load.
- **Review fixes for the reopen step and the Claude token work (Dde).** _Pending rows:_ every write to a pending
  requester row is now guarded by its status, so a row that was ended (given up, or cancelled with `oc cancel`) can
  neither be spent for a reopen nor be put back to `pending`, and a row that is no longer live writes no event or note.
  A missing or unusable project folder now backs off 15 s, 30 s, 60 s, ... (it was a fixed 15 s), its `no_session` and
  `reopen_failed` events are written once per hour per reason instead of at every retry, and after 5 such misses the row
  ends with `pending_gave_up` and the reason `project folder unavailable`. A reopen whose opener cannot be started is
  judged after 20 s instead of 90 s. The folder is resolved once per evaluation and handed to the opener as it is
  (`oc open-project` no longer resolves it again). The rule that the post-reopen wait outlasts the opener is a
  compile-time check in the product code (`reopen_flow.rs`, against `OPEN_TIMEOUT_MS`), not only in tests. A failed
  deferral of a broken row is logged (once a minute) instead of dropped. The reopen code moved to
  `dispatcher/reopen_flow.rs` (`pending_flow.rs` is 284 lines). _Claude backend:_ the session meta fails closed (a
  lock that cannot be taken is an error the wake reports, never an unlocked read or write), is written through a
  temporary file and a rename, and the `.lock` files of sessions that are gone or untouched for 7 days are removed; a
  task whose conversation transcripts were lost is never sent back to the agent's shared session (after 8 replacements
  it gets a random fresh conversation); an MCP config file of the same agent is removed only when it is older than 10
  minutes (a concurrent wake may still read it); the Claude project folders are listed once per lookup round instead
  of once per id.
- **Tick isolation and the pure retry and dependency rules (R1).** A dispatcher tick now runs its stages
  (continue, assignee nudges, pending requesters, requester nudges, failed turns, lease sweep) independently: a nudge
  that fails, or a whole stage that fails, is logged (one line, the same message at most once a minute) and everything
  after it still runs, so one poisoned row can no longer keep the lease sweep from running. Every nudge is also its own
  unit: two failing rows do not block a deliverable one. The tick code lives in `dispatcher/tick_stages.rs`. New pure
  modules, not wired yet: `dispatcher/retry.rs` (a budget of 3 dispatch attempts per task shared by deliveries and lease
  re-dispatches, backoff 5 s then 30 s, then a dead letter; waiting for a requester never spends it) and `hub/deps.rs`
  (dependency checks: no self-dependency, no duplicates, at most 20 dependencies, no cycle, chains of at most 50 levels).
- **Review fixes for the Claude token work and the idle tab (TK1b).** _Claude backend:_ a finished turn now writes the
  session's meta file before its pid file goes (a wake that comes in between sees the run as busy instead of reading an
  old list), and the meta is read and updated under a per-session lock (`<session>.lock`). A remembered per-task
  conversation is resumed only while its transcript is still on disk; if Claude Code removed it the task gets the next
  conversation id (a fresh `--session-id`, up to 3 times, then the agent's own session). One strict parser finds the
  task in a wake prompt, for the conversation and for the usage capture (a "Task ..." later in the text no longer
  counts), and the orchestrator never gets a per-task conversation. The agent name is checked (not empty, no leading
  `-`, no control character, at most 64 characters) before it becomes `--agent <name>`. MCP config files are named with
  a hash of the full agent name (`a.b` and `a_b` no longer delete each other's file) and `.tmp` leftovers older than an
  hour are removed. With `DISPATCH_CLAUDE_MAX_TURNS=0` the turn-limit message names no number. The agent-file allow list
  methods moved to `dispatcher/claude_allowed.rs` and the meta handling to `claude_meta.rs`
  (`claude_backend.rs` is 425 lines). _Idle tab and status:_ a `time.updated` in the future is not recent; when the
  session list of a folder comes back full (25) and no tab matched, one stderr line says a tab beyond it may be missed;
  `oc status` prints only the dispatcher's own pending reasons (anything else is `other`, control characters never
  reach the terminal) and ignores an unparseable `pending_since` when it computes the oldest age.
- **Review fixes for the reopen step (unit Dd).** The folder cap now counts one folder whatever its spelling: the
  `reopen` event stores the canonical path (the same one the opener gets), so `/a/proj`, `/a/proj/` and a symlink to it
  share the three-per-hour allowance; a folder that cannot be canonicalized is counted by its normalised path and is
  never opened. A row is judged only after the opener can no longer succeed (the 60 s `oc open-project` waits for the
  session, plus the time to start the tab, plus a margin: 90 s; the opener itself is stopped at 75 s), so a session
  that registers at 31-60 s is delivered instead of the row giving up. The row's one reopen and its `reopen` event are
  written in a single transaction before the spawn (if the event cannot be written nothing is spent or spawned). A
  newer result after a give-up gets a fresh nudge of its own (the nudge key includes the message id; a dead row is
  never revived). The pending scan looks at the least recently reviewed rows first and pauses a row whose review failed,
  so rows that keep failing or staying due cannot keep the ones behind them out of its 50-row limit. A failing nudge
  still ends the tick that meets it (the tick uses `?`), which delays the later steps of that tick (lease sweep); that
  is unchanged and noted as a known limit.
- **Fewer tokens in headless Claude turns (TK1).** Each turn now passes `--strict-mcp-config --mcp-config <file>` with the
  `a2a` hub and only the MCP servers the agent's tools line names (definitions from this product's own list, file `0600`
  under `claude-mcp/` next to the run folder, rebuilt when the tools change; `DISPATCH_CLAUDE_STRICT_MCP=0` turns it off,
  and a build failure falls back to the old behaviour with one log line). `--max-turns` (default 100,
  `DISPATCH_CLAUDE_MAX_TURNS`, 0 = none) ends a runaway run, and a run that hits it fails the task naming the limit. An
  assignee wake now runs in a Claude conversation of its own per (agent, task): first wake `--session-id`, a reply
  `--resume`, a new task a fresh one (the registered session still keys the run files, `oc cancel` and the lease
  sweep); `DISPATCH_CLAUDE_SESSION_PER_TASK=0` restores one resumed session per agent. The result event of every turn
  is kept as a `claude_turn` event of its task (tokens in/out, cache read/creation, cost, turns); it is not a `usage`
  event, because the transcript ingester already counts the turn in `oc stats`. **Behaviour change:** the integration test
  that expected the second task to `--resume` the first task's session now expects a fresh conversation. New code is in
  `dispatcher/claude_mcp.rs`, `claude_flags.rs`, `claude_task_session.rs` and `claude_usage_capture.rs`.
- **Idle orchestrator tab and pending results in `oc status` (unit E).** When a task is sent and no session of that agent
  is running a turn, the one idle tab of that agent in the folder that was used within the last 10 minutes
  (`IDLE_TAB_MAX_AGE_SECS`) is recorded as the session the task was sent from; two idle tabs, or two running ones, record
  none and log why; a session with an unknown agent is never recorded. `oc status` gets a PENDING block (results waiting
  by reason, the oldest age, a `run: oc continue <ctx>` hint for hop-capped ones, and the last 24 h of
  `pending_gave_up`, `pending_expired`, `pending_superseded`, `reopen`, `reopen_failed` and `message_dropped`; hidden when
  there is nothing to show), `oc status --json` an additive `pending` object, and the opencode status line "N results
  waiting" when N > 0. No task text is printed. New code is in `launcher/pending_status.rs`.
- **Reopen an orchestrator session for pending results (unit D).** A pending result for the orchestrator on opencode
  with no session now opens one: `oc open-project <folder> --prompt "A2A result is waiting: call a2a_inbox"`, started by
  the dispatcher as an argument array (no shell), with the canonical folder from the task, no task text, an allow-listed
  environment without credentials and a 90 s limit. Once per row (compare-and-set on `reopen_attempts`), at most 3 per
  folder per hour (counted from `reopen` events, which are written before the spawn so a crash cannot loop), never when
  the context is at its hop cap, when two sessions make the target ambiguous, for Claude results (reason `reopen not
available for claude`) or for a requester other than the orchestrator, and not if a session appears right before the
  spawn. A failed start is a `reopen_failed` event and is not retried. 30 s later the row is delivered, or ends as dead
  with `reopen did not produce a session`, the event `pending_gave_up` and a note in the task history. `DISPATCH_REOPEN=0`
  turns it off (reason `reopen disabled`). New code is in `dispatcher/reopen.rs` and `pending_flow.rs`.
- **Review fixes for pending results (unit Cc).** The requester session count is one function that only counts live
  sessions of the backend the result goes through (before, a Claude and an opencode session of the requester made two
  and held an opencode result for ever, and a lone Claude session counted as one for an opencode result that could
  never be delivered). Pending rows are now scanned directly, oldest first, 50 per tick, whatever the age of their
  task: a row whose task got a newer result ends as dead with the event `pending_superseded`; a row nobody took for
  `DISPATCH_PENDING_MAX_AGE_SECS` (default 7 days) ends with `pending_expired` and the reason
  "no orchestrator session for N days; result stays in the hub"; a row held by the hop cap is re-checked with a backoff
  and carries the reason `hop cap`. The note of an exhausted nudge goes to the task history only, so it is no new wake-up.
- **Internal refactor, no behaviour change.** `src/cli.rs` is now the `src/cli/` module (`help`, `init`, `mcp`, tests) and
  `src/targets/claude.rs` the `src/targets/claude/` module (`manifest`, `mcp`, `plugin`, tests), so every file is under
  500 lines. The code was moved unchanged and every path is re-exported; `codetypera2a help` is byte-identical. The
  stale-file detection (`Manifest`, `sync_file`) is in its own `claude/manifest.rs`.
- **Pending requester results (unit C).** A wake-up for a requester with no valid open session is no longer ended as
  `dead`: the nudge stays `pending` (`pending_since` set once, `reason`, `next_attempt_at` from the backoff 15 s, 30 s,
  60 s ... capped at 300 s), the task history gets one dispatcher note (marked, and not a new status message, so it
  wakes nobody), and each due tick asks the pure rules in `pending.rs`. One session in the task's project delivers, with
  the existing claim so two dispatchers cannot both send it; two sessions hold it (`two requester sessions`, the result is
  no longer sent to the newest of two when the task names no session); a row that would need a reopen keeps waiting
  (`reopen not available yet`; opening a session comes in a later unit). A result held by the hop cap is held as before
  and delivered after `oc continue`. Pending rows live in the database, so they survive a dispatcher restart. Nothing
  changes for a requester that has a valid session, and no wording of any message decides any of this. New code is in
  `dispatcher/pending_flow.rs`.
- **Review fixes for the lease sweep (5d).** Every pass through the hop cap now needs the dispatcher as sender and its
  own top-level marker on the message (`sent_by_dispatcher`): the sweep's lease failure and the dispatcher's own hop-cap
  notice. The old wording check (`hop_cap:` text) is gone, so an assignee cannot force wake-ups past the cap by writing
  that text or any `data`. A dispatcher message that can never be posted (for example a task whose history is damaged)
  no longer retries for ever: after the usual number of delivery attempts (5) the nudge ends as dead, a
  `message_dropped` event is recorded and, if the task is still open, a dispatcher note says so in its history. The
  6x stall cap now counts from the first hand-over of a task, so a requester who keeps replying cannot keep a stalled
  session alive for ever. **Upgrade note:** a task that is already `working` when the hub is upgraded gets a lease of
  the normal length but has no recorded hand-over, so a busy session is not renewed for it; if it runs longer than one
  lease it is sent to its agent once more (a duplicate prompt is possible) and then fails normally.
- **Hub schema v8 (additive; nothing reads it yet).** One migration for the pending-requester, retry and dependency
  work: `nudges.pending_since`, `nudges.reopen_attempts` (default 0) and `nudges.reason`; `tasks.dispatch_attempts`
  (default 0) and `tasks.released_at`; a `task_deps(task_id, depends_on, created_at)` table (both ids reference `tasks`
  with `ON DELETE CASCADE`, the pair is the primary key); indexes `idx_deps_dep`, `idx_tasks_release` and
  `idx_nudges_pending`. Existing rows: `dispatch_attempts` is 2 where `lease_retried` is 1 (else 0; `lease_retried`
  stays) and `released_at` is `created_at`, so nothing is released again. The pending plan's `attempts` and
  `next_try_at` already exist as `nudges.attempts` and `next_attempt_at`, so they are not added again. The v7 file is
  kept as `<db>.bak-v7` before the write lock, as for earlier steps. A database written by a newer a2a (a higher
  `user_version`) is now refused with a clear error instead of being opened; it is never touched. New code is in
  `hub/migrations_v8.rs`.
- **Stage triage.** `brain`, `mentor` and `orchestrator` now pick the stages a request needs from lines/files touched,
  risk, requirement clarity and reversibility. Small, low-risk changes go straight to an implementer with a targeted
  test; medium ones get a short combined plan, an implementer and an independent review; large or high-risk ones keep
  plan, architect, tasks, implementers, and independent review plus tests. `brain` and `mentor` state the stages with a
  one-line reason, and `orchestrator` follows `brain`'s triage instead of defaulting to the full chain.
- **Results only wake the requester's own session.** A task result or question is delivered only to a session that
  really runs the requester agent (for example `orchestrator`), never to another agent's tab. `detect` no longer
  accepts a lone running session of a different agent, the requester session must run the requester agent, the
  "newest session in the folder" fallback is gone, and the assignee's own session is never the requester. With no valid
  requester the result stays in the hub.
- **One-token chat replies.** Every agent except `orchestrator` now carries the same report-back block
  (`docs/report-back.md`, byte-equal in all 21 templates): its chat reply is exactly one lowercase token (`send`,
  `updated`, `done` or `failed`) and everything else goes through A2A (`a2a_update_task`, artifacts). Only the
  orchestrator talks to the user. Each template's own report section was replaced by the shared block.
- **Sessions are never switched to another agent (opencode backend only).** The dispatcher no longer changes the
  agent of a live opencode session when it delivers a wake or a task; a session known to run another agent is refused
  (`session refused: it is running <agent>`), that session row is retired, and the target agent's own session is used
  or created on the next try. One policy covers tasks and results: a session whose agent opencode does not report is
  accepted only when the dispatcher created or registered it for the target agent (a freshly created session gets its
  first prompt), and any other unknown-agent session is refused. The Claude backend is unchanged: a headless turn still
  passes `--agent <agent>` together with `--resume`/`--session-id` (whether that re-assigns a resumed session's agent is
  unverified), and a prompt typed into an interactive tmux pane is not agent-checked. `oc open-project --prompt` keeps
  its explicit switch. The task prompt now also carries the one-token chat rule.
- **Delivery hardening.** Retiring a refused session only touches the target agent's row; a task whose backend is not
  available fails closed instead of being sent through another runtime; at most two sessions are opened per task, then
  the assignee gets a `no_session` message instead of one new tab per retry.
- **Dependencies.** Updated: `ratatui` 0.29.0 -> 0.30.2, `instability` 0.3.10 -> 0.3.14, `rusqlite` 0.40.2 -> 0.43.0
  (bundled SQLite; `libsqlite3-sys` 0.38.2 -> 0.40.0) and `uuid` 1.28.0 -> 1.29.3, with no source changes. The
  declared minimum Rust (`rust-version`) is now 1.89, which `rusqlite` and `uuid` require. Not changed:
  `generic-array` 0.14.7 and `unicode-width` 0.2.0 (pinned with `=` by `crypto-common` and `ratatui`; they move only
  with `ed25519-dalek` 3 or a newer `ratatui`) and `ed25519-dalek` 2.2.0 (3.0.0 needs a security review first).
- **Internal refactor.** `dispatcher/dispatcher.rs` (1760 lines) is split into `sessions`, `hops`, `nudges`, `stall`,
  `lifecycle` and test modules, and the Claude backend tests moved to their own file; every file in `src/dispatcher/`
  is under 500 lines. A pure move: no behaviour or public path changes.
- **Hub schema v7 (lease columns, not used yet).** `tasks` gains `lease_expires_at` (ISO-8601 UTC text, NULL = no
  lease) and `lease_retried` (integer, default 0) plus index `idx_tasks_lease`. Opening an older database first keeps a
  consistent snapshot of it (`VACUUM INTO`, so committed WAL pages are included) as `<db>.bak-v<version>`, taken before
  the write transaction and published atomically; an existing backup is never replaced, and if the snapshot cannot be
  written the migration does not start. It then migrates once inside the write transaction; tasks already `working`
  (also those of a v1 file) get a lease of the configured length (600 s by default, like a claim) so they are not failed at once. The step adds each column only if
  missing and is safe to repeat; a newer database is left untouched. The migration code moved from `hub/db.rs` to `hub/migrations.rs`, and
  `db.rs` tests to `hub/db_tests.rs`. Nothing reads or sets a lease yet.
- **Pending-requester rules (groundwork).** New pure module `dispatcher/pending.rs` defines what to do with a
  requester result that finds no session: back off 15 s, 30 s, 60 s ... up to 5 min; deliver to exactly one
  requester session; hold on two sessions (`two requester sessions`) or a hop-capped context (`hop cap`, release with
  `oc continue`); reopen once per row and at most 3 times per folder per hour (`reopen cap`); give up with
  `reopen did not produce a session`; never touch a row that is not pending. Not wired in yet.
- **Task lease: `claim_task` starts it, new `heartbeat_task` renews it (additive wire change).** A claim now sets a
  lease (60 s final length; see the lease-sweep safety entry for the interim default) (`tasks.lease_expires_at`) and every task JSON gains an optional `leaseExpiresAt` (null when there is
  none). The new hub tool `heartbeat_task {id, agent}` lets only the claiming owner renew it; it is rejected for
  unclaimed, unknown, finished and `input-required`/`auth-required` tasks, and changes nothing else (not the state,
  owner, artifacts, `version` or `updated_at`, so it cannot make an `update_task` with `expectedVersion` conflict).
  An owner `update_task` also keeps the lease honest, in the same statement as the state change: it renews it
  while the task is `submitted`/`working` (so a task that resumes after a question gets a fresh one), and clears it
  when the task moves to `input-required`, `auth-required` or a final state; `lease_retried` is never touched.
  Existing clients keep working. Nothing enforces the lease yet: the dispatcher sweep and the agents' heartbeat calls
  arrive in the next units. `tools/list` now has 10 tools. New code is in `hub/server_lease.rs`.
- **Backup hardening and lease test/doc cleanup.** The pre-migration backup code moved to `hub/backup.rs`. Temporary
  snapshot names carry a process-wide counter, a non-UTF-8 database path is refused, the snapshot is flushed through a
  write handle, and on a filesystem without hard links the snapshot is renamed into place (never over an existing
  backup; if that fails the migration does not start). Temporary snapshots older than an hour that a crashed run left
  next to the database are removed at migration start. An existing `<db>.bak-vN` is still never replaced, and a note is
  printed to stderr saying it was kept as is. `heartbeat_task` is documented as advisory until the sweep acts, the
  tool description and `a2a/PROTOCOL.md` say it changes neither `version` nor `updated_at`, and clients must not assume
  a fixed number of tools.
- **The lease sweep replaces the stall check: a task no longer waits forever on a silent agent.** Every poll the
  dispatcher looks at `submitted`/`working` tasks that hold a lease. A lease that ran out (no
  `heartbeat_task`/`update_task` for the lease length, 60 s final) first checks the hop cap: a capped context fails the task at once
  (`lease expired (hop cap)`, event `lease_hop_capped`, nothing is sent again); otherwise the task is sent to its
  assignee once more (`submitted`, claimable again, `lease_retried = 1`, event `lease_retry`, the requester hears
  nothing yet); the second expiry fails it (`lease expired: <agent> did not renew within 60s after one retry.`, event
  `lease_failed`) and the requester is woken as for any failure. `input-required`, `auth-required` and finished tasks
  are never swept, and a task without a lease is left alone. Each task is swept in its own `BEGIN IMMEDIATE`
  transaction that re-reads it and changes it with a compare-and-swap on `version`, so two dispatchers or a late
  heartbeat/update give one outcome; the retry count lives in the database and survives a restart. Handing a task to
  its assignee starts its lease when it has none, so an agent that never answers still expires. The nudge-age stall
  check and `DISPATCH_STALL_SECS` are gone; a failed turn still fails the task at once (`agent_error`). `oc status`
  last-24h counts gain `lease_retry`, `lease_failed` and `lease_hop_capped`. Agents must call `heartbeat_task` about
  every 15 s (or `update_task`) while they work; the agent templates and helpers that do this are the next unit, so do
  not release before it.
- **Claude agents keep their tools; a refused tool is named.** Every headless Claude turn (the first and each
  `--resume`) passes `--allowedTools` with the installed agent file's `tools:` line, the hub (`mcp__a2a__*`) and the
  `Agent(...)` subagent list of the current release (no `--permission-mode`, no `--dangerously-skip-permissions`,
  nothing written to `settings.json`). Before a turn the installed agent file is compared with the current release's:
  a file `init` wrote and you never edited is refreshed, an edited or project file is kept with one logged warning
  naming the missing entries, and the turn still gets them. A turn that was refused tools now fails with
  `tool(s) refused: <names>` taken from the stream (`permission_denials` and refused tool results; the exact event
  fields are unverified against a live Claude Code, so the reader accepts several spellings), instead of the agent
  saying "no permission". `CLAUDE.md` gains one line: role tools and the a2a MCP are always available, a refused call
  is reported by tool name and error text. Claude Code's handling of `--resume` permissions and of the agent file's
  `tools:` versus `--allowedTools` is unverified; the opencode backend is untouched.
- **Lease sweep safety (default 600 s, kill switch, review fixes).** The lease length is `DISPATCH_LEASE_SECS`
  (default 600 s) for the claim, update, hand-over and grandfathered leases and for `heartbeat_task`, in every hub
  process and in the dispatcher. `0` does not mean "no lease": it only switches the dispatcher's sweep off, so the hub
  and the dispatcher can never disagree about whether a task has a lease. An assignee whose session is running a turn
  keeps the lease alive, but only the session this task was delivered to, and only while that session's latest
  delivery is this task (a session busy with a later task does not keep this one alive), and only for
  `DISPATCH_LEASE_MAX_AGE_SECS` (default 6 lease lengths) after the hand-over: past that the task fails as
  `lease expired (session stalled)` and the requester is woken once. The assignee prompt says
  `Keep the lease alive: call heartbeat_task every 15 s while working.` A lease that is not a timestamp is never swept
  (logged once per task, the log set is bounded). The requester is woken about a lease failure even at the hop cap, and
  that exemption needs the sweep's own marker on a message from the dispatcher, which an assignee's `update_task` cannot
  produce; no unrelated task of the context is flipped to `input-required`. A dispatcher message (no-agent, no-session,
  directory missing, delivery failed, agent error, hop notice) is written only against the version and open state it
  was read in: if the task only changed version it is posted on a second read, if the task is over an explicit
  `message_dropped` event is recorded, and if it cannot be posted the nudge stays retriable (and the hop-cap notice is
  not marked as given) instead of being lost. `DISPATCH_STALL_SECS` is gone from `codetypera2a help`; the `stall_*`
  counts of `oc status` keep counting old events for 24 hours.
- **Agents heartbeat.** The shared report-back block (`docs/report-back.md`, byte-equal in the 21 templates that
  report back) gains one rule: after claiming, call `a2a_heartbeat_task {id, agent}` about every 15 s while working, and
  stop when asking a question or finishing. A test ties the rule to `HEARTBEAT_SECS`. There is no separate CLI helper
  that agents use for a2a calls (they call the hub's MCP tools), so the heartbeat is the agent's own call, backed by the
  dispatcher's mid-turn renewal. The default lease stays at 600 s (`DISPATCH_LEASE_SECS`); it moves to 60 s once this has
  been run end to end. The block grew by 160 bytes; the template size budgets were not re-baselined, the block's own
  cap in `tests/agents_report.rs` went from 900 to 1100 bytes.
- **Known limit: a gave-up requester wake is only logged.** When waking the requester fails `MAX_ATTEMPTS` times the
  nudge is marked dead and logged (`nudge_dead`); the result stays in the hub and is not retried until the
  pending-requester work lands.
- **Template budgets.** `tests/agents_slim.rs` now pins the current template sizes and the triage block.
- **Task lease rules (groundwork).** New pure module `hub/lease.rs` defines the lease contract the dispatcher will
  enforce: a lease is 60 s and a heartbeat 15 s; when a `submitted` or `working` lease expires, a hop-capped context
  fails (`lease expired (hop cap)`), otherwise the task is re-dispatched once, then fails (`lease expired`).
  `input-required`, `auth-required` and terminal tasks are exempt. Nothing is wired in yet: no heartbeat tool and
  no sweep until the next units (the schema columns are in the v7 entry above). The package version is now 3.0.0 (docs say 3.0.x).

## [2.2.2] - 2026-11-14

### Changed

- **Updating agents.** updating agents to save tokens

## [2.2.1] - 2026-11-14

### Changed

- **Housekeeping.** `owasp-guardian` prompt trimmed again to stay under its byte budget (budgets now track the real
  sizes), the deep list is flushed to disk before and after its rename, and the cleanup tests kill the fake
  dispatchers they start even when a test fails.
- **Upgrade note.** `init` does not overwrite an installed `model-policy.json` without `--force`. A policy installed
  before 2.2.1 still lists `mentor` as read-only, so `check-models` flags `mentor` (now on the balanced tier) until
  `init --force` refreshes it.
- **No model line when nothing is priced.** If no installed model has a known price and none of a tier's preferred models
  is installed, the agent file loses its `model:` line on purpose, so opencode uses its own default.
- **Smaller reviewer and guardian prompts.** `pr-reviewer` and `owasp-guardian` lose repeated never-lists, examples and
  duplicated sections (about 1 kB and 5 kB); their behavior, tools and rules blocks are unchanged. Byte budgets are
  enforced by a test (`code-reviewer` 28 kB, `pr-reviewer` 31 kB, `owasp-guardian` 43 kB).
- **Model tiers for templates.** The `model:` of the `architect`, `mentor`, `code-reviewer` and `pr-reviewer` templates is now
  `github-copilot/claude-sonnet-5.5` (balanced tier); no agent defaults to the deep tier.
- **Reviewers carry fewer rules.** `code-reviewer` and `pr-reviewer` no longer include the writer-only rules
  (file-size and interface rules, the registry and workflow chunks, the per-language style packs); their rules block
  shrinks from about 33.6 kB to about 20 kB. They keep the security, testing and review rules for every language.
- **Token discipline for the orchestrator.** A short `## Token discipline` section (and one line in `brain`) tells the
  orchestrator to dispatch by reference with at most 12 lines of task text, never read a whole plan just to dispatch,
  judge on the artifact summary, batch reviewers and test runs across independent units, and send one status table
  per reply. A test pins the section and the orchestrator's 18 kB budget.
- **One compact report-back contract.** Every agent template that reports back now carries the same short block (the
  canonical text is `docs/report-back.md`, pinned byte for byte by a test): STATUS, SUMMARY (at most 8 lines), FILES
  (path:line), EVIDENCE (command: result), BLOCKERS. The orchestrator, brain and build use the same field names, and
  the dispatcher's task prompt and requester wake state it too, relaying any blocking choice complete.
- **Coordination and read-only agents no longer carry writer rules.** The synced "Engineering Standards" block (about
  1.5 kB) is removed from all 22 agent templates; each keeps its own `## Role boundary`, and writers and reviewers still
  get their full rules from their profile block. The orchestrator's native-helpers section shrinks to three lines
  (A2A first). A test pins both.

### Added

- **The `rdd-review` skill.** The receipt-driven review lifecycle now lives in a skill (about 3 kB) that loads only when a
  review is due, instead of in the always-loaded `CLAUDE.md`. `init --claude` installs it to `<claude dir>/skills/` and
  `init --opencode` to `<opencode config>/skills/` (opencode v2 reads `skills/<name>/SKILL.md`), with the same rules as
  `CLAUDE.md`: an existing or edited copy is kept, `--force` replaces it after a timestamped backup, a symlink is
  never replaced, and `uninstall` removes only unchanged copies and the folder when it is empty.
- **A lean `CLAUDE.md` for Claude Code.** `init --claude` installs a thin, role-neutral `CLAUDE.md` (about 3 kB) into the
  Claude config dir. It is written only when the file is missing or still exactly what `init` wrote; your own, edited or
  gentle-ai-managed file is kept, `--force` replaces it after a timestamped backup (`CLAUDE.md.bak-<UTC>`), and a
  symlink is never replaced. `uninstall` removes it only when unchanged; backups are never touched.
- **A note for a stale model override.** `init` and `models --recommended` print which `opencode.jsonc` overrides name a
  model your opencode does not have.
- **Deep models are opt-in.** `codetypera2a models deep list | add <agent>... | remove <agent>...` (and the
  `A2A_DEEP_AGENTS` environment variable, comma separated) put shipped agents on the strongest model: `opus` for the
  Claude subagent files at the next `init`, the most expensive installed model for opencode at the next
  `models --recommended`. No agent is deep by default.

### Fixed

- **Starting or replacing a dispatcher no longer kills dispatchers by name.** Only this home's registered and pidfile
  dispatchers are stopped; `reinstall`'s check also covers the legacy home, and pid claims are bounded to a valid pid.
  An older dispatcher of this home from a pre-registry build is no longer swept: stop it by hand (find the pid with
  `ps`, then `kill <pid>`). `oc stop` handles only registered dispatchers and the pid-file owner. An interrupt of a
  Claude turn only signals a run whose pid file names a live process that leads its own group.
- **`uninstall` and `reinstall` only touch the dispatchers of the home being cleaned.** They stop and count only
  dispatchers a pid file of that home claims (checked again right before each signal); other dispatchers are reported,
  never stopped, and no longer make `reinstall` fail. The cleanup tests run with a clean environment.

## [2.2.0] - 2026-11-08

### Added

- **`build` agent.** A pure executor: implements one approved task from `tasks.md` exactly as written, asks (`input-required`) instead of deciding, never commits. The orchestrator now routes approved tasks to it.

### Fixed

- **Closing opencode no longer kills Claude work.** The automatic `oc shutdown` of the last opencode now keeps the
  dispatcher and the `a2a-status` window while a Claude turn is running or a task is open for a Claude-backend
  agent (`--force` and `A2A_KEEP_RUNNING=1` are unchanged), and closes the status window by its exact name.
  The tab file also honors `A2A_TABS` on the dispatcher side, like the plugin.
- **Agent tabs in opencode read the runtime home again.** The TUI plugin looked for `tabs.jsonl` and
  `codetypera2a.path` in `<config>/a2a`, but the dispatcher writes them to `~/.codetypera2a` (since the runtime
  home move), so no agent tab ever opened. The plugin now resolves them like the Rust side (`A2A_TABS`,
  `A2A_DB`, `CODETYPERA2A_HOME`, `~/.codetypera2a`), with the legacy folder only as a fallback; the logic lives
  in `plugins/a2a/runtime-home.ts` with `bun test tests/runtime-home.test.ts`. Claude keeps its tmux windows.

## [2.1.14] - 2026-10-25

Claude Code becomes a full runtime for the hub: its agents are woken by the dispatcher, its usage and messages are
visible, and `init` sets everything up in one command.

### Added

- **Ollama models in opencode.** `init` (opencode) probes the local Ollama, `$OLLAMA_HOST` and every
  `--ollama-url <url>` host (remembered in `<config>/a2a/ollama.json`) with read-only `GET /api/tags` and
  `POST /api/show`, and writes one provider per host (`ollama`, `ollama-<host>`) into `opencode.jsonc`: only
  tool-capable models, embedding models are listed but not added. Idempotent, user edits kept, backup
  `opencode.jsonc.bak-a2a-ollama`, an unreachable host is one line, `--no-ollama` skips it.
- **Claude Code starts on the orchestrator.** `init` (plain or `--claude`) sets `"agent": "orchestrator"` in
  `<claude dir>/settings.json` when there is no `agent` key and the orchestrator agent is installed; another agent you
  chose is kept with a note, a rerun changes nothing, `init --no-default-agent` skips it.
- **A2A pane for Claude Code.** `oc messages --json [--since <iso>] [--limit N]` prints the latest task messages
  (task, from, to, state, text, ts), newest first and read-only. The mod `a2a-pane` (`plugins/claude-a2a/`) polls it
  with `oc status --json` and draws a pane beside the chat (dispatcher dot, tasks coloured by state with
  `from -> to`, the last messages of each, a highlighted block for `input-required` questions with option buttons and
  an input that run `oc answer`), a one-line band above the prompt when the pane is not placed, and `/a2a` to toggle
  it. `init --claude` writes it to a local marketplace folder (`<claude dir>/a2a-marketplace/`) and enables it itself
  by running `claude plugin marketplace add` and `claude plugin install a2a-pane@codetypera2a --scope user --config
exe=<binary>` (skipped when done, `claude plugin update` when the version changed, a failure is one line with the
  manual commands).
- **`init` is one command that finishes the job.** Plain `codetypera2a init` (screen, `--yes`, no terminal) gives
  the same complete Claude Code setup as `init --claude`; `--claude` / `--opencode` only limit it. Reruns refresh
  files the user did not edit through `<claude dir>/.a2a-manifest.json` (edited files are kept and named, `--force`
  replaces them, files from an install made before the manifest are replaced once with the old copy kept as
  `<file>.bak-a2a`, an up-to-date install writes 0 files) and repair our status line and hooks when the binary moved.
- **Claude Code in tmux.** A `SessionStart` hook (`oc statusline --hook ensure`) starts the dispatcher and the
  `a2a-status` window inside tmux (silent, detached, nothing outside tmux). Turns run by the Claude backend stream
  `stream-json` into `<db>.claude-runs/<session>.log` and get a tmux window per agent that follows them (`oc follow`;
  `DISPATCH_AUTO_OPEN=0` disables it; closing it never cancels the turn).
- **Claude Code agents are woken by the dispatcher.** A `Backend` trait (`src/dispatcher/backend.rs`) separates the
  dispatcher's rules from the runtime; `OpencodeBackend` is the unchanged default and `ClaudeBackend`
  (`claude_backend.rs`) runs a headless `claude -p --agent <name>` turn per wake (`--session-id <uuid>` first,
  `--resume` after, in the project folder, `--allowedTools` from the agent's `tools:` plus `mcp__a2a__*`, prompts
  with `mcp__a2a__*` names). Choose with `DISPATCH_BACKEND` and `DISPATCH_BACKEND_<AGENT>`; `CLAUDE_BIN` overrides the
  binary. A failed turn fails the task with `agent_error:`; `oc cancel` stops a running turn; `oc status` counts
  Claude turns. The dispatcher records no usage for these turns (the transcript ingester already does). Database
  schema v5 adds `sessions.backend` (NULL = opencode; backup `<db>.bak-v4`); the hub's `register_agent` no longer
  retires a Claude session.
- **Results for interactive Claude Code sessions.** `init --claude` adds a `UserPromptSubmit` hook
  (`oc statusline --hook inbox`) that puts the requester's finished results into the next prompt (marking them seen)
  and the footer shows `N results waiting`. Existing hooks are never overwritten.
- **`oc stats --model` per tool, with Claude Code usage.** The table is now split into one titled table per source
  (`opencode`, `claude code`), each with its own total and footnote; empty sources are skipped. Database schema v4
  adds `events.source` (NULL, the dispatcher's rows, reads as opencode), `events.ref` (unique per source), their
  indexes and an `ingest_offsets` table (backup `<db>.bak-v3`; a v2 file upgrades in one open). A new ingester
  (`src/launcher/claude_usage.rs`) reads the Claude Code transcripts under `$CLAUDE_CONFIG_DIR` or `~/.claude`
  (subagent transcripts too), one usage event per message id (the largest output wins when a message is streamed
  over several lines), from the byte offset where the last run stopped, tolerating bad JSON, a half-written last
  line and vanished files. The `claude code` table lists `in` (non-cached input), `out` and `cache r/w`
  separately, as Claude Code's `/usage` does (schema v6 adds `events.tokens_cache_read`/`tokens_cache_write`; backup
  `<db>.bak-v5`; the derived `claude-code` rows of v4/v5 are dropped and rebuilt from the transcripts on the next
  ingest). Cost is an estimate that prices cache reads at 0.1x and 5-minute / 1-hour cache writes at 1.25x / 2x of the
  input price (transcript `cache_creation` split), and stays blank for unlisted models; the `tasks` column of this
  table is `sessions`. Transcripts do not hold every call Claude Code bills (for example side queries), so figures can
  be lower than `/usage`. `oc stats --model` runs it first (a failure is a warning on stderr) and
  `oc stats --ingest` runs only it and prints the new rows.
- **Claude Code footer status line.** `init --claude` also adds a `statusLine` and `SubagentStart` / `SubagentStop`
  hooks to `settings.json` (only when absent, backup `settings.json.bak-a2a`, reruns change nothing). `oc statusline`
  prints one line: dispatcher up/down, open hub tasks (from>to) and the subagents Claude Code is running, tracked by
  `oc statusline --hook start|stop` in `<config>/a2a/statusline-subagents/` (`A2A_STATUSLINE_DIR` overrides; entries
  older than 10 minutes are ignored). It reads the hub read-only and always exits 0. Code: `src/launcher/statusline.rs`,
  `src/targets/settings.rs`.
- **Authenticated task assignment (opt-in).** When `<runtime home>/auth/trusted-keys` exists (lines of
  `<kid> <64 hex Ed25519 public key>`, at most two for rotation; optional `auth/revoked-jti`), only the orchestrator
  holding a valid signed credential may create tasks or act as a task's requester (reply, cancel). The trusted runtime
  hands the hub a one-shot 0600 credential file (`A2A_CREDENTIAL_FILE`, read once, then deleted); the hub verifies
  signature, key id, issuer, audience, exact agent `orchestrator`, lifetime (15 minutes at most, 60 s skew), replay and
  revocation, and on every call re-checks expiry and that the orchestrator session is live in the same project.
  `from`, `_meta` and environment values never establish identity; denials are stable categories with no secrets and
  create no rows. Assignees keep claiming and updating under the existing ownership rules. With no keys file nothing
  changes; with keys but no valid credential task creation is denied. A task can never be sent to
  `gentle-orchestrator`.
- **Callbacks reach an interactive Claude Code session in tmux.** The `SessionStart` hook records the session's pane
  (`<runtime home>/claude-runs/<session>.pane`, validated ids, never for headless runs: they carry `A2A_HEADLESS`); when
  a task you sent changes state, the Claude backend types the one-line nudge into that pane (only while it is not
  mid-turn, otherwise it retries) instead of running a headless turn, so you no longer have to ask for status.
- **CI:** the uninstall/reinstall integration test sets `SHELL` itself, so it no longer depends on the runner's shell.
- **Claude turns no longer fail with "Credit balance is too low".** Headless `claude -p` turns start without
  `ANTHROPIC_API_KEY` when your `claude.ai` subscription is logged in, so they use it instead of an API key left in
  the shell. `A2A_CLAUDE_AUTH=auto|subscription|api` chooses (default `auto`: subscription if `claude auth status` shows
  one, else the key, else Claude's own behaviour); the choice and the credential each turn really used (`apiKeySource`)
  are written to the dispatcher log.
- **The tmux wake-up no longer garbles your input box.** The nudge is pasted in one piece (bracketed paste) instead of typed
  key by key, is never sent while the input box already holds text, waits 8 s between two nudges to the same pane, and
  clears its own text if it was not submitted.
- **The interactive Claude session is registered.** The `SessionStart` hook registers it as the project's orchestrator
  (session, folder, tmux pane), so a finished task finds its requester and the nudge is typed into that pane.
  `list_agents` for a Claude caller no longer runs opencode.
- **`AGENTS.md` and `CLAUDE.md`.** Standing rules for the agents that work on this repository (read-only git, the version
  rule while developing, the go-to-production routine, safety defaults). Not an agent template and not shipped; `CLAUDE.md`
  imports it for Claude Code, opencode reads `AGENTS.md`.
- **Engineering rules, by what each agent can do.** The mandatory Code Quality, Clean Architecture, Security and
  Engineering Standards live in `docs/engineering-rules.md`, split by `<!-- rule:ID -->` markers into chunks (the numbered
  sections, code style and secure dispatch per language, design principles). `docs/rules-profiles.txt` composes profiles
  and gives each agent only what it can use: writers, reviewers, debuggers and test writers get the code rules, and only
  the languages they work in (the TypeScript agents no longer carry Go, Java or SQL); `architect`,
  `software-architecture-expert` and `plan` get short design, contract, security and definition-of-done chunks with no code
  examples; `security-scanner` the security and dispatch chunks; `test-runner` static analysis and testing; `brain`,
  `mentor`, `orchestrator`, `summarizer`, `doc-lookup`, `git-historian` and `pr-commenter` none. The orchestrator instead
  requires every implementation task to say "follow your rules, run the formatter, linter and tests, report real
  results". A test fails when an agent's block differs from its profile. `codetypera2a update` refreshes installed agents.
- **Agents are told who their orchestrator is.** The assignee nudge now names the requester and says to report only
  with `update_task`, never by creating a task; `gentle-orchestrator` is refused as a target and hidden from
  `list_agents`.
- **`codetypera2a uninstall` and `reinstall`.** Rust only. `uninstall` deletes everything, for good and with no backups:
  the agent and command files `init` installed in `~/.claude` and the opencode dir (never files you wrote), our entries in `opencode.jsonc`, `~/.claude.json` and
  `settings.json`, the shell block, the runtime homes and databases (legacy included), our dispatchers, the tmux window
  and the binary with `oc`. `reinstall` does the same except the binary, runs `init --yes` and verifies there is no live
  dispatcher, no legacy database and an empty database. Dry run unless `--yes`.
- **Runtimes stay apart by themselves.** The dispatcher only asks a runtime that has open work, routed by each
  task's context (a Claude session's tasks are `claude`, set by its `A2A_RUNTIME=claude` MCP entry), so a Claude-only
  install never contacts opencode and needs no setting.
- **`DISPATCH_ONLY=claude|opencode`.** Optional hard override: runs one runtime only: the other is never built, asked, woken or started, and new
  tasks are routed to the chosen one whatever the caller or per-agent override says. Unset keeps both.
- **`oc status --json` `diagnostics`.** An additive, read-only block: owner (`canonical`/`legacy`), whether the guard
  is enforced, open counts, oldest open age and 24-hour `stall_retry` / `stall_failed` counts. Existing keys are unchanged.

### Changed

- The live-legacy migration refusal now reads `... migration refused (owner=legacy-live, destination_touched=false; ...)`;
  the prefix and the check order are unchanged.
- New dependency: `ed25519-dalek`.

### Known limits (Claude Code)

- An interactive Claude Code session is never woken by the dispatcher (a headless `claude -p` cannot inject into it).
  It gets results on its next prompt through the `UserPromptSubmit` hook and the `N results waiting` footer, so an
  orchestrator that must react the moment a task finishes still works best in opencode.
- Agents run on Claude only when you route them there (`DISPATCH_BACKEND` / `DISPATCH_BACKEND_<AGENT>`); the default
  stays opencode.
- The `plan` agent and the `/plan-*` commands still look for plans in `.opencode/plans/`.
- Claude Code cost in `oc stats` is an estimate from the repo's price table (blank for models it does not list).

## [2.0.0] - 2026-10-24

The major version is for one breaking change: `codetypera2a init` is no longer opencode-only (see Changed).

### Added

- **Claude Code as an install target.** `codetypera2a init --claude` converts the embedded agent and slash-command
  templates to Claude Code's format and installs them into `~/.claude` (21 agents in `agents/`, 3 commands in
  `commands/`), then registers the MCP servers `a2a`, `codegraph`, `context7`, `engram` and `playwright` in the
  user-scope MCP file (`~/.claude.json`, backed up first as `~/.claude.json.bak-a2a`). Existing entries are never
  overwritten, except that a dead `a2a` binary path is repaired. The same source files feed both tools, so there
  is nothing extra to maintain. `$CLAUDE_CONFIG_DIR` and `--claude-dir <path>` choose another config dir (its MCP
  file is then `<dir>/.claude.json`). The converter maps the model to a tier (`sonnet`, `haiku`, `opus`; `gpt-*`
  becomes `inherit`; correction: since 2.2.1 Claude subagents never get `inherit`, an unknown model becomes `sonnet`),
  `tools:` to Claude Code tool names (`a2a_*` becomes `mcp__a2a`) and the colour to a name
  Claude Code accepts, and drops `mode` and `steps`.
- **Target picker.** On a terminal, `init` opens a multi-select screen (detected tools are checked, tools it cannot
  set up yet are listed as "coming soon": Codex CLI, Cursor, Gemini CLI, Kiro, VS Code Copilot Chat). New flags
  `--claude`, `--opencode`, `--all` and `--yes` skip the screen. Code lives in `src/targets/` (`mod.rs`,
  `convert.rs`, `claude.rs`, `picker.rs`).
- `oc stats --model` (also `--models`): the usage table per model instead of per agent, with tokens in/out, a share
  bar, cost, turns, tasks and agents that used each model. Events without a model are grouped as `unknown`. Plain
  `oc stats` is unchanged.
- **Database schema v3:** `events.model` is now a real column with the index `idx_events_model (kind, model)`, so
  usage can be tracked and queried per model. The first run of a 2.0 binary migrates the hub database in one
  transaction: it copies the file to `hub.db.bak-v2`, adds the column and fills it from the model saved in each
  existing usage event (rows without one stay empty and show as `unknown`). The dispatcher writes the model into
  the column (and still into `detail`). Older binaries keep working on a v3 file but do not fill the column;
  `oc stats --model` still attributes those rows from `detail`.

### Changed

- **BREAKING:** `init` without flags shows the picker on a terminal. Without a terminal, or with `--yes`, it sets up
  every tool it detects, which now includes Claude Code, instead of opencode only (opencode is still the fallback
  when nothing is detected). Scripts that relied on the old behaviour should pass `--opencode`.
- `update` and `init --md-only` still refresh only opencode's markdown; add `--claude` to refresh Claude Code's too.
- Claude Code agents differ from opencode's in three ways: only the 3 `plan-*` commands are embedded, so only those
  are converted; opencode's `permission.task` allow-list becomes `Agent(a, b)` in `tools:` (it limits an agent
  started with `claude --agent`); and the codegraph, engram and context7 tools are always added to each agent's
  `tools:`, because Claude Code gives an agent only the tools it lists.
- `help` and the README describe both tools.

### Not ported yet

- The dispatcher still wakes opencode sessions only. Agents that send a task and wait for the result (the
  `orchestrator`, `brain`) install for Claude Code but only work fully with opencode for now; Claude Code can
  already call the hub's `a2a_*` tools (as `mcp__a2a__*`).
- The live status UI (tabs plugin, `a2a-status` panel) has no Claude Code version yet; `oc status` and `oc watch`
  still work from a shell. Both are planned for the next phase.

## [1.4.0] - 2026-10-23

### Fixed

- `oc stats` printed `~$-0.0000` for an unpriced total and `n/a` for free opencode models; the total is now `~$0.0000` and `-free` models count as $0.

### Added

- opencode panels (`plugins/a2a/panels.tsx`, loaded by the tabs plugin and optional): a sidebar task table with a progress bar and the hop-cap marker, a banner above the prompt when a task waits for you or a context hit the hop cap, a footer status (dispatcher, open tasks, today's cost and tokens), a system notification and sound when a task needs you, completes or fails, and the commands `/a2a-answer` (pick one of the numbered options of an `input-required` task), `/a2a-continue` and `/a2a-cancel`. Each agent has its own colour (`color:` in its file).
- `oc status --json [--dir <folder>]` and `oc answer <task> <text>`: what the panels read and do.
- `.update.sh <version>` checks the version, changelog and clean tree, then pushes master and the tag.
- Executor agents (`code-debugger`, `test-case-generator`, `owasp-guardian`, `react-frontend-expert`, `typescript-mcp-expert`, `playwright-tester`, `api-design-architect`) get an "Act, don't deliberate" rule: start with the first concrete action and hand real design or tradeoff questions to `architect`, `mentor` or `brain` instead of deliberating in their own turn.
- A dispatcher started through the `oc` launcher (`oc dispatch`) was not recognised as one, so its pidfile looked stale and a second dispatcher took over (two "dispatcher up" lines per start, tasks delivered twice, `oc status` blind to it). It is now recognised under both names.
- The orchestrator told `plan` and `architect` to write plans under `~/.config/opencode/plans`, which they cannot write; plans now go in `.opencode/plans/<slug>/` of the project.
- `git-historian` reported "access denied" for `git -C <dir>` and piped commands; it is told to run plain git commands, and `git shortlog` / `git rev-list` are allowed.
- a2a needs tmux: `oc` (and the plugin's `oc ensure`) refuses to start the dispatcher and opencode when tmux is not installed or the pane is not inside tmux, and says what to do. opencode's own flags and plain subcommands (`models`, `run`, `--version`, ...) still run without it.
- The sidebar progress bar is a solid filled bar over a thin rule with the count on the right (`██████──────  6.0 / 12`), instead of `[####----]`.
- `plan` and `architect` may write to `~/.config/opencode/plans/<project>/<number>/` (Engram first, files when Engram is unavailable); the orchestrator uses that location and the small-chunks rule (work units of at most 400 changed lines).
- `oc stats` and `oc trace` show token counts with `k`, `M` and `B` suffixes (`770.8k`, `2.3M`).
- `codetypera2a init --md-only` (alias `codetypera2a update`) refreshes only the agent, command and PROTOCOL markdown; `opencode.jsonc`, MCP entries, the plugin and the models screen are left alone, and saved models are put back into the agent files.
- `oc stats` prints a coloured table sorted from the agent that used the most tokens to the least, with a share bar per agent, red failure counts and a total row. Values that are not known are left blank instead of `n/a`. Colour is only used on a terminal (and not with `NO_COLOR`).
- The project is now licensed under the Apache License 2.0 (was MIT): `LICENSE`, `NOTICE` and `Cargo.toml` updated.
- Added `CODE_OF_CONDUCT.md` (Contributor Covenant 2.1) and `SECURITY.md`; `CONTRIBUTING.md` covers the small-chunks rule, the Code of Conduct, licensing and releasing.
- The README is restructured: header with badges, "Use" first, A2A background, community and author sections, and the screenshots and demo GIF.
- `models` and `init --force` now write the chosen model into the installed agent files too. opencode resolves an agent's model from its file before `opencode.jsonc`, so a model picked in `models` was ignored and the file's template model was used.
- Delivery rule for every agent that writes files (the executors plus `software-architecture-expert` and `pr-commenter`) and for the orchestrator: work goes plan - design - task - implementation, and one task is at most 400 changed lines unless it is a migration that cannot be split. An agent that lacks the plan, design or task list asks for it with `input-required` instead of inventing it.
- The orchestrator states plans as a table (agent, goal, depends on, done when, state, progress bar) and sends every A2A task in a fixed shape (GOAL, CONTEXT, SCOPE, STEPS, ACCEPTANCE, LIMITS, REPORT BACK) so the receiver can start without asking.
- The orchestrator can call the read-only subagents `code-reviewer`, `doc-lookup`, `git-historian`, `security-scanner`, `summarizer` and `test-runner` through the Task tool (`permission.task` allowlist); the subagents get `steps` caps.

## [1.3.3] - 2026-10-23

### Fixed

- Starting opencode through the `oc` name (the `alias opencode='oc'` from `init --shell`, or the `oc` symlink) opened `a2a-status` tmux windows endlessly (106 in one report). The window ran `oc oc watch` and the dispatcher was started as `oc dispatcher`; `oc` handed those words to opencode, which failed, closed the window and got it reopened by the next startup check. Under the `oc` name the commands are now `oc watch` and `oc dispatch`.
- The `a2a-status` window no longer tries to open another one from inside itself, and a short-lived lock lets only one of several simultaneous callers (hub, tabs plugin, `oc`) open it.

### Added

- Releases keep the version being replaced installable from Homebrew as `codetypera2a@<version>` (keg-only), so older versions stay available next to the latest.
- `security-scanner` agent: checklist of the OWASP Top 10:2025 categories and parameter hunting for the OWASP Top 25 Parameters vulnerability classes.

## [1.3.2] - 2026-10-21

### Fixed

- A task whose agent's turn fails (for example a provider `HTTP 403`) now fails at once with that error (`agent_error`) instead of sitting in `submitted` until the stall timeout.
- `oc stop` / `oc shutdown` left the dispatcher stopped for a few seconds only: the hubs opencode keeps running restarted it every 15 s. A `.stopped` marker now stops that until `oc`, `oc ensure` or a new hub starts it explicitly; detached children are also reaped so a stopped dispatcher is not left as a zombie.
- The exit cleanup no longer prints `N other opencode(s) still running` (its output could end up in the dispatcher log).

## [1.3.1] - 2026-10-21

### Added

- Exiting opencode ends the setup: when the last opencode started through `oc` (or the tabs plugin) exits, open tasks are canceled, running turns are interrupted, the sessions are retired, the dispatcher stops and the `a2a-status` tab closes. Other opencodes still running keep it alive; `A2A_KEEP_RUNNING=1` disables it; `oc shutdown [--force]` does it by hand.
- `oc cancel <--all | task... | --context <ctx> | --dir <folder>>`: cancel open tasks from the terminal, mark their pending deliveries dead, and interrupt the turns that are running for them (`--no-interrupt` to leave those alone).

### Fixed

- Old dispatchers survived upgrades and ran next to the new one: against the new schema they failed (`NOT NULL constraint failed: nudges.updated_at`) and each opened its own session, so every task spawned several orchestrator/agent tabs. Dispatchers now register their version; `oc`/`oc ensure` replace an older one (never a newer one), and `oc stop` ends every dispatcher of the database. Dispatchers from before this version cannot be fixed: find the pid with `ps` and `kill` that exact pid (never stop dispatchers by a name pattern: it would also stop dispatchers of other homes).
- Delivery to a session whose folder no longer exists (a moved project) returned `HTTP 404` and was retried forever. Such sessions are retired and replaced, a task for a missing folder fails with `directory_missing`, and a failing delivery is retried 5 times with growing waits, then reported on the task as `delivery_failed` instead of looping.
- The dispatcher never opens an `orchestrator` session: there is one orchestrator per project, the user's own, and results return to it. The hub refuses a task sent to oneself or to `orchestrator`.

## [1.3.0] - 2026-10-21

### Added

- Hub database schema v2 (`a2a_hub.dbml`): `contexts`, agent status, task lineage/priority/version, session keys and leases, a nudge outbox with claim leases, event correlation ids. Migrated automatically from the old schema (a backup is kept next to the database as `<db>.bak-v1`); stop the running dispatcher (`oc stop`) before upgrading.
- `claim_task`: atomic task claim. Of several agents asking for the same task exactly one wins; `update_task` is refused for unclaimed `any` tasks and for non-owners, and takes an optional `expectedVersion`.
- Token and cost per agent: the dispatcher records what an assignee's session spent on each task (opencode's session totals), `oc stats` and `oc trace` show tokens and cost (an estimate from the published price table when opencode reports 0).

### Fixed

- Two agents could do the same `any` task and the second silently took it over, spending the tokens twice.

## [1.2.0] - 2026-10-20

### Added

- `oc open-project <dir> [--prompt <text>]`: opens a project in its own tmux tab running `oc` and can hand a task to that project's orchestrator.
- `oc status` prints each open task's `ctx=` and flags `HOP-CAPPED` contexts.

### Changed

- Orchestrator: no task, no `build`; no design, no tasks; no plan, no design.
- Orchestrator: route per request type (feature, debug only, debugger first, tests first), always ending with testing; plan/design/tasks persisted to Engram and `~/.config/opencode/plans/<project>/<slug>/`; `oc status` gate before every dispatch (answers waiting tasks, `oc continue` on hop caps); `db.dbml` step for the project's own SQL; opens other projects' tabs only when asked.

## [1.1.2] - 2026-10-20

### Changed

- CI and release workflows use `actions/checkout@v5` (Node 24), which removes the Node.js 20
  deprecation warning.
- First release cut by `release.yml`: pushing the tag creates the GitHub release and updates the
  Homebrew tap (`url` and `sha256`) automatically. No code changes since 1.1.1.

## [1.1.1] - 2026-10-19

### Added

- **GitHub Actions.** `ci.yml` runs `cargo test` and `codetypera2a eval` on Linux and macOS for every
  push to `master` and every pull request. `release.yml` runs when a `v*` tag is pushed: it checks the
  tag against the `Cargo.toml` version, creates the GitHub release, computes the tarball sha256 and
  updates `url` and `sha256` in the Homebrew tap. It needs the repository secret `TAP_GITHUB_TOKEN`.

### Fixed

- **A stale binary path no longer breaks the `a2a` MCP server.** After moving from `cargo install` to
  Homebrew (or any reinstall that moves the binary), `opencode.jsonc` and `a2a/codetypera2a.path`
  kept pointing at the old path and opencode failed with `NotFound: ChildProcess.spawn`. The tool now
  repairs itself:
  - `codetypera2a init` replaces only the `command` of an existing `a2a` entry when its path no
    longer exists (other keys are kept, no `--force` needed, so your edited agents are not touched).
  - `oc` (including the `opencode` alias) does the same check before starting, backs up
    `opencode.jsonc` to `opencode.jsonc.bak-a2a`, rewrites `codetypera2a.path` when it is dead, and
    prints one `oc: ...` line when it changed something. `oc help` and `oc --version` stay
    side-effect free.
  - A config with comments is not rewritten: the corrected command is printed instead.
  - A path that still exists, or a plain command name on `PATH`, is left alone.

## [1.1.0] - 2026-10-19

### Added

- **`codetypera2a eval`**: replays a fixed set of deterministic scenarios against the real hub and
  dispatcher with a fake opencode (no model, no network) and prints `PASS`/`FAIL`/`SKIP` per
  scenario; exits non-zero on any failure. Scenarios: routing correctness, hop cap, no duplicate
  nudges with two dispatchers on one database, and a reviewer task with a seeded bug routed to
  `code-reviewer` (plus a static check that the reviewer template is read-only). Grading real
  model output is a `SKIP` until a live mode exists. `--list` prints the scenario names and a
  name argument runs one.
- **Run tracing**: an `events` table records who sent each task, when it was claimed and delivered,
  state changes, hop-cap, no-session and stall events. `oc trace <task-id|prefix>` prints the timeline
  with offsets and total duration; `oc stats` summarizes tasks, deliveries and average duration per
  agent. Tokens and cost are stored as optional fields and shown as `n/a` because opencode usage is not
  read yet. Recording never breaks a dispatcher tick.
- **`codetypera2a --version`** (also `-V` and `version`), and `oc --version`.
- **Homebrew tap** [CarGDev/homebrew-codetypera2a](https://github.com/CarGDev/homebrew-codetypera2a):
  `brew install CarGDev/codetypera2a/codetypera2a` builds the tagged `v1.1.0` release from source with
  no `cargo` or clone needed. The formula test runs `--version`, `eval routing` and `oc help`.
- Crate metadata (`description`, `license`, `repository`, `homepage`) in `Cargo.toml`.

### Changed

- README: the Homebrew install section now uses the tap instead of the git.cargdev.io steps.

## [1.0.0] - 2026-10-19

First stable release: the Rust port of the Node.js prototype, with the hub, dispatcher, tabs plugin,
`oc` launcher, agent templates and model policy considered stable. The design follows the harness
engineering practices described in Google Research's
[harness2](https://github.com/google-research/harness2) and the
[awesome-harness-engineering](https://github.com/ai-boost/awesome-harness-engineering) list; the
README ("Harness engineering") maps each practice to the part of this project that implements it.

### Added

- **Harness engineering documentation**: README section mapping context, tools, guardrails,
  verification, memory, orchestration and observability to the matching features, and the
  harness2 patterns (propose, probe, compose; evidence-backed lessons) to the orchestrator rules.

- **A2A hub** (`codetypera2a hub`): MCP server over stdio with the A2A task lifecycle, messages with
  parts, artifacts, `contextId` grouping and a shared SQLite database. Tools: `register_agent`,
  `list_agents`, `send_message`, `inbox`, `get_task`, `list_tasks`, `update_task`, `cancel_task`.
- **Dispatcher** (`codetypera2a dispatcher`): wakes agents through the opencode v2 server API. Each
  agent gets its own session per project, created once and reused; results go back to the session
  the task was sent from (`from_session`, detected by the hub). Hop cap, stall retry, `no_session`
  reporting, single instance via a pidfile.
- **Tabs plugin** (`plugins/a2a/tui.ts`): opens each agent's session as an opencode session tab.
- **`oc` launcher**: runs opencode with the dispatcher; `oc status`, `watch`, `dispatch`, `stop`,
  `agent`, `continue`. Inside tmux it opens a detached `a2a-status` window that follows the
  dispatcher live. Also available as an `opencode` alias (`init --shell`).
- **`init`**: installs the agent templates, slash commands (`/plan-new`, `/plan-status`,
  `/plan-continue`), `PROTOCOL.md`, the model policy and the tabs plugin into the opencode config
  directory, registers the MCP servers `a2a`, `codegraph`, `context7`, `engram` and `playwright`
  (existing entries are never overwritten, a backup is kept) and sets `orchestrator` as the default
  agent. Options: `--force`, `--dir`, `--no-link`, `--shell`, `--tools`.
- **Agent templates** (`agents/`): 21 generic agents, including `orchestrator`, `plan`, `brain` and
  `architect`. Large work (more than ~400 changed lines) always goes brain -> plan -> architect ->
  plan (tasks) -> implementers; `architect` turns the spec into an architecture and work units of at
  most ~400 lines.
  Every agent must report back through `a2a_update_task` to the session a task came from.
- Orchestrator working patterns (ideas from Google Research's harness2): **independent verification**
  of every code change by `code-reviewer` and `test-runner`, **parallel probes** for uncertain work
  (2-3 different agents, read-only, compare artifacts), and **evidence-backed lessons** saved to Engram
  (`a2a/lessons/<project>`) that `brain` reads when routing.
- `a2a_list_agents` returns every agent opencode knows (built-in, user, project and plugin agents),
  and any of them can be an assignee.
- `check-models`: lints models against `model-policy.json` (accepts both the `agent` and `agents`
  config keys).
- Hub end-to-end test (`codetypera2a e2e-test`, also run by `cargo test`).
- Homebrew formula (`Formula/codetypera2a.rb`, builds from source with `--HEAD`).
- Documentation: `README.md`, `a2a/PROTOCOL.md`, `CONTRIBUTING.md`.

### Changed

- The hub starts the dispatcher itself when opencode loads it and restarts it every 15 seconds if it
  dies, so `oc` is optional.
- `init` registers the path the user invoked (for example `/opt/homebrew/bin/codetypera2a`) instead of
  the resolved target, so the MCP entry survives `brew upgrade`.
- Starting plain `opencode` now opens the dispatcher status tab in tmux: the tabs plugin runs the new
  `oc ensure` (dispatcher + status tab, no opencode) on every TUI start, using the binary path `init`
  records in `a2a/codetypera2a.path`. The `opencode` alias is optional.
- **Models by default.** Every agent template carries the model of its role (`claude-haiku-5.5` for
  routing, commands and lookups, `claude-sonnet-5.5` for everyday coding, `claude-opus-5.5` for the
  architect, `gpt-6.1-sol` for the reviewers). `model-policy.json` is rewritten to match: the old Opus deny
  and GPT blocks are gone, 19 Copilot models are allowed in three tiers (cheap, sonnet, deep), the stale
  agent names are dropped, and only the cheap agents are "read-only". Tests keep templates, tiers and
  policy in sync. `init` reports template models your opencode does not have; the models screen shows
  each agent's real current model and flags missing ones. Checked against a real opencode: all 21 resolve.
- **`codetypera2a models`** (and a screen at the end of `init`, `--no-models` to skip): a terminal UI to set
  each agent's model from the models opencode actually has, with role-based recommendations (cheap for
  routing and commands, balanced for everyday coding, deep for design, another model family for
  reviewers) and published Copilot prices. Saved as `agents.<name>.model` in `opencode.jsonc`; also
  `--recommended` and `--show`. The dispatcher now passes the agent's model when it opens a session
  (opencode sessions keep their own model and ignored the agent's). Warns when a pick violates
  `model-policy.json`.
- **Every nudge is delivered exactly once.** Two dispatchers could run at the same moment (the pidfile was
  created empty and filled afterwards, so a second dispatcher read it as stale and deleted it), and each
  one sent the same task to the agent, then crashed the tick on `UNIQUE constraint failed: nudges.key`.
  The pidfile now appears atomically with its pid inside, and a nudge is claimed in the database
  (`INSERT OR IGNORE`) before anything is sent, released again if nothing was delivered, so even two
  dispatchers cannot both deliver it. Covered by `tests/dispatcher_once.rs`.
- Agents no longer open Playwright unless they need a browser: every template except `playwright-tester`,
  `pr-reviewer`, `pr-commenter` and `code-reviewer` denies `"playwright_*"` (opencode v2 allows all MCP tools
  by default). `code-reviewer` keeps it but may use it only for web development (UI code), view-only,
  against a dev server it was given; never for backend, CLI, library or config changes.
- `code-reviewer`, `security-scanner` and `git-historian` get a read-only shell (`git diff`, `show`, `log`,
  `status`, `blame`, `ls-files`, `rev-parse`, `ls`; no pipes, redirects or chaining) through a
  `permission: bash` block, since `bash: false` also denied `git diff`. A test keeps the deny-all-first
  shape. Checked against the rules opencode resolves.
- The agent list is retried when opencode answers a not-yet-loaded folder with an empty list (it was
  treated as "no agents", which could fail a valid task with `no_agent`).
- `oc --help` (and `-h`, `help`) shows oc's own help and starts nothing; before, it ran opencode's help and
  started the dispatcher and the tmux status tab as a side effect. `oc` now reports whether the status
  tab was opened, was already open, or tmux is not in use.
- `opencode api` calls read their output through a temp file: opencode truncates large responses
  (the agent list is ~330 KB) when stdout is a pipe.

### Removed

- Company-specific and provider-specific content from the original prototype (agents, models, docs and
  the wiki integration), and the `sdd-*` skill dependency: `plan` now runs its own explore, propose,
  spec, design and tasks phases with approval gates.
- Creating one tmux window and session per agent (the prototype's `oc open`): agents are tabs in
  the opencode you already have open.
