---
name: Bug report
about: Something behaves wrong (crash, wrong verdict, provider parse failure…)
title: "[bug] "
labels: bug
assignees: ""
---

## What happened

<!-- Expected vs actual. Quote exact error strings. -->

## Steps to reproduce

1.
2.

## Environment

- OS / arch: <!-- e.g. Windows 11 x86_64 -->
- Rust: `rustc --version` →
- Commit: <!-- `git rev-parse --short HEAD` -->
- Brain provider: <!-- env var NAMES only (e.g. OPENAI_API_KEY set) — never values -->
- Mode: <!-- dry-run (default) or --live -->

## Output

```
<!-- cargo test / doctor / run output -->
```

## Safety impact

<!-- Did anything bypass guardrails, send real input unexpectedly, or leak content? If yes, also consider a private advisory (see SECURITY.md) instead of a public issue. -->
