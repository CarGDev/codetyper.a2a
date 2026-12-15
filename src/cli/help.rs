//! The `help` command and its text.
pub const HELP: &str = "\
codetypera2a - agent-to-agent hub for opencode and Claude Code

USAGE:
  codetypera2a <command> [options]

COMMANDS:
  version        Print the version (also --version, -V)
  init           Set up the tools you pick (a screen on a terminal; --claude / --opencode / --all skip it).
                 opencode: install agents, slash commands, the tabs plugin, PROTOCOL.md + model policy
                 into the opencode config dir and register the
                 MCP servers a2a, codegraph, context7, engram, playwright in opencode.jsonc
                 (opencode v2: mcp.servers; servers already configured are left alone)
                 agent-capabilities plugin: its dependencies are installed (npm ci, else bun) and the plugin is
                 added to the `plugins` array of opencode.jsonc once they are present; when both fail, the
                 command to run by hand is printed and nothing is registered
                 Claude Code: install the same agents and commands, converted to its format, in
                 ~/.claude and register the same MCP servers in ~/.claude.json
                 VS Code (Copilot Chat): `init --vscode [--workspace <dir>] [--mcp-user | --mcp-workspace] [--force] [--yes]` writes
                 the agents to <dir>/.github/agents and the a2a hub entry to ~/.copilot/mcp-config.json (or <dir>/.mcp.json). A dry
                 run unless --yes, and used on its own (not with --opencode/--claude/--all); `uninstall --vscode [--workspace <dir>] [--yes]` removes only what it wrote and left unchanged
  graph          Live terminal view of the hub: agents, sessions, tasks and their attachments as a graph of dots
                 (arrows move, Enter opens an attachment, v list view; --all, --dir <folder>, --once prints a tree)
  models         Choose each agent's model from the models opencode has (terminal UI);
                 --recommended applies the suggested ones, --show prints the table; `models deep list|add|remove <agent>...`
                 opts agents in to the strongest model (opus), none by default (also env A2A_DEEP_AGENTS)
  uninstall      Delete everything codetypera2a put on this machine, for good (no backups): the agent and command files
                 `init` installed in ~/.claude and the opencode config dir (never files you wrote), our MCP/plugin/hook/status-line entries, the shell
                 block, the runtime homes and databases (also the legacy ones, only when they are ours), the dispatcher of this home (it stops only
                 dispatchers a pid file of these homes claims; others are reported) and
                 the binary when cargo or brew owns it (and an oc link to it). Dry run unless --yes; --keep-binary keeps it
  reinstall      Same clean-up but keeps this binary, then runs init --yes and verifies: no dispatcher of this home, no
                 legacy database, empty database. Dry run unless --yes. Update the binary first: cargo install --path . --force
  hub            Run the A2A hub (MCP server over stdio; register it in opencode.jsonc). send_message takes an optional
                 blockedBy [task ids]: the task waits until they are completed and fails if one fails; `oc status`
                 shows such tasks as BLOCKED, and tasks the dispatcher could not deliver 3 times as DEAD-LETTER
  dispatcher     Run the dispatcher daemon that wakes sessions when the hub has work. Its task prompts ask for a
                 compact report: STATUS, SUMMARY (<=8 lines), FILES, EVIDENCE, BLOCKERS (docs/report-back.md)
  oc [cmd]       Run opencode in this pane with the dispatcher alongside: (none) | dispatch
                 (foreground, same pane) | agent <name> | status | stop | continue <contextId>.
                 Also available by running the binary as `oc` (init links it)
  usage          Token meter, opencode only: `usage [--json] [--set key=value]` shows the tokens opencode reported for one provider
                 this cycle against your budget (read-only by default; keys budget, reset_day, enabled, provider, warn_at,
                 alert_at; `--set` writes <runtime-home>/usage.json). These are tokens, not Copilot billing credits; off by default
  doctor         Read-only health check: hub database, dispatcher, leases, nudges, dead letters, blocked tasks, then tmux,
                 the opencode and claude CLIs (version, a2a MCP registered), installed agent files (current/stale/edited),
                 model policy, byte budgets, default agent, slash commands: PASS/WARN/FAIL per check, exit 1 only on
                 FAIL; `doctor [--json] [--workspace <dir>]`: --json prints the same as JSON, --workspace also checks
                 VS Code in that folder (agents, manifest, a2a MCP entry)
  identity       Opt-in caller identity: `identity status` (read-only: key ids, signing key file modes, whether the files are
                 safe; exit 1 when one is unsafe), `identity reissue <agent> [--yes]` (new signing key, previous key id kept as the
                 second key, old key backed up as <agent>.key.bak-<UTC>), `identity disable [--yes]` (moves the key list away:
                 legacy trust again). Dry run unless --yes; never prints key bytes
  inbox          Read-only list of the tasks waiting for an agent (`inbox [--agent <name>] [--dir <folder>] [--as assignee|requester]
                 [--json] [--limit N]`): ids, states, ages and a short title only; the CLI twin of the a2a_inbox tool, for hosts that poll
  check-models   Lint configured models against model-policy.json
  e2e-test       Run the hub end-to-end test
  eval           Replay deterministic scenarios (routing, hop cap, no duplicate nudges, seeded-bug
                 reviewer) against a fake opencode; --list names them, <name> runs one; exit 0 = no FAIL
  help           Show this help

