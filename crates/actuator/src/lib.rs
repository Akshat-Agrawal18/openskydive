#[cfg(windows)]
use open_skydive_guardrails::UNKNOWN_APP;
use open_skydive_guardrails::{Ctx, Decision, GuardVerdict, Guardrails};
use open_skydive_ipc::{A11yNode, Action, Verb};
use std::sync::Arc;

/// Backends: CGEvent+AX (macOS), SendInput+UIA (Windows), uinput+AT-SPI2 (Linux).
/// Callers MUST pass guardrails verdict Allow before dispatch.
pub trait Actuator {
    fn dispatch(&mut self, a: &Action) -> Result<(), String>;
    /// Adds what the input would actually reach right now to the guard
    /// context. `Err` blocks the action (fail closed).
    fn observe(&self, _a: &Action, _ctx: &mut Ctx) -> Result<(), String> {
        Ok(())
    }
}

/// Folds a target element into the context: secure is sticky, labels add up.
pub fn absorb(ctx: &mut Ctx, n: &A11yNode) {
    ctx.target_secure |= n.secure;
    let label = n.name.as_deref().unwrap_or(&n.role);
    ctx.target_label = format!("{} {label}", ctx.target_label).trim().to_string();
}
#[derive(Default)]
pub struct MockActuator {
    pub log: Vec<Verb>,
    pub fail_on: Option<Verb>,
}
impl Actuator for MockActuator {
    fn dispatch(&mut self, a: &Action) -> Result<(), String> {
        if self.fail_on == Some(a.verb) {
            return Err("mock-fail".into());
        }
        self.log.push(a.verb);
        Ok(())
    }
}

/// Records (non-secret) shape of actions; never logs text content itself.
#[derive(Default)]
pub struct DryRunActuator {
    pub log: Vec<String>,
}
impl Actuator for DryRunActuator {
    fn dispatch(&mut self, a: &Action) -> Result<(), String> {
        self.log.push(format!(
            "{:?} x={:?} y={:?} x2={:?} y2={:?} keys={:?} ms={:?} text_len={:?}",
            a.verb,
            a.x,
            a.y,
            a.x2,
            a.y2,
            a.keys,
            a.ms,
            a.text.as_ref().map(|t| t.len())
        ));
        Ok(())
    }
}

/// Wraps an actuator with Guardrails checks. `dispatch` blocks/confirms per policy;
/// `dispatch_confirmed` bypasses Confirm (after external confirmation) but never Block.
pub struct GuardedActuator<A: Actuator> {
    pub inner: A,
    pub guard: Arc<Guardrails>,
    pub ctx: Ctx,
}
impl<A: Actuator> GuardedActuator<A> {
    pub fn new(inner: A, guard: Arc<Guardrails>, ctx: Ctx) -> Self {
        Self { inner, guard, ctx }
    }
    pub fn dispatch_confirmed(&mut self, a: &Action) -> Result<(), String> {
        let v = self.verdict(a)?;
        match v.decision {
            Decision::Block => Err(refusal("blocked", &v)),
            Decision::Allow | Decision::Confirm => self.inner.dispatch(a),
        }
    }
    fn verdict(&self, a: &Action) -> Result<GuardVerdict, String> {
        a.validate().map_err(|e| format!("invalid-action:{e}"))?;
        let mut ctx = self.ctx.clone();
        self.inner
            .observe(a, &mut ctx)
            .map_err(|e| format!("blocked:no-target-info:{e}"))?;
        Ok(self.guard.check(a, &ctx))
    }
}
fn refusal(kind: &str, v: &GuardVerdict) -> String {
    format!(
        "{kind}:{}:{}",
        v.rule.as_deref().unwrap_or("?"),
        v.reason.as_deref().unwrap_or("")
    )
}
impl<A: Actuator> Actuator for GuardedActuator<A> {
    fn dispatch(&mut self, a: &Action) -> Result<(), String> {
        let v = self.verdict(a)?;
        match v.decision {
            Decision::Allow => self.inner.dispatch(a),
            Decision::Confirm => Err(refusal("confirm-required", &v)),
            Decision::Block => Err(refusal("blocked", &v)),
        }
    }
}

