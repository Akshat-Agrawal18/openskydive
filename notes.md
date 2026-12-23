# open-skydive — notes.md (dev log)

Tracked human log of what landed at each step, why, and how it was verified.
This file is **not** runtime output: the CLI writes run summaries to
`run-notes.md` (gitignored, default path, override with `--notes` /
`$OPEN_SKYDRIVE_NOTES`).

Companion docs: `README.md` (use/build/configure) · `ARCHITECTURE.md`
(design spec, REA evidence tags, §12 Phase-3 status).

**Maintenance rule:** every future change appends a dated entry here in the
same commit series: what changed (per crate/file), the decision + rejected
alternative, exact verification commands + results, and what remains open.

---

## Phase 1 — spec only (2026-12-15, per ARCHITECTURE.md §1–§10)

- Host + REA probes recorded: Windows NT 10.0.26300.0 AMD64; node/cargo
  present; REA 5.0.0 composite provider available but Ghidra/IDA
  `not_configured`, Hopper unsupported on Windows → deep decompile blocked.
- No lawful Skydive/ChatGPT-desktop target binary on this host → Skydive
  internals marked `[unknown]`, design derived from documented OS APIs
  (`[inferred]`). Rule set then and now: never fabricate REA evidence.
- Designed 10-crate workspace (capture/a11y/actuator/overlay/brain/
  guardrails/store/ipc/bench/cli), IPC schemas (§3), latency budgets (§4),
  platform matrix (§5), guardrail tiers (§6), speculative brain (§7),
  verification plan (§8: bench + 3-target CI).

## Phase 2 — runnable slice, mocks only (ARCHITECTURE.md §11)

- All 10 crates created with traits + mocks; guardrails Tier-1 basics,
  CPU dirty-rect, priority-queue sketch, `bench` CLI.
- `cargo check --workspace` passed (MSVC + GNU typecheck).
- `cargo test` **blocked on that host at that time**: no `link.exe`
  (VS Build Tools absent), MinGW lacked `libgcc_eh`. Tests written, unrun.
- serde dropped: crates.io DNS unresolvable on host → schemas stayed plain
  structs, JSON wire format deferred.
- Next steps recorded: install VS Build Tools **or** rely on CI; wire Ollama;
  Windows UIA/WGC backends.

## Phase 3 — completion (2026-12-20, this session)

### Scope decisions (asked user before writing code)

1. **Full Windows native** (chosen) over hardened-core-only / docs-only.
   Consequence: real UIA/GDI/SendInput/overlay on Windows; macOS+Linux stay
   typed-error stubs, compile-checked in CI only — never claimed runtime.
2. **Dry-run default** for real input (chosen): `run` logs actions via
   `DryRunActuator`; real `SendInput` only behind explicit `--live` (Windows).
3. **API-first brain** (user override of the suggested Ollama-first): any
   cloud provider via env key first, local Ollama only as fallback.
4. Pre-flight probe overturned §11 blockers: VS BuildTools 18 present,
   `cargo test --workspace` green, crates.io reachable, Ollama down/absent.
   → serde/ureq/windows-crate deps viable; no zero-dep hand-rolled JSON.

### Step 1 — `ipc` serde wire format (`feat(ipc)` commit)

- `Verb/Action/Rect/A11yNode/FrameMeta/Decision/GuardVerdict` derive
  serde; Verb snake_case (`space_left`), Decision lowercase
  (`allow|block|confirm` per ARCH §3).
- Added: `Action::{validate,to_json,from_json}`, `Rect::{union,intersects,
  contains_point}`, `A11yNode::{find_by_id,subtree_has_secure}`,
  `FrameMeta::{KEYFRAME_DIRTY_FRACTION=0.35, needs_keyframe}`.
  Removed dead `yes()`. Existing public APIs preserved (parallel lanes
  coded against them).
- Evidence: `cargo test -p open-skydive-ipc` → 8 passed (round-trip, wire
  strings, validate pass/fail incl. NaN/missing-coord, rect math, keyframe
  threshold).

### Step 2 — `guardrails` hardening (`feat(guardrails)` commit)

- Destructive block widened beyond `rm -rf`: whitespace-collapsed match,
  `rm -r -f`/`--recursive` token scan, `del /s`, `rd /s`, `format c:`,
  `mkfs`, `dd if=`, `drop|truncate table`, `Remove-Item -Recurse`, `:(){`.
