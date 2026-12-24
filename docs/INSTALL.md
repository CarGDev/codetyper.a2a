# Installing codetypera2a

One guide for the binary and every MCP server it uses. Commands here exist in this release; versions are `4.0.x`.

## 1. What you get

This tool lets a team of AI agents hand work to each other, in opencode or Claude Code, through a small local hub.
Each agent runs in its own session and results come back to the session that asked.

| Component     | What it is                                                                                                  |
| ------------- | ----------------------------------------------------------------------------------------------------------- |
| `a2a` hub     | An MCP server (`codetypera2a hub`) that stores tasks, messages and leases in a local SQLite file            |
| dispatcher    | A background process that wakes the agent that has work; started by the hub or by `oc`                      |
| `oc` launcher | `oc` runs opencode with the dispatcher alongside (`oc status`, `oc stop`, `oc continue`, ...)               |
| panels plugin | The opencode plugin that opens one tab per agent                                                            |
| agents        | 22 agent templates (`orchestrator`, `brain`, `plan`, `architect`, `build`, ...)                             |
| commands      | Slash commands `/plan-new`, `/plan-continue`, `/plan-status`, `/a2a-answer`, `/a2a-continue`, `/a2a-cancel` |

## 2. Requirements

| Need           | Detail                                                                                                  |
| -------------- | ------------------------------------------------------------------------------------------------------- |
| OS             | macOS or Linux (Windows is not supported)                                                               |
| Rust           | Rust 1.89 or newer (edition 2024) to build from source; Homebrew installs it for you. SQLite is bundled |
| tmux           | Required by opencode mode: one tab per agent and the `a2a-status` window. `brew install tmux`           |
| opencode       | v2 (developed against 2.0.32), `opencode --version`                                                     |
| Claude Code    | Optional, instead of or next to opencode (tested with 2.1.310)                                          |
| node and `npx` | Needed for `playwright` and for `npx ctx7 setup`                                                        |
| Homebrew       | Optional; the easiest install on macOS and Linux                                                        |

## 3. Install the binary

Pick one.

```sh
# Homebrew (builds from the tap; no cargo needed)
brew install CarGDev/codetypera2a/codetypera2a

# From a clone
git clone https://git.cargdev.io/CarGDev/codetyper.a2a.git
cd codetyper.a2a
cargo install --path . --force

# Without cloning
cargo install --git https://git.cargdev.io/CarGDev/codetyper.a2a.git --force
```

Check it: `codetypera2a --version`. With cargo, `~/.cargo/bin` must be on your `PATH`. If you used cargo before and
now use Homebrew, run `cargo uninstall codetypera2a` first so the old binary does not shadow the new one.

## 4. Run init

```sh
codetypera2a init
```

On a terminal `init` shows a screen listing the tools it knows (space toggles, `a` all, enter confirms, esc cancels).
Without a terminal, or with `--yes`, it sets up the tools it detects (opencode when it finds none).

| Flag                                | Effect                                                                                                     |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `--opencode` / `--claude` / `--all` | Skip the screen and set up that tool (or both)                                                             |
| `--yes`                             | No screen: use the detected tools                                                                          |
| `--shell`                           | Also add `alias opencode='oc'` to your shell rc file (optional)                                            |
| `--tools`                           | First run the companions' own opencode setup (`engram setup opencode`, `codegraph install`) when installed |
| `--no-link`                         | Do not create the `oc` symlink next to the binary                                                          |
| `--dir <path>`                      | Use another opencode config folder (`$OPENCODE_CONFIG_DIR` works too)                                      |
| `--claude-dir <path>`               | Use another Claude Code config folder (start Claude Code with `CLAUDE_CONFIG_DIR` set to it)               |
| `--no-default-agent`                | Do not make the orchestrator the default agent (section 8)                                                 |
| `--no-models`                       | Skip the model check and the model-choice screen                                                           |
| `--md-only`                         | Refresh only the agent, command and protocol markdown (same as the `update` command)                       |
| `--force`                           | Also replace `a2a/model-policy.json` (everything else shipped is replaced by plain `init` too)             |