/// Map key name -> Win32 virtual-key code. Pure, platform-independent, testable everywhere.
pub fn vk_for(name: &str) -> Option<u16> {
    let lower = name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "enter" | "return" => return Some(0x0D),
        "esc" | "escape" => return Some(0x1B),
        "tab" => return Some(0x09),
        "space" => return Some(0x20),
        "backspace" => return Some(0x08),
        "delete" | "del" => return Some(0x2E),
        "insert" => return Some(0x2D),
        "home" => return Some(0x24),
        "end" => return Some(0x23),
        "pageup" => return Some(0x21),
        "pagedown" => return Some(0x22),
        "arrowup" | "up" => return Some(0x26),
        "arrowdown" | "down" => return Some(0x28),
        "arrowleft" | "left" => return Some(0x25),
        "arrowright" | "right" => return Some(0x27),
        "ctrl" | "control" => return Some(0x11),
        "alt" => return Some(0x12),
        "shift" => return Some(0x10),
        "win" | "meta" => return Some(0x5B),
        _ => {}
    }
    // F1..F12
    if let Some(rest) = lower.strip_prefix('f') {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(n) = rest.parse::<u16>() {
                if (1..=12).contains(&n) {
                    return Some(0x70 + n - 1);
                }
            }
            return None;
        }
    }
    // Single char
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return match c {
            'a'..='z' => Some(c.to_ascii_uppercase() as u16),
            '0'..='9' => Some(c as u16),
            ' ' => Some(0x20),
            '-' => Some(0xBD),
            '=' => Some(0xBB),
            '[' => Some(0xDB),
            ']' => Some(0xDD),
            ';' => Some(0xBA),
            '\'' => Some(0xDE),
            ',' => Some(0xBC),
            '.' => Some(0xBE),
            '/' => Some(0xBF),
            '\\' => Some(0xDC),
            '`' => Some(0xC0),
            _ => None,
        };
    }
    None
}

/// Always available; real backend is WinSendInput on Windows only.
pub struct UnsupportedActuator;
impl Actuator for UnsupportedActuator {
    fn dispatch(&mut self, _a: &Action) -> Result<(), String> {
        Err(
            "actuator unsupported on this platform (Windows SendInput backend only in this slice)"
                .into(),
        )
    }
}

#[cfg(windows)]
#[derive(Default)]
pub struct WinSendInput;

#[cfg(windows)]
impl WinSendInput {
    pub fn new() -> Self {
        Self
    }
}

/// Esc+Esc and physical-pointer hard stop, fed by low-level input hooks.
/// Injected (synthetic) events never count as the user.
#[cfg(any(windows, test))]
mod hard_stop {
    use super::Guardrails;
    use std::time::Instant;

    pub fn key(g: &Guardrails, vk: u32, down: bool, injected: bool) {
        if vk == 0x1B && down && !injected {
            g.on_escape(Instant::now());
        }
    }

    /// `anchor` is where synthetic input last left the pointer.
    pub fn mouse(g: &Guardrails, anchor: &mut Option<(i32, i32)>, at: (i32, i32), injected: bool) {
        if injected {
            *anchor = Some(at);
        } else if let Some((x, y)) = *anchor {
            g.on_physical_input(f64::from(at.0 - x), f64::from(at.1 - y));
        }
    }
}

#[cfg(windows)]
pub use win::arm_hard_stop;

#[cfg(windows)]
mod win {
    use super::*;
    use std::sync::{Mutex, OnceLock};
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
        SetWindowsHookExW, WindowFromPoint, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG,
        MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    static GUARD: OnceLock<Arc<Guardrails>> = OnceLock::new();
    static ANCHOR: Mutex<Option<(i32, i32)>> = Mutex::new(None);

