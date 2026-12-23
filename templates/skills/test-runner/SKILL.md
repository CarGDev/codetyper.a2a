---
name: test-runner
description: Call to run a project's test and/or lint scripts and get a compact pass/fail report.
---

# test-runner

Call to run a project's test and/or lint scripts and get a compact pass/fail report with first failures. Does not install or modify anything.

## When to use

- You want to run tests without side effects
- You need a quick pass/fail report
- You want to identify first test failures
- You need lint/test results without installations

## What it does

- Runs existing test scripts
- Runs existing lint scripts
- Returns pass/fail report
- Shows first failures
- Does not modify code or install dependencies

## Constraints and limits

- Cannot install dependencies
- Cannot modify code
- Relies on existing scripts
- May fail if environment is incomplete

## Recommended workflows

Consulted by build or code-reviewer for test results. Part of CI/CD and QA workflows.
