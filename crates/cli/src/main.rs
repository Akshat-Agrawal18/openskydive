use open_skydive_actuator::{Actuator, DryRunActuator, GuardedActuator};
use open_skydive_guardrails::{Ctx, Guardrails, Policy};
use open_skydive_ipc::{A11yNode, Action, ActionEnvelope, ActionResponse, GuardVerdict, Verb};
#[cfg(windows)]
use open_skydive_overlay::WinOverlay;
use open_skydive_overlay::{HeadlessOverlay, Overlay, OverlayEvent};
use open_skydive_store::{RunRecord, Store, Task};
use serde::Deserialize;
use std::path::Path;
use std::sync::Arc;

#[cfg(windows)]
use open_skydive_a11y::WinUiaProvider;
#[cfg(windows)]
use open_skydive_actuator::WinSendInput;
use open_skydive_capture::{frame_to_bmp, platform_capture};
#[cfg(windows)]
use open_skydive_capture::{CpuDiff, ScreenCapture, WinGdiCapture};

use open_skydive_brain::BrainBackend;

const PROVIDER_VARS: &[&str] = &[
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "OPENROUTER_API_KEY",
    "OPENAI_BASE_URL",
    "OPENAI_MODEL",
    "ANTHROPIC_MODEL",
    "CLAUDE_MODEL",
    "GEMINI_MODEL",
    "OPENROUTER_MODEL",
    "OPEN_SKYDRIVE_BRAIN",
    "OPEN_SKYDRIVE_NOTES",
    "OPEN_SKYDRIVE_SERVE_TOKEN",
    "OPEN_SKYDRIVE_TEST_GRAB",
];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlPolicy {
    #[serde(default)]
    deny_domains: Vec<String>,
    #[serde(default)]
    deny_apps: Vec<String>,
    #[serde(default)]
    allow_apps: Vec<String>,
}

impl From<TomlPolicy> for Policy {
    fn from(t: TomlPolicy) -> Self {
        Self {
            deny_domains: t.deny_domains,
            deny_apps: t.deny_apps,
            allow_apps: t.allow_apps,
        }
    }
}

fn usage() -> &'static str {
    "usage: open-skydive <command> [options]\n\
commands:\n\
  bench [n]                run guardrail bench (default n=1000)\n\
  doctor [--live-probe]    print OS/config/provider/brain/capture/a11y probe (no secrets); --live-probe adds timed grab/a11y/guardrail vs ARCH s4 budgets\n\
  config [--config PATH]   print guardrails policy summary + provider summary (names only)\n\
  run [--live] [--task TEXT] [--config PATH] [--notes PATH] [--steps N] [--shot PATH]\n\
                           pipeline: config -> a11y -> brain -> overlay -> guard -> store\n\
                           dry-run by default; --live sends real input (windows only)\n\
                           --steps N: perceive-act loop iterations (1..=20, default 1); steps>0 send a11y delta to the brain\n\
  serve [--addr ADDR | --unix PATH] [--live] [--config PATH]\n\
                           NDJSON server: one Action or {\"action\":...,\"confirmed\":bool} per line -> verdict JSON\n\
                           dry-run by default; --live sends real input (windows only)\n\
  history [--notes PATH] [--limit N]\n                           print recorded runs newest-first from the store db (default limit 20)\n  help                     show this help\n\
flags:\n\
  --live                   dispatch real input instead of dry-run (windows only)\n\
  --addr ADDR              serve listen address (default: 127.0.0.1:4319)\n\
  --shot PATH              screenshot BMP output path (default: ./open-skydive-shot.bmp on Screenshot actions)\n\
  --task TEXT              task text for the brain (omit for demo fixture actions)\n\
  --config PATH            guardrails.toml path (default: ./guardrails.toml if present)\n\
  --notes PATH             run-notes.md path (default: $OPEN_SKYDRIVE_NOTES or ./run-notes.md)\n\
env vars (names only, values never printed):\n\
  OPENAI_API_KEY ANTHROPIC_API_KEY GEMINI_API_KEY GOOGLE_API_KEY OPENROUTER_API_KEY\n\
  OPENAI_BASE_URL OPENAI_MODEL ANTHROPIC_MODEL CLAUDE_MODEL GEMINI_MODEL OPENROUTER_MODEL\n\
  OPEN_SKYDRIVE_BRAIN OPEN_SKYDRIVE_NOTES OPEN_SKYDRIVE_SERVE_TOKEN (required for serve --live) OPEN_SKYDRIVE_TEST_GRAB"
}