    fn anchor() -> std::sync::MutexGuard<'static, Option<(i32, i32)>> {
        ANCHOR.lock().unwrap_or_else(|p| p.into_inner())
    }

    unsafe extern "system" fn key_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 {
            // SAFETY: for WH_KEYBOARD_LL, lparam points at a KBDLLHOOKSTRUCT.
            let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
            if let Some(g) = GUARD.get() {
                let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
                hard_stop::key(g, k.vkCode, down, k.flags.0 & LLKHF_INJECTED.0 != 0);
            }
        }
        CallNextHookEx(None, code, w, l)
    }

    unsafe extern "system" fn mouse_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 {
            // SAFETY: for WH_MOUSE_LL, lparam points at a MSLLHOOKSTRUCT.
            let m = &*(l.0 as *const MSLLHOOKSTRUCT);
            if let Some(g) = GUARD.get() {
                let injected = m.flags & LLMHF_INJECTED != 0;
                hard_stop::mouse(g, &mut anchor(), (m.pt.x, m.pt.y), injected);
            }
        }
        CallNextHookEx(None, code, w, l)
    }

    /// Call once before live dispatch. `Err` means there is no hard stop.
    pub fn arm_hard_stop(guard: Arc<Guardrails>) -> Result<(), String> {
        GUARD.set(guard).map_err(|_| "hard stop already armed")?;
        let (tx, rx) = std::sync::mpsc::channel();
        // LL hooks are delivered through the installing thread's message loop.
        std::thread::spawn(move || unsafe {
            let hooked = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), HINSTANCE::default(), 0)
                .and_then(|_| {
                    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), HINSTANCE::default(), 0)
                });
            let ok = hooked.is_ok();
            let _ = tx.send(hooked.map(|_| ()).map_err(|e| e.to_string()));
            let mut msg = MSG::default();
            while ok && GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {}
        });
        rx.recv().map_err(|e| e.to_string())?
    }

    fn cursor_pos() -> Result<(f64, f64), String> {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p) }.map_err(|e| format!("GetCursorPos failed: {e}"))?;
        Ok((f64::from(p.x), f64::from(p.y)))
    }

    /// Executable name without extension of the process owning `hwnd`.
    fn app_of(hwnd: HWND) -> Option<String> {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return None;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let named = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(process);
            named.ok()?;
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let stem = std::path::Path::new(&path).file_stem()?;
            Some(stem.to_string_lossy().into_owned())
        }
    }
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MOVE, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    fn screen_size() -> (i32, i32) {
        unsafe {
            (
                GetSystemMetrics(SM_CXSCREEN).max(1),
                GetSystemMetrics(SM_CYSCREEN).max(1),
            )
        }
    }
    fn norm(v: f64, max_px: i32) -> i32 {
        let denom = (max_px - 1).max(1) as f64;
        ((v * 65535.0 / denom) as i32).clamp(0, 65535)
    }
    fn mouse(
        dx: i32,
        dy: i32,
        flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
        data: u32,
    ) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
    fn key(
        vk: u16,
        scan: u16,
        flags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS,
    ) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
    fn send(inputs: &[INPUT]) -> Result<(), String> {
        if inputs.is_empty() {
            return Ok(());
        }
        // SAFETY: inputs fully constructed/validated by caller before this call.
        let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            let err = unsafe { GetLastError() };
            return Err(format!(
                "SendInput sent {}/{} (GetLastError={:?})",
                sent,
                inputs.len(),
                err
            ));
        }
        Ok(())
    }
    /// Button events ignore dx/dy without MOVE, so move to the start first.
    fn drag_inputs(from: (i32, i32), to: (i32, i32)) -> [INPUT; 4] {
        let go = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
        [
            mouse(from.0, from.1, go, 0),
            mouse(
                from.0,
                from.1,
                MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_ABSOLUTE,
                0,
            ),
            mouse(to.0, to.1, go, 0),
            mouse(to.0, to.1, MOUSEEVENTF_LEFTUP | MOUSEEVENTF_ABSOLUTE, 0),
        ]
    }
    /// The wheel acts at the cursor: move to the requested point first.
    fn scroll_inputs(at: Option<(i32, i32)>, delta: i32) -> Vec<INPUT> {
        let mut inputs = Vec::with_capacity(2);
        if let Some((x, y)) = at {
            inputs.push(mouse(x, y, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, 0));
        }
        inputs.push(mouse(0, 0, MOUSEEVENTF_WHEEL, delta as u32));
        inputs
    }
    fn need(v: Option<f64>, label: &str) -> Result<f64, String> {
        v.ok_or_else(|| format!("missing {label}"))
    }

    impl Actuator for WinSendInput {
        fn observe(&self, a: &Action, ctx: &mut Ctx) -> Result<(), String> {
            let uia = open_skydive_a11y::WinUiaProvider::new();
            // Where the input lands: screen points, or `None` for the focus.
            let targets = match a.verb {
                Verb::Click | Verb::Move | Verb::Scroll => {
                    vec![Some(a.x.zip(a.y).map_or_else(cursor_pos, Ok)?)]
                }
                Verb::Drag => vec![a.x.zip(a.y), a.x2.zip(a.y2)],
                Verb::Type | Verb::Press | Verb::Hotkey | Verb::Paste => vec![None],
                _ => return Ok(()),
            };
            let mut apps = Vec::new();
            for at in targets {
                let (node, urls) = uia.probe(at)?;
                absorb(ctx, &node);
                ctx.url = format!("{} {urls}", ctx.url).trim().to_string();
                let hwnd = match at {
                    Some((x, y)) => unsafe {
                        WindowFromPoint(POINT {
                            x: x as i32,
                            y: y as i32,
                        })
                    },
                    None => unsafe { GetForegroundWindow() },
                };
                apps.push(app_of(hwnd));
            }
            apps.dedup();
            // A drag across two apps has no single answer: treat as unknown.
            ctx.app = match apps.as_slice() {
                [Some(app)] => app.clone(),
                _ => UNKNOWN_APP.to_string(),
            };
            Ok(())
        }

        fn dispatch(&mut self, a: &Action) -> Result<(), String> {
            // Invariant: ALL validation happens before any SendInput call (except Type,
            // which pre-scans all chars before sending anything).
            if GUARD.get().is_some() {
                // The pointer hard stop measures from the first dispatch on.
                let at = cursor_pos()?;
                anchor().get_or_insert((at.0 as i32, at.1 as i32));
            }
            match a.verb {
                Verb::Wait => {
                    let ms = a.ms.unwrap_or(0).min(5000);
                    if ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                    }
                    Ok(())
                }
                Verb::Click => {
                    let x = need(a.x, "x for Click")?;
                    let y = need(a.y, "y for Click")?;
                    let (sw, sh) = screen_size();
                    let (nx, ny) = (norm(x, sw), norm(y, sh));
                    let inputs = vec![
                        mouse(nx, ny, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, 0),
                        mouse(nx, ny, MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_ABSOLUTE, 0),
                        mouse(nx, ny, MOUSEEVENTF_LEFTUP | MOUSEEVENTF_ABSOLUTE, 0),
                    ];
                    send(&inputs)
                }
                Verb::Move => {
                    let x = need(a.x, "x for Move")?;
                    let y = need(a.y, "y for Move")?;
                    let (sw, sh) = screen_size();
                    send(&[mouse(
                        norm(x, sw),
                        norm(y, sh),
                        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                        0,
                    )])
                }
                Verb::Drag => {
                    let x = need(a.x, "x for Drag")?;
                    let y = need(a.y, "y for Drag")?;
                    let x2 = need(a.x2, "x2 for Drag")?;
                    let y2 = need(a.y2, "y2 for Drag")?;
                    let (sw, sh) = screen_size();
                    let (nx, ny) = (norm(x, sw), norm(y, sh));
                    let (nx2, ny2) = (norm(x2, sw), norm(y2, sh));
                    send(&drag_inputs((nx, ny), (nx2, ny2)))
                }
                Verb::Scroll => {
                    let d = a.ms.unwrap_or(120).min(1200) as i32;
                    let delta = match (a.y, a.y2) {
                        (Some(y), Some(y2)) if y2 < y => -d,
                        _ => d,
                    };
                    let (sw, sh) = screen_size();
                    let at = a.x.zip(a.y).map(|(x, y)| (norm(x, sw), norm(y, sh)));
                    send(&scroll_inputs(at, delta))
                }
                Verb::Type => {
                    let text = a
                        .text
                        .as_deref()
                        .ok_or_else(|| "missing text for Type".to_string())?;
                    if text.chars().any(|c| c as u32 > 0xFFFF) {
                        return Err("type: astral-plane char unsupported".into());
                    }
                    for ch in text.chars() {
                        if GUARD.get().is_some_and(|g| g.is_aborted()) {
                            return Err("type: stopped by hard-stop".into());
                        }
                        let scan = ch as u16;
                        let inputs = vec![
                            key(0, scan, KEYEVENTF_UNICODE),
                            key(0, scan, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                        ];
                        send(&inputs)?;
                    }
                    Ok(())
                }
                Verb::Press => {
                    let k = a
                        .keys
                        .first()
                        .ok_or_else(|| "missing keys for Press".to_string())?;
                    let vk = vk_for(k).ok_or_else(|| format!("unknown key: {k}"))?;
                    send(&[key(vk, 0, Default::default()), key(vk, 0, KEYEVENTF_KEYUP)])
                }
                Verb::Hotkey => {
                    if a.keys.is_empty() {
                        return Err("missing keys for Hotkey".into());
                    }
                    let mut vks = Vec::with_capacity(a.keys.len());
                    for k in &a.keys {
                        vks.push(vk_for(k).ok_or_else(|| format!("unknown key: {k}"))?);
                    }
                    let mut inputs = Vec::with_capacity(vks.len() * 2);
                    for &vk in &vks {
                        inputs.push(key(vk, 0, Default::default()));
                    }
                    for &vk in vks.iter().rev() {
                        inputs.push(key(vk, 0, KEYEVENTF_KEYUP));
                    }
                    send(&inputs)
                }
                v => Err(format!("unsupported verb in actuator: {:?}", v)),
            }
        }
    }

    #[cfg(test)]
    mod input_tests {
        use super::*;
        #[test]
        fn drag_and_scroll_move_before_acting() {
            let flags = |i: &INPUT| unsafe { i.Anonymous.mi.dwFlags };
            let d = drag_inputs((1, 2), (3, 4));
            assert_eq!(flags(&d[0]), MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE);
            assert_eq!(flags(&d[1]), MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_ABSOLUTE);
            let s = scroll_inputs(Some((5, 6)), -120);
            assert_eq!(flags(&s[0]), MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE);
            assert_eq!(flags(&s[1]), MOUSEEVENTF_WHEEL);
            assert_eq!(scroll_inputs(None, 120).len(), 1);
        }
    }
}

