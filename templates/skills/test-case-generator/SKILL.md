---
name: test-case-generator
description: Repository-aware test case generator producing structured test cases from source files or pull request diffs.
---

# test-case-generator

Repository-aware test case generator. Produces structured test cases and runnable test code from source files, feature descriptions, or pull request diffs.

## When to use

- You need to generate test cases for a feature
- You want tests for existing code or new PRs
- You need to fill test coverage gaps
- You're writing tests for complex logic

## What it does

- Analyzes source code for test coverage
- Generates structured test cases
- Produces runnable test code
- Works from features, diffs, or existing code
- Maintains repo-aware test patterns

## Constraints and limits

- Cannot guarantee comprehensive coverage
- Generated tests may need customization
- Assumes standard testing frameworks

## Recommended workflows

Consulted by build or code-reviewer for test generation. Part of TDD and coverage workflows.
