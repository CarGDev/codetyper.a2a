# Backend lifecycle

## Problem

The dispatcher must wake an agent's session, check whether it is already busy (including inside a tmux pane it
cannot see directly), learn how a turn ended, read what it said when possible, and know which tools it actually
ran with, across two different runtimes: the opencode server and Claude Code.

## Why it matters

The dispatcher's state machine (claim, lease, retry) must never name a runtime directly; every runtime-specific
detail (HTTP calls, child processes, tmux panes, permission prompts) has to stay behind one trait so the rest of
the dispatcher stays the same when a backend changes.

## Current behavior

### The `Backend` trait (`src/dispatcher/backend.rs:58-148`)

| Method                   | Purpose                                                               | Default                       |
| ------------------------ | --------------------------------------------------------------------- | ----------------------------- |
| `name`                   | `"opencode"` or `"claude"`, used in `DISPATCH_BACKEND` and messages   | required                      |
| `stored_name`            | what `sessions.backend` holds (`None` = NULL = opencode)              | `None`                        |
| `style`                  | tool prefix (`a2a_` vs `mcp__a2a__`) and an extra assignee note       | required                      |
| `session_state`          | is a registered session still usable                                  | required                      |
| `runs_other_agent`       | does the runtime report a different agent running in this session     | `false`                       |
| `create_session`         | open a new session for an agent in a directory                        | required                      |
| `granted_tools`          | the tools a session may call, when the runtime fixes that list itself | `None` ("cannot tell")        |
| `last_reply`             | the text the session's last turn ended with, since a given time       | `None` ("cannot tell")        |
| `active_ids`             | sessions running a turn right now                                     | required                      |
| `send` / `send_for_task` | wake a session; `Ok(false)` = mid-turn, try later                     | required / defaults to `send` |
| `usage`                  | cumulative token usage, or `None` if this backend cannot be charged   | required                      |
| `failure_since`          | the error the session's last turn ended with                          | required                      |
| `agent_known`            | does the runtime know this agent name                                 | required                      |
| `request_tab`            | show the session to the user, where the runtime has a place for it    | no-op                         |
| `interrupt`              | stop the running turn                                                 | required                      |
| `sent_from`              | the usable session a task was sent from, if the runtime can tell      | `None`                        |
| `session_matches`        | validate an explicit requester session against project and agent      | `true`                        |

### OpencodeBackend

Talks to the running `opencode api` server over HTTP (`src/opencode.rs`): `agent_known` via `GET /api/agent`,
`active_ids` via `GET /api/session/active`, `session_state`/`runs_other_agent`/`sent_from` via
`GET /api/session/{id}`, `create_session` via `POST /api/session`, `send` via `POST /api/session/{id}/prompt`,
`usage` via `GET /api/session/{id}`, `failure_since` and `last_reply` by reading `GET /api/session/{id}/message`
(parsed by `src/opencode/reply.rs::parse_last_reply`), `interrupt` via `POST /api/session/{id}/interrupt`.
`granted_tools` is not overridden: opencode sessions do not self-report their allow-list today. A session is only
usable if its folder still exists on disk.

### ClaudeBackend (`src/dispatcher/claude_backend.rs`)

Every wake is one headless `claude -p` turn: the first wake of an agent in a project creates a session id and
runs `claude -p <prompt> --agent <name> --session-id <id>`; later wakes `--resume <id>`. `--allowedTools` is built
from the agent file's `tools:` line (`allowed_tools`, `claude_backend.rs:69-81`), always including `mcp__a2a__*`,
because a headless turn cannot ask for permission interactively. A turn is a child process tracked by pid file
(`<db>.claude-runs/<session>.pid`); its stream-json output goes to `<session>.log`, which `reply_in_log`
(`src/dispatcher/claude_stream.rs`) and the turn inspector read. `granted_tools` (`claude_backend.rs:396-398`)
returns `Some(self.allowed_for(agent, dir))`: the dispatcher stores the exact allow-list a headless turn ran with
as that session's capability report at hand-over (`Backend::granted_tools`), closing part of the "nobody reports
automatically" gap in `09-capability-registry.md` for headless Claude specifically.

An interactive Claude Code session instead lives in a tmux pane: the dispatcher types a nudge into it
(`src/dispatcher/wake.rs::inject`) rather than sending an HTTP prompt, and only when the pane still shows Claude
Code's own UI, is not mid-turn, and has no text already in its input box.

`usage` always returns `None` for Claude: a separate transcript ingester (`src/launcher/claude_usage.rs`) counts
turns for `oc stats` instead.

### Pane busy check — closes the earlier "known gap" (`src/dispatcher/wake_busy.rs`)