INIT OPTIONS:
  --identity     Dry run of the opt-in caller identity (<runtime home>/auth/signing/orchestrator.key and auth/trusted-keys).
                 NOT available in 3.0.x: --yes refuses until the release can mint the orchestrator's credential (U6).
                 Stands alone (no other init option); `--dir` here is the runtime home. Never prints key bytes
  --claude       Set up Claude Code (agents, commands, MCP servers, a lean CLAUDE.md, the rdd-review skill). An
                 differing CLAUDE.md or skill is replaced after a timestamped backup
                 (<file>.bak-<UTC>). opencode gets the same skill under <config>/skills
  --opencode     Set up opencode
  --all          Set up every tool init supports
  --yes          Do not show the screen: set up the tools it finds (opencode when none)
  --claude-dir <path>  Target Claude Code config dir
                 (default: $CLAUDE_CONFIG_DIR, else ~/.claude; its MCP file is <dir>/.claude.json
                 when CLAUDE_CONFIG_DIR is set, else ~/.claude.json)
  --dir <path>   Target opencode config dir
                 (default: $OPENCODE_CONFIG_DIR, else ~/.config/opencode)
  --shell        Add alias opencode='oc' to your shell rc (zsh/bash) so a bare `opencode`
                 starts the dispatcher and, in tmux, the live status window
  --tools        First run the official opencode setup of the tools you already have
                 (`engram setup opencode`, `codegraph install`); interactive
  --no-models    Skip the screen that sets each agent's model (run `codetypera2a models` later)
  --no-link      Do not create the `oc` symlink next to the binary
  --no-default-agent  Do not make the orchestrator Claude Code's main agent (`agent` in settings.json;
                 an agent you already chose is never replaced)
  --ollama-url <url>  Also look for Ollama models on this host (repeatable, e.g. http://100.99.194.92) and add
                 them to opencode.jsonc as provider ollama-<host>; remembered in <dir>/a2a/ollama.json.
                 The local Ollama (127.0.0.1:11434) and $OLLAMA_HOST are always checked
  --no-ollama    Skip the Ollama discovery
  --force        Also replace model-policy.json. Plain init already brings every other shipped file and the a2a
                 MCP entry to this release (a differing one is copied to <file>.bak-<UTC>; chosen models are kept)
  --policy-migrate  Compare model-policy.json with this release (dry run; --yes writes after a model-policy.json.bak-<UTC>
                 backup). Only keys the guard does not read are added; model entries need --accept-new-models and
                 restrictions (denyPatterns, blocked, readOnlyAgents) need --accept-new-restrictions; your values are never
                 changed. --policy-rollback [--yes] restores the newest backup (run again to undo). Both take --dir, --yes
  --diff         Preview only, nothing is written (not even a folder): per file create / update / keep-edited / unchanged /
                 refuse with a compact diff (40 lines max), and for the MCP config only the names of the keys that would
                 change. Takes --opencode, --claude, --vscode [--workspace <dir>], --dir, --claude-dir, --force; with
                 --yes (or any other option) it exits 2; exit 1 when the plan has a refusal. Parts it cannot predict are
                 listed as not previewed
  --md-only      Refresh only the agent/command/PROTOCOL markdown (keeps opencode.jsonc, MCP entries,
                 plugin and models; saved models are put back into the agent files). Also: `update`
                 (like plain init, a differing file is backed up and replaced)

ENV:
  A2A_DB, A2A_AGENT_DIR, A2A_POLICY, A2A_DISPATCHER_PID, OPENCODE_BIN, OC_MODEL, OC_MODEL_FORCE,
  DISPATCH_POLL_MS, DISPATCH_MAX_HOPS, DISPATCH_DRY_RUN
  DISPATCH_LEASE_SECS  how long a claimed task's lease lasts before the dispatcher re-dispatches it once and then
                 fails it (lease expired); an agent whose session is running a turn for that task keeps it alive
                 without calling anything (a self-polling agent renews it with a2a_heartbeat_task about every 15 s),
                 for up to DISPATCH_LEASE_MAX_AGE_SECS (default
                 6 lease lengths, at least 1 h), then it fails as stalled. Default 60. 0 = only the sweep is off;
                 leases are still stored, with the default length, so hub and dispatcher never disagree.
                 If tasks fail with `lease expired`, check that the dispatcher runs or raise it (e.g. 600)
  A2A_MAX_QUESTIONS    how often one task may ask its requester (input-required). Default 2, a task sent with
                 size trivial 1; 0 = no limit. A further question is refused: the agent assumes a safe default
                 and reports it as ASSUMED, or fails and lists what it needs
  DISPATCH_CLAUDE_STRICT_MCP  0 = do not pass --strict-mcp-config with a per-agent MCP file to headless Claude turns
  DISPATCH_CLAUDE_MAX_TURNS   --max-turns of a headless Claude turn (default 100; 0 = no flag)
  DISPATCH_CLAUDE_SESSION_PER_TASK  0 = one resumed Claude session per agent instead of one conversation per task
  DISPATCH_REOPEN  0 = never open an orchestrator session for a result nobody is listening for (default on;
                 the row then waits with the reason reopen disabled)
  DISPATCH_PENDING_MAX_AGE_SECS  how long a result may wait for a requester session before it ends with a
                 pending_expired event (default 604800 = 7 days)
  DISPATCH_BACKEND, DISPATCH_BACKEND_<AGENT>  run all / one agent on claude or opencode (default opencode)
  DISPATCH_ONLY  claude | opencode: never build, ask or wake the other runtime (optional; a runtime with
                 no open work is not contacted anyway)
  A2A_CREDENTIAL_FILE  one-shot 0600 credential the trusted runtime hands the hub; used only when
                 <runtime home>/auth/trusted-keys exists (then only the signed orchestrator can create tasks)
  A2A_CLAUDE_AUTH  auto | subscription | api: which credentials headless Claude turns use when both a
                 subscription login and ANTHROPIC_API_KEY exist (auto = the subscription)
  CODETYPERA2A_HOME  runtime home (default ~/.codetypera2a)

CHECK-MODELS OPTIONS:
  --config <f>   opencode.jsonc to read
  --policy <f>   model-policy.json to read
  --agents <d>   directory of agent .md files
  --strict       Also fail on agents without a model table entry
";

pub fn help() -> i32 {
    print!("{HELP}");
    0
}
