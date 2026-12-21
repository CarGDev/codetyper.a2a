# Capability registry

## Problem

The hub needs to know, before or after assigning a task, whether an agent actually has the tools the task needs,
without pretending to know what no session has ever reported.

## Why it matters

Assigning browser-automation work to an agent with no browser tools wastes a turn and, without a capability model,
looks identical to any other failure until the agent reports it could not do the work.

## Current behavior

### Sources (`src/hub/capabilities.rs:1-9`), never merged into one claim

| Source                                     | Where it comes from                                                  | Code                            |
| ------------------------------------------ | -------------------------------------------------------------------- | ------------------------------- |
| declared / denied                          | the `tools:` block of an agent file's frontmatter, read at hub start | `server_sessions.rs`            |
| reported                                   | the tool list a session sends with `register_agent {availableTools}` | `capabilities.rs::store_report` |
| reported (automatic, headless Claude only) | the allow-list a headless turn ran with                              | `Backend::granted_tools`        |
| (absent)                                   | nobody declared, denied or reported it                               | status `unknown`                |

### Status (`capabilities.rs:27-59`)

| Status      | Meaning                                                                       | Blocks a strict assignment                        |
| ----------- | ----------------------------------------------------------------------------- | ------------------------------------------------- |
| Verified    | a fresh session report lists it                                               | no                                                |
| Declared    | the agent's file allows it; no session confirmed it                           | no (unless `A2A_REQUIRE_VERIFIED_CAPABILITIES=1`) |
| Stale       | only a report older than `A2A_CAPABILITY_TTL_SECS` (default 86400 s) lists it | no                                                |
| Unknown     | nothing is known either way                                                   | no                                                |
| Unavailable | a fresh session report exists and does not list it                            | yes                                               |
| Denied      | the agent's file forbids it                                                   | yes                                               |

Denied always wins over availability: a tool being available is not the same as having permission to use it.

### Matching and spelling (`capabilities.rs::normal`, `covers`)

Case-insensitive, with a portable `browser.<action>` spelling mapped to the Playwright MCP server's tool ids:
`browser.navigate` normalizes to `playwright_browser_navigate`. Both runtimes' own MCP tool spellings are folded
to the same normal form before matching: Claude Code spells an MCP tool `mcp__<server>__<tool>`; opencode spells
the same tool `<server>_<tool>`. `normal()` strips the `mcp__` prefix and collapses the remaining `__` to a single
`_`, so `mcp__playwright__browser_navigate` (Claude) and `playwright_browser_navigate` (opencode) compare equal.
A stored entry may be an exact name or a `prefix*` pattern (`playwright_*` covers every `playwright_browser_...`
id, in either spelling).

### Policies on `send_message` (`capabilities.rs:22`, enforced in `recover_ops.rs` and the send path)

| Policy           | Behavior                                                                                       |
| ---------------- | ---------------------------------------------------------------------------------------------- |
| strict (default) | refuses an agent known to lack a required capability; creates no task; names compatible agents |
| auto             | the hub picks a qualifying agent itself; `to` may be omitted                                   |
| prefer           | only reports the check; the named agent is used regardless                                     |

`A2A_REQUIRE_VERIFIED_CAPABILITIES=1` makes `qualifies` require `Verified` status for automatic routing;
`Declared` alone is then not enough.

### Candidates (`capabilities.rs::candidates`)

Agents are filtered to `status = 'active'`, excluding named agents (the failed assignee, the requester, reserved
names), evaluated against the required list, and kept only if every capability is positively known (`qualifies`).
The result is sorted best first: fully verified agents before merely declared ones, then by name.

### The Playwright mismatch scenario, walked through with the real tests

Setup (`tests/unit/hub/server_recovery_tests.rs::with_agents`): `web-tester` has a session that reported
`playwright_browser_navigate` and `playwright_browser_click`; `orchestrator`'s file declares `playwright_*: false`
(denied); `playwright-tester` and `build` have nothing reported or declared for those tools.

1. A task requiring `["browser.navigate", "browser.click"]` is sent to `playwright-tester`. With the default
   `strict` policy and a session that reported only `bash`/`read`, the call is refused before any task row is
   created: `REQUIRED_CAPABILITY_UNAVAILABLE`, naming `browser.navigate (unavailable)` and suggesting
   `web-tester`.
2. With `capabilityPolicy: "auto"` the hub assigns `web-tester` itself and reports `status: "verified"`. With
   `capabilityPolicy: "prefer"` the task still goes to the originally named agent, with the check reported as
   `"unavailable"`.
3. In the full workflow test (`tests/unit/hub/server_workflow_tests.rs`), a task is sent to `playwright-tester` when
   nothing is known about it yet: `capabilityCheck[0].status == "unknown"`. The worker reports `failed` with
   blocker `REQUIRED_CAPABILITY_UNAVAILABLE` and `missingCapabilities` naming the browser tools, with
   `sideEffects.occurred = false`. The hub's automatic recovery then reassigns the same task to `web-tester`, the
   one agent known to have both tools.

## Diagram

```mermaid
flowchart TD
    A[send_message with requiredCapabilities] --> P{capabilityPolicy}
    P -->|strict| S{named agent qualifies?}
    S -->|no| R[refused, names compatible agents]
    S -->|yes| T1[task created]
    P -->|auto| C[candidates: best qualifying agent]
    C --> T2[task created for that agent]
    P -->|prefer| T3[task created for named agent, check reported only]
    H[Headless Claude turn hand-over] -->|granted_tools| AR[automatic reported status for that session]
```

## Implementation details

`requested` bounds and deduplicates a caller's `requiredCapabilities` list (at most 64 entries, short strings, no
control characters) before it is ever stored or checked. For a headless Claude turn, `note_handover`
(`src/dispatcher/followup.rs`) calls `Backend::granted_tools` and stores the result as that session's `reported`
capabilities the same way an explicit `register_agent {availableTools}` call would, so a headless agent's
capabilities are `verified` (fresh) or `stale` without it ever calling the tool itself.

## Failure scenarios

- A `strict` send to an agent with a denied capability: refused the same way as `unavailable`, since `blocks()`
  treats both the same.
- `reassign_task` to an agent that positively lacks a required capability: refused by `recover_ops::reopen`
  before anything changes.
- Automatic reassignment finds no qualifying agent: the requester is notified with the required capability list
  attached, rather than looping.
- A tool spelled `mcp__playwright__browser_click` by a Claude Code report and required as `browser.click`: still
  matches, because both normalize to `playwright_browser_click`.

## Verification

`tests/unit/hub/capabilities_tests.rs` (matching, status evaluation, declared/denied/reported precedence, the
Claude/opencode spelling fold), `tests/unit/hub/server_recovery_tests.rs` (policy behavior, candidates), `tests/unit/hub/
server_workflow_tests.rs` (the mismatch-to-reassignment scenario end to end), `tests/unit/dispatcher/
claude_backend_tests.rs` (what `granted_tools` reports for a given agent file).

## Known limitations

"Verified" is still ultimately the session's own statement (or, for headless Claude, the allow-list the
dispatcher itself observed the turn run with), not a probe run by the hub against the tool server. opencode
sessions still do not report their tools automatically; out of the box, most opencode agent capabilities start as
`declared` or `unknown` until an agent or plugin calls `register_agent {availableTools}`.
