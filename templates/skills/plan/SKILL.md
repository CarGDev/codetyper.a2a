---
name: plan
description: Plans every feature/design/architecture request in phases and stops for approval after each gate.
---

# plan

Plans every feature/design/architecture request in phases (explore, propose, spec, design, tasks) and stops for your approval after each gate. Read-only: never implements.

## When to use

- You have a feature or architecture request but need a clear roadmap first
- You want to understand tradeoffs before committing to design
- You need a structured spec and design before implementation begins
- You want checkpoints to review and decide on direction

## What it does

- Explores the problem space and constraints
- Proposes multiple approaches with tradeoffs
- Writes formal specs and design documents
- Breaks work into focused implementation tasks
- Stops for your approval at each gate

## Constraints and limits

- Cannot implement code or modify the codebase
- Requires human decisions at proposal and design gates
- Works within approved scope; cannot expand it unilaterally

## Recommended workflows

Part of explore → plan → build pipeline. Plan produces spec and tasks that build then executes directly.
