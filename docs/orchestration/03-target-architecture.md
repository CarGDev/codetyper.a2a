# Target architecture: conceptual components mapped to real modules

## Problem

A design for this engine can be described with conceptual components (an execution context manager, a task state
machine, a result handler, and so on) and with layers (transports, domain, persistence). Readers need to know
which real module implements each component, which layer it lives in, and which components were deliberately left
out as separate abstractions.

## Why it matters

Without this map, a reader comparing a design document to the code either assumes a missing class means a missing
feature, or goes looking for an object that was never meant to exist, or trusts a layer boundary that the code does
not actually enforce everywhere.

## Current behavior

| Conceptual component      | Layer            | Real module(s)                     | Notes                                    |
| ------------------------- | ---------------- | ---------------------------------- | ---------------------------------------- |
| Execution context manager | domain/store     | `commands.rs`, `store::executions` | Plain functions on a `Connection`        |
| Task state machine        | store            | trigger (`migrations_v10.rs:95`)   | Syncs execution state, incl. `verifying` |
| Dispatcher                | own process      | `dispatcher.rs`, `tick_stages.rs`  | 12 stages per tick                       |
| Result handler            | domain/transport | `commands::complete_execution`     | `hub::results` validation is pure        |
| Verification engine       | domain           | `domain::verification`             | Contracts, verdicts, repair loop         |
| Question broker           | store            | `store::questions`                 | One row per question, any mechanism      |
| Capability registry       | store            | `store::capabilities`              | Declared, denied, reported: not merged   |
| Recovery engine           | domain-adjacent  | `hub::recovery` + `recover_ops`    | `decide` is pure, applied under a tx     |
| Notification delivery     | store/dispatcher | `notifications`, `followup`        | Mirrored into delivery/receipt rows      |
| Turn inspector            | dispatcher       | `dispatcher::turn_inspect`         | Deterministic text classifier            |
| Continuation guard        | dispatcher       | `Facts.checkpoint` + one-shot rule | Stops a resent dead end or guess         |
| Persistence API           | store            | `src/store/`                       | `transaction`, `StoreError`, typed ids   |

## Diagram

```mermaid
flowchart TB
    subgraph Transports[Transports: no SQL]
        SE[server_exec.rs]
        SA[server_ask.rs]
        SR[server_recover.rs]
        SAR[server_artifacts.rs]
        SV[server_views.rs]
        SW[server_wait.rs]
    end
    subgraph Domain[src/domain: no SQL]
        CMD[commands.rs]
        CMDQ[commands_questions.rs]
        CMDR[commands_recovery.rs]
        QRY[queries.rs]
        VER[verification.rs]
    end
    subgraph Store[src/store: the only SQL for these flows]
        TASKS[tasks.rs]
        REPORTS[reports.rs]
        NOTIF[notifications.rs]
        EVT[events.rs]
        CKPT[checkpoints.rs]
        CONTR[contracts.rs]
        EXE[executions.rs]
        QBROKER[questions.rs / question_broker.rs]
    end
    subgraph Legacy[Still direct SQL: bounded, not growing]
        SEND[send_message]
        UPD[update_task]
        CLAIM[claim_task]
        DISPSTAGES[dispatcher follow-up stages]
    end
    DB[(SQLite)]
    SE --> CMD
    SE --> VER
    SA --> CMDQ
    SR --> CMDR
    SAR --> CMD
    SV --> QRY
    CMD --> TASKS
    CMD --> REPORTS
    CMD --> EXE
    CMDQ --> QBROKER
    CMDR --> NOTIF
    VER --> CONTR
    VER --> EVT
    TASKS --> DB
    QBROKER --> DB
    Legacy --> DB
```

## Implementation details

Layer rule and how it is enforced:

| Rule                                                                                  | Enforcement                                        |
| ------------------------------------------------------------------------------------- | -------------------------------------------------- |
| A transport holds no SQL: it parses args, builds a `Caller`, calls a command or query | 13 files, zero SQL calls                           |
| New state changes go through `src/store`, not ad hoc SQL                              | hub ≤26 statements, dispatcher ≤64; only goes down |
| A command runs in one transaction; result and side effects commit together            | `store::transaction`, every command                |

Enforcement code: `tests/unit/store/tests.rs::transports_and_domain_code_hold_no_sql` and `::direct_sql_does_not_spread`
for the first two rules; `src/store/mod.rs:135-160` plus `Hub::tx` for the third.

What still bypasses the persistence API, honestly: `send_message`, `update_task`, `claim_task`, `cancel_task`,
`heartbeat_task`, `inbox`, `list_tasks`, the session registry (`server_sessions.rs`), and the dispatcher's
delivery stages (nudge claiming, lease sweep, release, retry/delivery-budget bookkeeping) all still run SQL
directly against `src/hub/db.rs`'s connection. This is not an oversight: the user asked to avoid restructuring
these pre-existing, heavily tested handlers in the same change that introduced the layering. The ratchet test
means this list can only shrink.

Components deliberately NOT created as separate abstractions, and why:

- **A standalone execution-context "manager" service.** `executions.rs` is a set of functions that take the
  caller's `&Connection`; a separate service would add a process boundary and a second place for the fence
  (`check_fence`, `executions.rs:213-237`) to drift from the data it guards.
- **A typed state-machine enum with transition methods.** States stay plain strings; `tasks.state` has no `CHECK`
  constraint at all (`src/hub/migrations.rs:49`), because the state that matters is read by several languages'
  worth of callers (the hub, the dispatcher, `oc graph`, the opencode/Claude plugins) and validated at the point
  each writer sets it, not by a column constraint.
- **A notification delivery service distinct from the dispatcher's nudge stages.** Acknowledgment, reminders and
  the new delivery-attempt mirror all extend the same `nudges` table and the same per-tick stages already used
  for assignee and requester wake-ups, rather than introducing a parallel outbox.
- **A separate `get_current_execution`, `get_inbox`, `acknowledge_event`/`resolve_event`,
  `find_compatible_agents`/`get_agent_capabilities`, `get_child_tasks`/`get_pending_dependencies`,
  `get_question`/`get_pending_questions`, or `escalate_question`/`cancel_question` tool.** Each is covered by an
  existing or extended tool instead, to avoid a 24-tool catalog growing into dozens of near-duplicates.
- **A harness daemon separate from the dispatcher, a REST/HTTP API, or remote workers.** Not built; the dispatcher
  remains the one background process, and all access is through the MCP hub or the CLI.

## Failure scenarios

A conceptual component with no dedicated module (the task state machine, the continuation guard) has no single
point of failure to isolate; its correctness depends on the SQL trigger and the one-shot checks staying consistent
with every writer, which is why `migrations_v10_tests.rs` checks the trigger's effect directly rather than through
a Rust-level state object.

## Verification

`tests/unit/store/tests.rs` (layer rule, transaction semantics, idempotent events, context tree), `tests/unit/hub/
migrations_v10_tests.rs` (trigger behavior), `tests/unit/hub/executions_tests.rs` (fence and attempt history), `tests/unit/
hub/results_tests.rs` (result handler validation), `tests/unit/hub/server_contract_tests.rs` (verification engine),
`tests/unit/dispatcher/turn_inspect_tests.rs` (continuation guard one-shot behavior), `tests/unit/dispatcher/followup_tests.rs`
(notification delivery extensions).

## Known limitations

- This mapping reflects the code read for this work; it is not a guarantee that no other conceptual grouping could
  describe the same modules differently.
- The layering is PARTIAL by design (see the bypass list above); a reader must not assume every state change in
  this codebase goes through `src/domain` and `src/store` yet.
