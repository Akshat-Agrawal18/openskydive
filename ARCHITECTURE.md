# open-skydive — ARCHITECTURE.md (Phase 1)

Status: SPEC ONLY. No application code until approval. Claims tagged:
`[observed]` = REA/host evidence · `[inferred]` = public OS-API design · `[unknown]` = needs target/provider.

## 1. Host + REA evidence (2026-12-15)
- Host `[observed]`: Windows NT 10.0.26300.0, AMD64; node/npx + cargo/rustc present.
- REA `[observed]`: `rea-agents 5.0.0`, composite provider `ghidra+hopper+ida+native-macos+rea-artifact-graph+rea-dotnet-static`, MCP protocol 2026-07-28, 133 tools.
- Deep providers `[observed]`: ghidra/ida `not_configured`, hopper `unsupported_host` (Windows host).
- Probe `[observed]`: `open_binary(C:\Program Files\nodejs\node.exe)` → PE/x86_64 OK; `binary_overview` → `provider_unavailable` ("run `rea doctor`"). Artifact-graph path works; deep decompile does NOT until Ghidra configured.
- Target binaries `[observed]`: no ChatGPT-desktop/Skydive/Electron computer-use bundle found under LocalAppData\Programs|Packages (only OpenAI.Codex runtime cache, no app exe). → Skydive capture/transport internals `[unknown]`, cannot be evidence-grounded on this host. Do not fabricate.

Blocker handling: design below derived from documented OS APIs (`[inferred]`); re-run REA once (a) target path supplied + (b) `rea doctor`/Ghidra configured, then upgrade tags.

## 2. Crate boundaries (Rust workspace `open-skydive`)
| Crate | Owns | Never |
|---|---|---|
| `crates/capture` | ScreenCaptureKit/WGC+DXGI/PipeWire+XShm; dirty-rect; A11y-tree delta | input, policy |
| `crates/a11y` | AX/UIA/AT-SPI2 → normalized `A11yNode` JSON delta (<5ms target) | pixels encoding |
| `crates/actuator` | CGEvent+AX / SendInput+UIA patterns / evdev+uinput+AT-SPI actions | model calls |
| `crates/overlay` | Tauri/native transparent click-through HUD, canvas, hotkeys, Stop | capture of self (excluded) |
| `crates/brain` | Model router (local llama.cpp/vLLM/Ollama; cloud Realtime/Anthropic/OpenRouter/Gemini-Live), speculative prefetch | direct OS input (via guardrails→actuator) |
| `crates/guardrails` | Tier1 policy/regex/AST, Tier2 confirm, physical override | — (synchronous gate on every action) |
| `crates/store` | SQLite + `notes.md` scratchpad + priority task queue | raw AV retention (none by default) |
| `crates/ipc` | Schemas below; local shared-memory ring + optional WebRTC/WS | — |
| `crates/bench` | Synthetic moving-target + multi-app workflow, latency/CPM metrics | prod paths |
| `crates/cli` | `open-skydive` binary, config `guardrails.toml`, permissions UX | — |

## 3. IPC schemas (v1, serde)
```ts
type Verb = "click"|"drag"|"move"|"scroll"|"type"|"press"|"hotkey"|"paste"|"wait"
  |"screenshot"|"launch"|"spotlight"|"space_left"|"space_right"|"canvas"|"confirm"|"hangup";
interface Action { verb:Verb; x?:number; y?:number; x2?:number; y2?:number;
  text?:string; keys?:string[]; ms?:number; target_id?:string; /* A11y id, fast-mode */ }
interface A11yNode { id:string; role:string; name?:string; value?:string;
  rect:[n,n,n,n]; enabled:boolean; secure?:boolean; actions:string[]; children:A11yNode[] }
interface FrameMeta { seq:number; ts_us:number; dirty_rects:[n,n,n,n][];
  keyframe:boolean; a11y_delta:A11yNode[] }  // full frame only if dirty>threshold
interface GuardVerdict { decision:"allow"|"block"|"confirm"; reason?:string; rule?:string }
```
Transport: local loop = shared-memory ring (frames) + Unix/NP socket (JSON A11y/actions). Remote/cloud = WebRTC H.264/AV1+Opus data+media, same schemas. `[inferred]`

## 4. Latency budgets (targets, to be bench-verified)
| Stage | Budget |
|---|---|
| A11y delta extract | <5ms |
| Guardrail Tier1 (sync, pre-dispatch) | <2ms |
| Esc+Esc / physical-input abort | <1ms |
| Local perception→click e2e | <40ms (goal) |
| Cloud perception→click e2e | <120ms (goal) |
| Fast-mode CPM (synthetic) | >450 |
Local shared-memory path avoids network RTT; cloud path bounded by transport `[inferred]`.

## 5. Platform matrix
- macOS: ScreenCaptureKit SCStream + exclusion list; CGEvent + AXUIElement invoke; overlay `ignoresMouseEvents`. Build host needed (aarch64-apple-darwin CI).
- Windows: WGC + DXGI duplication dirty-rects; SendInput + UIA Invoke/Value; overlay `WS_EX_TRANSPARENT|WS_EX_LAYERED` + exclusion from capture.
- Linux: PipeWire/xdg-portal (Wayland) → XShm fallback (X11); `uinput` evdev (both) + AT-SPI2; overlay layer-shell. Needs Linux CI/host to verify.
Permission errors (TCC/portal/UAC) → graceful typed error + HUD guidance, never panic.