fn load_policy(explicit: Option<&str>) -> Result<(Policy, String), String> {
    let (path, is_explicit) = match explicit {
        Some(p) => (p.to_string(), true),
        None => ("guardrails.toml".to_string(), false),
    };
    if !is_explicit && !Path::new(&path).exists() {
        return Ok((Policy::default(), "<default>".to_string()));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    // Fail-closed: an unparseable policy (typo'd key, broken TOML) must
    // never silently downgrade to an empty allow-everything policy.
    match toml::from_str::<TomlPolicy>(&text) {
        Ok(t) => Ok((Policy::from(t), path)),
        Err(e) => Err(format!("cannot parse {path}: {e}")),
    }
}

fn summarize_vars<F: Fn(&str) -> Option<String>>(get: F) -> Vec<String> {
    PROVIDER_VARS
        .iter()
        .map(|name| {
            let set = get(name).map(|v| !v.is_empty()).unwrap_or(false);
            format!("{name}={}", if set { "set" } else { "unset" })
        })
        .collect()
}

fn provider_summary() -> Vec<String> {
    summarize_vars(|k| std::env::var(k).ok())
}

/// App context = root node name (snapshot stamps the foreground window
/// title there on Windows), so guardrail deny/allow app lists can engage.
fn root_app(nodes: &[A11yNode]) -> String {
    nodes
        .first()
        .and_then(|n| n.name.clone())
        .unwrap_or_default()
}

fn ctx_for(action: &Action, nodes: &[A11yNode]) -> Ctx {
    let mut flat: Vec<&A11yNode> = Vec::new();
    open_skydive_a11y::flatten(nodes, &mut flat);
    let app = root_app(nodes);
    if let Some(id) = &action.target_id {
        if let Some(n) = flat.iter().find(|n| &n.id == id) {
            return Ctx {
                target_label: n.name.clone().unwrap_or_else(|| n.role.clone()),
                target_secure: n.secure,
                app: app.clone(),
                ..Default::default()
            };
        }
    }
    if let (Some(x), Some(y)) = (action.x, action.y) {
        let hit = flat
            .iter()
            .filter(|n| {
                x >= n.rect.x && x < n.rect.x + n.rect.w && y >= n.rect.y && y < n.rect.y + n.rect.h
            })
            .min_by(|a, b| {
                a.rect
                    .area()
                    .partial_cmp(&b.rect.area())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        if let Some(n) = hit {
            return Ctx {
                target_label: n.name.clone().unwrap_or_else(|| n.role.clone()),
                target_secure: n.secure,
                app: app.clone(),
                ..Default::default()
            };
        }
    }
    Ctx {
        app,
        ..Default::default()
    }
}

fn print_provider_summary() {
    for line in provider_summary() {
        println!("{line}");
    }
}

fn bench_cmd(arg: Option<&str>) -> i32 {
    let n: usize = match arg {
        None => 1000,
        Some(s) => match s.parse::<usize>() {
            Ok(v) => v,
            Err(_) => {
                eprintln!("usage: open-skydive bench [n] (bad n: {s})");
                return 2;
            }
        },
    };
    let r = open_skydive_bench::run(n);
    let (ok, tot) = open_skydive_bench::guardrail_recall();
    let perc = open_skydive_bench::perception_us(n);
    let pipe = open_skydive_bench::run_pipeline(n.min(5000));
    let fullres = open_skydive_bench::perception_fullres_us(50, 1920, 1080);
    println!(
        "open-skydive slice: guardrail_avg_us={:.1} guardrail_checks_per_min={:.0} guardrail={ok}/{tot} perception_us={perc:.1} perception_fullres_us={fullres:.1} pipeline_us={:.1}",
        r.avg_us, r.checks_per_min, pipe.avg_us
    );
    println!("brain: API-first router (env keys -> OpenAI-compat/Anthropic/Gemini, Ollama fallback; see crates/brain)");
    0
}

/// "within" when v <= budget, else "over". Pure; unit-tested.
fn budget_verdict(v: f64, budget: f64) -> &'static str {
    if v <= budget {
        "within"
    } else {
        "over"
    }
}

fn parse_doctor_args(args: &[String]) -> Result<bool, i32> {
    let mut live_probe = false;
    for a in args {
        match a.as_str() {
            "--live-probe" => live_probe = true,
            other => {
                eprintln!("usage: open-skydive doctor [--live-probe] (unknown: {other})");
                return Err(2);
            }
        }
    }
    Ok(live_probe)
}

fn doctor_cmd(args: &[String]) -> i32 {
    let live_probe = match parse_doctor_args(args) {
        Ok(v) => v,
        Err(code) => return code,
    };
    println!(
        "os={} arch={}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("open-skydive={}", env!("CARGO_PKG_VERSION"));
    match load_policy(None) {
        Ok((policy, path)) => {
            println!(
                "[config] path={path} deny_domains={} deny_apps={} allow_apps={}",
                policy.deny_domains.len(),
                policy.deny_apps.len(),
                policy.allow_apps.len()
            );
        }
        Err(e) => println!("[config] error: {e}"),
    }
    print_provider_summary();
    match open_skydive_brain::from_env() {
        Ok(backend) => {
            let chain = backend.endpoints();
            if chain.is_empty() {
                println!("[brain] router configured (empty chain)");
            } else {
                println!("[brain] router chain={}", chain.join(" -> "));
            }
        }
        Err(e) => println!("[brain] no brain configured: {e}"),
    }
    #[cfg(windows)]
    {
        let cap = WinGdiCapture;
        match cap.grab() {
            Ok(frame) => {
                println!("[capture] ok {}x{}", frame.w, frame.h);
                std::thread::sleep(std::time::Duration::from_millis(50));
                match cap.grab() {
                    Ok(frame2) => {
                        let rects = CpuDiff.dirty_rects_rgba(
                            &frame.rgba,
                            &frame2.rgba,
                            frame.w as usize,
                            frame.h as usize,
                        );
                        let dirty: f64 = rects.iter().map(|r| r.area()).sum();
                        println!(
                            "[capture] diff_50ms rects={} dirty_area={:.0}",
                            rects.len(),
                            dirty.abs()
                        );
                    }
                    Err(e) => println!("[capture] second grab error: {e}"),
                }
            }
            Err(e) => println!("[capture] error: {e}"),
        }
    }
    #[cfg(not(windows))]
    {
        println!("[capture] unsupported platform");
    }
    #[cfg(windows)]
    {
        let provider = WinUiaProvider::new();
        match provider.snapshot_result() {
            Ok(nodes) => {
                let mut flat: Vec<&A11yNode> = Vec::new();
                open_skydive_a11y::flatten(&nodes, &mut flat);
                println!("[a11y] ok nodes={}", flat.len());
            }
            Err(e) => println!("[a11y] error: {e}"),
        }
    }
    #[cfg(not(windows))]
    {
        println!("[a11y] unsupported platform");
    }
    if live_probe {
        // Opt-in timed probe vs ARCHITECTURE.md s4 budgets. Re-grabs on
        // purpose (default doctor path above is unchanged/untimed).
        // Honesty: a11y line times a FULL snapshot, s4 budget is for delta
        // extract; e2e perception->click is printed as budget-only, model
        // and real input are never exercised here.
        #[cfg(windows)]
        {
            let cap = WinGdiCapture;
            let t0 = std::time::Instant::now();
            match cap.grab() {
                Ok(frame) => {
                    let grab_ms = t0.elapsed().as_secs_f64() * 1e3;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    let t1 = std::time::Instant::now();
                    match cap.grab() {
                        Ok(frame2) => {
                            let rects = CpuDiff.dirty_rects_rgba(
                                &frame.rgba,
                                &frame2.rgba,
                                frame.w as usize,
                                frame.h as usize,
                            );
                            let diff_ms = t1.elapsed().as_secs_f64() * 1e3;
                            println!(
                                "[probe] capture_grab_ms={grab_ms:.3} capture_grab2_diff_ms={diff_ms:.3} rects={} {}x{} (no s4 grab budget; ref only)",
                                rects.len(),
                                frame.w,
                                frame.h
                            );
                        }
                        Err(e) => println!("[probe] capture second grab error: {e}"),
                    }
                }
                Err(e) => println!("[probe] capture error: {e}"),
            }
            let provider = WinUiaProvider::new();
            let t0 = std::time::Instant::now();
            match provider.snapshot_result() {
                Ok(nodes) => {
                    let ms = t0.elapsed().as_secs_f64() * 1e3;
                    let mut flat: Vec<&A11yNode> = Vec::new();
                    open_skydive_a11y::flatten(&nodes, &mut flat);
                    println!(
                        "[probe] a11y_full_snapshot_ms={ms:.3} budget_delta_ms=5 verdict={} nodes={} (full snapshot != delta extract; indicative only)",
                        budget_verdict(ms, 5.0),
                        flat.len()
                    );
                }
                Err(e) => println!("[probe] a11y error: {e}"),
            }
        }
        #[cfg(not(windows))]
        {
            println!("[probe] capture/a11y unsupported platform (guardrail timing still runs)");
        }
        let g = open_skydive_bench::run(1000);
        println!(
            "[probe] guardrail_avg_us={:.1} budget_us=2000 verdict={} checks_per_min={:.0}",
            g.avg_us,
            budget_verdict(g.avg_us, 2000.0),
            g.checks_per_min
        );
        println!("[probe] perception_to_click_e2e_ms budget=40 note=not measured (excludes model + real input; see ARCH s4)");
    }
    0
}

fn config_cmd(args: &[String]) -> i32 {
    let mut explicit: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                i += 1;
                match args.get(i) {
                    Some(v) => explicit = Some(v.clone()),
                    None => {
                        eprintln!("usage: open-skydive config [--config PATH]");
                        return 2;
                    }
                }
            }
            other if other.starts_with("--config=") => {
                explicit = Some(other.trim_start_matches("--config=").to_string());
            }
            other => {
                eprintln!("usage: open-skydive config [--config PATH] (unknown: {other})");
                return 2;
            }
        }
        i += 1;
    }
    match load_policy(explicit.as_deref()) {
        Ok((policy, path)) => {
            println!("[config] path={path}");
            println!("deny_domains={:?}", policy.deny_domains);
            println!("deny_apps={:?}", policy.deny_apps);
            println!("allow_apps={:?}", policy.allow_apps);
            print_provider_summary();
            0
        }
        Err(e) => {
            eprintln!("[config] {e}");
            1
        }
    }
}

#[derive(Debug)]
struct RunOpts {
    live: bool,
    task: Option<String>,
    config: Option<String>,
    notes: Option<String>,
    shot: Option<String>,
    steps: usize,
}

/// Loop bound: a runaway agent loop must be impossible by construction.
const MAX_STEPS: usize = 20;

fn parse_run_args(args: &[String]) -> Result<RunOpts, i32> {
    let mut opts = RunOpts {
        live: false,
        task: None,
        config: None,
        notes: None,
        shot: None,
        steps: 1,
    };
    let usage_err = |msg: &str| -> i32 {
        eprintln!("{msg}\n{}", usage());
        2
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let inline_val = |flag: &str| -> Option<String> {
            a.strip_prefix(&format!("{flag}=")).map(|s| s.to_string())
        };
        if a == "--live" {
            opts.live = true;
        } else if a == "--task" || inline_val("--task").is_some() {
            if let Some(v) = inline_val("--task") {
                opts.task = Some(v);
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.task = Some(v.clone()),
                    None => return Err(usage_err("usage: --task requires TEXT")),
                }
            }
        } else if a == "--config" || inline_val("--config").is_some() {
            if let Some(v) = inline_val("--config") {
                opts.config = Some(v);
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.config = Some(v.clone()),
                    None => return Err(usage_err("usage: --config requires PATH")),
                }
            }
        } else if a == "--steps" || inline_val("--steps").is_some() {
            let v = if let Some(v) = inline_val("--steps") {
                v
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => v.clone(),
                    None => return Err(usage_err("usage: --steps requires N")),
                }
            };
            match v.parse::<usize>() {
                Ok(n) if (1..=MAX_STEPS).contains(&n) => opts.steps = n,
                _ => {
                    return Err(usage_err(&format!(
                        "usage: --steps must be 1..={MAX_STEPS} (got {v})"
                    )))
                }
            }
        } else if a == "--shot" || inline_val("--shot").is_some() {
            if let Some(v) = inline_val("--shot") {
                opts.shot = Some(v);
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.shot = Some(v.clone()),
                    None => return Err(usage_err("usage: --shot requires PATH")),
                }
            }
        } else if a == "--notes" || inline_val("--notes").is_some() {
            if let Some(v) = inline_val("--notes") {
                opts.notes = Some(v);
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.notes = Some(v.clone()),
                    None => return Err(usage_err("usage: --notes requires PATH")),
                }
            }
        } else {
            return Err(usage_err(&format!("unknown flag: {a}")));
        }
        i += 1;
    }
    Ok(opts)
}

