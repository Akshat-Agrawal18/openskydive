## Summary

<!-- What changed, per crate/file. Why now? Link the issue if any. -->

## Verification evidence

<!-- Exact commands + exit codes + counts. Claims without evidence get sent back. -->

- [ ] `cargo test --workspace` — __ passed / __ failed
- [ ] `cargo clippy --workspace --all-targets` — clean
- [ ] `cargo fmt --all -- --check` — clean
- [ ] Smoke run (if behavior-facing): `cargo run -p open-skydive-cli -- doctor` / `run` output pasted below

## Safety checklist

- [ ] No real input synthesized by tests (`--live` code paths untouched or env-gated only)
- [ ] New dispatch paths pass `Guardrails::check` / `GuardedActuator`
- [ ] No secrets, keys, or captured content committed (env var **names** only)
- [ ] No raw AV retained on disk; secure-field values scrubbed
- [ ] Public trait APIs preserved, or all callers updated in this PR

## Docs

- [ ] `notes.md` entry added (what / why / evidence)
- [ ] `README.md` status table updated if behavior changed
- [ ] `ARCHITECTURE.md` updated if a design claim changed

## Notes

<!-- Anything reviewers should not miss: platform limits, follow-ups, deferred work. -->
