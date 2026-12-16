# Orchestration documentation index

One page per topic of the A2A orchestration engine (hub schema v10). Read `20-known-limitations.md` alongside
whichever document you need: nothing here claims the system is complete where a fact sheet said otherwise.

1. [01-current-architecture.md](01-current-architecture.md) — the hub, dispatcher and backends today.
2. [02-gap-analysis.md](02-gap-analysis.md) — what the pre-orchestration system could not do and why.
3. [03-target-architecture.md](03-target-architecture.md) — the architecture this work was built toward.
4. [04-task-and-execution-lifecycle.md](04-task-and-execution-lifecycle.md) — task states, attempts, and how
   one becomes the other.
5. [05-control-protocol.md](05-control-protocol.md) — the MCP tool call protocol between an agent and the hub.
6. [06-reliable-communication.md](06-reliable-communication.md) — nudge delivery, retries, dead letters and
   acknowledgment.
7. [07-question-broker.md](07-question-broker.md) — how a blocking question is asked, stored and answered.
8. [08-backend-lifecycle.md](08-backend-lifecycle.md) — opencode/Claude Code sessions, leases and hand-over.
9. [09-capability-registry.md](09-capability-registry.md) — declared, denied, reported and verified capabilities.
10. [10-recovery-engine.md](10-recovery-engine.md) — the failure taxonomy and the retry/reassign policy.
11. [11-requirements-and-context.md](11-requirements-and-context.md) — canonical requirements (four scopes)
    and `get_current_task` context recovery.
12. [12-persistence-and-migration.md](12-persistence-and-migration.md) — the full v10 schema (now the whole
    target model), migration safety, backup/restore, and the DBML comparison.
13. [13-concurrency-and-execution-safety.md](13-concurrency-and-execution-safety.md) — `store::transaction`,
    atomic claims, the execution fence, and single-writer discipline.
14. [14-security-and-authorization.md](14-security-and-authorization.md) — who may call what, verification's
    self-check, the permission hook, opt-in command execution, and redaction.
15. [15-observability.md](15-observability.md) — event identity/causation, `tool_executions`, `model_usage`,
    `get_task` trace/tree views, and `codetypera2a metrics`.
16. [16-mcp-tool-reference.md](16-mcp-tool-reference.md) — all 24 hub tools, the `get_task` views, and the
    legacy-to-typed migration.
17. [17-integration-test-strategy.md](17-integration-test-strategy.md) — scenario categories mapped to test
    functions, and what is not covered.
18. [18-implementation-results.md](18-implementation-results.md) — the 42-workstream implementation matrix and
    the persistence/domain layering roadmap.
19. [19-operational-runbook.md](19-operational-runbook.md) — commands and the environment variable table.
20. [20-known-limitations.md](20-known-limitations.md) — every limitation and deferred item, by cause.
21. [21-persistence-and-domain-api.md](21-persistence-and-domain-api.md) — the `store`/`domain` layering, what
    moved, and what still runs SQL directly.
22. [22-task-contracts-and-verification.md](22-task-contracts-and-verification.md) — acceptance criteria, the
    `verifying` state, repair, and opt-in harness checks.
23. [23-checkpoints-and-resume.md](23-checkpoints-and-resume.md) — saving and resuming progress across retries,
    reassignment and compaction.
