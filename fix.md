# Observed A2A hub and orchestrator problems

## 1. `list_tasks` output is too large to show inline

Observed 2026-12-10, not yet investigated.

`list_tasks` with `limit` 10 returned 74.4 KB (full history and artifacts), too large to show inline.

Suggestion: add a compact mode.

## 2. A task can be `completed` while its artifact says `input-required`

Observed 2026-12-10, not yet investigated.

Task `46638121-668a-46ee-8fdc-2bc821037876` is `completed`, but its artifact says `STATUS: input-required`. The hub appears to accept the contradiction.

## 3. `list_agents` does not show agent availability

Observed 2026-12-10, not yet investigated.

`list_agents` does not show whether an agent is actually running and able to pick up a task.

## 4. `oc status` shows delivery retries and pending results

Observed 2026-12-10, not yet investigated.

`oc status` showed:

- DELIVERY RETRIES: 6 in progress.
- PENDING: 2 results waiting for an orchestrator session, oldest 48h (`reopen not available for claude: 2`).
- Last 24h: `pending_gave_up` 6, `reopen` 4, `reopen_failed` 2.

## 5. Orchestrator limits are enforced only by instructions

Observed 2026-12-10, not yet investigated.

The orchestrator's Bash tool is not technically restricted; its limits exist only in its instructions. Under those instructions it cannot run installs or diagnostics, even when the user asks.

Suggested exception: "May run install and diagnostic commands when the user asks."

## 6. Instruction conflicts

Observed 2026-12-10, not yet investigated.

- `~/.claude/CLAUDE.md` says "do small, understood work directly", while the orchestrator definition says never implement.

## 7. OC status block

Observed 2026-12-10, not yet investigated
- oc status was blocked by the permission classifier, so I won't retry it. I'll check the A2A hub directly for related tasks before creating any.
- The orchestrator definition says it runs in OpenCode, but the session identifies as Claude Code.


