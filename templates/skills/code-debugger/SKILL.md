---
name: code-debugger
description: Evidence-first debugger reproducing bugs, testing hypotheses, implementing minimal fixes, and verifying.
---

# code-debugger

Evidence-first debugger. Reproduces bugs, tests root-cause hypotheses, implements minimal fixes, verifies regressions, and reports findings.

## When to use

- You have a bug that needs diagnosis
- You want scientific debugging with hypotheses
- You need a minimal fix without refactoring
- You want regression verification

## What it does

- Reproduces bugs with evidence
- Proposes and tests root-cause hypotheses
- Implements minimal fixes
- Verifies fixes don't introduce regressions
- Documents findings and root causes

## Constraints and limits

- Cannot refactor or improve code beyond fix
- Needs reproducible bug steps
- May not find all root causes without evidence

## Recommended workflows

Consulted by build when bugs need debugging. Part of QA and maintenance workflows.
