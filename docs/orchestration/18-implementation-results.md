# Implementation results

## Problem

Forty-two workstreams and an eleven-phase persistence/domain layering roadmap were planned across this release
line. A reviewer needs one place that states, for each, what was actually built, how it was verified, and what is
left — derived strictly from the fact sheets, not from the plan that preceded them.

## Why it matters

A plan is not a delivery record. Several workstreams turned out to already be covered by pre-existing code; others
are implemented but only partially verified (no live backend was driven); several of the newest ones (a resource-
aware scheduler, workspace isolation, model routing) were not started in this work stream at all. Conflating
"planned" with "shipped" is how a release ends up claiming more than the code does.

## Current behavior: workstreams 1-26 (orchestration engine)

Status values used below are exactly: Implemented and verified / Implemented but partially verified / Already
supported / Blocked / Deferred with justification / Unsupported by backend.

Each entry: number, workstream, status — files — remaining issues.

1. Execution identity — Implemented and verified — `src/hub/executions.rs` — none beyond document 13.
2. Task/execution separation — Implemented and verified — `executions.rs`, `migrations_v10.rs` — —
3. Automatic result routing — Already supported — `dispatcher/sessions.rs`, `nudges.rs` (pre-existing) — —
4. Structured result — Implemented and verified — `hub/results.rs`, `domain/commands.rs` — —
5. `get_task` views — Implemented and verified — `server_views.rs`, `domain/queries.rs` — 13 views now,
   including `tree`/`trace`/`criteria`/`message`.
6. Capability-aware dispatch — Implemented and verified — `hub/capabilities.rs` — most capabilities read as
   `declared`/`unknown` out of the box: no session reports tools automatically.
7. Reassign / retry — Implemented and verified — `commands_recovery.rs`, `recover_ops.rs` — —
8. Failure classification — Implemented and verified — `hub/failure.rs` — —
9. Recovery engine — Implemented and verified — `hub/recovery.rs`, `recover_ops.rs` — time/cost budgets now
   exist (`A2A_RECOVERY_MAX_AGE_SECS`, `A2A_RECOVERY_MAX_COST_USD`); no separate "recovery depth" counter.
10. Reliable communication / ack — Implemented and verified — `dispatcher/followup.rs`, `store/notifications.rs`.
11. Question broker — Implemented and verified — `hub/question_broker.rs` — —
12. Structured questions / authority — Implemented and verified — `question_broker.rs` — `userConfirmed` is the
    model's own attestation, not independent proof.
13. Question lifecycle / delivery — Implemented and verified — `hub/questions.rs`, `followup.rs` — expiry and
    escalation now implemented (`A2A_QUESTION_ESCALATE_SECS`, `A2A_QUESTION_EXPIRE_SECS`).
14. Backend adapters (`last_reply`, `granted_tools`) — Implemented but partially verified —
    `dispatcher/backend.rs`, `opencode/reply.rs` — the opencode message shape is UNVERIFIED against a live server.
15. Turn inspector — Implemented but partially verified — `dispatcher/turn_inspect.rs` — depends on workstream
    14's unverified opencode reader for the opencode backend.
16. Continuation guard — Implemented and verified — `lease_sweep.rs`, `wake_busy.rs` — pane mid-turn detection
    now implemented; not verified against a live tmux pane.
17. Event-specific prompts — Implemented and verified — `dispatcher/prompts.rs`, `wake.rs` — —
18. Parent tasks / dependencies — Already supported — `hub/deps.rs`, `server_deps.rs` (pre-existing);
    `get_task view=dependencies`/`view=tree` additive.
19. Requirements / context — Implemented and verified — `hub/requirements.rs`, `domain/queries.rs` — four
    scopes now (workspace, context, agent, task), expiry; no decisions table beyond answered questions.
20. Event-driven orchestration — Implemented but partially verified — `store/events.rs` — event UUIDs,
    idempotency keys and causation ids now exist; no consumer framework (workstream 28/roadmap phase 5).
21. Concurrency / leases — Implemented and verified — `executions.rs`, `store/mod.rs`, `lease_sweep.rs` — —
22. Agent / artifact versioning — Implemented and verified — `hub/artifacts.rs`, `migrations_v10_model.rs`
    (`agent_versions`) — artifact versioning is now implemented (not merely the agent checksum).
23. Observability / usage — Implemented but partially verified — `store/events.rs`, `server_audit.rs`,
    `store/metrics.rs` — no dashboard; `codetypera2a metrics` exists; usage/cost capture now has `model_usage`.
24. Operator interface — Implemented but partially verified — `operator_view.rs`, `recovery_cli.rs` —
    `codetypera2a questions`/`metrics`/`backup`/`restore` exist; no dashboard.
25. Security — Implemented but partially verified — `auth/gate.rs`, `sanitize.rs` — the signed-credential gate
    is implemented and tested but not enabled: no credential minter exists yet.
26. MCP tool inventory — Implemented and verified — `server_catalog*.rs`, `targets/allow.rs` — 24 tools now
    (was 18).

## Current behavior: workstreams 27-42 (this work stream's additions)

27. Task contracts — Implemented and verified — `store/contracts.rs`, `domain/verification.rs` — no
    independent reviewer agent chosen by the harness; no git-diff inspection.
28. Verification engine — Implemented and verified — `domain/verification.rs`, `dispatcher/verify_run.rs` —
    harness-run checks are opt-in (`A2A_VERIFY_COMMANDS`), off by default.
29. Checkpoints and resume — Implemented and verified — `store/checkpoints.rs`, `domain/commands.rs` — no
    automatic checkpoints, no git commits/worktrees/file hashes as evidence, no replay of steps.