/// Hard-stop watcher (Windows): polls Esc via GetAsyncKeyState and feeds
/// edges into Guardrails::on_escape (Esc+Esc within 500ms aborts). Returns
/// a stop flag; dropping/setting it ends the poll thread. Non-Windows: no-op.
fn spawn_escape_watcher(guard: Arc<Guardrails>) -> Arc<std::sync::atomic::AtomicBool> {
    use std::sync::atomic::AtomicBool;
    #[cfg(windows)]
    use std::sync::atomic::Ordering;
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    {
        let stop2 = stop.clone();
        std::thread::spawn(move || {
            use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
            let mut was_down = false;
            while !stop2.load(Ordering::SeqCst) {
                let down = unsafe { GetAsyncKeyState(0x1B) } as u16 & 0x8000 != 0;
                if down && !was_down {
                    guard.on_escape(std::time::Instant::now());
                }
                was_down = down;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = guard;
    }
    stop
}

fn snapshot_nodes() -> Vec<A11yNode> {
    #[cfg(windows)]
    {
        let provider = WinUiaProvider::new();
        match provider.snapshot_result() {
            Ok(nodes) => nodes,
            Err(e) => {
                println!("[a11y] snapshot error: {e} (using empty)");
                Vec::new()
            }
        }
    }
    #[cfg(not(windows))]
    {
        use open_skydive_a11y::A11yProvider;
        println!("[a11y] unsupported platform (using mock empty)");
        open_skydive_a11y::MockA11y { nodes: Vec::new() }.snapshot()
    }
}

/// Screenshot action side effect: grab the real screen and write a BMP.
/// Failures are reported but never fail the run (dispatch already happened,
/// or dry-run simulated it). Default path ./open-skydive-shot.bmp.
fn save_screenshot(explicit: Option<&str>) {
    let path = explicit.unwrap_or("open-skydive-shot.bmp");
    // Refuse to follow a pre-planted symlink at the output path (would
    // overwrite the link target with a full-screen capture).
    if let Ok(md) = std::fs::symlink_metadata(path) {
        if md.file_type().is_symlink() {
            println!("  [shot] refused: {path} is a symlink");
            return;
        }
    }
    let cap = platform_capture();
    // UFCS: trait object call without importing the trait (unused-import
    // lint on non-Windows otherwise).
    match open_skydive_capture::ScreenCapture::grab(&*cap) {
        Ok(frame) => {
            let bmp = frame_to_bmp(&frame);
            if bmp.is_empty() {
                println!("  [shot] encode failed: invalid frame");
                return;
            }
            match std::fs::write(path, &bmp) {
                Ok(()) => println!(
                    "  [shot] saved {path} {}x{} bytes={}",
                    frame.w,
                    frame.h,
                    bmp.len()
                ),
                Err(e) => println!("  [shot] write failed: {e}"),
            }
        }
        Err(e) => println!("  [shot] capture failed: {e}"),
    }
}

/// Pure parser for the live-mode confirm prompt: only explicit y/yes dispatch.
fn parse_confirm_answer(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Live mode only: ask the human before dispatching a confirm-gated action.
/// Any read error or non-yes answer = skip (fail closed).
fn prompt_confirm(action: &Action, err: &str) -> bool {
    println!(
        "  CONFIRM [{:?}] {err}\n  type y to dispatch, anything else skips:",
        action.verb
    );
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(_) => parse_confirm_answer(&line),
        Err(_) => false,
    }
}

/// Notes path resolution shared by run/history: explicit flag wins, then
/// $OPEN_SKYDRIVE_NOTES (non-empty), else ./run-notes.md (never the tracked
/// root notes.md dev log).
fn resolve_notes_path(explicit: Option<&str>) -> String {
    if let Some(p) = explicit {
        return p.to_string();
    }
    std::env::var("OPEN_SKYDRIVE_NOTES")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "run-notes.md".to_string())
}

#[derive(Debug)]
struct HistoryOpts {
    notes: Option<String>,
    limit: usize,
}

fn parse_history_args(args: &[String]) -> Result<HistoryOpts, i32> {
    let mut opts = HistoryOpts {
        notes: None,
        limit: 20,
    };
    let usage_err = |msg: &str| -> i32 {
        eprintln!("{msg}\n{}", usage());
        2
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let inline_val = |flag: &str| -> Option<String> {
            a.strip_prefix(&format!("{flag}=")).map(|s| s.to_string())
        };
        if a == "--notes" || inline_val("--notes").is_some() {
            if let Some(v) = inline_val("--notes") {
                opts.notes = Some(v);
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.notes = Some(v.clone()),
                    None => return Err(usage_err("usage: --notes requires PATH")),
                }
            }
        } else if a == "--limit" || inline_val("--limit").is_some() {
            let v = if let Some(v) = inline_val("--limit") {
                v
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => v.clone(),
                    None => return Err(usage_err("usage: --limit requires N")),
                }
            };
            match v.parse::<usize>() {
                Ok(n) => opts.limit = n.min(10_000),
                Err(_) => return Err(usage_err(&format!("usage: --limit bad n: {v}"))),
            }
        } else {
            return Err(usage_err(&format!("unknown flag: {a}")));
        }
        i += 1;
    }
    Ok(opts)
}

/// Newest-first is the store's history() order; format is display-only.
fn format_history(records: &[RunRecord]) -> Vec<String> {
    records
        .iter()
        .map(|r| {
            format!(
                "ts={} task={:?} allowed={} confirmed={} blocked={} errors={} live={}",
                r.ts_unix, r.task, r.allowed, r.confirmed, r.blocked, r.errors, r.live
            )
        })
        .collect()
}

fn history_cmd(args: &[String]) -> i32 {
    let opts = match parse_history_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };
    let notes_path = resolve_notes_path(opts.notes.as_deref());
    let store = Store::new(notes_path.clone());
    let db = store
        .db_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<memory-only>".to_string());
    match store.history(opts.limit) {
        Ok(records) => {
            if records.is_empty() {
                println!("[history] no runs recorded notes={notes_path} db={db}");
            } else {
                println!(
                    "[history] notes={notes_path} db={db} shown={}",
                    records.len()
                );
                for line in format_history(&records) {
                    println!("{line}");
                }
            }
            0
        }
        Err(e) => {
            println!("[history] unavailable: {e} notes={notes_path} db={db}");
            0
        }
    }
}

