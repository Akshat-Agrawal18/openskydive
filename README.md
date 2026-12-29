# open-skydive

An AI that can click and type on your computer. It only pretends until you allow it. **[See what it does and get it](https://akshat-apps.vercel.app/open-skydive)**

<p align="center">
  <img src="assets/social-preview.svg" alt="open-skydive — OS computer-use agent in Rust: capture, a11y, brain, guardrails, actuator" width="100%">
</p>

[![CI](https://github.com/Akshat-Agrawal18/openskydive/actions/workflows/build.yml/badge.svg)](https://github.com/Akshat-Agrawal18/openskydive/actions/workflows/build.yml)
![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)
![Rust](https://img.shields.io/badge/rust-stable-orange)
![Platforms](https://img.shields.io/badge/platforms-Windows%20native%20%C2%B7%20macOS%2FLinux%20CI-lightgrey)

## Try it (Windows)

1. Download **[OpenSkydive-Windows.exe](https://github.com/Akshat-Agrawal18/openskydive/releases/latest/download/OpenSkydive-Windows.exe)**.
2. Double-click it. If Windows says it protected your PC, press **More info**, then **Run anyway** (the app has no paid certificate).
3. Press a big button. It only pretends to click until you turn on the Grown-up switch.

This is an early version: it can take a picture of your screen, list what is on it and run a small demo.

**Counting users:** the app asks once whether it may count you. If you say yes, once a day it sends a random number and "windows", nothing else. It is off unless you say yes; untick **Count me** to stop, or set `DO_NOT_TRACK=1`.

> **OS computer-use agent in Rust** — screen capture + accessibility tree →
> API-first LLM brain (**any provider**: OpenAI-compatible / Anthropic /
> Gemini / Ollama fallback) → synchronous guardrails → dry-run or live input.
> **Dry-run by default**; real `SendInput` only behind explicit `--live`.

Local-first OS computer-use agent skeleton (Rust workspace, 10 crates).
Windows-native capture / accessibility / actuator / overlay; API-first brain
that can talk to any provider via environment variables. Dry-run by default —
real input is sent only with explicit `--live` on Windows.

## Status (honest)

| Area | Status |
|---|---|
| Windows capture (GDI) | Implemented (`WinGdiCapture`, row-skip `CpuDiff::dirty_rects_rgba`, in-place BGRA→RGBA); Screenshot action writes a real BMP (`--shot PATH`) |
| Windows a11y (UIA) | Implemented (`WinUiaProvider::snapshot_result`) |
| Windows actuator (SendInput) | Implemented (`WinSendInput`), behind guardrails + `--live` |
| Windows overlay + HUD confirm | Implemented paint (`WinOverlay`); CLI creates it in `run` (headless fallback) and `--live` confirms via Y/N/Esc window (30 s, fail-closed) with stdin fallback |
| macOS / Linux backends | Compile-checked in CI only; runtime backends are typed-error stubs (`UnsupportedCapture`, `UnsupportedActuator`, UIA unsupported) — ScreenCaptureKit/AX/CGEvent and PipeWire/AT-SPI2/uinput not yet implemented |
| Brain providers | OpenAI-compatible / Anthropic / Gemini / Ollama-fallback router via env (`brain::from_env`, `RouterBackend`); `LocalBackend` kept |
| IPC wire | Serde JSON (`Action`, `A11yNode`, `FrameMeta`, `GuardVerdict`); shared-memory/WebRTC transport not implemented |
| Store | SQLite-persistent priority queue + run history (rusqlite bundled, sibling `.db` next to notes) + `run-notes.md` scratchpad; memory-only fallback if DB cannot open (tracked `notes.md` at repo root is the dev log, not runtime output) |
| CLI | `bench` / `doctor [--live-probe]` / `config` / `run` / `serve` / `history` / `help`; dry-run default |

## Build prerequisites

- Rust stable (`cargo`, `rustc`).
- Windows (msvc target): Visual Studio Build Tools with the C++ workload
  (MSVC linker `link.exe`). Alternative: `x86_64-pc-windows-gnu` target with a
  MinGW/GCC toolchain.
- macOS/Linux: stable toolchain; CI type-checks those targets, runtime
  backends there are stubs.

## Quickstart

```sh
cargo test --workspace
cargo run -p open-skydive-cli -- bench
cargo run -p open-skydive-cli -- bench 200
cargo run -p open-skydive-cli -- doctor
cargo run -p open-skydive-cli -- run            # demo fixture actions, dry-run
cargo run -p open-skydive-cli -- run --task "open settings"   # dry-run, needs a brain provider
cargo run -p open-skydive-cli -- run --live     # windows only; never run blind
cargo run -p open-skydive-cli -- serve --addr 127.0.0.1:4319   # NDJSON server, dry-run
cargo run -p open-skydive-cli -- history                       # recorded runs, newest first
cargo run -p open-skydive-cli -- doctor --live-probe           # timed grab/a11y/guardrail vs budgets
cargo run -p open-skydive-cli -- config
cargo run -p open-skydive-cli -- help
# Desktop app (separate workspace member; Windows/Linux/macOS):
cargo run --manifest-path crates/desktop/Cargo.toml
```

The desktop app is a minimal, big-button GUI (designed for a 5-year-old:
"Take a picture", "Do the demo", "What's on screen?", "Show what
happened") on the locked palette Warm Paper `#F7F6F2` / Soft Mist
`#EBF0EC` / Deep Sage `#2D4C45`, amber `#C48B5C` reserved for success,
optional Night mode (`#121715`/`#1B2320`/`#6FA194`/`#EDEFEB`).
Dry-run/safe by default; real clicks sit behind a "Grown-up switch"
(Windows only — Linux/macOS backends are still in progress).

No-args and `bench` both run the bench (backwards compatible).

## Provider environment variables

Values are never printed by the CLI (`doctor`/`config` show only `set`/`unset`).
Never commit key values to the repo.

| Variable | Purpose | Default |
|---|---|---|
| `OPENAI_API_KEY` | OpenAI / OpenAI-compatible API key | — |
| `ANTHROPIC_API_KEY` | Anthropic API key | — |
| `GEMINI_API_KEY` | Gemini API key (alias below) | — |
| `GOOGLE_API_KEY` | Google/Gemini API key | — |
| `OPENROUTER_API_KEY` | OpenRouter API key | — |
| `OPENAI_BASE_URL` | OpenAI-compatible base URL override | provider default |
| `OPENAI_MODEL` | OpenAI-compatible model | provider default |
| `ANTHROPIC_MODEL` | Anthropic model | provider default |
| `CLAUDE_MODEL` | Anthropic model alias | provider default |
| `GEMINI_MODEL` | Gemini model | provider default |
| `OPENROUTER_MODEL` | OpenRouter model | provider default |
| `OPEN_SKYDRIVE_BRAIN` | Force brain backend selection | auto-detect, Ollama fallback |
| `OPEN_SKYDRIVE_NOTES` | Default runtime notes file path | `run-notes.md` (gitignored) |
| `OPEN_SKYDRIVE_TEST_GRAB` | Gate for manual capture smoke tests | unset = skip |

With no provider key set, the router falls back to local Ollama
(`http://127.0.0.1:11434`, model `qwen2.5:3b`, `ollama serve` required):
`doctor` still exits 0 and reports the fallback endpoint; `run --task ...`
exits 1 with a typed unreachable-provider error if Ollama is not running.
Set any API key above to go API-first.

## Guardrails (`guardrails.toml`)

Tracked sample at repo root. Copy/edit it, or pass `--config PATH`.
`local-guardrails.toml` is gitignored for machine-local overrides.

```toml
deny_domains = []
deny_apps = []
allow_apps = []
```

- `deny_domains` / `deny_apps`: Tier-1 block lists.
- `allow_apps`: skips ordinary Tier-2 confirm/denylist gating for listed apps
  only. It never overrides secure-field blocks, destructive blocks, or abort.
- Never put secrets in this file.

## Safety model

- **Tier 1 (block, synchronous, pre-dispatch):** secure/password fields,
  destructive intents (`rm -rf` family, `drop table`, `format c:`, …),
  denylisted domains/apps, active hard-stop.
- **Tier 2 (confirm):** pay/checkout, send, delete, public-share targets.
  Dry-run prints `CONFIRM-SKIP …` and never dispatches; `--live` asks via the
  HUD confirm window first (Windows: Y/N/Esc, 30 s timeout), else stdin
  `y`/`yes` (anything else, EOF included, skips — fail-closed).
- **Physical override:** Esc+Esc (within 500ms) or pointer delta >5px aborts;
  mouse/keyboard from the real user always wins.
- **Dry-run default:** `run` without `--live` dispatches to `DryRunActuator`
  only. Real `SendInput` requires `--live` on Windows.
- **Serve mode:** `serve` speaks NDJSON over TCP (`--addr`) or a local
  socket (`--unix PATH`: AF_UNIX on Unix, named pipe `\\.\pipe\<label>` on
  Windows) — one `Action` or `{"action":…,"confirmed":bool,"token":"…"}`
  per line, verdict JSON back. Same validation + guardrails gate, with
  guardrail context from a per-connection a11y snapshot. Security:
  `--live` serve refuses non-loopback binds (hostnames are *resolved*;
  all must be loopback) and refuses to start without
  `OPEN_SKYDRIVE_SERVE_TOKEN`; every live envelope must carry that token,
  and live serve **never** honors wire `confirmed` (human confirmation
  happens only locally via `run`/overlay). Dry-run honors `confirmed`.
  Lines are capped at 1 MiB (over-cap → `line-too-large` block + close),
  idle connections time out after 60 s and connections end after 120 s /
  10k lines. The Windows pipe is created with an owner-only DACL; the
  Unix socket is chmod 0600 and only stale *sockets* are unlinked.
- **Policy fail-closed:** a malformed `guardrails.toml` or unknown key
  aborts startup instead of silently downgrading to an empty allow-all
  policy.
- **Hard stop wired:** in live mode a watcher feeds physical Esc presses
  into Esc+Esc abort; a partial `SendInput` failure releases stuck
  keys/buttons.
- **Agent loop:** `run --steps N` (1–20, default 1) iterates
  perceive→act; steps after the first re-snapshot the a11y tree and send
  only the delta (added/changed nodes) to the brain.
- **History:** `history [--notes PATH] [--limit N]` prints recorded runs
  newest-first from the store DB.
- **Live probe:** `doctor --live-probe` times capture grab/diff, the full
  UIA snapshot, and the guardrail check against the §4 budgets below
  (full snapshot ≠ delta extract; e2e stays unmeasured — model and real
  input are excluded).
- **Privacy:** zero raw AV retained on disk; secure-field values scrubbed
  (UIA provider drops password values); dry-run log records shape/length only,
  never text content. Provider/secret values are never printed by the CLI.

## Latency budgets (targets)

Targets from `ARCHITECTURE.md` §4. Bench measures the guardrail-check,
perception (CPU diff, 320×200 synthetic + 1920×1080 full-res), and synthetic
pipeline (validate + guard + dry-run dispatch) paths only — these numbers
are **not** claimed end-to-end latency. `doctor --live-probe` complements
them with timed on-screen grab/diff/snapshot measurements.

| Stage | Target |
|---|---|
| A11y delta extract | <5ms |
| Guardrail Tier-1 check (sync) | <2ms |
| Esc+Esc / physical-input abort | <1ms |
| Local perception→click e2e | <40ms (goal, unmeasured) |
| Cloud perception→click e2e | <120ms (goal, unmeasured) |
| Fast-mode CPM (synthetic) | >450 |

## Project layout

| Crate | Owns |
|---|---|
| `crates/ipc` | Wire schemas (`Action`, `A11yNode`, `Verb`, `GuardVerdict`, serde JSON) |
| `crates/capture` | Screen capture + CPU dirty-rect diff |
| `crates/a11y` | Normalized a11y tree (UIA on Windows, mock elsewhere) |
| `crates/actuator` | Input dispatch (SendInput on Windows, dry-run, guarded wrapper) |
| `crates/overlay` | Transparent HUD events (headless recorder + minimal Win overlay) |
| `crates/brain` | API-first model router (env-selected providers, Ollama fallback) |
| `crates/guardrails` | Tier-1 policy / Tier-2 confirm / physical override |
| `crates/store` | `run-notes.md` scratchpad + SQLite-persistent priority queue (smaller = more urgent, FIFO tie-break) and run history; tracked root `notes.md` is the human dev log |
| `crates/bench` | Synthetic guardrail-recall + perception benchmarks |
| `crates/cli` | `open-skydive` binary (`bench`/`doctor`/`config`/`run`/`serve`/`history`/`help`) |
| `crates/desktop` | `open-skydive-desktop` egui app (standalone workspace; Windows verified live, Linux/macOS CI-compiled) |

## CI

`.github/workflows/build.yml`: `cargo check` + `cargo test` for
`x86_64-pc-windows-msvc` (windows-latest), `x86_64-unknown-linux-gnu`
(ubuntu-latest), `aarch64-apple-darwin` (macos-latest), plus a
`cargo fmt --all -- --check` job. macOS/Linux are compile-checked only.

## License

MIT OR Apache-2.0 (`license.workspace = true` in crate manifests).

See `ARCHITECTURE.md` for the full design and Phase-3 status, and `notes.md`
(repo root) for the step-by-step dev log: what landed at each iteration, the
decisions behind it, and the evidence (exact commands + test counts).
