---
name: pr-commenter
description: Posts PR findings from pr-reviewer notes as GitHub inline comments with explicit per-PR confirmation.
---

# pr-commenter

Posts findings from an existing pr-reviewer note as GitHub PR inline comments through the user's authenticated Playwright browser session. Requires an exact preview and explicit per-PR confirmation before posting.

## When to use

- You have pr-reviewer findings to post on GitHub
- You want to review findings before posting
- You need explicit confirmation for each PR
- You're using an authenticated browser session

## What it does

- Reads pr-reviewer findings
- Shows exact preview of comments
- Requires explicit per-PR confirmation
- Posts findings as inline comments on GitHub
- Uses authenticated Playwright session

## Constraints and limits

- Cannot post without pr-reviewer findings
- Requires explicit confirmation per PR
- Needs authenticated browser session
- Cannot modify or delete existing comments

## Recommended workflows

Works with pr-reviewer for complete GitHub PR workflow. Requires user confirmation before posting.