**opencode** writes to `~/.config/opencode`: `agents/`, `commands/`, the plugin under `plugins/`, `a2a/PROTOCOL.md`,
`a2a/model-policy.json`, `a2a/codetypera2a.path`, and the MCP entries in `opencode.jsonc`. Every shipped file that
differs and the `a2a` MCP entry are brought to this release after a `<file>.bak-<UTC>` copy; `model-policy.json` only
with `--force`. Chosen models stay (saved in `opencode.jsonc`, else the agent file's own `model:` line); other MCP
entries and files that are not shipped are never touched.

**Claude Code** writes to `~/.claude`: converted `agents/`, `commands/`, a lean `CLAUDE.md`, the skills (one per agent
plus `rdd-review`), `settings.json` (status line and four hooks, only when absent; backup `settings.json.bak-a2a`)
and the MCP servers in `~/.claude.json` (backup `~/.claude.json.bak-<UTC>`). `init` remembers what it wrote in `.a2a-manifest.json`.

`init` itself has no dry run (it writes as soon as you run it); `uninstall` and `reinstall` do (section 11). To see what
`init` would change first, run `codetypera2a init --diff` with the same target flags: it prints, per file, create / update /
keep-edited / unchanged / refuse with a short diff, and for `opencode.jsonc` and `~/.claude.json` only the names of the keys
that would change, never values. It writes nothing (not even a folder), runs no tool setup and no `claude plugin` command,
exits 1 when the plan has a refusal and 2 on a usage error (`--diff --yes` included). Parts it cannot predict (skills,
agent models you did not save yet, the `oc` link, `--shell`, `--tools`, `CLAUDE.md`, `settings.json` keys, the plugin registration) are
listed as "not previewed". Every printed key or text line is cleaned of control characters, and a key that looks like a
token is shown as "(redacted key)". A config or agent file that is a symlink (stow, chezmoi) is refused by `--diff` with the
class of its target ("a symlink to a file inside/outside the config folder", never a name), because plain `init` would write
through it: replace the link by a real file, or run `init` knowing that. Models you saved with `models` are applied
before comparing, so they are not shown as edits.

### 4b. opencode plugins

`init --opencode` writes `plugins/agent-capabilities` into the opencode config dir, installs its runtime
dependencies there (`npm ci --omit=dev`, falling back to `bun install --frozen-lockfile --production`) and adds its
absolute path to the `plugins` array of `opencode.jsonc` (a backup is kept as `opencode.jsonc.bak-a2a`). The
dependencies are not part of the binary; `init` installs them with the package manager. The plugin is registered only
after all its runtime packages (`@opentui/core`, `@opentui/solid`, `solid-js`) are present. When both package managers
fail, the files stay, nothing is registered and `init` prints the command to run by hand (`cd <plugin dir> && npm ci
--omit=dev`), then run `init` again. A file with comments is not rewritten; the snippet to add is printed. Re-running
`init` installs nothing when the dependencies are present.

### 4c. Claude Code

`init` can set up [Claude Code](https://code.claude.com) too. On a terminal it opens a screen that lists
the tools it knows, marks the ones it found and lets you pick (space toggles, `a` all, enter confirms,
esc cancels); tools it cannot set up yet are listed as "coming soon":

```text
Which agents should it set up?

› ■ Claude Code (detected) — global only
  ■ opencode (detected) — global only
  □ Codex CLI (coming soon)
  □ Cursor (coming soon)
  ...
```

`codetypera2a init` is the one command: whatever you pick (or it detects with `--yes` or without a terminal; opencode
when it finds none) is set up completely, with nothing left to run by hand. `--claude` or `--opencode` limit it to
one tool and give the same result as picking only that tool on the screen; `--all` does both.

| For Claude Code it installs                                                                                                                                     | Where                                                                                                                                                                                                               |
| --------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| the agents, converted (`agents/`)                                                                                                                               | `~/.claude/agents/<name>.md` (model tier, tool list and color translated; `mode`, `steps` and `permission` have no Claude Code equivalent and are dropped)                                                          |
| a lean `CLAUDE.md` (about 3 kB: authorization, blocking choices, A2A coordination and reports, RDD pointer, Engram, safety, language)                           | `~/.claude/CLAUDE.md`. A differing file (yours, edited or managed by gentle-ai) is replaced after a backup `CLAUDE.md.bak-<UTC timestamp>`; a symlink is never replaced. `uninstall` removes it only when unchanged |
| the `rdd-review` skill (about 3 kB, loaded on demand when a gentle-ai review is due; also installed for opencode under `~/.config/opencode/skills/rdd-review/`) | `~/.claude/skills/rdd-review/SKILL.md`, with the same backup rules as `CLAUDE.md`, in opencode too. `uninstall` removes only unchanged copies (and the folder when empty); skills of yours are never touched        |
| one skill per shipped agent (22, from `templates/skills/<agent>/`: its purpose, when to use it, its workflow); each agent file names it under `skills:`         | `~/.claude/skills/<agent>/SKILL.md` and `~/.config/opencode/skills/<agent>/SKILL.md`, with the same backup and uninstall rules as `rdd-review`                                                                      |
| slash commands, converted (`commands/`)                                                                                                                         | `~/.claude/commands/` (`/plan-new`, `/plan-continue`, `/plan-status`, `/a2a-answer`, `/a2a-continue`, `/a2a-cancel`; opencode's `agent:` becomes "delegate to that subagent")                                       |
| MCP servers `a2a`, `codegraph`, `context7`, `engram`, `playwright`                                                                                              | `~/.claude.json` (`mcpServers`, the user scope `claude mcp add --scope user` writes; backup `~/.claude.json.bak-<UTC>`; `a2a` is replaced by this release's entry, other existing entries are never overwritten)    |
| a footer status line and four hooks (`SubagentStart`, `SubagentStop`, `UserPromptSubmit`, `SessionStart`)                                                       | `~/.claude/settings.json` (`statusLine`, `hooks`; backup `settings.json.bak-a2a`; only added when absent, your own status line and hooks are kept)                                                                  |

The footer reads like `a2a ● · 2 tasks: orchestrator>coder, coder>tester · 1 subagent: Explore`: whether the
dispatcher is up, the hub tasks in flight (from/to) and the subagents Claude Code is running right now. It is
`oc statusline`, a single fast line that reads the hub read-only and exits 0 whatever it is given; the two hooks
run `oc statusline --hook start|stop`, which keep one small file per running subagent in
`~/.codetypera2a/statusline-subagents/` (entries older than 10 minutes are ignored). To turn it off, remove
the `statusLine` key and the four `oc statusline` hooks from `settings.json`; `init` re-adds them on its next run
unless you already have a status line of your own. A hook or status line of ours whose binary path is gone (the
binary moved) is repaired on the next run; yours are never touched.

**Re-running is safe and also an upgrade.** A missing file is written and a differing shipped one is copied to
`<file>.bak-<UTC>`, replaced and named in the output; an agent's model line is kept (the `models deep` list wins).
An up-to-date install writes 0 files. `<claude dir>/.a2a-manifest.json` records what `init` wrote.

It is the same source files as for opencode, so there is nothing extra to maintain. `--claude-dir <path>`
or `$CLAUDE_CONFIG_DIR` target another config dir (its MCP file is then `<dir>/.claude.json`, which
Claude Code reads when started with `CLAUDE_CONFIG_DIR=<dir>`). `codetypera2a update --claude` refreshes
the converted markdown by the same rules.

**Default agent.** Claude Code starts on the orchestrator by itself: `init` writes `"agent": "orchestrator"` to
`<claude dir>/settings.json` (user scope, every project) when the file has no `agent` key and
`agents/orchestrator.md` is installed. An `agent` you already set is kept (init prints a note); a project's
`.claude/settings.json` or `claude --agent <name>` still wins. `init --no-default-agent` skips it; to undo it,
delete the `agent` line (the original file is saved as `settings.json.bak-a2a`).

Check it: `claude mcp list` shows `a2a`, and a new `claude` session opens on the orchestrator (its stream-json
init event lists only the orchestrator's tools). Every agent also works as a subagent of any Claude Code session.

To run agents headless in Claude Code (`DISPATCH_BACKEND=claude`), and for the known limits of the Claude Code
integration, see [REFERENCE.md](REFERENCE.md#headless-claude-turns).

### 4d. The A2A pane (Claude Code)

`init --claude` also writes a Claude Code "mod" (a plugin of function hooks, `plugins/claude-a2a/` in this repo,
plugin name `a2a-pane`) into a local marketplace folder, `~/.claude/a2a-marketplace/` (or `<dir>/a2a-marketplace/`
for `--claude-dir` / `$CLAUDE_CONFIG_DIR`). Once enabled it polls `oc status --json` and `oc messages --json` every
second and shows:

- the dispatcher dot, then one row per task (`? 1a2b3c4d orchestrator -> code-reviewer input-required`, coloured by
  state) with the last three messages of that task under it, then a live log tail of its running headless Claude turn
  (as many lines as fit, at least 10; tokens redacted; opencode runs write no log);
- for every task that waits for you, a highlighted "Waiting for you" block with the question, one button per numbered
  option (press it to run `oc answer <task> <option>`), and an input to type your own answer;
- `/a2a` opens or closes the pane; `/a2a compact` hides the log lines and `/a2a verbose` (the default) shows them.

The pane docks beside the chat from about 110 to 144 columns; below that, or while it is closed, a one-line band
above the prompt (`a2a ● 2 open · 1 waiting: 1a2b3c4d code-reviewer: Which branch?`) takes its place, and the footer
status line is unchanged. In a terminal that is too narrow `/a2a` still opens it inline.

`init` also runs `claude plugin marketplace add` and `claude plugin install a2a-pane@codetypera2a --scope user
--config exe=<binary>` itself (against the same config dir: `CLAUDE_CONFIG_DIR` is passed to the child), skipping a
step that is already done and running `claude plugin update` when the pane version changed. If `claude` is missing or a
step fails, `init` prints one failure line with the exact commands and carries on. Restart Claude Code to see the pane.
`exe` is the binary the mod runs (`<exe> oc status --json`); change it later in `/config` (plugin `a2a-pane`).

**tmux.** Inside tmux, Claude Code behaves like opencode with its tabs plugin. A `SessionStart` hook
(`oc statusline --hook ensure`) starts the dispatcher and opens the detached `a2a-status` window when a session
starts; it prints nothing, returns at once and does nothing outside tmux. With `DISPATCH_BACKEND=claude`, each agent
the dispatcher wakes also gets a tmux window named after it that follows the turn live (`oc follow`, fed by
`<db>.claude-runs/<session>.log`); `DISPATCH_AUTO_OPEN=0` turns the windows off, and closing one never cancels the turn
(`oc cancel` does).

To remove the pane: `claude plugin uninstall a2a-pane@codetypera2a`, `claude plugin marketplace remove codetypera2a`,
then delete `~/.claude/a2a-marketplace`. Remove the `SessionStart` hook from `settings.json` to stop the automatic
dispatcher start.

### 4e. Ollama models (opencode)

`init` looks for Ollama models and adds them to `opencode.jsonc` as providers, so they show in `opencode models` and in
`codetypera2a models`:

```sh
codetypera2a init --opencode --ollama-url http://100.99.194.92   # also check this host (repeatable)
codetypera2a init --no-ollama                                    # skip the discovery
```

- Checked on every `init`: the local Ollama (`http://127.0.0.1:11434`), `$OLLAMA_HOST`, and every host given with
  `--ollama-url`. Hosts from the flag are remembered in `<config>/a2a/ollama.json`, so later runs re-check them without
  the flag. A URL without a port is tried as given, then on `:11434`.
- Only read-only calls are made: `GET /api/tags` and `POST /api/show` (the model name), with a 2 s connect and 5 s total
  timeout. An unreachable host is one line in the output; `init` goes on. `curl` must be on `PATH`.
- Each host becomes one provider: `ollama` for this machine, `ollama-<host>` for the rest (for example
  `ollama-100-99-194-92`), with `@ai-sdk/openai-compatible`, `options.baseURL = <host>/v1`, zero cost and the context
  length from `/api/show`. Only models that report the `tools` capability are added (agents need tool calls); embedding
  models are listed in the output but not added.
- Safe edits: existing provider entries and models you edited are kept (missing models are added), a changed file is first
  copied to `opencode.jsonc.bak-a2a-ollama`, a second run changes nothing, and a file with comments is not rewritten (the
  snippet is printed). `init --md-only` / `update` never touch `opencode.jsonc`.
- Claude Code cannot take arbitrary providers, so this is opencode only. Check the provider with
  `opencode models --standalone | grep ollama`.

## 5. Every MCP server

`init` registers these five. `a2a` is required; the others are optional companions.

| Server       | Purpose                       | Used by                                                                                                                                                                                                                                    | Install                                         | Registered as                         | Check                                                     |
| ------------ | ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------- | ------------------------------------- | --------------------------------------------------------- |
| `a2a`        | Task hub, messages, leases    | every agent                                                                                                                                                                                                                                | comes with the binary                           | local `[codetypera2a, hub]`           | `a2a_list_agents` in a session                            |
| `codegraph`  | Code index and call paths     | orchestrator, brain, mentor, plan, architect, build, code-debugger, api-design-architect, react-frontend-expert, typescript-mcp-expert, software-architecture-expert, test-case-generator, owasp-guardian, security-scanner, code-reviewer | install script or npm (section 6)               | local `codegraph serve --mcp`         | `codegraph --version`, then `codegraph init` in a project |
| `engram`     | Memory that survives sessions | orchestrator, brain, mentor, plan                                                                                                                                                                                                          | `brew install gentleman-programming/tap/engram` | local `engram mcp --tools=agent`      | `engram --version`                                        |
| `context7`   | Up-to-date library docs       | plan, architect, build, code-debugger, api-design-architect, react-frontend-expert, typescript-mcp-expert, software-architecture-expert, test-case-generator, playwright-tester, doc-lookup                                                | remote, nothing to install                      | remote `https://mcp.context7.com/mcp` | ask an agent for a library's docs                         |
| `playwright` | Browser automation            | agents with browser tools (templates enable it)                                                                                                                                                                                            | `npx` fetches it                                | local `npx -y @playwright/mcp@latest` | needs `node` and `npx` on `PATH`                          |

The "Used by" column follows `src/targets/companions.rs`: every other agent (for example `pr-reviewer`, `test-runner`,
`git-historian`, `summarizer`) gets none of the three, and an agent you add yourself keeps all three.

**Shapes.** opencode keeps them in `opencode.jsonc` under `mcp.servers` (`type: local` with a `command` array, or
`type: remote` with a `url`). Claude Code keeps them in `~/.claude.json` under `mcpServers`.

**Cost.** Each tool list is added to every turn of an agent that has it. Rough, estimated sizes (an estimate from the
tool catalog, not a measurement): engram about 5,000 tokens, codegraph about 1,800, context7 about 900 per turn. That is why
the table above gives each agent only the companions its job needs; headless Claude turns also get a minimal MCP file
with just those servers. `oc stats --model` shows real usage.

## 6. Each companion

**engram** (memory)

```sh
brew install gentleman-programming/tap/engram
engram setup opencode
```

**codegraph** (code index)

```sh
curl -fsSL https://raw.githubusercontent.com/colbymchenry/codegraph/main/install.sh | sh
# or: npm i -g @colbymchenry/codegraph
codegraph install          # once
codegraph init             # once in each project you want indexed
```

**context7** works as configured (remote URL). For an API key and skill: `npx ctx7 setup --opencode`.

**playwright** needs nothing installed: the entry runs `npx -y @playwright/mcp@latest` on demand.

`codetypera2a init --tools` runs the `engram` and `codegraph` setups for you when those programs are installed;
`init` also prints the exact next step for anything missing.

## 7. First run and check

Restart opencode (or run `opencode reload`); it opens on the orchestrator and the a2a MCP server starts the
dispatcher. Then:

```sh
oc status                  # dispatcher state, sessions, open tasks, blocked tasks, dead letters
codetypera2a doctor        # read-only health check: PASS/WARN/FAIL per check, exit 1 only on FAIL
codetypera2a doctor --json # the same as JSON
codetypera2a doctor --workspace <dir>  # also check VS Code (agents, manifest, a2a MCP entry) in that folder
```

`doctor` also checks tmux, the `opencode` and `claude` programs and their a2a MCP registration, installed agent files
(current, stale or edited), the model policy, byte budgets, `default_agent` and the slash commands. Those extra checks
are at most a WARN, with the fix in the line; it never changes a file.

Inside a session, ask the agent to call `a2a_list_agents`: it lists the registered agents.

## 8. Default agent

`init` sets `default_agent` to `orchestrator` in `opencode.jsonc` (and Claude Code starts on the orchestrator) unless
you pass `--no-default-agent`. A `default_agent` you already had is replaced and `init` says what it was. To change
it later, edit `default_agent` in `opencode.jsonc`, or start Claude Code with `claude --agent <name>`.

## 8b. Token meter (opencode only)

`codetypera2a usage` is a read-only meter of the tokens opencode reported for one provider this cycle (not Copilot billing
credits). It is off by default; turn it on with `codetypera2a usage --set enabled=true --set budget=30000` (settings live in
`<runtime-home>/usage.json`, the ledger in `<runtime-home>/usage/`). `usage --json` prints a stable object for scripts. The dispatcher feeds the ledger from the hub's live opencode sessions only; usage a session had before the meter first saw it is not counted. The opencode footer (the same line as the a2a status) appends the meter after `·`, refreshed every 30 s (one `usage --json` call at a time, 3 s timeout; the last good value is kept for 5 minutes, then hidden); it shows tokens, never credits.

## 8c. Caller identity (opt-in)

Off by default. `codetypera2a identity status` shows whether `<runtime home>/auth/trusted-keys` exists, the key ids and
the file modes (read-only, no key bytes); `codetypera2a doctor` reports the same as its `identity` check. The list must be
a regular file that group and others cannot write, inside a private `auth/` folder owned by you; otherwise the hub
refuses every credential. Enabling is not available in 4.0.x: the release cannot yet mint the credential the orchestrator needs, so `init --identity
--yes` and `identity reissue --yes` refuse (the dry runs still print the plan) until per-agent credentials (U6). If a list
already exists, `identity status`/`doctor` warn and `identity disable --yes` moves it aside (legacy open mode returns; that
is a fail-open window by design).

## 9. Leases, retries and environment variables

A claimed task has a lease. The dispatcher renews it while the agent's turn runs; an agent that picked a task up itself calls `a2a_heartbeat_task` about every 15 s. When the lease runs out the dispatcher
sends the task once more and then fails it with `lease expired`. Set these in the environment the dispatcher starts in:

| Variable                                       | Meaning                                                                                 |
| ---------------------------------------------- | --------------------------------------------------------------------------------------- |
| `DISPATCH_LEASE_SECS`                          | Lease length in seconds; default 60; `0` only turns the sweep off                       |
| `DISPATCH_LEASE_MAX_AGE_SECS`                  | How long a running turn may keep a task alive; default 6 lease lengths, at least 1 hour |
| `DISPATCH_RETRY_BASE_MS`                       | Base delay of delivery retries (3 attempts per task; 5 s, then 30 s)                    |
| `DISPATCH_MAX_HOPS`                            | Agent-to-agent wake-ups per context before it pauses (default 40)                       |
| `DISPATCH_POLL_MS`                             | Poll interval (default 3000)                                                            |
| `DISPATCH_PENDING_MAX_AGE_SECS`                | How long a result waits for a session (default 7 days)                                  |
| `DISPATCH_BACKEND`, `DISPATCH_BACKEND_<AGENT>` | `opencode` (default) or `claude`, for all agents or one                                 |
| `DISPATCH_CLAUDE_MAX_TURNS`                    | `--max-turns` of a headless Claude turn (default 100, `0` = no flag)                    |
| `DISPATCH_CLAUDE_STRICT_MCP`                   | `0` turns off the minimal per-turn MCP file                                             |
| `DISPATCH_CLAUDE_SESSION_PER_TASK`             | `0` goes back to one Claude session per agent                                           |
| `A2A_DB`                                       | Path of the hub database                                                                |

## 10. VS Code and other targets

**VS Code (Copilot Chat)** is installable. Always look first: without `--yes` the command only prints its plan.

```sh
codetypera2a init --vscode                      # dry run in the current folder: lists every file and where it goes
codetypera2a init --vscode --yes                # write the agents and the hub entry
codetypera2a init --vscode --workspace ~/code/app --yes
codetypera2a init --vscode --mcp-workspace --yes
```

It writes the agents to `<workspace>/.github/agents/<name>.agent.md` and the `a2a` hub entry (exact tool ids, no
wildcard, no environment values) to the user file `~/.copilot/mcp-config.json`, which is outside the workspace and so
only written with `--yes`. `--mcp-workspace` writes `<workspace>/.mcp.json` instead; VS Code reads that file only when
you turn on its experimental setting `chat.mcp.workspaceRootConfig.enabled` (this tool never edits VS Code settings).
Other servers in the file are kept, an invalid JSON file is refused and left alone, symlinks are never written
through (a symlinked workspace root itself is accepted: it is resolved first, and the checks apply to the real folder), and an agent file you edited is kept (`--force` replaces it after a `.bak-<UTC>` backup). Run it again
and it writes 0 files (the one exception: a user MCP file with a mode wider than 0600 is tightened to 0600, its content is not rewritten).
Run `init --vscode` on its own: it cannot be combined with `--opencode`, `--claude` or `--all`. The workspace may not be `/` or
your home folder. Remove it with `codetypera2a uninstall --vscode --workspace <dir>` (a dry run; add `--yes`), which
removes only the files it wrote and left unchanged, and the `a2a` entry only when it is exactly what the CURRENT binary
writes (an entry from an older release or another exe path is kept). It refuses to touch anything behind a symlinked
folder, refuses a symlinked `.github/.a2a-manifest.json` before removing anything (exit 1), and with a damaged `.github/.a2a-manifest.json` it removes nothing and exits 1.

Limits, honestly: VS Code agents are **not woken**; they poll the hub inbox (the `a2a/inbox` tool, or `codetypera2a inbox --agent <name>` in a terminal, a read-only list of what waits in the folder) and heartbeat their own lease. Unverified
against a real VS Code: the tool-name spelling in the agents' `tools` list (`a2a/<tool>`), whether VS Code asks you to
trust the `a2a` server the first time, and the minimum VS Code version. `init --all` does not include VS Code.

**Codex CLI, Gemini CLI, Cursor, Copilot CLI and Kiro** are planned, not installed by `init` yet. The plan is in
`.opencode/plans/multi-target/plan.md`.

## 11. Upgrade and uninstall

- **Upgrade:** update the binary (`brew upgrade codetypera2a`, or `cargo install --path . --force`), then run
  `codetypera2a update` (or `init --md-only`). `init` is idempotent: shipped files that differ are backed up and
  replaced, chosen models are kept, and an up-to-date install writes 0 files.
  An older `a2a/model-policy.json` is kept as it is: run `codetypera2a init --policy-migrate` (a dry run, it also says whether that file is the one the hub reads) to see what
  the release has that yours lacks; `--yes` backs the file up and adds only keys the guard does not read. Model entries
  (`allow`, `agentDefaults`, `reviewBy`) and restrictions (`denyPatterns`, `blocked`, `readOnlyAgents`) are listed and added
  only with `--accept-new-models` / `--accept-new-restrictions`; an entry you deleted is never re-added by itself, and a
  missing restriction stays a `doctor` WARN until you add or accept it. `codetypera2a init --policy-rollback --yes` puts the
  newest backup back (run it again to undo it); at most 20 backups are kept. Only `smallDefault` is added without a flag;
  restriction items match exactly; `A2A_POLICY` does not expand a literal `~`.
- **Uninstall:** `codetypera2a uninstall` is a dry run that lists what it would remove; `codetypera2a uninstall --yes`
  does it, with no backups. `--keep-binary` keeps the binary.
- **Reinstall:** `codetypera2a reinstall` (dry run) and `codetypera2a reinstall --yes` clean up, keep the binary,
  then run `init --yes`.

### Manual removal

If you do not use `codetypera2a uninstall`, remove the pieces by hand:

```sh
brew uninstall codetypera2a            # or: cargo uninstall codetypera2a
brew untap CarGDev/codetypera2a        # optional: remove the tap too
rm -f ~/.cargo/bin/oc                  # the oc symlink, if init created it
```

Then remove `mcp.servers.a2a` (and `default_agent` if you want your old one back; the previous file
is saved as `opencode.jsonc.bak-a2a`) from `~/.config/opencode/opencode.jsonc`, the block between
`# >>> a2a (codetypera2a) >>>` and `# <<< a2a (codetypera2a) <<<` from your shell rc, and the
installed `~/.config/opencode/{a2a,plugins/a2a}` folders. For Claude Code, remove the `a2a` entry (and the
companions if you do not want them) from `mcpServers` in `~/.claude.json` (`claude mcp remove a2a --scope user`),
the agent and command files `init` wrote to `~/.claude/{agents,commands}`, and the A2A pane (see section 4d).

## 12. Troubleshooting

| Symptom                                                                        | What to do                                                                                                                             |
| ------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------- |
| `oc` or the plugin refuses to start                                            | tmux is missing or you are outside it: `brew install tmux`, then run inside a `tmux` session                                           |
| An MCP server does not show up                                                 | Re-run `codetypera2a init`, restart opencode; for `engram` and `codegraph` check `engram --version` and `codegraph --version`          |
| The a2a path is stale after moving the binary                                  | `codetypera2a init` or any `oc` run repairs it                                                                                         |
| Results do not come back to an opencode tab that uses Claude Code as its model | Fixed in 3.0.23: upgrade, run `codetypera2a init`, restart opencode and let the orchestrator register again (its next message does it) |
| An agent's question is waiting                                                 | Answer in the orchestrator chat in your own words; it pops the question up itself. `/a2a-answer <text>` does the same                  |
| A worker tab shows `orchestrator` as its agent                                 | A tab switched by a version before 3.0.22: close it. It is no longer used, and its agent gets a new tab on its next task               |
| A task fails with `question budget spent`                                      | The agent asked more than `A2A_MAX_QUESTIONS` times (default 2): give the missing decision in a new task, or raise the variable        |
| You want to see who is doing what                                              | `oc graph` (agents, sessions, tasks and attachments as a live graph; `?` lists the keys)                                               |
| Work stops with a hop cap message                                              | Reply "continue" on the task or run `oc continue <contextId>`                                                                          |
| Tasks fail with `lease expired`                                                | Check the dispatcher is running (`oc status`; a self-polling agent must call `a2a_heartbeat_task`), or raise `DISPATCH_LEASE_SECS`     |
| Dispatcher not running                                                         | `oc status`; start it with `oc`, or open opencode: the a2a server starts it. `oc stop` stops it                                        |
| Something else looks wrong                                                     | `codetypera2a doctor`                                                                                                                  |