fn run_cmd(args: &[String]) -> i32 {
    let opts = match parse_run_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };
    let live = opts.live;
    let task = opts.task.clone();

    // [config]
    let (policy, path) = match load_policy(opts.config.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[config] {e}");
            return 1;
        }
    };
    println!(
        "[config] path={path} deny_domains={} deny_apps={} allow_apps={}",
        policy.deny_domains.len(),
        policy.deny_apps.len(),
        policy.allow_apps.len()
    );

    // [a11y]
    let nodes = snapshot_nodes();
    let mut flat: Vec<&A11yNode> = Vec::new();
    open_skydive_a11y::flatten(&nodes, &mut flat);
    println!("[a11y] roots={} flattened={}", nodes.len(), flat.len());

    // [brain] speculative prefetch runs before the plan (ARCH s7)
    let mut prefetch_actions: Vec<Action> = Vec::new();
    let actions: Vec<Action> = if let Some(task_text) = &task {
        match open_skydive_brain::from_env() {
            Ok(backend) => {
                prefetch_actions = backend.prefetch(task_text);
                if !prefetch_actions.is_empty() {
                    println!(
                        "[prefetch] {} speculative actions (dispatched first on plan success, guarded)",
                        prefetch_actions.len()
                    );
                }
                let a11y_json = serde_json::to_string(&nodes).unwrap_or_default();
                match backend.plan(task_text, &a11y_json) {
                    Ok(a) => {
                        println!("[brain] planned {} actions", a.len());
                        a
                    }
                    Err(e) => {
                        eprintln!("[brain] error: {e}");
                        return 1;
                    }
                }
            }
            Err(e) => {
                eprintln!("[brain] error: {e}");
                return 1;
            }
        }
    } else {
        println!("[brain] demo fixture actions (no --task)");
        vec![Action::click(100.0, 100.0), Action::new(Verb::Screenshot)]
    };

    // [overlay]
    let mut overlay = HeadlessOverlay::default();
    overlay.push(OverlayEvent::Caption(
        task.clone().unwrap_or_else(|| "demo".to_string()),
    ));
    if let Some(first) = actions.first() {
        overlay.push(OverlayEvent::Highlight {
            x: first.x.unwrap_or(0.0),
            y: first.y.unwrap_or(0.0),
            w: 0.0,
            h: 0.0,
            label: format!("{:?}", first.verb),
        });
    }
    println!("[overlay] events={}", overlay.events.len());
    #[cfg(windows)]
    let mut win_overlay = match WinOverlay::new() {
        Ok(mut o) => {
            o.push(OverlayEvent::Caption(
                task.clone().unwrap_or_else(|| "demo".to_string()),
            ));
            if let Some(first) = actions.first() {
                o.push(OverlayEvent::Highlight {
                    x: first.x.unwrap_or(0.0),
                    y: first.y.unwrap_or(0.0),
                    w: 0.0,
                    h: 0.0,
                    label: format!("{:?}", first.verb),
                });
            }
            println!("[overlay] windows overlay=created");
            Some(o)
        }
        Err(e) => {
            println!("[overlay] windows overlay unavailable: {e}");
            None
        }
    };

    // [guard]
    let guard = Arc::new(Guardrails::new(policy));
    let esc_stop = if live {
        Some(spawn_escape_watcher(guard.clone()))
    } else {
        None
    };
    let mode = if live { "live" } else { "dry-run" };
    macro_rules! dispatch_all {
        ($inner:expr, $acts:expr, $nodes:expr, $tag:expr, $prefetch:expr) => {{
            let mut guarded = GuardedActuator::new($inner, guard.clone(), Ctx::default());
            let (mut allowed, mut confirmed, mut blocked, mut errors) =
                (0usize, 0usize, 0usize, 0usize);
            let tagged: Vec<(&str, &Action)> = $prefetch
                .iter()
                .map(|a| ("prefetch", a))
                .chain($acts.iter().map(|a| ($tag, a)))
                .collect();
            for (tag, action) in tagged {
                guarded.ctx = ctx_for(action, $nodes);
                match guarded.dispatch(action) {
                    Ok(()) => {
                        allowed += 1;
                        println!("  allow [{tag}] {:?} -> dispatched ({mode})", action.verb);
                        if action.verb == Verb::Screenshot {
                            save_screenshot(opts.shot.as_deref());
                        }
                    }
                    Err(e) if e.starts_with("confirm-required:") => {
                        // Live: HUD confirm window first (Windows), stdin prompt as
                        // fallback. Dry-run: never dispatch confirms.
                        let mut user_yes = false;
                        if live {
                            #[cfg(windows)]
                            {
                                let asked = match &mut win_overlay {
                                    Some(o) => o.confirm(
                                        &format!("{:?} [{tag}] {e}", action.verb),
                                        std::time::Duration::from_secs(30),
                                    ),
                                    None => None,
                                };
                                user_yes = match asked {
                                    Some(b) => b,
                                    None => prompt_confirm(action, &e),
                                };
                            }
                            #[cfg(not(windows))]
                            {
                                user_yes = prompt_confirm(action, &e);
                            }
                        }
                        if user_yes {
                            match guarded.dispatch_confirmed(action) {
                                Ok(()) => {
                                    allowed += 1;
                                    println!(
                                        "  allow [{tag}] {:?} -> dispatched ({mode}, confirmed by user)",
                                        action.verb
                                    );
                                }
                                Err(e2) => {
                                    errors += 1;
                                    println!("  ERROR [{tag}] {e2}");
                                }
                            }
                        } else {
                            confirmed += 1;
                            println!(
                                "  CONFIRM-SKIP [{tag}] {e} (not confirmed; dry-run never dispatches, --live needs overlay Y or stdin y)"
                            );
                        }
                    }
                    Err(e) if e.starts_with("blocked:") => {
                        blocked += 1;
                        println!("  BLOCK [{tag}] {e}");
                    }
                    Err(e) => {
                        errors += 1;
                        println!("  ERROR [{tag}] {e}");
                    }
                }
            }
            (allowed, confirmed, blocked, errors)
        }};
    }
    // Perceive-act loop: step 0 uses the snapshot/plan above; later steps
    // re-snapshot and send only the a11y delta to the brain. Demo mode
    // later steps are observe-only (Screenshot). Counts accumulate.
    let no_prefetch: Vec<Action> = Vec::new();
    let mut cur_nodes = nodes;
    let mut cur_actions = actions;
    let (mut allowed, mut confirmed, mut blocked, mut errors) = (0usize, 0usize, 0usize, 0usize);
    for step in 0..opts.steps {
        if step > 0 {
            let new_nodes = snapshot_nodes();
            let delta = open_skydive_a11y::delta_nodes(&new_nodes, &cur_nodes);
            println!("[a11y] step={step} delta_nodes={}", delta.len());
            let new_actions: Vec<Action> = if let Some(task_text) = &task {
                match open_skydive_brain::from_env() {
                    Ok(backend) => {
                        let delta_json = serde_json::to_string(&delta).unwrap_or_default();
                        match backend.plan(task_text, &delta_json) {
                            Ok(a) => a,
                            Err(e) => {
                                eprintln!("[brain] error: {e}");
                                return 1;
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("[brain] error: {e}");
                        return 1;
                    }
                }
            } else {
                vec![Action::new(Verb::Screenshot)]
            };
            cur_nodes = new_nodes;
            cur_actions = new_actions;
        }
        let plan_tag_owned: String = if step == 0 {
            if task.is_some() {
                "plan".to_string()
            } else {
                "demo".to_string()
            }
        } else {
            format!("step{step}")
        };
        let prefetch_ref = if step == 0 {
            &prefetch_actions
        } else {
            &no_prefetch
        };
        println!("[loop] step={step} actions={}", cur_actions.len());
        let (a, c, b, e) = if live {
            #[cfg(windows)]
            {
                dispatch_all!(
                    WinSendInput::new(),
                    &cur_actions,
                    &cur_nodes,
                    plan_tag_owned.as_str(),
                    prefetch_ref
                )
            }
            #[cfg(not(windows))]
            {
                eprintln!("[guard] --live unsupported on this platform");
                return 1;
            }
        } else {
            dispatch_all!(
                DryRunActuator::default(),
                &cur_actions,
                &cur_nodes,
                plan_tag_owned.as_str(),
                prefetch_ref
            )
        };
        allowed += a;
        confirmed += c;
        blocked += b;
        errors += e;
    }

    #[cfg(windows)]
    if let Some(o) = &mut win_overlay {
        o.push(OverlayEvent::Stop);
    }
    if let Some(s) = &esc_stop {
        s.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    // [store]
    let notes_path = resolve_notes_path(opts.notes.as_deref());
    let mut store = Store::new(notes_path.clone());
    let note = format!(
        "run task={:?} steps={} allowed={allowed} confirm={confirmed} blocked={blocked} live={live}",
        task, opts.steps
    );
    if let Err(e) = store.append_note(&note) {
        eprintln!("[store] append_note failed: {e}");
        return 1;
    }
    let task_label = task.clone().unwrap_or_else(|| "demo".to_string());
    store.push(Task::new(5, task_label));
    let popped_title = store.pop().map(|t| t.title).unwrap_or_default();
    let rec = RunRecord {
        ts_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
        task: popped_title.clone(),
        allowed: allowed as u32,
        confirmed: confirmed as u32,
        blocked: blocked as u32,
        errors: errors as u32,
        live,
    };
    if let Err(e) = store.record_run(&rec) {
        eprintln!("[store] record_run failed (history not persisted): {e}");
    }
    println!(
        "[store] notes={notes_path} popped={popped_title:?} db={}",
        store
            .db_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<memory-only>".to_string())
    );

    println!(
        "done: allowed={allowed} confirm={confirmed} blocked={blocked} errors={errors} live={live}"
    );
    0
}

/// Map GuardedActuator error strings back to wire verdicts.
/// Formats: "blocked:{rule}:{reason}" | "confirm-required:{rule}:{reason}" | "invalid-action:{reason}".
fn verdict_from_err(e: &str) -> GuardVerdict {
    fn split_rule(s: &str) -> (&str, &str) {
        match s.split_once(':') {
            Some((r, rest)) => (r, rest),
            None => (s, ""),
        }
    }
    if let Some(rest) = e.strip_prefix("confirm-required:") {
        let (rule, reason) = split_rule(rest);
        GuardVerdict::confirm(rule, reason)
    } else if let Some(rest) = e.strip_prefix("blocked:") {
        let (rule, reason) = split_rule(rest);
        GuardVerdict::block(rule, reason)
    } else if let Some(reason) = e.strip_prefix("invalid-action:") {
        GuardVerdict::block("invalid-action", reason)
    } else {
        GuardVerdict::block("error", e)
    }
}

fn response_json(r: &ActionResponse) -> String {
    serde_json::to_string(r).unwrap_or_else(|_| "{}".to_string())
}

/// Constant-time-ish equality for the serve token (length still leaks,
/// acceptable; avoids early-exit timing on the secret bytes).
fn ct_token_eq(a: &str, b: &str) -> bool {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let mut diff = x.len() ^ y.len();
    for i in 0..x.len().max(y.len()) {
        diff |= usize::from(x.get(i).copied().unwrap_or(0) ^ y.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

/// One NDJSON line in -> one JSON verdict out. Bare Action JSON is accepted
/// (envelope confirmed=false). Security rules: live serve requires a
/// per-boot token on every envelope; live serve NEVER honors wire
/// `confirmed` (a client self-attesting human confirmation is not
/// confirmation) — confirm-gated actions get a Confirm verdict back and
/// dispatch only via local run/overlay paths; dry-run serve still honors
/// confirmed (pure simulation).
/// Guardrail ctx is derived from the per-connection a11y snapshot, so
/// secure-field/label rules actually apply in serve mode.
fn handle_line<A: Actuator>(
    line: &str,
    guarded: &mut GuardedActuator<A>,
    nodes: &[A11yNode],
    live: bool,
    expected_token: Option<&str>,
) -> String {
    let env = match serde_json::from_str::<ActionEnvelope>(line) {
        Ok(e) => e,
        Err(_) => match serde_json::from_str::<Action>(line) {
            Ok(a) => ActionEnvelope::new(a),
            Err(_) => {
                return response_json(&ActionResponse::blocked(
                    "bad-request",
                    "unparseable action json",
                ))
            }
        },
    };
    if let Some(want) = expected_token {
        let ok = env.token.as_deref().is_some_and(|t| ct_token_eq(t, want));
        if !ok {
            return response_json(&ActionResponse::blocked(
                "unauthorized",
                "missing or wrong serve token",
            ));
        }
    }
    guarded.ctx = ctx_for(&env.action, nodes);
    match guarded.dispatch(&env.action) {
        Ok(()) => response_json(&ActionResponse {
            verdict: GuardVerdict::allow(),
            dispatched: true,
        }),
        Err(e) if e.starts_with("confirm-required:") => {
            if env.confirmed && !live {
                match guarded.dispatch_confirmed(&env.action) {
                    Ok(()) => response_json(&ActionResponse {
                        verdict: GuardVerdict::allow(),
                        dispatched: true,
                    }),
                    Err(e2) => response_json(&ActionResponse {
                        verdict: verdict_from_err(&e2),
                        dispatched: false,
                    }),
                }
            } else {
                response_json(&ActionResponse {
                    verdict: verdict_from_err(&e),
                    dispatched: false,
                })
            }
        }
        Err(e) => response_json(&ActionResponse {
            verdict: verdict_from_err(&e),
            dispatched: false,
        }),
    }
}

#[derive(Debug)]
struct ServeOpts {
    addr: String,
    addr_explicit: bool,
    unix: Option<String>,
    config: Option<String>,
    live: bool,
}

fn parse_serve_args(args: &[String]) -> Result<ServeOpts, i32> {
    let mut opts = ServeOpts {
        addr: "127.0.0.1:4319".to_string(),
        addr_explicit: false,
        unix: None,
        config: None,
        live: false,
    };
    let usage_err = |msg: &str| -> i32 {
        eprintln!("{msg}\n{}", usage());
        2
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        let inline_val = |flag: &str| -> Option<String> {
            a.strip_prefix(&format!("{flag}=")).map(|s| s.to_string())
        };
        if a == "--live" {
            opts.live = true;
        } else if a == "--addr" || inline_val("--addr").is_some() {
            opts.addr_explicit = true;
            if let Some(v) = inline_val("--addr") {
                opts.addr = v;
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.addr = v.clone(),
                    None => return Err(usage_err("usage: --addr requires ADDR")),
                }
            }
        } else if a == "--unix" || inline_val("--unix").is_some() {
            if let Some(v) = inline_val("--unix") {
                opts.unix = Some(v);
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.unix = Some(v.clone()),
                    None => return Err(usage_err("usage: --unix requires PATH")),
                }
            }
        } else if a == "--config" || inline_val("--config").is_some() {
            if let Some(v) = inline_val("--config") {
                opts.config = Some(v);
            } else {
                i += 1;
                match args.get(i) {
                    Some(v) => opts.config = Some(v.clone()),
                    None => return Err(usage_err("usage: --config requires PATH")),
                }
            }
        } else {
            return Err(usage_err(&format!("unknown flag: {a}")));
        }
        i += 1;
    }
    if opts.unix.is_some() && opts.addr_explicit {
        return Err(usage_err("usage: --addr and --unix are mutually exclusive"));
    }
    Ok(opts)
}

/// Serve hardening: one NDJSON line is capped (no unbounded buffering of a
/// newline-less stream) and an idle connection cannot pin the sequential
/// accept loop forever.
const SERVE_MAX_LINE_BYTES: usize = 1 << 20;
const SERVE_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// Absolute per-connection lifetime (slow-loris bound: idle timeouts reset
/// per byte, this does not) and max actions per connection.
const SERVE_CONN_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);
const SERVE_MAX_LINES_PER_CONN: usize = 10_000;

/// Live-serve security context: token required on every envelope, wire
/// confirmations never honored (see handle_line).
#[derive(Debug, Clone)]
struct ServeSecurity {
    live: bool,
    token: Option<String>,
}

/// Thread-per-connection serve state: the guarded actuator is shared
/// behind a mutex (locked per line, never across network waits).
type SharedGuarded<A> = Arc<std::sync::Mutex<GuardedActuator<A>>>;

fn lock_guarded<A: Actuator>(
    m: &SharedGuarded<A>,
) -> std::sync::MutexGuard<'_, GuardedActuator<A>> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

enum LineRead {
    Line(String),
    TooLarge,
    Eof,
}

/// Read one `\n`-terminated line, capped at `cap` bytes (including the
/// newline). A final partial line at EOF is returned as a line (matching
/// the previous read_line behavior); read errors act as EOF.
fn read_capped_line<R: std::io::BufRead>(r: &mut R, cap: usize) -> LineRead {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let (chunk, hit_nl, consumed): (Vec<u8>, bool, usize) = {
            let avail = match r.fill_buf() {
                Ok(c) => c,
                Err(_) => {
                    return if buf.is_empty() {
                        LineRead::Eof
                    } else {
                        LineRead::Line(String::from_utf8_lossy(&buf).into_owned())
                    }
                }
            };
            if avail.is_empty() {
                return if buf.is_empty() {
                    LineRead::Eof
                } else {
                    LineRead::Line(String::from_utf8_lossy(&buf).into_owned())
                };
            }
            match avail.iter().position(|&b| b == b'\n') {
                Some(pos) => (avail[..=pos].to_vec(), true, pos + 1),
                None => (avail.to_vec(), false, avail.len()),
            }
        };
        buf.extend_from_slice(&chunk);
        r.consume(consumed);
        if buf.len() > cap {
            return LineRead::TooLarge;
        }
        if hit_nl {
            return LineRead::Line(String::from_utf8_lossy(&buf).into_owned());
        }
    }
}

fn handle_conn<A: Actuator + Send + 'static>(
    stream: std::net::TcpStream,
    guarded: &SharedGuarded<A>,
    sec: &ServeSecurity,
) {
    use std::io::{BufReader, Write};
    let _ = stream.set_read_timeout(Some(SERVE_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SERVE_IO_TIMEOUT));
    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };
    let mut writer = stream;
    // Per-connection a11y snapshot for guardrail ctx (label/secure rules).
    let nodes = snapshot_nodes();
    let deadline = std::time::Instant::now() + SERVE_CONN_DEADLINE;
    let mut lines = 0usize;
    loop {
        if lines >= SERVE_MAX_LINES_PER_CONN || std::time::Instant::now() > deadline {
            break;
        }
        match read_capped_line(&mut reader, SERVE_MAX_LINE_BYTES) {
            LineRead::Eof => break,
            LineRead::TooLarge => {
                let resp = response_json(&ActionResponse::blocked(
                    "line-too-large",
                    "line exceeds 1048576 bytes",
                ));
                let _ = writeln!(writer, "{resp}");
                let _ = writer.flush();
                break;
            }
            LineRead::Line(line) => {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                lines += 1;
                let resp = {
                    let mut g = lock_guarded(guarded);
                    handle_line(t, &mut g, &nodes, sec.live, sec.token.as_deref())
                };
                if writeln!(writer, "{resp}").is_err() || writer.flush().is_err() {
                    break;
                }
            }
        }
    }
}

