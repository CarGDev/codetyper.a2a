# Known limitations

## Problem

This document collects every limitation and deferred item the fact sheets and the source itself admit to, so that
none of it is scattered only inside the documents that happen to touch it.

## Why it matters

A system that is honest about what it does not do is more trustworthy than one that is silent about it. Several of
the items below are not bugs — they are scope boundaries drawn on purpose — but a reader who only saw documents
11-19 and 21-23 could easily miss that they exist, because each of those documents mentions only the limitation
local to its own topic.

## Current behavior: the inventory, grouped by cause

### Backend limitation

Each entry: item — consequence — recommended next step.

- opencode's native permission/question events are not captured (a TUI plugin ships, not a server-side one;
  opencode's v2 API needs `ctx.permission.hook("evaluate", ...)`) — a permission denial on opencode always
  surfaces as a failed task with `PERMISSION_DENIED`, never as an in-turn question; this is the one open backend
  integration — write the opencode server-side plugin, mirroring `src/launcher/permission_hook.rs`'s Claude hook.
- Headless Claude cannot ask at all; its refused tools are only discovered after the turn ends
  (`src/dispatcher/claude_permissions.rs`) — same consequence as above, for headless Claude — no in-turn channel
  to add without changing the backend's own interaction model.
- opencode's MCP transport carries no per-call session identity (`CallerIdentity::Unknown`,
  `src/dispatcher/resolver.rs`) — identity is resolved by agent name and project folder, not a proven session,
  unless one is proven elsewhere or an `executionId` is passed — none available within opencode's current
  integration; the fence's `executionId` check is the mitigation already in place.
- The Claude pane mid-turn detection (`src/dispatcher/wake_busy.rs`) reads the pane's screen text, not a
  structured signal — the earlier "lease expired on a long pane turn" gap is closed in source, but not verified
  against a real pane — manually exercise an interactive Claude pane through a real nudge delivery.
- The opencode last-reply shape (`src/opencode/reply.rs`) is written defensively against an unverified message
  shape — the turn inspector answers "cannot tell" on anything unexpected (its documented fail-safe), not
  exercised live — capture a real `/api/session/{id}/message` response and add it as a fixture.

### Deferred by scope (not started in this work stream)

Each entry: item — consequence — recommended next step.

- Resource-aware scheduler (concurrency limits, file locks, fairness, priorities beyond `priority`) — several
  agents can be dispatched against the same workspace at once with no coordination beyond task dependencies —
  design a scheduler workstream once a concrete contention problem is observed.
- Workspace isolation (worktrees, containers) — two tasks in the same directory can interfere with each other's
  files — add worktree- or container-backed isolation per task when a concrete need appears.
- Context engineering / token-budget engine — nothing bounds how much context an agent's own session
  accumulates; the harness stores the brief and requirements, not a model's context window — build a
  token-budgeting layer once a concrete overflow problem is observed.
- Tool execution gateway for non-hub tools (sandboxing, secret injection, timeouts) — a tool call outside the
  hub's own MCP tools has none of this engine's redaction, audit, or time limits — build a gateway if non-hub
  calls need the same guarantees.
- Model routing and escalation — the backend/model for a session are resolved once at task creation (document 8),
  not re-evaluated per step — add routing policy once more than one model per task is a real requirement.
- Agent evaluation framework beyond per-agent metrics — `codetypera2a metrics` reports per-agent attempt/success
  numbers only; no structured evaluation harness exists — build one if agent quality needs systematic measurement.
- Workflow templates — every task is delegated ad hoc; no reusable, named workflow shape exists — add templates
  once repeated workflow shapes are identified.
- Knowledge retrieval — nothing in the hub indexes or retrieves external knowledge for an agent — out of scope
  until a concrete retrieval need is defined.
- Deterministic replay — a task's history can be read back, but there is no mechanism to replay an execution
  deterministically from its checkpoints — would need recorded model inputs/outputs, not just harness state.
- Performance and load testing — no load-testing harness exists for the hub or dispatcher at scale — build one
  before relying on this at a scale beyond what the test suite exercises.
- A mission-control TUI beyond `oc graph`/`status`/`codetypera2a questions`/`metrics` — an operator has several
  separate point-in-time views, not one live dashboard — build one once the separate views prove insufficient.
- The final schema cutover (dropping the JSON columns, re-keying `agents`/`sessions` by id) —
  `tasks.history`/`artifacts`/`status_message` stay JSON, read by every existing reader; `nudges` has no
  mandatory `event_id` (document 12) — follow the staged plan: dual-write, then cut over, each its own version.
