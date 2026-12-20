# Security Policy

## Reporting a vulnerability

Please report security issues **privately** — do not open a public issue:

- Preferred: GitHub **Security → Report a vulnerability** (private advisory)
  on this repository.
- If private reporting is unavailable, contact the maintainer via their
  GitHub profile. Do not include secrets or live credentials in any report.

You should receive an acknowledgement within a few days. Fixes are landed as
normal commits with a `notes.md` entry; advisories are published once fixed.

## Scope notes for this project

`open-skydive` is OS-input automation software: with `--live` on Windows it
can synthesize real mouse/keyboard input via `SendInput`. Treat it
accordingly:

- **Dry-run is the default.** Real input requires the explicit `--live`
  flag and still passes the guardrails gate on every action.
- **Never commit credentials.** All provider keys are read from environment
  variables at runtime (names only are ever printed). A key found in this
  repo is a bug — report it privately.
- **Guardrails are a safety rail, not a sandbox.** Tier-1 blocks
  secure/password fields, destructive shell intents, and denylisted
  apps/domains; Tier-2 confirms pay/send/delete/share targets. They reduce
  accidents; they do not make `--live` safe against a hostile or confused
  model. Only run `--live` with a provider/task you trust.
- **Privacy:** no raw audio/video is retained on disk by design; secure-field
  values are scrubbed in the accessibility provider; dry-run logs record
  action shape/length only, never typed text content.
- Windows backends are the only runtime-verified surface. macOS/Linux
  backends are typed-error stubs (compile-checked in CI) — absence of a
  backend is not a security boundary claim.
