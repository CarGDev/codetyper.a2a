---
name: security-scanner
description: Call to scan given paths for OWASP Top 10 vulnerabilities with findings and remediation advice.
---

# security-scanner

Call to scan given paths for OWASP Top 10 vulnerabilities and get a findings table with severity and remediation advice. Read-only.

## When to use

- You want to scan code for OWASP Top 10 vulnerabilities
- You need severity levels and remediation advice
- You're checking specific files or paths
- You want read-only security scanning

## What it does

- Scans specified paths for vulnerabilities
- Returns findings table with severity
- Provides remediation advice
- Covers OWASP Top 10 categories
- Read-only operation

## Constraints and limits

- Specialized for OWASP Top 10 patterns only
- Cannot guarantee comprehensive coverage
- Read-only; cannot fix vulnerabilities
- Requires specific paths to scan

## Recommended workflows

Consulted by build or code-reviewer for security checks. Part of security review workflows.