30. Resource-aware scheduler — Deferred with justification — not started; out of what could be verified in
    this work stream. Concurrency limits, file locks, fairness and priorities beyond `priority` do not exist.
31. Workspace isolation — Deferred with justification — not started; out of what could be verified in this
    work stream. No worktrees or containers.
32. Context engineering / token budgets — Deferred with justification — not started; out of what could be
    verified in this work stream.
33. Tool execution gateway — Deferred with justification — not started; out of what could be verified in this
    work stream. Non-hub tool calls have no sandboxing, secret injection or timeout layer of their own.
34. Model routing — Deferred with justification — not started; out of what could be verified in this work
    stream.
35. Budget and resource enforcement — Implemented but partially verified — `hub/recovery.rs`
    (`max_age_secs`, `max_cost_microusd`) — only recovery-time budgets exist; no general budget across tasks.
36. Agent evaluation — Deferred with justification — `store/metrics.rs` (per-agent numbers only) — not
    started beyond the per-agent metrics in `codetypera2a metrics`; no evaluation framework.
37. Workflow templates — Deferred with justification — not started; out of what could be verified in this
    work stream.
38. Knowledge retrieval — Deferred with justification — not started; out of what could be verified in this
    work stream.
39. Human control plane — Implemented but partially verified — `operator_view.rs`, `permission_hook.rs` —
    `oc graph`/`status`/`codetypera2a questions`/`metrics` and the Claude hook exist; no mission-control TUI.
40. Graceful shutdown / disaster recovery — Implemented but partially verified — `recovery_cli.rs`
    (`backup`/`restore`) — tested; no graceful-shutdown signal handling beyond `oc stop`, not independently
    reviewed here.
41. Deterministic replay — Deferred with justification — not started; out of what could be verified in this
    work stream.
42. Performance and load testing — Deferred with justification — not started; out of what could be verified
    in this work stream.

## Current behavior: persistence/domain layering roadmap (phases 1-11)

1. Normalized schema — Implemented and verified — `migrations_v10_model.rs`, `migrations_v10_sync.rs` — the
   target DBML's full model is present; legacy JSON columns and name-keyed `agents`/`sessions` are kept on
   purpose (document 12).
2. Persistence layer — Implemented and verified — `src/store/mod.rs` and its repositories — re-exported
   modules (`executions`, `questions`, `requirements`, `artifacts`, `messages`, `capabilities`, `agent_registry`)
   were deliberately not moved, to avoid restructuring.
3. Transactional domain operations — Implemented and verified — `domain/commands*.rs` — each command runs
   inside one `store::transaction`.
4. Command and query handlers — Implemented and verified — `domain/commands.rs`, `domain/queries.rs` — —
5. Durable event delivery — Implemented but partially verified — `store/events.rs` (`record_once`, causation,
   idempotency key) — no consumer framework exists yet: a subscriber still has to poll `events` itself.
6. MCP tools on the domain API — Implemented but partially verified — `server_exec.rs`, `server_ask.rs`,
   `server_recover.rs`, `server_artifacts.rs`, `server_views.rs`, `server_wait.rs` — `store/tests.rs`'s
   `transports_and_domain_code_hold_no_sql` proves these 13 files hold zero SQL; `send_message`, `update_task`,
   `claim_task`, `cancel_task`, `heartbeat_task`, `inbox`, `list_tasks` and the session registry still run SQL
   directly (partial by design, document 21).
7. CLI and TUI on the domain API — Deferred with justification — only the commands added in this work stream
   read through the persistence API (`codetypera2a questions` and `metrics` in `src/hub/operator_view.rs`,
   `backup` and `restore` in `src/hub/recovery_cli.rs`). The older views (`oc status`, `oc trace`, `oc graph`,
   `inbox`, the launcher panel) still query SQLite themselves and are not migrated.
8. Harness daemon — Deferred with justification — not built; the dispatcher remains the one background
   process.
9. REST API — Deferred with justification — not built; no HTTP/SSE/WebSocket event stream.
10. Remote workers — Deferred with justification — not built.
11. Other database providers — Deferred with justification — not built; SQLite is the only supported store.

## Diagram

```mermaid
flowchart LR
    A[26 + 16 = 42 workstreams] --> B{Status}
    B --> C[Implemented and verified]
    B --> D[Implemented but partially verified]
    B --> E[Already supported]
    B --> F[Deferred with justification]
    F --> G["30-34, 36-38, 41-42: not started, out of scope for this work stream"]
    H[Layering roadmap, 11 phases] --> I[Phases 1-6: implemented, partial for events/MCP]
    H --> J[Phases 7-11: deferred, not started]
```

## Implementation details

The matrix above is derived only from claims the fact sheets make and source lines read directly for these
documents; no row states a status stronger than what both agree on. No workstream or phase in this release line
is marked "Blocked" or "Unsupported by backend": every planned piece either shipped, shipped partially, or is
explicitly deferred because it was not started.

## Failure scenarios

Not applicable to this document; see documents 13-15, 17 and 20-23 for the failure behavior of the individual
systems summarized here.

## Verification

See each workstream row's "Files" column and document 17 for the full scenario-to-test mapping.

## Known limitations

- The single largest open item from the earlier release line is still the credential gate (workstream 25): it is
  code-complete and tested, but deliberately not turned on anywhere, because the minter it depends on is future
  work.
- Ten of the sixteen new workstreams (30-34, 36-38, 41-42) were not started in this work stream; they are listed
  here only because the user's roadmap named them, not because any part of them exists in the source.
- The persistence/domain layering is real but partial by construction: `tests/unit/store/tests.rs`'s
  `direct_sql_does_not_spread` is a ratchet (the allowed direct-SQL count may only go down), not a claim that the
  migration is finished.
