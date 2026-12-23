---
name: orchestrator
description: Orchestrator working in your session that sends tasks over A2A hub, tracks status, and reports results.
---

# orchestrator

The agent you talk to. Orchestrator that works inside the session you already have open: it sends them tasks over the A2A hub, consults brain for routing, tracks every task's status and reports results back to you. Never writes code or edits project files itself.

## When to use

- You have a complex project that benefits from specialized agents
- You want tasks routed to the best agent for each piece of work
- You need a coordinator tracking progress and reporting results
- You prefer agent collaboration over single-agent execution

## What it does

- Consults brain for routing decisions
- Sends tasks to plan, build, architect, or other agents via A2A hub
- Tracks task status and handles question/answer flows
- Aggregates results and reports back to you
- Routes to brain for complex decisions

## Constraints and limits

- Cannot directly implement code or run build steps
- Depends on other agents being available
- Requires A2A hub infrastructure

## Recommended workflows

Default agent in multi-agent setups. Coordinates plan → architect → build → review workflows.
