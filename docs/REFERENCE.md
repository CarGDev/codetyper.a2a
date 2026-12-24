# Reference

This page holds the detail that the [README](../README.md) leaves out: every command and flag, how leases and
pending results behave, the headless Claude runtime, the doctor checks, the layout and the model policy internals.
Setup steps are in [INSTALL.md](INSTALL.md).

## A2A protocol relationship

The hub borrows the task model of the [A2A protocol](https://github.com/a2aproject/A2A): a task id, a `contextId`,
messages made of parts, and the states `submitted`, `working`, `input-required`, `completed` and `failed`. It does
**not** implement the A2A wire protocol (HTTP agent cards and JSON-RPC). The hub is a local, opencode-native
version of the same idea, with the messages in SQLite and exposed to agents as `a2a_*` MCP tools, so no agent
needs to know how another one is built. The protocol agents follow is in [`a2a/PROTOCOL.md`](../a2a/PROTOCOL.md).

## Commands

| Command                           | What it does                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `oc help`                         | oc's own help (opencode's is `opencode --help`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `oc status`                       | dispatcher state, running sessions, open tasks, and a PENDING block: results waiting for an orchestrator session by reason, the oldest age, and the last 24 h of `pending_gave_up`, `pending_expired`, `pending_superseded`, `reopen`, `reopen_failed`, `message_dropped` (no task text)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `oc watch`                        | live view of the dispatcher log (what the tmux window shows)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `oc dispatch`                     | run the dispatcher in this pane (foreground)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `oc stop`                         | stop this home's registered dispatchers and the pid-file owner (after an upgrade `oc` then starts the current one)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `oc continue <ctx>`               | allow more hops for a context that hit the hop cap                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `oc trace <task>`                 | timeline of one task (id or 8-character prefix): sender, claim, delivery, state changes, duration                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `oc shutdown`                     | end everything: cancel open tasks, interrupt running turns, retire this folder's project sessions, stop the dispatcher (runs automatically when the last opencode exits, unless a Claude Code turn or an open task on a Claude agent is still live, in which case the dispatcher and the `a2a-status` window stay up; `A2A_KEEP_RUNNING=1` disables, `--force` ends everything)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `oc cancel`                       | cancel open tasks (`--all`, task ids, `--context`, `--dir`) and interrupt the turns working on them                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `oc stats`                        | coloured per-agent table, most tokens first, with a share bar: tasks, average duration (`3m 46s`), tokens in/out (`1.3M/13.1k`) and cost (opencode's figure, or an estimate from the price table when it reports 0); unknown values stay blank                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `oc stats --model`                | the same table per model, one titled table per tool (`opencode`, `claude code`), each with its own total (read from the `events.model` / `events.source` columns of the hub database, schema v6): tokens in/out, share bar, cost, turns, tasks and agents that used it; opencode events without a recorded model are grouped as `unknown`. It first reads new Claude Code transcripts (`$CLAUDE_CONFIG_DIR` or `~/.claude`, `projects/**/*.jsonl`) into the hub, once per message id, so reruns add nothing; the `claude code` table shows `in` (non-cached input), `out` and `cache r/w` apart, with `sessions` instead of `tasks` (schema v6), and its cost is an estimate that prices cache reads at 0.1x and cache writes at 1.25x (5 minutes) / 2x (1 hour) of the input price, blank for models the price table does not list. Transcripts omit some calls Claude Code bills (side queries), so totals can sit below `/usage`. A transcript that cannot be read only prints a warning |
| `oc stats --ingest`               | only the transcript step above: prints how many new `claude code` usage rows were added                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `oc status --json`                | the same state as JSON (tasks, whole questions, the last 50 `log` lines of each running headless Claude turn, progress, today's cost, `pending`); `--dir <folder>`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `oc messages --json`              | recent task messages as JSON, newest first (`--since <iso>`, `--limit N`); what the Claude Code pane reads                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `oc follow <log>`                 | render a Claude agent's live turn log (what its tmux window runs)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `oc answer <task> <text>`         | reply to a task that waits for you (`input-required`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `oc retry <task>`                 | retry a failed, lease-expired or stuck task (id or 8-character prefix) as its requester, with the retry budget and side-effect check of `a2a_retry_task`; `--reason <text>`; asks in a terminal unless `--yes`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `oc agent <name>`                 | switch this folder's newest session to another agent                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `oc graph` (`codetypera2a graph`) | live view of agents, sessions, tasks and attachments as a graph of dots; see [The graph view](#the-graph-view)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `oc open-project <dir>`           | open another project in its own tmux tab (`--prompt <text>` sends it to that project's orchestrator session; a tab that runs another agent is never switched)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `oc ensure`                       | start the dispatcher and the status tab without starting opencode                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `codetypera2a models`             | choose each agent's model (`--show`, `--recommended`; `models deep add\|remove\|list` opts agents in to the strongest model)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `codetypera2a init --md-only`     | refresh only the agent/command markdown (alias `codetypera2a update`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `codetypera2a eval`               | replay the deterministic scenarios (routing, hop cap, no duplicate nudges, orchestration, seeded-bug reviewer); `--list` shows them                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `codetypera2a --version`          | print the version (also `-V`, `version`; `oc --version` too)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `codetypera2a check-models`       | lint models against `model-policy.json`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `codetypera2a e2e-test`           | hub end-to-end test (also run by `cargo test`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |

a2a needs tmux (one tab per agent): `oc` refuses to start when tmux is not installed or the pane is not
inside it. opencode's own flags and plain subcommands (`models`, `run`, `--version`) still work without it.

## Stats

`oc stats` looks like this:

<p align="center">
  <img src="../images/oc-stats.png" alt="oc stats: agents sorted by tokens, with share bars, cost and average duration" width="100%">
</p>

`oc stats --model` (alias `--models`) gives the same view per model, with one titled table per tool
(`opencode`, `claude code`); this is the opencode table:

<p align="center">
  <img src="../images/oc-stats-models.png" alt="oc stats --models: models sorted by tokens, with share bars, cost, turns, tasks and agents" width="100%">
</p>

## Inside opencode

Whenever opencode starts, `oc ensure` starts the dispatcher and a detached `a2a-status` tab. Outside tmux it stops
with a message instead. No alias is needed: `codetypera2a init --shell` only adds `alias opencode='oc'`, which does
the same through `oc`.

The plugin adds a few things to the opencode TUI (they come from `plugins/a2a/panels.tsx`; if they do not
show up, the tabs still work):

- **Sidebar:** a progress bar (`██████──────  6.0 / 12`) and one row per task with a state symbol, the
  agent in its own colour (the `color:` of its agent file) and a `⚠ hop cap` marker. Under it, a live log tail of each
  running headless Claude turn (at least 10 lines; opencode runs write no log) and, for a task that waits for you, its
  whole question with every option.
- **Tabs:** when the dispatcher hands a task to an agent in another project than the requester's, that agent's
  session opens as a tab (the dispatcher appends to `tabs.jsonl` in the runtime home; the plugin of the opencode
  running in that project opens it). Work inside the same project opens no tab. Each time the requester is woken
  about the task, the agent's tab closes if the agent has no open task left in that folder and no open question; the
  orchestrator's tab is never closed. `DISPATCH_SHOW_TABS=0` turns both off. Headless Claude turns are separate:
  their tmux follow window opens for every delivery (`DISPATCH_AUTO_OPEN=0` turns it off).
- **Footer:** `a2a ● N open · ~$cost · tokens today`.
- **Banner** above the prompt when a task waits for you or a context hit the hop cap.
- **Notifications:** a toast and, with the window in the background, a system notification and sound when
  a task needs you, finishes or fails.
- **Questions:** answer in the orchestrator chat in your own words; no task id, option number or command is needed.
- **Commands:** `/a2a-answer <your answer>` (optional: sends your text to the waiting task; with no text it shows what waits),
  `/a2a-continue` and `/a2a-cancel`. They are command files (`commands/a2a-*.md`) installed for opencode and Claude Code;
  the panels plugin adds the same three to the opencode command palette (with the interactive picker).

## The graph view

`codetypera2a graph` (or `oc graph`) shows the hub as a graph, in the terminal, read-only.

- **Dots.** `⬤` agent, `○` session (green when live), `●` task (coloured by state; a task that is being worked on or
  waits for an answer pulses), `▪` attachment (an artifact of a task). Lines join an agent to its sessions, a session
  to the tasks sent from it, a task to its assignee and to its attachments.
- **Details.** The panel on the right shows the selected dot: its facts, what it links to, and the start of an
  attachment or of a task's latest message.
- **Keys.** Arrows or `hjkl` move to the nearest dot in that direction, `Tab` / `Shift+Tab` walk every node, `Enter`
  opens an attachment (or a task's latest message) to read, `v` switches between the graph and a tree list, `/`
  searches labels, ids and facts (`n` / `N` next and previous match, `Esc` clears), `l` shows every label, `a`
  switches between this project and every project, `r` reloads now, `?` lists the keys, `q` quits.
- **Mouse.** Click a dot, its label or a list row to select it; click it again to open it; the wheel walks the nodes
  or scrolls an open attachment; a click outside an open attachment closes it.
- **Options.** `--all` (every project; the default is the project of the current folder), `--dir <folder>`,
  `--limit <n>` (the newest n tasks, default 40, at most 500), `--once` (print the tree as text and exit; no
  terminal needed).
- **Limits.** It reads `hub.db` every 2 s and writes nothing. Ended sessions are left out. Text is cleaned before
  it is drawn (no escape sequences, credential-looking strings redacted); an attachment is cut at 60,000 characters.

## Questions and task size

The harness asks the user as little as it can, and never through a command.

- **Who answers.** You do. A worker asks through its task only (`input-required`), never in its own tab. The
  dispatcher wakes the orchestrator, which always pops the question up at once with the interactive question tool.
  Workers ask only for a destructive or irreversible step, a secret or a real product decision; anything with a safe
  default they assume and report.
- **How you answer.** In the orchestrator chat, in your own words. Any reply is the answer and is sent to the task
  with its context. `/a2a-answer <text>` and the command-palette entry do the same and are optional.
- **Budget.** The hub records each question in `task_questions` (schema v9). A task may ask `A2A_MAX_QUESTIONS` times
  (default 2; `0` = no limit), a `trivial` task once. A further `input-required` is refused with what to do instead:
  assume the safest reversible default and report it as `ASSUMED:`, or fail and list what is needed.
- **Memory.** A requester inbox notice of a question carries `answeredBefore`: the last 3 answers given in the same
  `contextId`; the orchestrator marks what they already settle as the suggested default.
- **Size.** `send_message {size}` takes `trivial`, `small`, `medium` or `large` (stored in `tasks.size`). For
  `trivial` and `small` the dispatcher tells the assignee that the message is the approved task: no `plan.md`,
  `design.md` or `tasks.md`, targeted checks only. `build`, `code-debugger` and `api-design-architect` accept such a
  direct task; larger work still follows plan, design, tasks.
- **Tabs.** A tab the dispatcher opened for a worker stays that worker's. `oc open-project --prompt` only prompts a
  session that already runs the orchestrator (or one that appeared with the new tab), and the hub does not register
  a worker's session as the orchestrator.

## Plans and small chunks

The orchestrator makes work go plan, design, task, implementation, and each implementation task is one
work unit of at most 400 changed lines with its tests and docs (a migration that cannot be split is the
only exception). Plans are saved to Engram first (`a2a/plans/<project>/<slug>`); when Engram is not
available they are files in `~/.config/opencode/plans/<project>/<number>/` (`plan.md`, `design.md`,
`tasks.md`; `<number>` is the next free integer) or `.opencode/plans/<slug>/` in the project.

Protocol details: [`a2a/PROTOCOL.md`](../a2a/PROTOCOL.md).

## Leases and delivery

**Leases.** A claimed task has a lease. A turn the dispatcher started is kept alive by the dispatcher, so its agent
spends no call on `a2a_heartbeat_task`; only an agent that picked a task up itself (no dispatcher wake) calls it about every 15 s while
it works. When the lease runs out (no heartbeat
or `a2a_update_task`, and the agent's session is not running a turn), the dispatcher sends the task to its agent once
more and then fails it with `lease expired`, which wakes the requester like any failure; a context at its hop cap fails
at once. A question (`input-required`) is never timed out. `DISPATCH_LEASE_SECS` sets the length (default 60 s; `0` only
switches the sweep off, leases are stored either way). An agent whose session is running a turn for that very task keeps
it alive, but only for `DISPATCH_LEASE_MAX_AGE_SECS` (default 6 lease lengths, at least 1 h, so a 60 s lease does not stop one long
build at 6 minutes); after that the task fails as `lease expired (session stalled)`. **If tasks fail with `lease expired`**, check
that the dispatcher is running (`oc status`), or raise the lease (for example `DISPATCH_LEASE_SECS=600`); `DISPATCH_LEASE_SECS=0` only turns the sweep off. `oc status` counts `lease_retry`,
`lease_failed` and `lease_hop_capped`. Every task has one budget of 3 dispatch attempts counted per claimed wake-up delivery
(retried after 5 s, then 30 s; a lease re-dispatch spends none but needs one left); when it is spent the task becomes `input-required` with a
`dead_letter:` message and your reply on it renews the budget (`oc status` shows `DEAD-LETTER` and `DELIVERY RETRIES`).

**Pending results.** A result is never dropped because nobody is listening. When the requester has no open session (or two sessions
make the target ambiguous), the wake-up stays `pending` in the hub instead of being given up: it is retried after 15 s,
30 s, 60 s ... (at most 300 s apart), the task history gets one dispatcher note ("result is waiting for an orchestrator
session"), and it is delivered exactly once as soon as a single valid requester session exists. A result held by the hop
cap stays held until `oc continue`. A pending result is looked at whatever the age of its task. It ends (never silently:
an event `pending_superseded` or `pending_expired` and a reason in the row) when the task got a newer result, or when
no session appeared for `DISPATCH_PENDING_MAX_AGE_SECS` (default 7 days). If no session exists, the dispatcher reopens an orchestrator tab for that folder once per result
(`oc open-project`, tmux only, a fixed prompt, never task text), at most 9 times per folder per hour, never when the hop
cap holds the result or two sessions make it ambiguous, and never for Claude results (`DISPATCH_REOPEN=0` turns it
off). If that produces no session the result stays in the hub and the task history says so.

**Session liveness.** Each hub call that carries a session id revives only that session's own `sessions` row to `live`
(`Hub::touch_session`), so a session that is still running is not held as gone. The hub can revive a row only if the
session has one. The orchestrator calls `a2a_register_agent` at every startup and resume, which creates or refreshes that
row; without it the hub has nothing to revive and pending results wait. `a2a_list_agents` with a `directory` argument
shows `live` per agent. `oc` shutdown retires, and interrupts the running turns of, only the folder's project sessions. Task
cancellation and the dispatcher stop stay hub-wide by design (deferred, not fixed).

## Harness engineering

codetyper.a2a is a small agent harness: everything around the model (prompts, tools, memory,
delegation, checks) is plain files you can read and edit. The design follows the practices in Google
Research's [harness2](https://github.com/google-research/harness2) and the
[awesome-harness-engineering](https://github.com/ai-boost/awesome-harness-engineering) list:

| Practice                                      | Where it lives here                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| --------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Context: give each agent only what it needs   | One session per agent and project; tasks carry a message with parts and a `contextId`; `codegraph` and `engram` MCP servers for retrieval instead of reading whole trees, and each agent only gets the companions its job calls for (`src/targets/companions.rs`, names matched exactly, unknown agents keep all three; the opencode templates switch the others off, the Claude Code converter does not list them; a per-task turn limit applies to headless Claude turns, not to a session woken in a tmux pane), because every companion's tool schemas are loaded on every turn |
| Tools: narrow, well-described interfaces      | The hub's `a2a_*` MCP tools (`send_message`, `inbox`, `get_task`, `update_task`, `heartbeat_task`, ...; `send_message` takes an optional `blockedBy` list so a task can wait for others; it is released when they complete and failed if one fails; `oc status` lists them as `BLOCKED`, and the orchestrator template explains `blockedBy` and `dead_letter:` tasks); `playwright_*` denied unless an agent needs a browser                                                                                                                                                        |
| Guardrails: least privilege and bounded loops | `tools:` / `permission:` blocks per agent template; read-only shells for reviewers; hop cap per context (`oc continue` to allow more); `model-policy.json` lint                                                                                                                                                                                                                                                                                                                                                                                                                     |
| Verification: independent checks              | Every code change is checked by `code-reviewer` and `test-runner`, and the reviewers are separate agents with read-only rules                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| Parallel probes (harness2)                    | For uncertain work the orchestrator sends 2-3 read-only probes to different agents and compares their artifacts before choosing                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| Evidence-backed lessons (harness2)            | Lessons are saved to Engram (`a2a/lessons/<project>`) only with evidence, and `brain` reads them when routing                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| Memory and state                              | SQLite hub (`hub.db`) for tasks and nudges; Engram for long-term lessons                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| Orchestration: plan, decompose, hand off      | `orchestrator` -> `brain` -> `plan` -> `architect` -> implementers -> tests, route chosen per request (debug only, debugger first, tests first) and stages sized by a stage triage (small: implementer + targeted test; medium: short plan, implementer, review; large or high-risk: full chain; 3.0.x), plans saved to Engram and `~/.config/opencode/plans/`; `oc open-project <dir>` opens another project in a tmux tab                                                                                                                                                         |
| Observability                                 | `oc status`, `oc watch`, the live `a2a-status` tmux window and the dispatcher log; `oc trace <task>` for a per-task timeline and `oc stats` per agent                                                                                                                                                                                                                                                                                                                                                                                                                               |
| Evals                                         | `codetypera2a eval` replays fixed scenarios (routing, hop cap, no duplicate nudges, seeded-bug reviewer) offline with a fake opencode; `cargo test` and CI can gate on its exit code                                                                                                                                                                                                                                                                                                                                                                                                |
| Human in the loop                             | Plan approval gates; the dispatcher reports back to the session the task came from                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |

## Headless Claude turns

**Agents that work by themselves.** Start the dispatcher with `DISPATCH_BACKEND=claude` (all agents) or
`DISPATCH_BACKEND_<AGENT>=claude` (one agent, name upper-cased, other characters `_`, e.g.
`DISPATCH_BACKEND_CODE_REVIEWER=claude`); `CLAUDE_BIN` points at another `claude`. Without it nothing changes: opencode
runs every agent. A task sent to such an agent runs one headless turn in the project folder
(`claude -p --agent <name> --session-id <uuid>`, later `--resume <uuid>`, `--allowedTools` from the agent's `tools:`
plus `mcp__a2a__*`), with the same rules as for opencode: one wake per task and status message, hop cap, retries,
lease sweep (a failing row or stage never stops the rest of a tick, the lease sweep included). A failed turn (non-zero exit or an error result) fails the task with `agent_error:`, `oc cancel`
stops a running turn, `oc status` shows `claude turns running`, and `oc stats --model` counts the turns from their
transcripts (the dispatcher does not record them, so nothing is counted twice). Set
`DISPATCH_BACKEND_ORCHESTRATOR=opencode` if your orchestrator runs in opencode while the rest runs in Claude Code.

**Fewer tokens per Claude turn.** Three things keep a headless turn small, each with a switch. (1) _Minimal MCP
config:_ every turn gets `--strict-mcp-config --mcp-config <file>`, a file with only the `a2a` hub and the servers that
agent's tools line names (`mcp__codegraph__*`, `mcp__engram__*`, `mcp__context7__*`, `mcp__playwright__*`), so a
worker without the browser no longer loads Playwright's tools. The definitions come from this product's own list, never
from your `~/.claude.json`; the file is written `0600` under `<runtime home>/claude-mcp/` (one per agent and content),
and if it cannot be built the turn runs as before (one log line). `DISPATCH_CLAUDE_STRICT_MCP=0` turns it off. Leave
`ENABLE_TOOL_SEARCH` as it is: set to `false` it makes Claude Code load every MCP tool definition up front and defeats
the saving. (2) _`--max-turns`:_ default 100, `DISPATCH_CLAUDE_MAX_TURNS=<n>` changes it, `0` passes no flag; a run
that stops there fails the task with a message naming the limit. (3) _One conversation per task:_ an assignee wake of a
task starts its own conversation (`--session-id`), a reply on the same task resumes it (`--resume`), and a new task
starts a fresh one, so history no longer piles up across tasks; the requester keeps its single resumed session.
`DISPATCH_CLAUDE_SESSION_PER_TASK=0` brings the old one-session-per-agent back. To measure, `oc stats --model` shows the
transcript totals per model; `oc trace <task>` also lists a `claude_turn` event per turn (tokens in/out, cache read and
creation, cost, turns) read from the turn's result event, which `oc stats` does not count twice. The size of the saving
depends on your servers and is not measured by the tests.

**Tools in headless Claude turns.** A headless turn cannot ask for permission, so it only has the tools it is told it
may use. Every turn, a resumed one included, runs exactly
`claude -p <prompt> --output-format stream-json --verbose --agent <name> (--session-id <uuid> | --resume <uuid>)
[--add-dir <task folder>] --allowedTools <the agent file's tools: line, mcp__a2a__*, and the Agent(...) subagent list of
the current release>`; it passes no `--permission-mode` or `--dangerously-skip-permissions`, and nothing is written to
your `settings.json`. Before each turn the dispatcher compares the installed agent file with what this release would
install: a file `init` wrote and you never edited is refreshed; any other (edited, or a project's own copy) is kept, a
warning naming the missing entries goes to the dispatcher log, and the turn still gets them on `--allowedTools`. If a
tool is refused anyway, the task fails with `tool(s) refused: <names>` (read from the turn's `permission_denials` and
refused tool results) instead of a vague "no permission". To check a run, read the dispatcher log line about the agent file, and the argument list of a running turn (`ps`, or a
`CLAUDE_BIN` wrapper script that logs `"$@"`).
The `UserPromptSubmit` hook (`oc statusline --hook inbox`) adds the finished results to your next prompt in an
interactive Claude Code session and marks them seen; set `A2A_REQUESTER` if your requester is not `orchestrator`.

**Known limits.**

- An interactive Claude Code session is never woken by the dispatcher (a headless `claude -p` cannot inject into
  it). Results reach it on its next prompt through the `UserPromptSubmit` hook and the `N results waiting`
  part of the footer, so an orchestrator that must react the moment a task finishes still works best in opencode.
- The opencode tabs plugin has no Claude Code version; the A2A pane (see [INSTALL.md](INSTALL.md#4d-the-a2a-pane-claude-code)) is the Claude Code counterpart of the
  panels, and `oc status` and `oc watch` still work from a shell.
- Agents run on Claude only when routed there (`DISPATCH_BACKEND` / `DISPATCH_BACKEND_<AGENT>`); the default stays opencode.
- To keep the two runtimes apart, set `DISPATCH_ONLY=claude` (or `opencode`) for the hub and the dispatcher: the other runtime is never started or woken and new tasks route to the chosen one.
- The `plan` agent and the `/plan-*` commands still look for plans in `.opencode/plans/`.

## Inbox

`codetypera2a inbox --agent <name>` lists what waits for an agent in the current folder (and below it): id, state,
age, lease, a short title, and for a blocking question only the number of options. `--as requester` shows results and
questions you have not seen yet; `--dir`, `--json` and `--limit N` (1 to 200) are the other options. It only reads the hub,
never marks anything seen, and a missing hub is an empty list. Poll-only hosts such as VS Code can run it from a shell;
agents use the `a2a_inbox` tool.

## Token meter

The opencode footer shows the meter after the a2a status (`·`), refreshed every 30 s from `codetypera2a usage --json`; it shows tokens, never credits, and only for sessions the hub registered.

`codetypera2a usage` shows how many tokens opencode reported for one provider (default `github-copilot`) in the current
cycle, against a budget you set: `22,798 / 30,000 tokens · resets Dec 1`, with a level (normal, warn at 80%, alert at 95%).
These are tokens as opencode counts them, not Copilot billing credits, and the meter reads no credentials and calls no
Copilot endpoint. It is off until you turn it on: `codetypera2a usage --set enabled=true --set budget=30000` (other keys:
`reset_day` 1 to 28, `provider`, `warn_at`, `alert_at`; each key once; the whole new setting is validated before
`<runtime-home>/usage.json` is written atomically, mode 0600, with a `usage.json.bak-<UTC>` copy of the file it replaces).
Plain `usage` and `usage --json` only read: they create no file or folder and wait at most 2 s for a busy ledger
(`ledger is busy, try again`, exit 1). The ledger is `<runtime-home>/usage/ledger.jsonl`; the dispatcher feeds it: when the meter is
on, a tick stage reads (at most every 30 s and for at most 1.5 s, never failing a tick) the cumulative tokens of the
hub's live opencode sessions through the same local opencode call it already uses, and nothing else (no credentials, no
opencode files). Only sessions the hub registered are counted: a Copilot tab the hub never registered is not. The first
time the meter sees a session it only records where it stands, so tokens used before that are not counted. Usage a session had before the meter first saw it is not counted; a session created and used within one 30 s feed interval is not counted at all. Ledger rows from an older format carry no totals: their sessions are re-seeded at their current total, up to N tokens (the rows' own, shown in the warning) are not counted, never more. Files of the meter are opened with the platform's `O_NOFOLLOW` (`libc`), so a symlink in their place is refused. Only tokens are recorded: a change of cost alone is not. `doctor` reports the settings file (`usage-meter`).

## Doctor

`codetypera2a doctor` (add `--json` for scripts) checks the hub without changing anything: schema version, migration
backup, dispatcher lock, stale sessions, hop-capped contexts, expired leases, pending and dead nudges, dead-lettered
tasks and tasks blocked on dependencies, and the `DISPATCH_LEASE_SECS` range. It also checks, still read-only: tmux on
`PATH`; the `opencode` and `claude` programs (`--version`, 3 s limit, no shell, output cut and cleaned) and whether the
`a2a` MCP server is registered in `opencode.jsonc` and `~/.claude.json`; how many installed agent files are current,
stale, edited, missing or unreadable (against this release and the manifest; opencode keeps no manifest, so a model chosen
with `models` counts as edited); the pre-2.2.1 `model-policy.json` shape; the agent byte budgets; `default_agent`; and the
`/a2a-answer`, `/a2a-continue`, `/a2a-cancel` commands. `codetypera2a doctor --workspace <dir>` adds VS Code: the agent
files in `<dir>/.github/agents`, their manifest, the `a2a` entry in `~/.copilot/mcp-config.json` and `<dir>/.mcp.json`
(equal to what `init` writes or not), a user MCP file wider than 0600 and symlinked folders; without `--workspace` that
check is skipped, and doctor cannot see VS Code's `chat.mcp.workspaceRootConfig.enabled` setting. Each check is PASS, WARN
or FAIL; the exit code is 1 only when something FAILs (the hub checks), so a missing or older optional piece is a WARN. It
opens the database read-only, never creates it or any file, and prints counts, names and ages, never task text, file
contents, environment values or tokens.

## Clean uninstall and reinstall

```sh
codetypera2a uninstall            # dry run: lists everything it would delete
codetypera2a uninstall --yes      # delete it all, for good (no backups); --keep-binary keeps the binary
codetypera2a reinstall --yes      # same, keeps this binary, runs init --yes, then verifies a clean state
```

Written in Rust, no scripts. It deletes the agent and command files `init` installed in `~/.claude` and the opencode config dir
(only those template files and their `.bak-a2a` copies; agents and commands you wrote are never touched), the A2A pane, our MCP entries (`a2a` and the companions `init` added), `default_agent`, the Ollama providers, our
status line, hooks and plugin entries, the shell-rc block, both runtime homes with every database (the legacy
`~/.codetypera2a` too), the `a2a-status` tmux window, the dispatcher of each home being cleaned (`codetypera2a dispatcher`,
`oc dispatch`; only one a pid file of that home claims, and a dispatcher of any other home is reported and never stopped)
and, for `uninstall`, the binary and the `oc` link (also `cargo uninstall` / `brew uninstall`). The binary is removed only from
a cargo or Homebrew location (never a build folder or a copy you placed by hand), `oc` only when it is a link to that binary,
and a runtime home only when it is named `.codetypera2a`, is the legacy `<opencode dir>/a2a`, or holds our files. Your own entries in
`opencode.jsonc`, `~/.claude.json` and `settings.json` are kept, but those files are rewritten without comments.
`reinstall` ends with `verified: no dispatcher, no legacy database, the database is empty` (for this home), or lists what is not clean.

## Layout and state

```
agents/     agent templates installed by init
commands/   slash commands installed by init
plugins/    opencode TUI plugin (a2a tabs) installed by init; plugins/claude-a2a/ is the Claude Code pane mod
a2a/        PROTOCOL.md (installed)
src/hub/    MCP server (server.rs), SQLite state (db.rs), project identity, e2e test
src/dispatcher/  wakes sessions through the opencode v2 API
src/launcher/    `oc`
src/targets/     install targets: mod.rs (Claude Code, opencode, coming-soon list, detection),
                 convert.rs (opencode agent/command markdown to Claude Code), claude/ (installer),
                 settings.rs (status line and hooks), picker.rs (the `init` selection screen)
src/ollama.rs    Ollama discovery and the opencode provider entries `init` writes
src/stats_view.rs  `oc stats` and `oc stats --model` tables
```

State: `~/.codetypera2a/hub.db` (+ `.dispatcher.pid`, `.dispatcher.log`).
Env overrides: `A2A_DB`, `A2A_AGENT_DIR`, `A2A_POLICY`, `OPENCODE_BIN`, `DISPATCH_*`.

## Models

```sh
codetypera2a models                 # terminal UI: pick each agent's model from what opencode has
codetypera2a models --recommended   # apply the suggestions below without the UI
codetypera2a models --show          # print the table, change nothing
```

<p align="center">
  <img src="../images/codetyepra2a-models.png" alt="codetypera2a models: choose each agent's model from the models opencode has" width="100%">
</p>

`init` offers the same screen at the end (skip with `--no-models`; without a terminal it only prints
a hint). Keys: up/down move, `Enter` opens a filterable model list, `r` applies the recommendations,
`c` clears all overrides, `u` undoes, `s` saves, `q` quits. Choices are saved as `agents.<name>.model`
(`"provider/model"`, optional `#variant`) in `opencode.jsonc`, with a backup
(`opencode.jsonc.bak-a2a-models`); other settings are kept. A file with comments is not rewritten; the
snippet to add is printed instead. The dispatcher passes the agent's model when it opens a session
(a session keeps its own model and would otherwise ignore the agent's).

**Defaults.** Every agent template ships with the model of its role in its `model:` line (the table below),
so the agents work out of the box on GitHub Copilot. The screen shows each agent's real current model
(your `opencode.jsonc` override wins over the file's), marks one your opencode does not have in red, and
`init` prints which template models are missing on your machine. A choice you save overrides the file
and survives `init`.

**The table** (GitHub Copilot, token prices from the GitHub docs, USD per 1M tokens in/out, 2026-10;
for models you lack, the screen recommends the next best one you have, GitHub Copilot preferred):

| Tier                                                 | Agents                                                                                                                                                                                                                                     | opencode                                                                      | Claude Code | $ in / out  |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------- | ----------- | ----------- |
| Cheap: routing, running commands, summaries, lookups | `brain`, `test-runner`, `summarizer`, `doc-lookup`, `git-historian`, `pr-commenter`                                                                                                                                                        | `claude-haiku-5.5` (or `gpt-6-luna`)                                          | `haiku`     | 0.10 / 0.50 |
| Balanced: everyday coding, reviewing, design         | every other shipped agent (`orchestrator`, `plan`, `build`, `architect`, `mentor`, `code-debugger`, `code-reviewer`, `pr-reviewer`, `owasp-guardian`, `security-scanner`, the test, frontend and architecture agents, `playwright-tester`) | `claude-sonnet-5.6` (or `gpt-5.6-terra`)                                      | `sonnet`    | 2 / 10      |
| Deep: only agents you opt in                         | none by default                                                                                                                                                                                                                            | `claude-opus-5.6` (or `gpt-6.1-sol`), else the most expensive installed model | `opus`      | 4 / 20      |

A Claude Code subagent never gets `inherit`: it gets its tier's model, and `sonnet` when nothing else applies.

**Deep is opt-in.** No agent runs on the strongest model unless you ask:

```sh
codetypera2a models deep list                 # the agents on the deep list (from the file and from the environment)
codetypera2a models deep add architect plan   # shipped agents only; at most 32
codetypera2a models deep remove plan
A2A_DEEP_AGENTS=architect,plan                # the same list from the environment; it adds to the file, never removes
```

The list is `deep-agents.json` in the runtime home. A change applies at the next `codetypera2a init` (the Claude
subagent files get `opus`) or `codetypera2a models --recommended` (opencode gets the strongest installed model).

**When a preferred model is not installed.** opencode picks by price among the installed models that have a known
price: the cheapest for the cheap tier, the lower median for balanced, the most expensive for deep. If no installed
model has a known price, the agent file gets **no `model:` line** on purpose, so opencode uses its own default.
`init` and `models --recommended` rewrite the agent files this way (a model you chose and that is installed is kept),
and print a note for any `opencode.jsonc` override that names a model your opencode does not have.

Agents you add yourself get no recommendation; pick any model or leave opencode's default. The very
top models (`claude-fable-5.1`, `gpt-6-astra`: 10 / 50) are never recommended; pick them by hand where
the extra cost is worth it.

## Model policy

`a2a/model-policy.json` (used by `check-models`; `init` writes it to `<opencode config dir>/a2a/model-policy.json`)
allows every model above, in three tiers
(`cheap`, `sonnet`, `deep`), and anything else is "unknown". The agents listed in `readOnlyAgents`
(`brain`, `summarizer`, `doc-lookup`, `git-historian`, `test-runner`, `pr-commenter`) must stay on a
`cheap` model. A pick the policy does not allow is still saved; the screen warns and `check-models` flags
it. `init` does not overwrite an existing policy file (add `--force`): an older installed policy may still list `mentor`
as read-only, so `check-models` flags `mentor` (now on the balanced tier) until `init --force` refreshes it.

`codetypera2a init --policy-migrate [--dir <path>]` is a dry run: it names the file it works on (and says whether that is
the policy the hub reads, or warns that the hub reads another path) and lists what this release has that your policy
lacks. The policy is a security control, so nothing that could loosen or change behaviour is added by itself: with
`--yes` it backs the file up as `model-policy.json.bak-<UTC>` and adds only keys the guard does not read (for example
`smallDefault`). Entries of `allow`, `agentDefaults` and `reviewBy` the release has and you lack are listed as "not added"
(a deleted entry is NOT re-added, because a deletion cannot be told from a new entry) and are added only with
`--accept-new-models`; items of `denyPatterns`, `blocked` and `readOnlyAgents` the release has and you lack are listed
and appended only with `--accept-new-restrictions` (they only restrict, but they can block something you use). Your
values, your own entries and your key order are never changed; invalid JSON, a repeated key or a symlink is refused.
`doctor` WARNs, and plain `init` prints the exact command, while a release restriction is missing (an entry you removed
on purpose keeps that WARN: add it or accept it). `init --policy-rollback [--yes]` restores the newest backup byte for
byte (newest by stamp, then number) after backing the current file up, so a second `--policy-rollback --yes` undoes the
first; it warns when the restored file is not valid JSON, and at most 20 backups are kept (the oldest go first). Only
`smallDefault` is ever added by `--yes` alone; any other new top-level key is listed as "needs review" and needs
`--accept-new-models`. Restriction items are compared exactly (case and spaces count), so ` Summarizer` does not satisfy
`summarizer`. `A2A_POLICY` is used as written (a literal `~` is not expanded). A policy folder with more than 10,000 entries
is not pruned (nothing is deleted) and a rollback there is refused; symlinks and folders named like backups are counted and ignored.

## Security

- Sessions the dispatcher opens use **your opencode configuration and permissions** (for example an
  allow-all `bash` rule, which opencode lets a session inherit). There is no sandbox; agents run with whatever
  tools you give them.
- The `orchestrator`, `plan` and `architect` templates cannot edit project files. Plans go to `.opencode/plans/`
  or `~/.config/opencode/plans/`. Probes and reviews are read-only by instruction.
- Check the `tools:` and `permission:` blocks of any agent you add.
- Task messages are stored in a local SQLite file (`~/.codetypera2a/hub.db`): never put secrets in them.

## Caller identity

By default the hub trusts the `agent`/`from` argument of every call (one user, one machine). An opt-in layer signs the
primary agent's connection: with a `<runtime home>/auth/trusted-keys` file (lines `<id> <64 hex public key>`, at most 2
keys) the hub requires a signed credential for the orchestrator's task creation and requester actions and checks
`agent` against it for claim/update/heartbeat/cancel/replies. `codetypera2a identity status` is read-only: on/off, the
key ids, signing key file modes and whether the files are safe (never key bytes), exit 1 when one is unsafe; `doctor` has
an `identity` check (off is a PASS). The key list must be a regular file that others cannot write, in a private `auth/`
folder you own; anything else fails closed. Enabling is **not available yet** (4.0.x and 4.1.0): this release cannot mint the credential the orchestrator's hub needs, so with
a key list in place it could no longer create tasks. `codetypera2a init --identity` and `identity reissue <agent>` show
their plan (dry run) but `--yes` refuses until per-agent credentials (unit U6) exist; nothing is written. If a key list
exists from an earlier build, `identity status` and `doctor` warn loudly and `identity disable --yes` removes it (moves
it aside; a missing list means the legacy open mode, so deleting or renaming it, which a process of yours can do, also
turns identity off). It does **not**
defend against another process of the same user that can read your runtime home or open the database, and assignees
still run with legacy trust (see `a2a/PROTOCOL.md`, Known limits).

**Authenticated assignment (opt-in).** Create `<runtime home>/auth/trusted-keys` (`<kid> <hex Ed25519 public key>`,
at most two keys) and only an orchestrator holding a signed, short-lived credential can create tasks or reply and
cancel as the requester; the runtime passes it as a one-shot 0600 file in `A2A_CREDENTIAL_FILE`. Without the file
nothing changes; with it and no valid credential, task creation is denied. Anyone who can delete that file or change
the runtime home can switch it off, so keep both private.

**Local commands are not gated.** `oc cancel`, `oc retry` and the other `oc` commands open the hub database
in-process, not through an MCP connection, so the trusted-keys check does not apply to them: `oc retry` acts as the
task's requester. They need what writing the database needs anyway. Without a terminal (a script) `oc retry` and
`oc cancel` do not ask before acting.