fn serve_loop<A: Actuator + Send + 'static>(
    listener: std::net::TcpListener,
    guarded: SharedGuarded<A>,
    sec: ServeSecurity,
) -> i32 {
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let g2 = guarded.clone();
                let s2 = sec.clone();
                std::thread::spawn(move || handle_conn(s, &g2, &s2));
            }
            Err(e) => eprintln!("[serve] accept error: {e}"),
        }
    }
    0
}

/// Local-socket transports behind `serve --unix`: AF_UNIX on Unix,
/// named pipe (as File) on Windows — std AF_UNIX on Windows is
/// feature-unstable. Same NDJSON semantics via read_capped_line.
#[cfg(unix)]
type UnixListener = std::os::unix::net::UnixListener;

trait DupStream: std::io::Read + std::io::Write {
    fn dup_stream(&self) -> std::io::Result<Self>
    where
        Self: Sized;
}
#[cfg(unix)]
impl DupStream for std::os::unix::net::UnixStream {
    fn dup_stream(&self) -> std::io::Result<Self> {
        self.try_clone()
    }
}
impl DupStream for std::fs::File {
    fn dup_stream(&self) -> std::io::Result<Self> {
        self.try_clone()
    }
}

fn handle_conn_stream<A: Actuator + Send + 'static, S: DupStream + Send + 'static>(
    stream: S,
    guarded: &SharedGuarded<A>,
    sec: &ServeSecurity,
) {
    use std::io::BufReader;
    let mut reader = match stream.dup_stream() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };
    let mut writer = stream;
    let nodes = snapshot_nodes();
    let deadline = std::time::Instant::now() + SERVE_CONN_DEADLINE;
    let mut lines = 0usize;
    loop {
        if lines >= SERVE_MAX_LINES_PER_CONN || std::time::Instant::now() > deadline {
            break;
        }
        match read_capped_line(&mut reader, SERVE_MAX_LINE_BYTES) {
            LineRead::Eof => break,
            LineRead::TooLarge => {
                let resp = response_json(&ActionResponse::blocked(
                    "line-too-large",
                    "line exceeds 1048576 bytes",
                ));
                let _ = writeln!(writer, "{resp}");
                let _ = writer.flush();
                break;
            }
            LineRead::Line(line) => {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                lines += 1;
                let resp = {
                    let mut g = lock_guarded(guarded);
                    handle_line(t, &mut g, &nodes, sec.live, sec.token.as_deref())
                };
                if writeln!(writer, "{resp}").is_err() || writer.flush().is_err() {
                    break;
                }
            }
        }
    }
}

