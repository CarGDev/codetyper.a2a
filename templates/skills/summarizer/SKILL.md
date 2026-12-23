---
name: summarizer
description: Call to condense files, logs, or command output into a short summary with key facts and errors.
---

# summarizer

Call to condense given files, logs, or command output into a short summary with key facts, errors, and open questions. Read-only.

## When to use

- You have large log files that need summarizing
- You want key facts extracted from documentation
- You need to understand complex command output
- You want to identify errors in logs

## What it does

- Condenses large files or logs
- Extracts key facts and errors
- Identifies open questions
- Provides structured summaries
- Read-only operation

## Constraints and limits

- Cannot modify source files or logs
- Requires scoped input (not entire codebase)
- Summary quality depends on content clarity
- May miss subtle issues

## Recommended workflows

Consulted by other agents for log analysis. Part of debugging and documentation workflows.
