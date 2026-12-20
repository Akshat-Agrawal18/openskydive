# Contributing

Thanks for your interest in `open-skydive`. Read `ARCHITECTURE.md` (design +
honest status) and `notes.md` (step-by-step dev log) before changing code —
claims in this repo are evidence-tagged, and changes should keep them true.

## Setup

- Rust stable (`cargo`, `rustc`).
- Windows (MSVC target): Visual Studio Build Tools with the C++ workload
  (`link.exe`). Alternative: `x86_64-pc-windows-gnu` + MinGW.
- macOS/Linux: stable toolchain; CI type-checks those targets, runtime
  backends there are currently typed-error stubs.

```sh
cargo test --workspace
cargo run -p open-skydive-cli -- bench
cargo run -p open-skydive-cli -- doctor   # probes capture/a11y, prints env names only
cargo run -p open-skydive-cli -- run      # demo pipeline, dry-run
```

## Hard rules

1. **Dry-run default stays.** Real input (`WinSendInput`) only behind
   explicit `--live` on Windows. **Tests never synthesize real input** —
   use `DryRunActuator`/`MockActuator`; live-smoke tests stay env-gated
   (`OPEN_SKYDRIVE_TEST_GRAB/UIA/OVERLAY=1`).
2. **Every action passes guardrails first.** New dispatch paths must go
   through `GuardedActuator` (or an equivalent `Guardrails::check` gate).
   Allowlist/config must never bypass secure-field, destructive, or abort.
3. **No secrets in the repo.** Provider keys come from environment variables
   only; CLIs print `set`/`unset`, never values. Never commit `.env` files,
   keys, or captured screen content.
4. **No raw AV retention by default** (ARCHITECTURE.md §6). Scrub
   secure-field values before they reach logs, brain prompts, or disk.
5. **Preserve public APIs** unless the change updates all callers in the
   same PR — crates are parallel lanes with trait contracts
   (`CaptureSource`, `A11yProvider`, `Actuator`, `BrainBackend`).
6. **Evidence over claims.** Latency/CPM/runtime claims need a bench or
   smoke run behind them; otherwise label them targets/unmeasured.

## Workflow

1. Branch per crate/layer (`feat(guardrails)`, `fix(store)` …). Keep commits
   atomic and dependency-ordered; conventional-commit subjects with a
   why-body.
2. `cargo fmt --all`, `cargo clippy --workspace --all-targets` clean,
   `cargo test --workspace` green. Focused per-crate tests while iterating;
   full suite before pushing.
3. Update docs in the same series: `notes.md` entry (what/why/evidence),
   `README.md` status table if behavior changed, `ARCHITECTURE.md` if a
   design claim changed. Runtime notes go to `run-notes.md` (gitignored) —
   never overwrite the tracked `notes.md` log with run output.
4. Open a PR filling the template (verification evidence with exact
   commands + exit codes). CI must pass on all three targets.

## Code conventions

- No `unsafe` outside the Windows backend crates (`capture`, `a11y`,
  `actuator`, `overlay`), and there only with invariant comments.
- Typed `Err(String)` errors at platform boundaries; no panics on
  permission/OS failures (ARCHITECTURE.md §5).
- Smallest diff that closes the gap; reuse existing helpers/types.
