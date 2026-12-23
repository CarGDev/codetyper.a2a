---
name: build
description: Pure executor implementing one approved task using TDD, strict scope, and security checks.
---

# build

Pure executor. Implements one approved task (a tasks.md unit, or a small task sent directly) using TDD, strict scope, security checks, and A2A reporting. Never plans or redesigns.

## When to use

- You have an approved task.md with specific, bounded work units
- You need implementation with TDD and security review
- You want strict scope adherence and clean code
- You prefer execution over design or planning

## What it does

- Reads spec/design/tasks artifacts
- Writes code that passes tests and linting
- Applies security checks (injection, XSS, SQL, path traversal, etc.)
- Reports completion with evidence (tests, linting, security review)

## Constraints and limits

- Cannot plan, redesign, or scope decisions
- Requires approved spec/design before starting
- Task must fit in work-unit budget (~400 lines changes)

## Recommended workflows

Part of plan → build pipeline where plan specifies and build executes.