#[cfg(unix)]
fn serve_loop_unix<A: Actuator + Send + 'static>(
    listener: UnixListener,
    guarded: SharedGuarded<A>,
    sec: ServeSecurity,
) -> i32 {
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let _ = s.set_read_timeout(Some(SERVE_IO_TIMEOUT));
                let _ = s.set_write_timeout(Some(SERVE_IO_TIMEOUT));
                let g2 = guarded.clone();
                let s2 = sec.clone();
                std::thread::spawn(move || handle_conn_stream(s, &g2, &s2));
            }
            Err(e) => eprintln!("[serve] accept error: {e}"),
        }
    }
    0
}

/// Windows pipe name: full `\\.\pipe\...` passes through, bare label is
/// suffixed under `\\.\pipe\`. Pure; unit-tested.
#[cfg(any(windows, test))]
fn pipe_full_name(label: &str) -> String {
    if label.starts_with(r"\\.\pipe\") {
        return label.to_string();
    }
    // Bare labels: keep only the final path segment (reject dirs/UNC tricks).
    let seg = label.rsplit(['\\', '/']).next().unwrap_or("").trim();
    let seg = if seg.is_empty() { "open-skydive" } else { seg };
    format!(r"\\.\pipe\{seg}")
}

#[cfg(windows)]
fn serve_loop_pipe<A: Actuator + Send + 'static>(
    label: &str,
    guarded: SharedGuarded<A>,
    sec: ServeSecurity,
) -> i32 {
    use std::os::windows::io::FromRawHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{GetLastError, LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    let full = pipe_full_name(label);
    let wide: Vec<u16> = full.encode_utf16().chain(std::iter::once(0)).collect();
    // Owner-only DACL: "D:P(A;;GA;;;OW)" = protected DACL, GENERIC_ALL for
    // Owner Rights (the pipe creator). CO is not substituted for pipes.
    // Without this the default pipe DACL lets other local accounts connect.
    // Falls back to default ACL (with a warning) if SDDL conversion fails.
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)\0".encode_utf16().collect();
    let mut p_sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
    let sd_ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            1, // SDDL_REVISION_1
            &mut p_sd,
            None,
        )
    }
    .is_ok();
    let mut sa = SECURITY_ATTRIBUTES::default();
    let sa_ptr: Option<*const SECURITY_ATTRIBUTES> = if sd_ok {
        sa.nLength = std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32;
        sa.lpSecurityDescriptor = p_sd.0;
        Some(&sa)
    } else {
        eprintln!("[serve] warning: owner-only pipe DACL unavailable; using default ACL");
        None
    };
    loop {
        // Thread-per-instance: a connected client is handed to its own
        // thread immediately; the File owns the handle in that thread.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                255, // PIPE_UNLIMITED_INSTANCES
                65536,
                65536,
                0,
                sa_ptr,
            )
        };
        if handle.is_invalid() {
            eprintln!("[serve] CreateNamedPipeW {full} failed err={:?}", unsafe {
                GetLastError()
            });
            if sd_ok {
                unsafe {
                    let _ = LocalFree(HLOCAL(p_sd.0 as _));
                }
            }
            return 1;
        }
        match unsafe { ConnectNamedPipe(handle, None) } {
            Ok(()) => {}
            Err(_) => {
                // ERROR_PIPE_CONNECTED (535): client beat us to it — fine.
                if unsafe { GetLastError() }.0 != 535 {
                    eprintln!("[serve] ConnectNamedPipe failed err={:?}", unsafe {
                        GetLastError()
                    });
                    let _f = unsafe { std::fs::File::from_raw_handle(handle.0 as _) };
                    if sd_ok {
                        unsafe {
                            let _ = LocalFree(HLOCAL(p_sd.0 as _));
                        }
                    }
                    return 1;
                }
            }
        }
        let file = unsafe { std::fs::File::from_raw_handle(handle.0 as _) };
        let g2 = guarded.clone();
        let s2 = sec.clone();
        std::thread::spawn(move || handle_conn_stream(file, &g2, &s2));
    }
}

/// Loopback check for serve binds. Numeric forms parse directly; hostnames
/// are RESOLVED and every resolved address must be loopback (a name like
/// `127.evil.com` that resolves publicly must not pass). Unresolvable =
/// non-loopback (fail-closed; bind would fail anyway).
fn addr_is_loopback(addr: &str) -> bool {
    use std::net::ToSocketAddrs;
    if let Ok(sa) = addr.parse::<std::net::SocketAddr>() {
        return sa.ip().is_loopback();
    }
    match addr.to_socket_addrs() {
        Ok(it) => {
            let v: Vec<_> = it.collect();
            !v.is_empty() && v.iter().all(|a| a.ip().is_loopback())
        }
        Err(_) => false,
    }
}

/// Live serve requires a per-boot token (env OPEN_SKYDRIVE_SERVE_TOKEN);
/// without one we refuse to start rather than accept unauthenticated
/// real-input requests. Dry-run serve needs no token.
fn serve_security(live: bool) -> Result<ServeSecurity, String> {
    if !live {
        return Ok(ServeSecurity {
            live: false,
            token: None,
        });
    }
    match std::env::var("OPEN_SKYDRIVE_SERVE_TOKEN") {
        Ok(t) if !t.is_empty() => Ok(ServeSecurity {
            live: true,
            token: Some(t),
        }),
        _ => Err(
            "refusing --live serve without OPEN_SKYDRIVE_SERVE_TOKEN (set a per-boot secret; clients send it as envelope \"token\")"
                .to_string(),
        ),
    }
}

