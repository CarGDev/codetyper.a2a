<!-- markdownlint-disable-next-line MD041 -->

<a id="top"></a>

<div align="center">

<img src="images/a2a_banner.png" alt="codetyper.a2a banner" width="100%">

<img src="images/a2a_logo.png" alt="codetyper.a2a logo" width="120">

<h1>codetyper.a2a</h1>

<p><strong>An agent-to-agent hub for opencode v2: every agent in its own tab, one orchestrator in charge.</strong></p>

<p>
<a href="https://github.com/CarGDev/codetyper.a2a/releases"><img src="https://img.shields.io/github/v/release/CarGDev/codetyper.a2a?style=for-the-badge&label=release" alt="Latest release"></a>
<img src="https://img.shields.io/badge/version-4.1.0-2ac3de?style=for-the-badge" alt="Version 4.1.0">
<img src="https://img.shields.io/badge/Rust-1.89%2B-f74c00?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 1.89+">
<img src="https://img.shields.io/badge/macOS%20%C2%B7%20Linux-7aa2f7?style=for-the-badge" alt="Platform">
<a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-blue.svg?style=for-the-badge" alt="License: Apache 2.0"></a>
</p>

<p>
<a href="#use"><strong>Use</strong></a> &bull;
<a href="#install"><strong>Install</strong></a> &bull;
<a href="a2a/PROTOCOL.md"><strong>Protocol</strong></a> &bull;
<a href="CHANGELOG.md"><strong>Changelog</strong></a> &bull;
<a href="https://cargdev.io/"><strong>Website</strong></a> &bull;
<a href="https://cargdev.io/blog"><strong>Blog</strong></a>
</p>

<br/>

<p>
Your agents work one at a time and report only to you. A single long session carries everything,
forgets it on compaction, and has no second opinion.
<strong>codetyper.a2a gives each agent its own session, a task board to talk through, and a dispatcher
that wakes the right one.</strong> An orchestrator plans, routes and delegates; the result comes back
to the session that asked. One Rust binary, no Node.
</p>

<sub><strong>WORKS WITH</strong> <a href="https://opencode.ai">opencode v2</a> &middot; speaks the task model of the
<a href="https://github.com/a2aproject/A2A">Agent2Agent (A2A) protocol</a> &middot; macOS and Linux &middot; needs tmux</sub>

</div>

---

## Use

<p align="center">
  <img src="images/oc-running.gif" alt="opencode running with a2a: the orchestrator sends tasks, agents open as tabs, the status tab follows along" width="100%">
</p>

Start a tmux session first (a2a needs tmux: one tab per agent, and `oc` refuses to start outside it), then run opencode in it:

```sh
tmux
opencode        # or: oc
```

Whenever opencode starts, the tabs plugin runs `oc ensure`, which starts the dispatcher and a detached `a2a-status` tab.
opencode opens on the `orchestrator`. Ask it for something; it plans, routes, sends tasks and ends its turn. Each
assignee gets its own tab, and the orchestrator's tab is woken with the result. Switch tabs with `Ctrl+Tab`.

A dispatcher started outside tmux opens the window of a Claude Code turn next to a live Claude Code pane of the same
project (its own pane counts only when it is in that project); without one it logs the reason (`oc watch`). If opencode tasks run as Claude Code after the opencode service
was started from inside Claude Code, quit opencode, run `oc stop`, stop that service and run `oc` from a clean pane.