- Confirm (pay/send/delete/share) now applies to Click/Hotkey/Type/Paste/
  Press, not just click. Deny-apps/domains case-insensitive exact/substring.
- `allow_apps` semantics fixed: skips denylists + confirms for listed apps
  only; **never** overrides secure-field, destructive, or hard-stop.
- Esc+Esc is now real: single Esc records timestamp, second within 500 ms
  aborts (`Mutex<Option<Instant>>`); `on_physical_input(Δ>5px)` aborts.
- Evidence: `cargo test -p open-skydive-guardrails` → 15 passed.

### Step 3 — `brain` API-first router (`feat(brain)` commit)

- Deleted: hand-escaped JSON payload, `num_after` scraping, raw TcpStream,
  `CloudBackend` stub.
- New backends: `OpenAiCompatBackend` (OpenAI/OpenRouter/**any**
  OpenAI-compatible `base_url`), `AnthropicBackend` (`/v1/messages`),
  `GeminiBackend` (`generateContent`, key never in errors), `LocalBackend`
  (Ollama `/api/generate`, now fallback only).
- `RouterBackend` failover in priority order; `from_env()` reads keys only
  (never prints values): forced `OPEN_SKYDRIVE_BRAIN` = only that provider,
  otherwise all configured providers in order OpenAI → Anthropic → Gemini →
  OpenRouter → Ollama fallback.
- `parse_actions`: fence-strip → whole-string `Action`/`{"actions":[…]}`/
  array → balanced-brace scan with string-escape tracking; non-finite coords
  filtered. Default `prefetch`: “open ‹app›” → Launch, “screenshot” → verb.
- Found+fixed during lane: minimal `{"verb","x","y"}` failed direct parse
  (`keys` had no serde default) → interim normalized-Value fallback;
  `ureq="2"` lacks `json` feature → manual `into_string`+`serde_json`;
  `RouterBackend: Debug` manual impl (dyn trait has none).
- Evidence: `cargo test -p open-skydive-brain` → 33 passed, hermetic
  (canned provider payloads, zero network/live/key use).

### Step 4 — Windows native backends (`feat(windows)` commit)

Deps: `windows = 0.58` behind `[target.'cfg(windows)'.dependencies]` only —
macOS/Linux CI never compiles it. Two compiler-driven fix rounds (handles
not `Option<>`, `CoCreateInstance(&CUIAutomation,…)` not `::new()`,
`CurrentControlType()` id → role string, `UIA_PATTERN_ID` not GUID,
`BSTR` names, 4-arg `TextOutW`).

- `capture`: `WinGdiCapture` — GetDC → metrics → compatible DC/bitmap →
  `BitBlt(SRCCOPY|CAPTUREBLT)` → `GetDIBits` top-down 32bpp → BGRA→RGBA;
  `DcGuard` RAII cleanup on every path; `CapturedFrame` length-validated;
  `CpuDiff::dirty_rects_rgba` pixel-accurate.
- `a11y`: `WinUiaProvider::snapshot_result` — RawViewWalker walk bounded
  depth ≤12 / ≤2000 nodes; cross-process COM tolerates
  `RPC_E_CHANGED_MODE`; password ⇒ `secure=true`, value suppressed;
  offscreen ⇒ disabled; sentinel bounds ⇒ zero rect; pattern probes
  Invoke/Toggle/ExpandCollapse/Value/Select. `delta_nodes` now deep-
  compares (changed value/rect/name detected; old impl compared ids only).
- `actuator`: `WinSendInput` — **all** keys/coords validated before any
  `SendInput` (no partial hotkeys); Click/Move/Drag/Scroll(wheel, capped)/
  Type(unicode pairs, astral-plane → pre-send Err)/Press/Hotkey/Wait(≤5 s);
  unmapped verbs → typed `unsupported verb` Err. `vk_for` full table.
  `GuardedActuator` enforces verdicts: Allow→dispatch, Confirm→
  `confirm-required:…` Err (inner untouched), Block→`blocked:…` Err;
  `dispatch_confirmed` bypasses Confirm only, never Block.
  `DryRunActuator` logs verb+shape+`text_len` only — never text content.
- `overlay`: `WinOverlay` — layered/transparent/topmost/noactivate tool
  window, `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` attempted,
  hollow-red Highlight rects + Caption paint, ≤64-message pump per push,
  Stop ⇒ hide, Drop ⇒ destroy.
- Non-Windows: `UnsupportedCapture/Actuator`, UIA Err stub, `WinOverlay::new`
  Err — typed errors, never panics (ARCH §5 rule).
- Evidence: focused tests 13 passed (a11y 3, actuator 4, capture 4,
  overlay 2). Env-gated smokes pass on this host: GDI grab 1418×798, UIA
  snapshot non-empty (823–978 nodes across runs), overlay create+push+drop.
  No test synthesizes real input (Wait-0 / pre-send errors only).

### Step 5 — `store` + `bench` (`feat(store,bench)` commit)

- Store heap bug fixed: derived `Ord` popped largest-priority/largest-title
  (max-heap). Now `(Reverse<priority>, Reverse<seq>)`: smaller = more
  urgent, FIFO tie-break. `Task::new`, `len/is_empty`; note lines sanitized
  (CR/LF→space) against log injection.
- Bench: `guardrail_recall` expanded 2→6 cases; new `perception_us`
  (320×200 RGBA, moving 8×8 block, `dirty_rects_rgba`).
- Evidence: store 5 passed; bench 2 passed; recall 6/6.

### Step 6 — `cli` pipeline (`feat(cli)` commit)

- Subcommands: `bench [n]` (no-args compat preserved), `doctor`
  (OS/config/provider-names/capture+a11y probes, exit 0),
  `config` (policy summary, no values), `run [--live][--task][--config]
  [--notes]`, `help`. Exit codes: 0 ok · 1 provider/live/IO runtime ·
  2 usage/config-parse.
- `run` pipeline: config (`guardrails.toml` or `--config`) → a11y snapshot
  (real UIA on Windows) → brain plan (or labelled demo fixtures without
  `--task`) → headless overlay events → per-action `GuardedActuator`
  (DryRun default; `WinSendInput` only `--live` on Windows) with
  `ctx_for` (target_id hit → smallest containing node → default;
  CONFIRM-SKIP/BLOCK/ERROR accounted, inner never called) → store note +
  queue pop. Confirm/blocked are **correct outcomes**, exit stays 0.
- `guardrails.toml` parsing: explicit path bad/missing ⇒ exit 2; default
  path bad ⇒ warn + defaults.
- Evidence: cli 6 unit tests passed; smokes — `bench 200` exit 0
  (`guardrail=6/6`), `doctor` exit 0 (`[capture] ok 1418x798`,
  `[a11y] ok nodes=978`, all keys `unset`, Ollama fallback reported),
  demo `run` exit 0 (`allowed=2 confirm=0 blocked=0 live=false`),
  `run --task …` with no provider ⇒ typed connection-refused, exit 1,
  unknown command ⇒ usage, exit 2. `run --live` never executed.

### Step 7 — reconciliation fixes (same commit series)

- `Action` fields gained `#[serde(default)]` (all but `verb`): minimal
  model JSON parses directly; brain’s Value-normalization fallback kept as
  belt-and-braces. Regression test `from_json_minimal_model_output`.
- CLI bench label corrected `cpm=` → `guardrail_checks_per_min=` +
  `guardrail_avg_us=` (old label implied action CPM; bench measures the
  guardrail check only — ARCH §4 CPM target remains unclaimed/unmeasured).
- Stale `brain default: local-first Ollama…` print → API-first wording.
- Clippy: `#[derive(Default)]` on unit providers; `cargo clippy --fix`
  for `map_or`→`is_none_or`, collapsible match-if, `contains()` idiom.
- Runtime notes renamed `notes.md` → `run-notes.md` (CLI default, help,
  README, .gitignore) so this tracked dev log is never clobbered by runs.
- README consistency: store row, `OPEN_SKYDRIVE_NOTES` default, no-key
  fallback paragraph (doctor reports Ollama fallback, still exit 0).

### Step 8 — docs + CI + git (`docs:` commit)

- `.github/workflows/build.yml`: removed literal trailing `{}` after
  `${{ matrix.target }}` in both `run:` lines (invalid target bug);
  added `cargo fmt --all -- --check` job. YAML validated via python-yaml.
- `README.md` rewritten consistent with landed behavior; sample
  `guardrails.toml` (no secrets ever); `ARCHITECTURE.md` §11 marked
  superseded + §12 Phase-3 status with honest remaining list.
- `git init -b main`; history reconstructed as dependency-ordered atomic
  commits (see log map below). Intermediate trees grow crate-by-crate in
  dependency order (ipc → guardrails → brain → store → windows-native →
  bench → cli → docs) so each layer depends only on earlier commits.

### Final verification (2026-12-20, settled tree)

| Command | Result |
|---|---|
| `cargo test --workspace` | **83 passed, 0 failed** (ipc 9, guardrails 15, brain 33, a11y 3, actuator 4, capture 4, overlay 2, store 5, bench 2, cli 6) |
| `cargo clippy --workspace --all-targets` | 0 warnings |
| `cargo fmt --all -- --check` | clean |
| `cargo check --target x86_64-unknown-linux-gnu` (8 pure crates) | clean — non-Windows cfg branches compile |
| `cargo check --target aarch64-apple-darwin` (8 pure crates) | clean |
| brain+cli cross-checks on this host | blocked only in `ring` cc build (no Linux/macOS C compiler here); CI runners have cc — expected green there |
| env-gated smokes (`OPEN_SKYDRIVE_TEST_GRAB/UIA/OVERLAY=1`) | GDI grab + UIA snapshot + overlay lifecycle pass |
| `run` demo / `run --task` no-provider / bogus cmd | exit 0 / exit 1 typed / exit 2 usage |

### Commit ↔ step map

| Commit subject (prefix) | Step |
|---|---|
| `chore(ipc):` | 1 |
| `feat(guardrails):` | 2 |
| `feat(brain):` | 3 |
| `feat(store):` | 5 (store half) |
| `feat(windows):` | 4 |
| `feat(bench):` | 5 (bench half) |
| `feat(cli):` | 6 + 7 |
| `docs:` | 8 (incl. this file) |
| `fix(actuator):` | 3.1a |
| `refactor(bench,brain):` | 3.1b |
| `feat(cli):` | 3.1c |
| `ci:` | 3.1d |
| `docs:` (Phase 3.1 entry) | 3.1e |
| `feat(store):` | v2 store |
| `feat(serve):` | v2 serve |
| `feat(overlay):` | v2 HUD confirm |
| `feat(bench):` | v2 pipeline |
| `fix(bench):` | v2 doc lint |
| `chore(release):` | v2 0.2.0 bump |
| `docs:` (v2 entry) | v2 docs |
| `feat(doctor):` | v3 live-probe |
| `feat(history):` | v3 history |
| `feat(overlay):` | v3 canvas/label paint |
| `fix(serve):` | v3 serve hardening |
| `fix(cli):` | v3 bool-assert lint |
| `chore(release):` | v3 0.3.0 bump |
| `docs:` (v3 entry) | v3 docs |
| `perf(capture):` | v4 diff/grab perf |
| `fix(capture):` | v4 capture lints |
| `feat(bench):` | v4 full-res metric |
| `feat(shot):` | v4 screenshot BMP |
| `chore(release):` | v4 0.4.0 bump |
| `docs:` (v4 entry) | v4 docs |
| `feat(run):` | v5 agent loop |
| `feat(serve):` | v5 --unix socket |
| `chore(deps):` | v5 lockfile |
| `chore(release):` | v5 0.5.0 bump |
| `docs:` (v5 entry) | v5 docs |
| `fix(serve):`/`fix(guardrails):`/`fix(brain):`/`fix(ipc):`/`fix(policy):`/`fix(store):`/`fix(capture):`/`fix(actuator):`/`fix(cli):` | v6 security series |
| `feat(desktop):`/`style(desktop):` | v6 desktop app + design system |
| `ci:`/`ci(desktop):` | v6 CI pinning + desktop workflow |
| `chore(release):` | v6 0.6.0 bump |
| `docs:` (v6 entry) | v6 docs |

Exact hashes: `git log --oneline`.

## Phase 3.1 — fix+improve pass (2026-12-20, same day)

Gap-hunt against the Phase-3 honest-remaining list + CI annotations.
Commits: `27f9b4e` fix(actuator) · `5075052` refactor(bench,brain) ·
`8699a72` feat(cli) · `26a879e` ci · docs commit after this entry.

- **3.1a `GuardedActuator` validates first** (`fix(actuator)`): model-emitted
  NaN/missing-coordinate actions previously reached guardrails + inner
  actuator unchecked. Both `dispatch` and `dispatch_confirmed` now reject
  `invalid-action:…` before anything else; inner never called. +1 test.
- **3.1b Honest naming + router introspection** (`refactor(bench,brain)`):
  `BenchResult.cpm` → `checks_per_min` (it was guardrail-check throughput;
  ARCH §4 action-CPM target remains unmeasured — CLI label already corrected
  in Phase 3, field name lied until now). `RouterBackend::endpoints()`
  exposes the failover chain (no keys) for `doctor`.
- **3.1c CLI wiring completed** (`feat(cli)`):
  - *Prefetch* (ARCH §7) was implemented in brain but never called by the
    CLI. Now computed before `plan`, printed, and dispatched first
    (tagged `[prefetch]`/`[plan]`/`[demo]`) through the same guard; if the
    plan then fails, exit 1 with nothing dispatched — prefetch is not
    executed on a failed plan (one-shot CLI has no concurrent speaker).
  - *Live confirm prompt*: Tier-2 confirms were dead ends
    (`CONFIRM-SKIP … wire HUD`). Dry-run still never dispatches confirms;
    `--live` now prompts per action (`y`/`yes` only, fail-closed on
    EOF/error/other — pure parser unit-tested) then `dispatch_confirmed`.
  - *Windows overlay hook*: `run` was headless-only despite `WinOverlay`
    existing. On Windows it now creates the overlay, pushes Caption +
    Highlight, pushes Stop at the end; failure degrades to headless with a
    printed note. (Import is `cfg(windows)`-gated — caught pre-CI because
    Linux/macOS clippy `-D warnings` would flag it unused.)
  - *Doctor probes*: router chain (`a -> b -> …`) instead of first endpoint
    only; capture probe now grabs twice 50 ms apart and prints dirty-rect
    count/area (`CpuDiff::dirty_rects_rgba` on real frames).
- **3.1d CI** (`ci`): `actions/checkout@v4` → `v5` (Node 20 deprecation
  annotation on every job of the Phase-3.1-predecessor runs); added
  per-target `cargo clippy … -- -D warnings` so CONTRIBUTING's “clippy
  clean” claim is enforced on all three OSes, not just locally on Windows.
- **Evidence:** `cargo test --workspace` → **85 passed** (actuator 5,
  cli 7 — confirm-parser test added; +2 over Phase 3). Clippy windows
  clean. Smokes: `bench 200` exit 0; `doctor` exit 0 with
  `[brain] router chain=http://127.0.0.1:11434`,
  `[capture] diff_50ms rects=0 dirty_area=0`, `[a11y] ok nodes=1072`;
  demo `run` exit 0 with `[overlay] windows overlay=created`,
  `allow [demo] Click -> dispatched (dry-run)`, `notes=run-notes.md`;
  `run --task "open notepad"` prints `[prefetch] 1 speculative actions…`
  then typed Ollama-refused error, exit 1. `--live` still never executed
  (confirm-prompt path covered by parser unit test + compile, not a live
  smoke — deliberate). Cross-target clippy verdict = CI run of `26a879e`:
  first run **red** — fmt job caught unformatted 3.1a/b edits (disk had been
  formatted but never committed) and linux clippy caught `needless_return`
  in the three env-gated smoke tests (early-return is only “unneeded” where
  the following block is `cfg(windows)`-only). Both fixed follow-up
  (`style:` fmt commit + gated-`if` restructure in a11y/capture/overlay,
  semantics preserved, gated smokes re-verified); linux-target clippy
  `-D warnings` on the 8 pure crates re-run locally green (brain/cli need
  CI's cc for `ring`). The new gate caught real defects on first use.

## v2 (0.2.0) — persistence, transport, HUD confirm (2026-12-21)

Scope: implement the Phase-3.1 remaining-list items verifiable on this host
(macOS/Linux runtime backends still unverifiable here — stayed stubs).
One focused commit per chunk throughout: `62d4c81` store · `b9757e2` serve ·
`6a77ba0` overlay confirm · `d9f0024` bench pipeline · `132d356` bench doc-lint
fix · `a07c42a` 0.2.0 bump · docs commit after this entry.

- **Store SQLite** (`62d4c81`): rusqlite bundled; `tasks`+`runs` tables; queue
  survives restart, pop deletes its row; memory-only fallback if DB open
  fails (never panics); CLI records every run (`RunRecord`) and prints the
  db path. 9 store tests incl. reopen persistence.
- **Serve mode** (`b9757e2`): NDJSON over TCP; wire types
  `ActionEnvelope{action,confirmed}` / `ActionResponse{verdict,dispatched}`
  in ipc; bare `Action` accepted; same validate+guard gate; confirm-gated
  dispatch only on `confirmed:true`. Socket smoke verified live with a
  python client: allow→dispatched, missing-y→block/invalid-action,
  garbage→block/bad-request.
- **HUD confirm** (`6a77ba0`): `WinOverlay::confirm` keydown window
  (Y/N/Esc, atomic state, timeout→`None` fail-closed; non-Windows `None`).
  `--live` tries overlay (30 s) then stdin prompt. The lane agent died on
  a usage limit after landing the implementation; orchestrator inspected
  the diff and re-verified the env-gated timeout smoke. No `--live`
  dispatch executed during v2 work — confirm flow is unit/env-gate
  verified, not live-smoked, by design.
- **Bench pipeline** (`d9f0024`, lint fix `132d356`): `run_pipeline` =
  validate + guard + guarded dry-run dispatch only (perception/model/
  transport excluded); CLI prints `pipeline_us`. Caught post-commit by the
  clippy gate: doc-list continuation lint — fixed as its own commit.
- **Release** (`a07c42a`): workspace `0.2.0`, CITATION synced. Tag + GitHub
  Release after this docs commit, once CI on the new HEAD is green.

Evidence: `cargo test --workspace` → **99 passed** (ipc 14, guardrails 15,
brain 33, cli 10, store 9, bench 3, actuator 5, capture 4, a11y 3, overlay
3); clippy `-D warnings` clean on Windows + Linux-target pure crates
(store's bundled SQLite and brain's `ring` need CI's C compiler — local
Linux cross-clippy only covers the 8 pure crates); fmt clean. Smokes:
bench prints `pipeline_us`; doctor chain+diff; demo `run` creates the
Windows overlay, records history (`db=run-notes.db`); serve socket
round-trip above; `run --task` with no provider still typed-fails exit 1.

## v3 (0.3.0) — live probe, history, overlay paint, serve hardening (2026-12-21)

Host-verifiable improvements only; macOS/Linux runtime still unverifiable
here. One commit per chunk: `c6a22b3` doctor probe · `8182782` history ·
`ce539dc` overlay paint · `262ceb7` serve hardening · `f8ab39f` cli lint fix ·
`c5719b1` 0.3.0 bump · docs commit after this entry.

- **Doctor `--live-probe`** (`c6a22b3`): opt-in timed capture grab/grab+diff,
  full UIA snapshot, guardrail avg vs §4 budgets; default doctor unchanged.
  Host numbers: grab 50.064ms cold, grab2+diff 103.863ms (1418x798, 0 rects),
  full snapshot 2034.026ms/899 nodes (budget is for *delta* extract <5ms —
  printed as indicative, verdict=over), guardrail 0.8us (budget 2000us,
  within). E2E perception->click stays budget-only (40ms), not measured.
  Lint fix `f8ab39f`: bool-assert-comparison in the new parse test.
- **History command** (`8182782`): `history [--notes] [--limit N]` prints
  `Store.history` newest-first; empty/no-db prints a line, exit 0. Notes
  resolution factored into `resolve_notes_path` shared with `run`.
- **Overlay paint** (`ce539dc`): `Canvas` points now draw as a green
  Polyline (≥2 points) and `Highlight` labels render above/below the rect —
  both were silently ignored in `paint` before. Env-gated smoke pushes Canvas.
- **Serve hardening** (`262ceb7`): `read_capped_line` replaces unbounded
  `read_line` — 1 MiB cap, over-cap (incl. newline-less) → block
  `line-too-large` + close; 60s read/write timeouts so an idle client cannot
  pin the sequential accept loop. Socket smoke: allow → oversize block →
  connection closed.

Evidence: `cargo test --workspace` → **104 passed** (cli 10→15; ipc 14,
guardrails 15, brain 33, store 9, bench 3, actuator 5, capture 4, a11y 3,
overlay 3); clippy `-D warnings` clean Windows + Linux-target pure crates;
fmt clean. Tag + GitHub Release after this docs commit, once CI on the new
HEAD is green. `--live` still never executed.

## v4 (0.4.0) — capture perf, full-res bench, real Screenshot (2026-12-21)

Latency/capability pass toward frontier-class agents; every commit pushed
immediately. Chunks: `3856884` capture perf · `70521cc` capture lint fix ·
`b0bc644` full-res bench · `aab2f05` Screenshot BMP · `37bc524` 0.4.0 bump ·
docs commit after this entry.

- **Capture perf** (`3856884`, fix `70521cc`): `dirty_rects{,_rgba}` compare
  whole rows first (memcmp skip) and scan only dirty rows — same single
  bounding rect, cross-row bbox tests added. WinGDI grab swaps BGRA→RGBA
  in place (was: second full-frame alloc+copy). Host probe note: numbers
  are load-noisy (grab 50–166ms cold across runs, screen-dependent diff);
  deterministic synthetic full-res number is in bench instead.
- **Full-res bench** (`b0bc644`): `perception_fullres_us(50,1920,1080)`
  printed by `bench`; host ~16.1ms/frame synthetic moving-block (8.3MB
  buffers; segment only, not e2e). Guardrail ~6µs, pipeline ~8µs same run.
- **Screenshot tool** (`aab2f05`): pure `frame_to_bmp` (32bpp bottom-up,
  alpha forced 255, header/layout tests); `run` saves a real capture on
  Screenshot dispatch (`--shot PATH`, default `./open-skydive-shot.bmp`,
  gitignored; failures non-fatal). Host-verified: 1418×798,
  4,526,310 bytes, BMP header parsed by python.

Evidence: `cargo test --workspace` → **107 passed** (capture 4→6, bench
3→4; cli 15, ipc 14, guardrails 15, brain 33, store 9, actuator 5, a11y 3,
overlay 3); clippy `-D warnings` clean Windows; fmt clean. Tag + Release
after CI on this HEAD is green. `--live` still never executed.

## v5 (0.5.0) — agent loop + local-socket serve (2026-12-21)

Frontier-paradigm pass: iterative perceive-act loop and local IPC socket.
Every commit pushed immediately. Chunks: `39cf6df` run loop · `3c2fa13`
serve --unix · `4c24e5a` lockfile · `5b2004e` 0.5.0 bump · docs ·
`26e7c6b` Cargo.toml table-order fix (macOS CI E0433: serde_json/toml had
been stranded under the windows-target table; moved last, linux tree
verified).

- **Perceive-act loop** (`39cf6df`): `run --steps N` (1..=20, default 1 =
  prior behavior). Step 0 = snapshot+brain as before (prefetch included);
  steps >0 re-snapshot, send only `delta_nodes` JSON to the brain (demo
  mode: observe-only Screenshot), counts accumulate into one store record.
  Host: `--steps 2` demo — step1 delta 62/801 nodes, allowed=3, exit codes
  verified (`--steps 0` → 2).
- **Serve --unix** (`3c2fa13`): local socket beside TCP. Unix = AF_UNIX
  (std); Windows = named pipe byte-mode loop (std AF_UNIX is
  feature-unstable on Windows) handled as File through the same generic
  `DupStream` handler + capped lines + guard gate. `--addr`+`--unix` →
  usage exit 2. Host pipe smoke: click→allow/dispatched,
  garbage→block/bad-request. Lockfile in its own commit (`4c24e5a`).

Evidence: `cargo test --workspace` → **110 passed** (cli 15→18; capture 6,
bench 4, guardrails 15, ipc 14, brain 33, store 9, actuator 5, a11y 3,
overlay 3); clippy `-D warnings` clean Windows + Linux-target pure crates;
fmt clean. Tag + Release after CI on this HEAD is green. `--live` still
never executed; loop behavior with a real brain provider is unverified on
this host (no provider keys) — demo path + parser/unit verified.

## v6 (0.6.0) — full security hardening + desktop app (2026-12-23)

Explorer audit (23 findings) drove this release; every commit pushed
immediately. Chunks: `072d91f` loopback-live refusal · `bd86057` guardrail
expansion · `579125b` brain hardening · `e30f182` desktop crate ·
`ac212c4` ipc bounds/token · `1f54ad6` desktop design system ·
`32b3077` serve token/ctx/caps · `ef65f5d` policy fail-closed ·
`85ab1e4` store perms · `9f60fbb` capture encode safety · `b27238b`
actuator cleanup · `ebf3ce2` Esc watcher + app ctx · `e664e92` pipe DACL ·
`53108e7` CI pinning · `eaf72b2` cfg-unix fixes · `3021e89` desktop CI ·
`bf1b6e1` winit features · `4ca3a9a` 0.6.0 bump · docs after.

Security fixes by audit item:
- Serve: `--live` requires `OPEN_SKYDRIVE_SERVE_TOKEN` (envelope token,
  constant-time compare); live never honors wire `confirmed`; loopback
  check resolves hostnames (all must be loopback); per-connection a11y
  snapshot feeds guardrail ctx; 120s/10k-line conn caps; DryRun log cap;
  pipe owner-only DACL `D:P(A;;GA;;;OW)` (CO verified broken for pipes);
  unix socket unlink-only-sockets + chmod 0600.
- Guardrails: keys in haystack; destructive patterns (del/erase /f,
  diskpart, vssadmin, cipher /w, shutdown, dd of=/dev/, delete from,
  xp_cmdshell, powershell -enc, git reset --hard, curl|shell, chmod 777,
  rm -Recurse); Drag is Tier-2; Launch-of-shell and Win+R/Alt+F4 and
  force-push confirm. Esc watcher wired in live run/serve; foreground
  title stamped as root name so deny/allow apps engage.
- Brain: SYSTEM_PROMPT marks task+a11y untrusted (prompt-injection);
  plaintext-http to non-loopback refused; redirects(0); write timeout;
  1MB response cap; Gemini key as header (was URL query) + model charset
  allowlist; endpoint display redacts userinfo/query; plans capped at
  32 actions / 10k text / 8 keys.
- IPC: validate bounds (text/keys/target_id/coords), Move/Scroll/Launch
  required fields, iterative depth-capped tree search.
- Policy/store/capture/actuator: TOML fail-closed + deny_unknown_fields;
  notes/db 0600 + symlink refusal, tasks/history caps; frame_to_bmp
  re-validates; partial SendInput releases stuck keys/buttons; screenshot
  symlink refusal (cli+desktop).
- CI: SHAs pinned, `permissions: contents: read`, persist-credentials
  false, `--locked`; concurrency cancel superseded (this also kills the
  failure-email spam from push-per-commit intermediate runs).

Desktop app (`crates/desktop`, egui 0.30, standalone workspace):
5yo-first minimal UI on the provided locked palette (Warm Paper/Soft Mist/
Deep Sage/Charcoal/Slate, amber only on success, Night mode toggle,
generous whitespace). Windows: runs live here (launch+snapshot QA done).
Linux/macOS: same source, CI check+test green (desktop workflow, incl.
apt GUI deps + winit wayland/x11 features). Runtime backends on
Linux/macOS are still stubs — the app says so plainly.

Evidence: workspace tests **125 passed** (cli 21, brain 39, ipc 17,
guardrails 17, capture 7, store 9, actuator 5, bench 4, a11y 3, overlay 3)
+ desktop 11; clippy `-D warnings` clean win + linux pure crates; CI green
windows/linux/macos (build+desktop workflows). `--live` dispatch still
never executed (by design); live-serve token path unit-tested + refusal
smoked, not live-driven.

Deferred (documented, not hidden): overlay confirm accepts injected keys
from same-session processes (needs LL hook flag check); pipe DACL falls
back to default ACL with warning if SDDL conversion fails.

---

## Remaining / not done (honest list)

- macOS runtime backends (ScreenCaptureKit / AX / CGEvent) — not implemented;
  Linux runtime (PipeWire-portal / AT-SPI2 / uinput) — not implemented.
  Both are typed-error stubs today; CI type-checks only.
- Tier-2 confirm: dry-run skips safely; `--live` asks the HUD window first
  (Windows, Y/N/Esc), then stdin (fail-closed). Biometric confirm not wired.
- Transport: NDJSON over TCP + local socket (`--unix`: AF_UNIX/named pipe)
  landed (v2+v5). Shared-memory frame ring + WebRTC (§3) still not implemented.
- Overlay paint draws rects+labels+canvas polylines now (v3); no demo GIF yet.
- `--live` path compiled + unit-tested (Wait-0/pre-send errors) but never
  benchmarked end-to-end by design; perception→click latency/CPM targets
  (§4) remain goals, not measurements. Skydive dirty-rect/keyframe probes
  (§10) still need a target binary + runtime telemetry.
- REA deep decompile still needs `rea doctor`/Ghidra + a lawful target path.

## Next-step candidates

1. macOS/Linux backend spikes behind the existing traits (needs a host or
   CI-only unverified work — label claims accordingly).
2. Shared-memory frame ring / WebRTC transport (§3) on top of NDJSON serve.
3. Demo GIF for the README (overlay + doctor probe output).
4. A11y event-driven delta (snapshot is still a full-tree walk per step,
   ~2s at ~900 nodes; delta *sending* landed in v5, delta *extraction*
   from UIA events has not).