A headless Claude turn has a pid file and is trivially "mid-turn"; an interactive pane has none, so its screen
used to be the only sign, and the dispatcher never read it. `wake_busy::sessions` now reads every recorded pane
(`<session>.pane` file next to the pid files) and asks whether its screen shows a running turn: Claude Code's own
UI offers to interrupt ("... (esc to interrupt)") exactly while a turn runs. A pane that cannot be read (gone,
unreadable) counts as idle, never as busy on a guess. The lease sweep's `assignee_mid_turn` check consults this
set before treating a long pane turn as silence, which is what closes the pre-existing gap: a long interactive
turn no longer hits `lease expired` purely because the dispatcher could not see inside the pane. This is NOT
verified against a live tmux pane; `wake_busy.rs`'s own tests use a private tmux server and a literal screen
string, not a real Claude Code UI.

### What is still unsupported, and the fallback

| Gap                             | Why                                            | Fallback                                   |
| ------------------------------- | ---------------------------------------------- | ------------------------------------------ |
| Native question events          | no plugin or headless Claude emits one         | turn inspector parks a `detected` question |
| Permission prompts, Claude Code | a headless turn cannot ask interactively       | `PermissionRequest` hook asks (doc 07)     |
| Permission prompts, opencode    | no server-side permission plugin ships here    | none: one open backend integration         |
| opencode capability self-report | no session reports `availableTools` on its own | none: needs `register_agent`               |

## Diagram

```mermaid
flowchart TB
    Dispatcher -->|trait Backend| B{which backend}
    B -->|opencode| OC[OpencodeBackend]
    B -->|claude headless| CL[ClaudeBackend: claude -p]
    B -->|claude interactive| PN[ClaudeBackend: tmux pane]
    OC -->|HTTP| API[opencode api server]
    CL -->|spawns| CHILD[child process, pid file, log file]
    CL -->|granted_tools| ALLOW[allow-list reported as capabilities at hand-over]
    PN -->|tmux send-keys / paste-buffer| PANE[tmux pane]
    PN -->|screen read| BUSY[wake_busy::sessions: is the pane mid-turn]
    CHILD -->|PermissionRequest hook| QBROKER[question_broker: mechanism=permission]
```

## Implementation details

`backend::build` constructs one backend per name in `DISPATCH_ONLY`'s effective set; `running_everywhere` merges
`active_ids` across every built backend, since "busy" must be checked regardless of which backend a session is
actually running under. The lease sweep merges `active_ids` with `wake_busy::sessions` before deciding a task's
assignee is idle.

## Failure scenarios

- `session_state` reports `FolderGone`: the session is retired rather than resumed, since Claude Code and
  opencode both resolve sessions by folder.
- A `send` call races a turn that just started: the dispatcher's cached `active_ids` check can miss it, so a
  backend that can be raced re-checks itself.
- `check_runs_agent` refuses to wake a session known to run a different agent, or an unregistered session whose
  agent is simply unreported; a tab is never switched to another agent's work.
- A pane whose screen cannot be captured (tmux gone, pane closed) is never treated as busy: a stalled pane still
  eventually hits the ordinary lease rule rather than being kept alive forever on a guess.

## Verification

`tests/unit/dispatcher/backend_send_tests.rs` (send-checked unit tests for agent-switch refusal), `tests/unit/opencode/
reply_tests.rs` (last-reply parsing of both known message shapes), `tests/unit/dispatcher/wake_tests.rs` (pane safety
and submission tests, several of which skip themselves when tmux is not installed), `tests/unit/dispatcher/
wake_busy_tests.rs` (a folder without panes has no busy session; a screen counts as busy only while it
offers to interrupt), `tests/unit/dispatcher/claude_backend_tests.rs` (allow-list construction, `granted_tools`).

## Known limitations

- `src/opencode/reply.rs`'s message-shape parsing is UNVERIFIED against a live opencode server; only
  `error.message` from this endpoint was previously read elsewhere in the codebase.
- `claude_permissions.rs`'s exact field names for a denial (`permission_denials[].tool_name`, refused
  `tool_result` wording) are UNVERIFIED against a live Claude Code; the reader accepts several spellings and
  ignores what it does not recognize.
- The `PermissionRequest` hook is UNVERIFIED against a live Claude Code session: its JSON shape (`session_id`,
  `tool_name`, `tool_input`) is the documented one, but no real session drove it in this work.
- opencode sessions still do not report their own tools; `granted_tools` is Claude-headless only.
- The pane-busy check is UNVERIFIED against a live tmux pane running real Claude Code; its tests use a
  synthetic screen string.
