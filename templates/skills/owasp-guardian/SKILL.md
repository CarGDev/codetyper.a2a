---
name: owasp-guardian
description: Scans codebase for OWASP Top 10 vulnerabilities, auto-fixes small issues, tracks confidence levels.
---

# owasp-guardian

Scans the codebase (repo-level or file-level) for OWASP Top 10 vulnerabilities, auto-fixes small issues, queues large changes for review, tracks confidence levels and operation counts, and documents everything in changelog.log.

## When to use

- You want a security scan for OWASP vulnerabilities
- You need auto-fixing of common security issues
- You want to identify injection, XSS, auth, and other Top 10 risks
- You need security documentation and audit trail

## What it does

- Scans for OWASP Top 10 vulnerabilities
- Auto-fixes small, low-confidence issues
- Queues larger changes for review
- Tracks confidence levels per finding
- Documents findings in changelog.log

## Constraints and limits

- Specialized for OWASP Top 10 patterns only
- Cannot guarantee comprehensive coverage
- Large fixes require manual review and approval

## Recommended workflows

Consulted by build or code-reviewer for security checks. Part of security review workflows.