Common commands (every command and flag is in [docs/REFERENCE.md](docs/REFERENCE.md#commands)):

| Command                   | What it does                                                                        |
| ------------------------- | ----------------------------------------------------------------------------------- |
| `oc status`               | dispatcher state, running sessions, open tasks, results waiting                     |
| `oc graph`                | live graph of agents, sessions, tasks and attachments (mouse, search, `?` for keys) |
| `oc watch`                | live view of the dispatcher log                                                     |
| `oc trace <task>`         | timeline of one task: sender, claim, delivery, state changes                        |
| `oc stats`                | tokens, cost and duration per agent (`--model` per model)                           |
| `oc answer <task> <text>` | reply to a task that waits for you (`input-required`)                               |
| `oc retry <task>`         | retry a stuck or lease-expired task (id or 8-char prefix)                           |
| `oc cancel`               | cancel open tasks and interrupt the turns working on them                           |
| `oc ensure`               | start the dispatcher and the status tab without opencode                            |
| `oc stop`                 | stop this home's dispatchers                                                        |
| `codetypera2a init`       | install or refresh agents, commands, plugins and MCP entries                        |
| `codetypera2a doctor`     | read-only health check                                                              |
| `codetypera2a --version`  | print the version                                                                   |

## How a task travels

<p align="center">
  <img src="images/a2a_flow.jpeg" alt="Flow of a task: user, orchestrator, dispatcher, hub, specialist agents and back" width="100%">
</p>

A task has an id, a `contextId`, messages and a state (`submitted`, `working`, `input-required`, `completed`,
`failed`), as in the [A2A protocol](https://github.com/a2aproject/A2A). The hub keeps them in SQLite and exposes
them to agents as MCP tools (`a2a_*`). This is the local, opencode-native version of that model, not the A2A wire protocol.

- **Leases.** A claimed task has a lease. The dispatcher renews it while the agent's turn runs, so a dispatched agent
  spends no call on heartbeats; a silent agent's task is sent once more and then fails with `lease expired`. A
  question (`input-required`) is never timed out.
- **Questions.** A worker asks through its task, never in its own tab; the orchestrator is woken and always pops the
  question up for you. You answer in your own words: no task id, option number or command. A task
  may ask twice (`A2A_MAX_QUESTIONS`), a trivial one once, and then has to assume a safe default or fail.
- **Graph view.** `oc graph` shows agents, sessions, tasks and their attachments as a live graph of dots in the
  terminal, with mouse, search and an attachment reader ([docs/REFERENCE.md](docs/REFERENCE.md#the-graph-view)).
- **Task size.** A task sent as `trivial` or `small` is its own approved task: one implementer, no plan, design or
  tasks documents.
- **Pending results.** A result is never dropped because nobody is listening: it waits in the hub until a
  requester session exists, then is delivered exactly once.
- **The harness remembers, the model reasons.** A worker asks the hub what it is working on
  (`a2a_get_current_task`) and reports a typed result (`a2a_report_task_result`); the hub routes it to whoever asked.
  A question is a record with options and an authority (`a2a_ask_question`, `a2a_answer_question`), not a line in
  a chat. `codetypera2a questions` shows what is pending, `codetypera2a metrics` what happened.
- **Done means verified.** Give a task acceptance criteria and a completed result waits in `verifying` until
  somebody other than its assignee settles each one (`a2a_verify_task`); a failed criterion sends it back for a
  bounded repair. `a2a_create_checkpoint` lets the next session resume where the last one stopped.
- **Recovery without rebuilding.** A failed task is retried or reassigned in place (`a2a_retry_task`,
  `a2a_reassign_task`): same task, brief, requirements and history, a new execution attempt, a bounded budget.
  A task can name the capabilities it needs (`requiredCapabilities`), and a reported mismatch goes to an agent
  known to have them. The design and its limits: [docs/orchestration/](docs/orchestration/README.md).
- **Budgets.** Each task gets 3 dispatch attempts; when they are spent it becomes `input-required` with a
  `dead_letter:` message, and your reply renews the budget.

The lease, budget and pending-result rules, with their environment variables, are in
[docs/REFERENCE.md](docs/REFERENCE.md#leases-and-delivery). The harness design is in
[docs/REFERENCE.md](docs/REFERENCE.md#harness-engineering).

## Install

The full guide, with every MCP server, is [docs/INSTALL.md](docs/INSTALL.md). The short version:

- macOS or Linux, [opencode](https://opencode.ai) v2 or [Claude Code](https://code.claude.com), and `tmux`
  (`brew install tmux`). Building from source needs Rust 1.89 or newer (`brew install rust` or
  [rustup](https://rustup.rs)); SQLite is bundled.

```sh
brew install CarGDev/codetypera2a/codetypera2a      # Option A: Homebrew (the tap builds it)
codetypera2a --version                                # codetypera2a 4.1.0
```

```sh
git clone https://git.cargdev.io/CarGDev/codetyper.a2a.git     # Option B: from source
cd codetyper.a2a
cargo install --path . --force                                  # into ~/.cargo/bin
```

Then run `codetypera2a init --shell` (installs the agents, commands, plugin and the MCP entries `a2a`, `codegraph`,
`context7`, `engram`, `playwright`; `--shell` adds `alias opencode='oc'`), restart opencode, and check with `oc status`
and `codetypera2a doctor`. `init` is safe to re-run; `codetypera2a update` refreshes only the markdown after an upgrade.
Leases default to 60 s (`DISPATCH_LEASE_SECS`).

For Claude Code, `init` opens a picker and sets up the agents, commands, `CLAUDE.md`, MCP servers, a footer status
line and the A2A pane. See [INSTALL.md section 4c](docs/INSTALL.md#4c-claude-code).

Preview any change first with `codetypera2a init --diff` (it writes nothing). Upgrading an older policy file:
`codetypera2a init --policy-migrate` is a dry run, and `--yes` applies it. VS Code (Copilot Chat) is a separate target:
`codetypera2a init --vscode` (dry run without `--yes`), see [INSTALL.md section 10](docs/INSTALL.md#10-vs-code-and-other-targets).

## Choosing models

```sh
codetypera2a models                 # terminal UI: pick each agent's model from what opencode has
codetypera2a models --recommended   # apply the suggested models without the UI
codetypera2a models --show          # print the table, change nothing
```

Every agent template ships with a recommended model for its role (cheap, balanced or deep tier), so the agents
work out of the box. Your choices are saved in `opencode.jsonc` and survive `init`
(shipped files you edited are replaced after a `<file>.bak-<UTC>` backup).

No agent runs on the strongest (deep) model unless you opt it in with `codetypera2a models deep add <agent>` or
`A2A_DEEP_AGENTS`. When no priced model is installed, the agent file gets no `model:` line and opencode uses its
default. Tiers, the policy file and the details are in [docs/REFERENCE.md](docs/REFERENCE.md#models).

## Security

- Dispatched sessions use **your opencode configuration and permissions**; there is no sandbox.
- Keep agents least-privilege (check the `tools:` and `permission:` blocks of any agent you add). The opt-in
  caller identity layer is described in [docs/REFERENCE.md](docs/REFERENCE.md#caller-identity), and the full
  [security notes](docs/REFERENCE.md#security) are there too.
- Task messages live in a local SQLite file (`~/.codetypera2a/hub.db`): never put secrets in them.

See [SECURITY.md](SECURITY.md) to report a vulnerability privately.

## Documentation

| Document                                 | What it covers                                                                                                 |
| ---------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| [docs/INSTALL.md](docs/INSTALL.md)       | Requirements, `init` flags, every MCP server, Claude Code, the A2A pane, Ollama, VS Code, upgrade and removal  |
| [docs/REFERENCE.md](docs/REFERENCE.md)   | Full command table, stats, leases and delivery, headless Claude turns, doctor, layout, models, caller identity |
| [a2a/PROTOCOL.md](a2a/PROTOCOL.md)       | The task protocol the agents follow                                                                            |
| [CHANGELOG.md](CHANGELOG.md)             | What changed, release by release                                                                               |
| [CONTRIBUTING.md](CONTRIBUTING.md)       | Setup, tests and conventions                                                                                   |
| [SECURITY.md](SECURITY.md)               | Reporting a vulnerability privately                                                                            |
| [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) | Community standards                                                                                            |

## Contributing

Contributions are welcome: bug reports, agent templates, tests and docs. Start with
[CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).

## Community

- Issues and ideas: <https://github.com/CarGDev/codetyper.a2a/issues>
- Questions and security reports: [carlos@cargdev.io](mailto:carlos@cargdev.io)
- Articles and notes: <https://cargdev.io/blog>

## About the author

<table>
<tr>
<td width="140" valign="top">
<img src="https://cargdev.io/cargdevpage/image/real_carlos.jpeg" width="120" alt="Carlos Gutierrez">
</td>
<td valign="top">

Built by [Carlos Gutierrez](https://cargdev.io/) (CarGDev), senior software engineer and AI enthusiast.
He builds tools around coding agents (codetyper for Neovim, this hub for opencode) and writes about it on
his [blog](https://cargdev.io/blog).

</td>
</tr>
</table>

<div align="center">

<a href="https://cargdev.io/"><img src="https://img.shields.io/badge/Website-cargdev.io-2ac3de?style=for-the-badge&logo=googlechrome&logoColor=white" alt="Website"></a>
<a href="https://cargdev.io/blog"><img src="https://img.shields.io/badge/Blog-cargdev.io%2Fblog-bb9af7?style=for-the-badge" alt="Blog"></a>
<a href="https://github.com/CarGDev"><img src="https://img.shields.io/badge/GitHub-CarGDev-181717?style=for-the-badge&logo=github&logoColor=white" alt="GitHub"></a>
<a href="mailto:carlos@cargdev.io"><img src="https://img.shields.io/badge/Email-carlos%40cargdev.io-7aa2f7?style=for-the-badge&logo=maildotru&logoColor=white" alt="Email"></a>

</div>

## License

[Apache License 2.0](LICENSE). Copyright 2026 Carlos Gutierrez. See [NOTICE](NOTICE).

<div align="center"><a href="#top">Back to top</a></div>