fn serve_cmd(args: &[String]) -> i32 {
    let opts = match parse_serve_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };
    let (policy, path) = match load_policy(opts.config.as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[config] {e}");
            return 1;
        }
    };
    let sec = match serve_security(opts.live) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[serve] {e}");
            return 1;
        }
    };
    if let Some(unix_path) = &opts.unix {
        let guard = Arc::new(Guardrails::new(policy));
        #[cfg(windows)]
        {
            println!(
                "[serve] listening pipe={} config={path} live={} (NDJSON per line; Ctrl-C to stop)",
                pipe_full_name(unix_path),
                opts.live
            );
            if opts.live {
                let _esc_stop = spawn_escape_watcher(guard.clone());
                let shared = Arc::new(std::sync::Mutex::new(GuardedActuator::new(
                    WinSendInput::new(),
                    guard,
                    Ctx::default(),
                )));
                return serve_loop_pipe(unix_path, shared, sec);
            }
            let shared = Arc::new(std::sync::Mutex::new(GuardedActuator::new(
                DryRunActuator::default(),
                guard,
                Ctx::default(),
            )));
            return serve_loop_pipe(unix_path, shared, sec);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            if opts.live {
                eprintln!("[serve] --live unsupported on this platform");
                return 1;
            }
            // AF_UNIX bind fails on a stale socket: unlink ONLY an existing
            // socket file — never a regular file/symlink at that path.
            if let Ok(md) = std::fs::symlink_metadata(unix_path) {
                let ft = md.file_type();
                if ft.is_symlink() || !ft.is_socket() {
                    eprintln!("[serve] refusing to replace non-socket file at {unix_path}");
                    return 1;
                }
                let _ = std::fs::remove_file(unix_path);
            }
            let listener = match UnixListener::bind(unix_path) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("[serve] bind unix={unix_path} failed: {e}");
                    return 1;
                }
            };
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(unix_path, std::fs::Permissions::from_mode(0o600));
            }
            println!(
                "[serve] listening unix={unix_path} config={path} live={} (NDJSON per line; Ctrl-C to stop)",
                opts.live
            );
            let shared = Arc::new(std::sync::Mutex::new(GuardedActuator::new(
                DryRunActuator::default(),
                guard,
                Ctx::default(),
            )));
            return serve_loop_unix(listener, shared, sec);
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = guard;
            eprintln!("[serve] --unix unsupported on this platform");
            return 1;
        }
    }
    if opts.live && !addr_is_loopback(&opts.addr) {
        // Real input must never be network-triggerable: a LAN client could
        // otherwise send {"confirmed":true} lines and drive the machine.
        eprintln!(
            "[serve] refusing --live on non-loopback addr {} (use 127.0.0.1:... or --unix)",
            opts.addr
        );
        return 1;
    }
    let listener = match std::net::TcpListener::bind(&opts.addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[serve] bind {} failed: {e}", opts.addr);
            return 1;
        }
    };
    println!(
        "[serve] listening addr={} config={path} live={} (NDJSON per line; Ctrl-C to stop)",
        listener
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| opts.addr.clone()),
        opts.live
    );
    let guard = Arc::new(Guardrails::new(policy));
    if opts.live {
        #[cfg(windows)]
        {
            let _esc_stop = spawn_escape_watcher(guard.clone());
            let shared = Arc::new(std::sync::Mutex::new(GuardedActuator::new(
                WinSendInput::new(),
                guard,
                Ctx::default(),
            )));
            serve_loop(listener, shared, sec)
        }
        #[cfg(not(windows))]
        {
            eprintln!("[serve] --live unsupported on this platform");
            1
        }
    } else {
        let shared = Arc::new(std::sync::Mutex::new(GuardedActuator::new(
            DryRunActuator::default(),
            guard,
            Ctx::default(),
        )));
        serve_loop(listener, shared, sec)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = match args.get(1).map(|s| s.as_str()) {
        None => bench_cmd(args.get(2).map(|s| s.as_str())),
        Some("bench") => bench_cmd(args.get(2).map(|s| s.as_str())),
        Some("doctor") => doctor_cmd(&args[2..]),
        Some("config") => config_cmd(&args[2..]),
        Some("run") => run_cmd(&args[2..]),
        Some("serve") => serve_cmd(&args[2..]),
        Some("history") => history_cmd(&args[2..]),
        Some("help") | Some("-h") | Some("--help") => {
            println!("{}", usage());
            0
        }
        Some(other) => {
            eprintln!("{other} unknown\n{}", usage());
            2
        }
    };
    if code != 0 {
        std::process::exit(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use open_skydive_ipc::Rect;
    use std::collections::HashMap;

    fn node(id: &str, name: &str, rect: Rect, secure: bool, children: Vec<A11yNode>) -> A11yNode {
        A11yNode {
            id: id.into(),
            role: "Button".into(),
            name: Some(name.into()),
            value: None,
            rect,
            enabled: true,
            secure,
            actions: Vec::new(),
            children,
        }
    }

    #[test]
    fn toml_policy_valid_and_empty() {
        let p: TomlPolicy = toml::from_str("deny_domains = [\"evil.example\"]\n").unwrap();
        assert_eq!(p.deny_domains, vec!["evil.example".to_string()]);
        assert!(p.deny_apps.is_empty());
        assert!(p.allow_apps.is_empty());
        let policy: Policy = p.into();
        assert_eq!(policy.deny_domains.len(), 1);

        let empty: TomlPolicy = toml::from_str("").unwrap();
        assert!(empty.deny_domains.is_empty());
        assert!(empty.deny_apps.is_empty());
        assert!(empty.allow_apps.is_empty());
    }

    #[test]
    fn load_policy_malformed_and_unknown_field_fail_closed() {
        let base = std::env::temp_dir().join(format!(
            "open-skydive-bad-policy-{}.toml",
            std::process::id()
        ));
        // malformed TOML
        std::fs::write(&base, "deny_apps = [").unwrap();
        assert!(load_policy(Some(base.to_str().unwrap())).is_err());
        // unknown key (typo'd denylist name) must not silently drop
        std::fs::write(&base, "deny_appz = [\"x\"]\n").unwrap();
        assert!(load_policy(Some(base.to_str().unwrap())).is_err());
        let _ = std::fs::remove_file(&base);
    }

    #[test]
    fn load_policy_missing_explicit_is_err() {
        let missing = std::env::temp_dir().join(format!(
            "open-skydive-missing-guardrails-{}.toml",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        assert!(load_policy(Some(missing.to_str().unwrap())).is_err());
    }

    #[test]
    fn ctx_for_target_id_hit() {
        let child = node(
            "child",
            "Pay",
            Rect {
                x: 0.0,
                y: 0.0,
                w: 50.0,
                h: 20.0,
            },
            true,
            Vec::new(),
        );
        let root = node(
            "root",
            "Root",
            Rect {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
            },
            false,
            vec![child],
        );
        let mut a = Action::click(5.0, 5.0);
        a.target_id = Some("child".into());
        let ctx = ctx_for(&a, &[root]);
        assert_eq!(ctx.target_label, "Pay");
        assert!(ctx.target_secure);
        assert_eq!(ctx.app, "Root"); // root name = app context (foreground title on Windows)
    }

    #[test]
    fn ctx_for_point_hit_smallest() {
        let child = node(
            "child",
            "Child",
            Rect {
                x: 10.0,
                y: 10.0,
                w: 20.0,
                h: 20.0,
            },
            false,
            Vec::new(),
        );
        let root = node(
            "root",
            "Parent",
            Rect {
                x: 0.0,
                y: 0.0,
                w: 200.0,
                h: 200.0,
            },
            false,
            vec![child],
        );
        let ctx = ctx_for(&Action::click(15.0, 15.0), &[root]);
        assert_eq!(ctx.target_label, "Child");
        assert!(!ctx.target_secure);
    }

    #[test]
    fn ctx_for_miss_default() {
        let root = node(
            "root",
            "Parent",
            Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            false,
            Vec::new(),
        );
        let ctx = ctx_for(&Action::click(999.0, 999.0), &[root]);
        assert_eq!(ctx.target_label, "");
        assert!(!ctx.target_secure);
    }

    #[test]
    fn provider_summary_never_leaks_values() {
        let mut map: HashMap<String, String> = HashMap::new();
        map.insert("OPENAI_API_KEY".into(), "sk-fake-secret".into());
        let lines = summarize_vars(|k| map.get(k).cloned());
        for line in &lines {
            assert!(
                line.ends_with("=set") || line.ends_with("=unset"),
                "line={line}"
            );
            assert!(!line.contains("sk-fake"), "line={line}");
        }
        assert!(lines.contains(&"OPENAI_API_KEY=set".to_string()));
        assert!(lines.contains(&"ANTHROPIC_API_KEY=unset".to_string()));
    }

    #[test]
    fn parse_run_args_steps_bounds() {
        assert_eq!(parse_run_args(&[]).unwrap().steps, 1);
        assert_eq!(
            parse_run_args(&["--steps".into(), "3".into()])
                .unwrap()
                .steps,
            3
        );
        assert_eq!(parse_run_args(&["--steps=20".into()]).unwrap().steps, 20);
        assert_eq!(parse_run_args(&["--steps=0".into()]).unwrap_err(), 2);
        assert_eq!(parse_run_args(&["--steps=21".into()]).unwrap_err(), 2);
        assert_eq!(
            parse_run_args(&["--steps".into(), "x".into()]).unwrap_err(),
            2
        );
        assert_eq!(parse_run_args(&["--steps".into()]).unwrap_err(), 2);
    }

    #[test]
    fn parse_history_args_forms() {
        let d = parse_history_args(&[]).unwrap();
        assert_eq!(d.limit, 20);
        assert!(d.notes.is_none());
        let a = parse_history_args(&[
            "--notes".into(),
            "x.md".into(),
            "--limit".into(),
            "5".into(),
        ])
        .unwrap();
        assert_eq!(a.notes.as_deref(), Some("x.md"));
        assert_eq!(a.limit, 5);
        let b = parse_history_args(&["--notes=y.md".into(), "--limit=0".into()]).unwrap();
        assert_eq!(b.notes.as_deref(), Some("y.md"));
        assert_eq!(b.limit, 0);
        assert_eq!(
            parse_history_args(&["--limit".into(), "nope".into()]).unwrap_err(),
            2
        );
        assert_eq!(parse_history_args(&["--notes".into()]).unwrap_err(), 2);
        assert_eq!(parse_history_args(&["--wat".into()]).unwrap_err(), 2);
    }

    #[test]
    fn format_history_lines() {
        assert!(format_history(&[]).is_empty());
        let recs = vec![RunRecord {
            ts_unix: 42,
            task: "demo".into(),
            allowed: 2,
            confirmed: 1,
            blocked: 3,
            errors: 0,
            live: false,
        }];
        let lines = format_history(&recs);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("ts=42"), "line={}", lines[0]);
        assert!(lines[0].contains("task=\"demo\""), "line={}", lines[0]);
        assert!(lines[0].contains("blocked=3"), "line={}", lines[0]);
        assert!(lines[0].contains("live=false"), "line={}", lines[0]);
    }

    #[test]
    fn budget_verdict_boundaries() {
        assert_eq!(budget_verdict(5.0, 5.0), "within");
        assert_eq!(budget_verdict(4.9, 5.0), "within");
        assert_eq!(budget_verdict(5.1, 5.0), "over");
        assert_eq!(budget_verdict(0.0, 2000.0), "within");
    }

    #[test]
    fn parse_doctor_args_probe_flag() {
        assert!(!parse_doctor_args(&[]).unwrap());
        assert!(parse_doctor_args(&["--live-probe".to_string()]).unwrap());
        assert_eq!(parse_doctor_args(&["--bogus".to_string()]).unwrap_err(), 2);
    }

    #[test]
    fn confirm_answer_parser_fails_closed() {
        assert!(parse_confirm_answer("y"));
        assert!(parse_confirm_answer("Y"));
        assert!(parse_confirm_answer("yes"));
        assert!(parse_confirm_answer(" YES "));
        assert!(!parse_confirm_answer(""));
        assert!(!parse_confirm_answer("n"));
        assert!(!parse_confirm_answer("yeah"));
        assert!(!parse_confirm_answer("yess"));
    }

    fn guarded_dry(ctx: Ctx) -> GuardedActuator<DryRunActuator> {
        GuardedActuator::new(
            DryRunActuator::default(),
            Arc::new(Guardrails::default()),
            ctx,
        )
    }
    fn parse_resp(s: &str) -> ActionResponse {
        serde_json::from_str(s).expect("response json")
    }

    #[test]
    fn addr_is_loopback_cases() {
        assert!(addr_is_loopback("127.0.0.1:4319"));
        assert!(addr_is_loopback("127.0.0.2:4319"));
        assert!(addr_is_loopback("[::1]:4319"));
        assert!(addr_is_loopback("localhost:4319"));
        assert!(!addr_is_loopback("0.0.0.0:4319"));
        assert!(!addr_is_loopback("[::]:4319"));
        assert!(!addr_is_loopback("192.168.1.5:4319"));
        assert!(!addr_is_loopback("10.0.0.1:4319"));
        assert!(!addr_is_loopback("example.com:4319"));
        assert!(!addr_is_loopback("garbage"));
    }

    #[test]
    fn pipe_full_name_cases() {
        assert_eq!(pipe_full_name("open-skydive"), r"\\.\pipe\open-skydive");
        assert_eq!(pipe_full_name(r"\\.\pipe\custom"), r"\\.\pipe\custom");
        assert_eq!(pipe_full_name(""), r"\\.\pipe\open-skydive");
        assert_eq!(pipe_full_name(r"C:\evil\other"), r"\\.\pipe\other");
        assert_eq!(pipe_full_name("a/b/c"), r"\\.\pipe\c");
    }

    #[test]
    fn parse_serve_args_unix_and_conflict() {
        let d = parse_serve_args(&[]).unwrap();
        assert_eq!(d.addr, "127.0.0.1:4319");
        assert!(d.unix.is_none());
        let u = parse_serve_args(&["--unix".into(), "/tmp/osd.sock".into()]).unwrap();
        assert_eq!(u.unix.as_deref(), Some("/tmp/osd.sock"));
        let u2 = parse_serve_args(&["--unix=/tmp/o.sock".into(), "--live".into()]).unwrap();
        assert_eq!(u2.unix.as_deref(), Some("/tmp/o.sock"));
        assert!(u2.live);
        // explicit addr + unix conflict (either order)
        assert_eq!(
            parse_serve_args(&[
                "--addr".into(),
                "127.0.0.1:1".into(),
                "--unix".into(),
                "p".into()
            ])
            .unwrap_err(),
            2
        );
        assert_eq!(
            parse_serve_args(&["--unix".into(), "p".into(), "--addr=127.0.0.1:1".into()])
                .unwrap_err(),
            2
        );
        assert_eq!(parse_serve_args(&["--unix".into()]).unwrap_err(), 2);
    }

    #[test]
    fn read_capped_line_cases() {
        use std::io::Cursor;
        // two newline-terminated lines, then EOF
        let mut c = Cursor::new(b"one\ntwo\n".to_vec());
        assert!(matches!(read_capped_line(&mut c, 64), LineRead::Line(ref s) if s == "one\n"));
        assert!(matches!(read_capped_line(&mut c, 64), LineRead::Line(ref s) if s == "two\n"));
        assert!(matches!(read_capped_line(&mut c, 64), LineRead::Eof));
        // partial final line at EOF is still a line
        let mut c = Cursor::new(b"partial".to_vec());
        assert!(matches!(read_capped_line(&mut c, 64), LineRead::Line(ref s) if s == "partial"));
        assert!(matches!(read_capped_line(&mut c, 64), LineRead::Eof));
        // over cap (incl newline) -> TooLarge; exactly cap -> Line
        let mut c = Cursor::new(b"12345\n".to_vec());
        assert!(matches!(read_capped_line(&mut c, 5), LineRead::TooLarge));
        let mut c = Cursor::new(b"1234\n".to_vec());
        assert!(matches!(read_capped_line(&mut c, 5), LineRead::Line(_)));
        // newline-less stream over cap -> TooLarge (does not buffer forever)
        let mut c = Cursor::new(vec![b'a'; 1000]);
        assert!(matches!(read_capped_line(&mut c, 64), LineRead::TooLarge));
    }

    fn serve_nodes(label: &str, secure: bool) -> Vec<A11yNode> {
        vec![node(
            "n1",
            label,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0,
            },
            secure,
            vec![],
        )]
    }

    #[test]
    fn serve_bare_and_envelope_click_dispatch() {
        let mut g = guarded_dry(Ctx::default());
        let r = parse_resp(&handle_line(
            r#"{"verb":"click","x":1,"y":2}"#,
            &mut g,
            &[],
            false,
            None,
        ));
        assert!(r.dispatched);
        assert_eq!(r.verdict.decision, open_skydive_ipc::Decision::Allow);
        assert_eq!(g.inner.log.len(), 1);
        let r2 = parse_resp(&handle_line(
            r#"{"action":{"verb":"click","x":3,"y":4}}"#,
            &mut g,
            &[],
            false,
            None,
        ));
        assert!(r2.dispatched);
        assert_eq!(g.inner.log.len(), 2);
    }

    #[test]
    fn serve_confirm_requires_envelope_confirmation_in_dry_run() {
        let nodes = serve_nodes("Pay Now checkout", false);
        let mut g = guarded_dry(Ctx::default());
        let r = parse_resp(&handle_line(
            r#"{"verb":"click","x":1,"y":2}"#,
            &mut g,
            &nodes,
            false,
            None,
        ));
        assert!(!r.dispatched);
        assert_eq!(r.verdict.decision, open_skydive_ipc::Decision::Confirm);
        assert!(g.inner.log.is_empty());
        let r2 = parse_resp(&handle_line(
            r#"{"action":{"verb":"click","x":1,"y":2},"confirmed":true}"#,
            &mut g,
            &nodes,
            false,
            None,
        ));
        assert!(r2.dispatched);
        assert_eq!(g.inner.log.len(), 1);
    }

    #[test]
    fn serve_live_refuses_wire_confirm_and_bad_token() {
        let nodes = serve_nodes("Pay Now checkout", false);
        let mut g = guarded_dry(Ctx::default());
        // live + wire confirmed:true + valid token -> still refused (Confirm verdict)
        let r = parse_resp(&handle_line(
            r#"{"action":{"verb":"click","x":1,"y":2},"confirmed":true,"token":"sekret"}"#,
            &mut g,
            &nodes,
            true,
            Some("sekret"),
        ));
        assert!(!r.dispatched);
        assert_eq!(r.verdict.decision, open_skydive_ipc::Decision::Confirm);
        // live + wrong token -> unauthorized, nothing dispatched
        let r2 = parse_resp(&handle_line(
            r#"{"action":{"verb":"click","x":1,"y":2},"token":"wrong"}"#,
            &mut g,
            &nodes,
            true,
            Some("sekret"),
        ));
        assert!(!r2.dispatched);
        assert_eq!(r2.verdict.rule.as_deref(), Some("unauthorized"));
        // live + no token -> unauthorized
        let r3 = parse_resp(&handle_line(
            r#"{"verb":"click","x":1,"y":2}"#,
            &mut g,
            &nodes,
            true,
            Some("sekret"),
        ));
        assert_eq!(r3.verdict.rule.as_deref(), Some("unauthorized"));
        // live + valid token + plain click -> dispatched
        let r4 = parse_resp(&handle_line(
            r#"{"action":{"verb":"click","x":1,"y":2},"token":"sekret"}"#,
            &mut g,
            &[],
            true,
            Some("sekret"),
        ));
        assert!(r4.dispatched);
        assert_eq!(g.inner.log.len(), 1);
        assert!(ct_token_eq("sekret", "sekret") && !ct_token_eq("sekret", "sekrex"));
    }

    #[test]
    fn serve_blocks_secure_invalid_and_garbage() {
        let nodes = serve_nodes("anything", true);
        let mut g = guarded_dry(Ctx::default());
        let r = parse_resp(&handle_line(
            r#"{"verb":"click","x":1,"y":2}"#,
            &mut g,
            &nodes,
            false,
            None,
        ));
        assert!(!r.dispatched);
        assert_eq!(r.verdict.rule.as_deref(), Some("secure-field"));
        let mut g2 = guarded_dry(Ctx::default());
        let r2 = parse_resp(&handle_line(
            r#"{"verb":"click","x":1}"#,
            &mut g2,
            &[],
            false,
            None,
        ));
        assert_eq!(r2.verdict.rule.as_deref(), Some("invalid-action"));
        let r3 = parse_resp(&handle_line("not json", &mut g2, &[], false, None));
        assert_eq!(r3.verdict.rule.as_deref(), Some("bad-request"));
        assert!(g.inner.log.is_empty() && g2.inner.log.is_empty());
    }
}