- Moving the legacy hub handlers and the dispatcher's own SQL behind the persistence API — `send_message`,
  `update_task`, `claim_task`, `cancel_task`, `heartbeat_task`, `inbox`, `list_tasks`, the session registry, and
  the dispatcher's delivery stages still run SQL directly (ratcheted by `direct_sql_does_not_spread`, document
  21) — migrate one handler at a time into `src/store`, lowering the ratchet's limit each time.
- A harness daemon separate from the dispatcher; a REST/HTTP API; SSE/WebSocket events; remote workers; other
  database providers — the dispatcher stays the one background process, SQLite the only store — each is a
  separate, larger project; none is started.

### Trust model

Each entry: item — consequence — recommended next step.

- The signed-credential gate (`src/hub/auth/gate.rs`) is implemented and tested but not enabled: there is no
  credential minter — every deployment runs as `Gate::Open`; an agent name is trusted as given, bounded only by
  the "only the assignee"/"only the requester" row checks — build the minter before enabling the gate anywhere.
- A capability's `verified` status is the session's own self-report via `register_agent {availableTools}`, never
  a probe the hub runs itself — a careless session could report tools it does not have, treated as verified —
  would need the hub to independently probe a session's tool list, which the transport does not support.
- `userConfirmed=true` on `answer_question` is the orchestrator model's own attestation, not independently
  verified proof a human decided — a model could set the flag without a real confirmation happening — out of
  scope without a UI-level confirmation channel between the hub and an actual person.
- `A2A_VERIFY_COMMANDS=1` runs a task-supplied shell command (`acceptanceCriteria[].check`) unattended, in the
  task's own folder — whoever may set `acceptanceCriteria` effectively gets unattended shell execution when this
  is on; off by default for exactly this reason — keep it off unless the caller setting `check` is trusted.
- Claude Code's `PermissionRequest` hook prints no decision on purpose, so it also cannot auto-approve anything
  a future feature might want — nothing is ever approved from this path, the intended safety property — none
  needed; this is a deliberate boundary.

### Not verified live

Each entry: item — consequence — recommended next step.

- No end-to-end run with a real opencode session and a real Claude Code session was driven for this work stream
  — everything in documents 11-19 and 21-23 that depends on a live backend turn is verified against unit tests
  and synthetic data, not a live model session — run a manual or scripted end-to-end pass before relying on this.
- The opencode last-reply message shape is UNVERIFIED against a live opencode server — see "Backend limitation"
  above — capture a real response and add it as a fixture.
- tmux pane behavior, including the new mid-turn busy detection, has not been rehearsed — the wake/inject logic
  is unit-tested against synthetic `tmux capture-pane` output, not a real terminal — exercise a real pane.
- The manual database restore procedure (document 12) has not been rehearsed end to end with real processes
  stopped and real files swapped — a real incident response could discover a step that does not work as written
  — rehearse it once in a disposable environment.
- `A2A_VERIFY_COMMANDS=1` has not been exercised end to end in a live dispatcher tick against a task-supplied
  command — the runner is unit-tested in isolation, the opt-in flag's full tick path is not — exercise it once.
- The credential gate has not been exercised through a real minted credential in this release line — no minter
  exists outside the test suite's own signing helpers — build the minter, then rehearse.
- The permission hook has not been exercised against a live, interactive Claude Code session — it is unit-tested
  against synthetic hook JSON only — exercise it once with a real session and a real permission prompt.

## Diagram

```mermaid
flowchart TD
    A[Known limitations] --> B[Backend limitation: 5 items]
    A --> C[Deferred by scope: 13 items]
    A --> D[Trust model: 5 items]
    A --> E[Not verified live: 7 items]
```

## Implementation details

Every item above was taken either verbatim from a fact sheet's own "LIMITATION", "NOT implemented", "NOT verified
live", "Deferred" or "not started" marker, or read directly from the cited source line. None is inferred beyond
what one of the two sources states.

## Failure scenarios

Not applicable as a standalone section here; each limitation's own consequence column above states its practical
effect, and the relevant failure-scenario tables are in documents 13-17 and 21-23.

## Verification

This document is a synthesis, not new test coverage; see documents 13-18 and 21-23 for the test functions that
verify the behavior around each limitation (where the surrounding feature is tested, even though the limitation
itself, by definition, is not).

## Known limitations

This list is itself bounded by what the fact sheets and the source disclosed; it does not claim to be exhaustive
beyond that.
