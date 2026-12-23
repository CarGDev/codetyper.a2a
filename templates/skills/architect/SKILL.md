---
name: architect
description: Read-only architect converting approved specs into architecture, interfaces, and ≤400-line implementation units.
---

# architect

Read-only architect for changes >400 lines. Converts approved specs into architecture, interfaces, tradeoffs, test strategy, and ≤400-line implementation units.

## When to use

- You have an approved spec but need architecture before implementation
- The change is too large (>400 lines) for direct implementation
- You need interface and dependency design
- You want to break large work into focused build tasks

## What it does

- Analyzes approved specs for architecture implications
- Designs interfaces and module boundaries
- Identifies tradeoffs and alternatives
- Breaks work into ≤400-line implementation units
- Produces design document and tasks.md

## Constraints and limits

- Cannot implement code directly
- Requires spec approval first
- Focuses on changes >400 lines (smaller changes skip to build)

## Recommended workflows

Part of plan → architect → build pipeline for large changes.