#[cfg(test)]
mod t {
    use super::*;
    fn ctx(label: &str, secure: bool) -> Ctx {
        Ctx {
            app: "x".into(),
            url: "".into(),
            target_secure: secure,
            target_label: label.into(),
        }
    }
    #[test]
    fn dry_run_logs_without_text_content() {
        let mut d = DryRunActuator::default();
        let mut a = Action::new(Verb::Type);
        a.text = Some("super-secret-value".into());
        d.dispatch(&a).unwrap();
        assert_eq!(d.log.len(), 1);
        assert!(!d.log[0].contains("super-secret-value"));
        assert!(d.log[0].contains("text_len=Some(18)"));
        assert!(d.log[0].contains("Type"));
    }
    #[test]
    fn guarded_allow_block_confirm() {
        let guard = Arc::new(Guardrails::default());
        // allow passes
        let mut g = GuardedActuator::new(MockActuator::default(), guard.clone(), ctx("ok", false));
        g.dispatch(&Action::click(1.0, 2.0)).unwrap();
        assert_eq!(g.inner.log, vec![Verb::Click]);
        // secure -> blocked, inner not called
        let mut g2 = GuardedActuator::new(MockActuator::default(), guard.clone(), ctx("", true));
        let e = g2.dispatch(&Action::click(1.0, 2.0)).unwrap_err();
        assert!(e.starts_with("blocked:secure-field"), "{e}");
        assert!(g2.inner.log.is_empty());
        // pay -> confirm-required, inner NOT called
        let mut g3 = GuardedActuator::new(
            MockActuator::default(),
            guard.clone(),
            ctx("Pay Now checkout", false),
        );
        let e = g3.dispatch(&Action::click(1.0, 2.0)).unwrap_err();
        assert!(e.starts_with("confirm-required:pay"), "{e}");
        assert!(g3.inner.log.is_empty());
        // dispatch_confirmed on pay -> Ok + called
        g3.dispatch_confirmed(&Action::click(1.0, 2.0)).unwrap();
        assert_eq!(g3.inner.log, vec![Verb::Click]);
        // dispatch_confirmed on secure -> Err blocked
        let mut g4 = GuardedActuator::new(MockActuator::default(), guard, ctx("", true));
        let e = g4.dispatch_confirmed(&Action::click(1.0, 2.0)).unwrap_err();
        assert!(e.starts_with("blocked:secure-field"), "{e}");
        assert!(g4.inner.log.is_empty());
    }
    #[test]
    fn hard_stop_ignores_synthetic_input() {
        let g = Guardrails::default();
        let mut anchor = None;
        hard_stop::mouse(&g, &mut anchor, (900, 900), false); // nothing sent yet
        hard_stop::mouse(&g, &mut anchor, (10, 10), true);
        hard_stop::mouse(&g, &mut anchor, (14, 10), false);
        for _ in 0..2 {
            hard_stop::key(&g, 0x1B, true, true);
        }
        hard_stop::key(&g, 0x1B, true, false);
        hard_stop::key(&g, 0x1B, false, false);
        assert!(!g.is_aborted());
        hard_stop::key(&g, 0x1B, true, false);
        assert!(g.is_aborted());
        g.reset();
        hard_stop::mouse(&g, &mut anchor, (40, 10), false);
        assert!(g.is_aborted());
    }
    #[test]
    fn observed_target_reaches_the_guard() {
        struct Seeing(Result<bool, ()>);
        impl Actuator for Seeing {
            fn dispatch(&mut self, _a: &Action) -> Result<(), String> {
                panic!("must not dispatch");
            }
            fn observe(&self, _a: &Action, ctx: &mut Ctx) -> Result<(), String> {
                ctx.target_secure |= self.0.map_err(|()| "uia down")?;
                Ok(())
            }
        }
        for (seen, rule) in [(Ok(true), "secure-field"), (Err(()), "no-target-info")] {
            let mut g = GuardedActuator::new(Seeing(seen), Default::default(), ctx("ok", false));
            for r in [
                g.dispatch(&Action::click(1.0, 2.0)),
                g.dispatch_confirmed(&Action::click(1.0, 2.0)),
            ] {
                let e = r.unwrap_err();
                assert!(e.starts_with(&format!("blocked:{rule}")), "{e}");
            }
        }
    }
    #[test]
    fn guarded_rejects_invalid_actions() {
        let guard = Arc::new(Guardrails::default());
        // NaN coordinate: invalid before guardrails, inner never called (both paths)
        let mut g = GuardedActuator::new(MockActuator::default(), guard.clone(), ctx("ok", false));
        let e = g.dispatch(&Action::click(f64::NAN, 0.0)).unwrap_err();
        assert!(e.starts_with("invalid-action:"), "{e}");
        assert!(g.inner.log.is_empty());
        let e = g
            .dispatch_confirmed(&Action::click(f64::NAN, 0.0))
            .unwrap_err();
        assert!(e.starts_with("invalid-action:"), "{e}");
        assert!(g.inner.log.is_empty());
        // click missing y likewise
        let e = g.dispatch(&Action::new(Verb::Click)).unwrap_err();
        assert!(e.starts_with("invalid-action:"), "{e}");
    }
    #[test]
    fn vk_table() {
        assert_eq!(vk_for("a"), Some(0x41));
        assert_eq!(vk_for("A"), Some(0x41));
        assert_eq!(vk_for("z"), Some(0x5A));
        assert_eq!(vk_for("0"), Some(0x30));
        assert_eq!(vk_for("9"), Some(0x39));
        assert_eq!(vk_for("F5"), Some(0x74));
        assert_eq!(vk_for("f1"), Some(0x70));
        assert_eq!(vk_for("f12"), Some(0x7B));
        assert_eq!(vk_for("enter"), Some(0x0D));
        assert_eq!(vk_for("Return"), Some(0x0D));
        assert_eq!(vk_for("ArrowUp"), Some(0x26));
        assert_eq!(vk_for("arrowup"), Some(0x26));
        assert_eq!(vk_for("UP"), Some(0x26));
        assert_eq!(vk_for("esc"), Some(0x1B));
        assert_eq!(vk_for("Escape"), Some(0x1B));
        assert_eq!(vk_for("tab"), Some(0x09));
        assert_eq!(vk_for("space"), Some(0x20));
        assert_eq!(vk_for("backspace"), Some(0x08));
        assert_eq!(vk_for("delete"), Some(0x2E));
        assert_eq!(vk_for("Del"), Some(0x2E));
        assert_eq!(vk_for("ctrl"), Some(0x11));
        assert_eq!(vk_for("Control"), Some(0x11));
        assert_eq!(vk_for("alt"), Some(0x12));
        assert_eq!(vk_for("shift"), Some(0x10));
        assert_eq!(vk_for("win"), Some(0x5B));
        assert_eq!(vk_for("Meta"), Some(0x5B));
        assert_eq!(vk_for("bogus"), None);
        assert_eq!(vk_for(""), None);
        assert_eq!(vk_for("f13"), None);
    }
    #[cfg(windows)]
    #[test]
    fn win_send_input_safe_paths() {
        let mut w = WinSendInput::new();
        let mut wait = Action::new(Verb::Wait);
        wait.ms = Some(0);
        w.dispatch(&wait).unwrap();
        let mut press = Action::new(Verb::Press);
        press.keys = vec!["bogus-key-xyz".into()];
        assert!(w.dispatch(&press).is_err());
        let click = Action::new(Verb::Click); // missing coords
        let e = w.dispatch(&click).unwrap_err();
        assert!(e.contains("missing"), "{e}");
    }
}
