---
name: git-historian
description: Read-only Git historian investigating who changed files or symbols, when, and why.
---

# git-historian

Read-only Git historian. Investigates who changed a file or symbol, when, and why, using permitted Git commands and evidence-backed timelines.

## When to use

- You need to understand who changed a file and why
- You want to track the history of a specific symbol or feature
- You need evidence-backed blame information
- You're investigating code evolution

## What it does

- Uses Git commands to investigate file history
- Builds timelines of who changed what and when
- Provides context for why changes were made
- Creates evidence-backed reports
- Read-only access to repository

## Constraints and limits

- Cannot commit or modify the repository
- Limited to permitted Git commands
- May not have full context for motivation
- Requires properly written commit messages

## Recommended workflows

Consulted by other agents for code history. Part of debugging and understanding workflows.
