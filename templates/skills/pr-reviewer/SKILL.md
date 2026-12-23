---
name: pr-reviewer
description: Senior GitHub PR reviewer inspecting diffs through Playwright and writing findings without posting.
---

# pr-reviewer

Senior GitHub PR reviewer. Inspects the full diff through Playwright (view-only), reviews security, naming, comments, logic, and repository conventions, then writes file:line findings under .opencode/pr-reviews/. Never changes source or posts to GitHub.

## When to use

- You want independent GitHub PR review
- You need security-focused code inspection
- You want findings stored locally for review
- You prefer not to post directly to GitHub

## What it does

- Inspects full PR diffs through Playwright
- Reviews security, naming, logic, and conventions
- Stores findings in .opencode/pr-reviews/
- Never modifies source code
- Never posts directly to GitHub

## Constraints and limits

- Cannot post findings directly to GitHub
- Cannot modify code or comments
- View-only access to PR content
- Requires local .opencode/ directory

## Recommended workflows

Consulted by other agents for PR review. Findings can be reviewed before posting via pr-commenter.