## 6. Guardrails (Phase 3 spec)
Tier1 blocks/pauses: send/delete/pay/share intents; `rm -rf`; password fields (`AXSecureTextField`/`UIA_IsPasswordPropertyId`/AT-SPI password role); denylisted domains/apps from `guardrails.toml` (allowlist wins only if explicitly configured).
Tier2: HUD `confirm` (keypress/biometric). Physical override: mouse Δ>5px or any key → yield; Esc+Esc/HUD Stop → flush queue <1ms. Privacy: zero raw AV on disk; redact password/banking windows pre-encoder.

## 7. Brain / speculative pipelining
Partial transcript → router immediately; `launch/focus` + A11y prefetch run while user still speaking; final transcript only gates irreversible verbs (guardrails re-check).

## 8. Verification plan (Phase 4)
`crates/bench`: deterministic moving-target, multi-app workflow; assert latency/CPM/guardrail-recall/abort targets above; fixtures: password+payment pages must block 100%.
CI `.github/workflows/build.yml`: `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin` — compile+unit tests per target; Linux/macOS runtime claims only where CI/host exists.

## 9. Open unknowns / decisions needed
1. REA deep provider: configure Ghidra (`rea doctor`) + supply lawful target binary path? Or proceed inferred-only?
2. Workspace path (proposed `Downloads\open-skydive`) + default brain backend (local-first vs cloud)?

## 10. Open Questions / Empirical Probes
- Skydive dirty-rect threshold + keyframe cadence: probe via runtime telemetry when target available.
- WS_EX_TRANSPARENT capture exclusion on WGC vs DXGI: verify per-OS.
- Wayland layer-shell availability varies by compositor: fallback probe.
- Local VLM grounding latency on 16GB: measure qwen2.5:3b-class vs cloud.


## 11. Phase-2 slice status (2026-12-15)
- cargo check --workspace PASS (10 crates, msvc+gnu typecheck).
- cargo test BLOCKED on host: no link.exe (VS Build Tools absent); w64devkit mingw lacks libgcc_eh. Tests written (guardrails/capture/bench), unrun locally.
- Addendum: the BLOCKED note above is superseded by §12 (Phase-3 status, 2026-12-20); kept for history, do not treat as current state.
- serde dropped: crates.io DNS unresolvable on host; schemas are plain structs, JSON wire format deferred.
- Next: install VS Build Tools (C++ workload) OR rely on CI; wire Ollama HTTP; Windows UIA/WGC backends.

## 12. Phase-3 status (2026-12-20)
What landed:
- Serde JSON wire on IPC types (`Action`/`A11yNode`/`Rect`/`FrameMeta`/`GuardVerdict`/`Verb`, snake_case verbs, `Action::validate`, `to_json`/`from_json`); `Policy`/`Ctx` also serde-derived.
- API-first brain router: `brain::from_env() -> Result<RouterBackend, String>`, `RouterBackend: BrainBackend`; `LocalBackend` (Ollama) kept as fallback. Providers selected purely by env (OpenAI-compatible / Anthropic / Gemini / OpenRouter), values never printed.
- Windows-native backends: `capture::WinGdiCapture` (`ScreenCapture`, `CapturedFrame{w,h,rgba}`, `CpuDiff::dirty_rects_rgba`, `UnsupportedCapture` elsewhere); `a11y::WinUiaProvider::snapshot_result` (cfg-windows, typed errors, secure values scrubbed); `actuator::WinSendInput` (cfg-windows) + `DryRunActuator` + `GuardedActuator` (Allow→dispatch, Confirm→`confirm-required:…`, Block→`blocked:…`, `dispatch_confirmed` never bypasses Block) + `UnsupportedActuator`; `overlay::WinOverlay::new() -> Result<_, String>` (minimal layered-window paint) + `HeadlessOverlay`.
- Guardrails hardening: destructive-pattern set incl. `rm -r -f` token scan and `drop table`/`truncate table`, deny domain/app, allowlist that never overrides secure/destructive/abort, Tier-2 confirm expanded to Click/Hotkey/Type/Paste/Press, double-Esc within 500ms abort (`on_escape`), physical-input >5px abort (`on_physical_input`).
- Store queue fix: priority smaller = more urgent (0 highest), FIFO within equal priority via `(Reverse<priority>, Reverse<seq>)` heap entry, `Task::new`, `len`/`is_empty`; `append_note` sanitizes CR/LF (no line injection).
- CLI (`open-skydive` binary): `bench [n]` (guardrail recall + perception µs), `doctor` (OS/config/provider-set-brain/capture/a11y probes, no secret values), `config` (`guardrails.toml` summary), `run [--live] [--task TEXT] [--config PATH] [--notes PATH]` pipeline config→a11y→brain→overlay→guard→store, dry-run by default, `--live` windows-only; `help`. Exit codes: 0 ok, 1 brain/live/IO failure, 2 usage.
- CI fix: removed invalid trailing `{}` on target args in `.github/workflows/build.yml`; matrix windows-msvc/linux-gnu/macos-aarch64 check+test, plus `cargo fmt --all -- --check` job.

Honest remaining:
- macOS ScreenCaptureKit/AX/CGEvent and Linux PipeWire/AT-SPI2/uinput are NOT implemented — runtime backends are typed-error stubs; CI compile-check only.
- Overlay paint is minimal (highlight rect + caption); no canvas/HUD interaction loop in CLI path (headless recorder used).
- WebRTC/shared-memory transport NOT implemented; JSON wire now exists via serde, transport is still in-process calls.
- SQLite still pending (`notes.md` + in-memory queue only).
- Live-input path is unbenchmarked by design; latency budgets remain targets, bench measures guardrail+perception paths only, not claimed e2e.

