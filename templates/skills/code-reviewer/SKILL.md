---
name: code-reviewer
description: Read-only code reviewer inspecting files and diffs for bugs, security, logic, and style issues.
---

# code-reviewer

Read-only code reviewer. Inspects scoped files/diffs for bugs, security, logic, naming, and comment issues; reports prioritized findings without modifying code.

## When to use

- You want independent code review before merging
- You need security-focused inspection for critical changes
- You want style and logic issues identified
- You prefer review without auto-fixing

## What it does

- Inspects scoped code files or diffs
- Identifies bugs, security issues, and logic errors
- Checks naming, comments, and code style
- Prioritizes findings by severity
- Reports findings without suggesting fixes

## Constraints and limits

- Cannot modify code or suggest fixes
- Read-only access only
- Requires scoped input (not full codebase review)

## Recommended workflows

Part of build → code-reviewer review gate. Used in pull request reviews and before merges.
