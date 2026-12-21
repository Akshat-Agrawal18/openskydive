/// Transparent click-through HUD (WS_EX_TRANSPARENT / ignoresMouseEvents / layer-shell),
/// excluded from capture. Tauri/native impl Phase 2b; slice = headless recorder.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayEvent {
    Highlight {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        label: String,
    },
    Caption(String),
    Canvas(Vec<(f64, f64)>),
    Stop,
}
pub trait Overlay {
    fn push(&mut self, e: OverlayEvent);
}
#[derive(Default)]
pub struct HeadlessOverlay {
    pub events: Vec<OverlayEvent>,
}
impl Overlay for HeadlessOverlay {
    fn push(&mut self, e: OverlayEvent) {
        self.events.push(e);
    }
}

/// Always available no-op overlay (non-Windows backing).
pub struct UnsupportedOverlay;
impl Overlay for UnsupportedOverlay {
    fn push(&mut self, _e: OverlayEvent) {}
}

#[cfg(windows)]
pub struct WinOverlay {
    pub hwnd: usize,
    pub events: Vec<OverlayEvent>,
}

#[cfg(not(windows))]
pub struct WinOverlay {
    _private: (),
}

impl WinOverlay {
    pub fn new() -> Result<Self, String> {
        #[cfg(windows)]
        {
            win::new()
        }
        #[cfg(not(windows))]
        {
            Err("overlay unsupported on this platform (Windows layered-window backend only in this slice)".into())
        }
    }

    /// Interactive confirm prompt. `Some(true)` = Y, `Some(false)` = N/Esc/closed,
    /// `None` = timed out or unavailable (fail-closed; non-Windows always `None`).
    pub fn confirm(&mut self, label: &str, timeout: std::time::Duration) -> Option<bool> {
        #[cfg(windows)]
        {
            win::confirm(label, timeout)
        }
        #[cfg(not(windows))]
        {
            let _ = (label, timeout);
            None
        }
    }
}

#[cfg(windows)]
impl Overlay for WinOverlay {
    fn push(&mut self, e: OverlayEvent) {
        win::push(self, e)
    }
}
#[cfg(not(windows))]
impl Overlay for WinOverlay {
    fn push(&mut self, _e: OverlayEvent) {}
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::Mutex;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        GetLastError, BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::*;

    static EVENTS: Mutex<Vec<OverlayEvent>> = Mutex::new(Vec::new());
    const CLASS_NAME: &str = "OpenSkydiveOverlay";
    const CONFIRM_CLASS_NAME: &str = "OpenSkydiveConfirm";
    // Confirm prompt state: -1 pending, 0 no, 1 yes. Only touched via this atomic
    // (and CONFIRM_LABEL below, set before window creation) to keep the wndproc safe.
    static CONFIRM_STATE: AtomicI32 = AtomicI32::new(-1);
    static CONFIRM_LABEL: Mutex<String> = Mutex::new(String::new());

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() {
                    paint(hdc);
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn confirm_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY invariants: CONFIRM_STATE only via atomics; CONFIRM_LABEL set before
        // CreateWindowExW and only read (cloned) here; hwnd/msg are OS-provided.
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() {
                    // SAFETY: hdc is live paint DC from BeginPaint.
                    let label: String = CONFIRM_LABEL.lock().map(|v| v.clone()).unwrap_or_default();
                    let label_wide: Vec<u16> = label.encode_utf16().collect();
                    let _ = TextOutW(hdc, 16, 16, &label_wide);
                    let hint_wide: Vec<u16> = "Press Y to allow, N or Esc to cancel"
                        .encode_utf16()
                        .collect();
                    let _ = TextOutW(hdc, 16, 48, &hint_wide);
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                // 0x59='Y', 0x79='y', 0x4E='N', 0x6E='n', 0x1B=VK_ESCAPE
                let decision = match wparam.0 as u32 {
                    0x59 | 0x79 => Some(1),
                    0x4E | 0x6E | 0x1B => Some(0),
                    _ => None,
                };
                if let Some(v) = decision {
                    CONFIRM_STATE.store(v, Ordering::SeqCst);
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if CONFIRM_STATE.load(Ordering::SeqCst) == -1 {
                    CONFIRM_STATE.store(0, Ordering::SeqCst);
                }
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn confirm(label: &str, timeout: std::time::Duration) -> Option<bool> {
        unsafe {
            // SAFETY: statics set before any window exists; wndproc only reads them.
            CONFIRM_STATE.store(-1, Ordering::SeqCst);
            if let Ok(mut l) = CONFIRM_LABEL.lock() {
                *l = label.to_owned();
            }
            let class_wide: Vec<u16> = CONFIRM_CLASS_NAME
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(confirm_wnd_proc),
                hInstance: HINSTANCE::default(),
                lpszClassName: PCWSTR(class_wide.as_ptr()),
                ..std::mem::zeroed()
            };
            let atom = RegisterClassW(&wc);
            if atom == 0 {
                let err = GetLastError();
                // ERROR_CLASS_ALREADY_EXISTS = 1410
                if err.0 != 1410 {
                    return None;
                }
            }
            let sw = GetSystemMetrics(SM_CXSCREEN).max(1);
            let sh = GetSystemMetrics(SM_CYSCREEN).max(1);
            let width: i32 = 520;
            let height: i32 = 190;
            let x = ((sw - width) / 2).max(0);
            let y = ((sh - height) / 2).max(0);
            let title_wide: Vec<u16> = "open-skydive confirm"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                x,
                y,
                width,
                height,
                HWND::default(),
                HMENU::default(),
                HINSTANCE::default(),
                None,
            ) {
                Ok(h) if !h.is_invalid() => h,
                _ => return None,
            };
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
            let deadline = std::time::Instant::now() + timeout;
            while CONFIRM_STATE.load(Ordering::SeqCst) == -1 && std::time::Instant::now() < deadline
            {
                let mut got = false;
                for _ in 0..64 {
                    let mut msg: MSG = std::mem::zeroed();
                    if !PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                        break;
                    }
                    got = true;
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    if CONFIRM_STATE.load(Ordering::SeqCst) != -1 {
                        break;
                    }
                }
                if !got && CONFIRM_STATE.load(Ordering::SeqCst) == -1 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            // Destroy if still present (timeout path), then briefly drain messages.
            let still_exists = IsWindow(hwnd).as_bool();
            if still_exists {
                let _ = DestroyWindow(hwnd);
                for _ in 0..20 {
                    pump();
                    if !IsWindow(hwnd).as_bool() {
                        break;
                    }
                }
            }
            match CONFIRM_STATE.load(Ordering::SeqCst) {
                1 => Some(true),
                0 => Some(false),
                _ => None,
            }
        }
    }

    unsafe fn paint(hdc: HDC) {
        // SAFETY: hdc is a live paint DC; all GDI objects created here are deleted/restored.
        let snapshot: Vec<OverlayEvent> = EVENTS.lock().map(|v| v.clone()).unwrap_or_default();
        let hollow = GetStockObject(HOLLOW_BRUSH);
        for ev in &snapshot {
            match ev {
                OverlayEvent::Highlight { x, y, w, h, label } => {
                    let pen = CreatePen(PS_SOLID, 2, COLORREF(0x0000FF));
                    if pen.is_invalid() {
                        continue;
                    }
                    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
                    let old_brush = if hollow.is_invalid() {
                        HGDIOBJ::default()
                    } else {
                        SelectObject(hdc, hollow)
                    };
                    let _ = Rectangle(
                        hdc,
                        *x as i32,
                        *y as i32,
                        (*x + *w) as i32,
                        (*y + *h) as i32,
                    );
                    if !old_brush.is_invalid() {
                        let _ = SelectObject(hdc, old_brush);
                    }
                    if !old_pen.is_invalid() {
                        let _ = SelectObject(hdc, old_pen);
                    }
                    let _ = DeleteObject(HGDIOBJ(pen.0));
                    // Label above the rect when there is room, else below it.
                    if !label.is_empty() {
                        let wide: Vec<u16> = label.encode_utf16().collect();
                        let ty = if *y >= 18.0 {
                            (*y - 18.0) as i32
                        } else {
                            (*y + *h + 2.0) as i32
                        };
                        let _ = TextOutW(hdc, *x as i32, ty, &wide);
                    }
                }
                OverlayEvent::Canvas(points) => {
                    // Polyline through the points (needs >= 2); single/no
                    // points draw nothing.
                    if points.len() >= 2 {
                        let pen = CreatePen(PS_SOLID, 2, COLORREF(0x0000FF00));
                        if !pen.is_invalid() {
                            let pts: Vec<POINT> = points
                                .iter()
                                .map(|(px, py)| POINT {
                                    x: *px as i32,
                                    y: *py as i32,
                                })
                                .collect();
                            let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
                            let _ = Polyline(hdc, &pts);
                            if !old_pen.is_invalid() {
                                let _ = SelectObject(hdc, old_pen);
                            }
                            let _ = DeleteObject(HGDIOBJ(pen.0));
                        }
                    }
                }
                OverlayEvent::Caption(s) => {
                    let wide: Vec<u16> = s.encode_utf16().collect();
                    let _ = TextOutW(hdc, 10, 10, &wide);
                }
                _ => {}
            }
        }
    }

    fn pump() {
        unsafe {
            for _ in 0..64 {
                let mut msg: MSG = std::mem::zeroed();
                if !PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn new() -> Result<WinOverlay, String> {
        unsafe {
            // Start with a clean shared event list for this window.
            if let Ok(mut v) = EVENTS.lock() {
                v.clear();
            }
            let class_wide: Vec<u16> = CLASS_NAME
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: HINSTANCE::default(),
                lpszClassName: PCWSTR(class_wide.as_ptr()),
                ..std::mem::zeroed()
            };
            let atom = RegisterClassW(&wc);
            if atom == 0 {
                let err = GetLastError();
                // ERROR_CLASS_ALREADY_EXISTS = 1410
                if err.0 != 1410 {
                    return Err(format!("RegisterClassW failed (GetLastError={:?})", err));
                }
            }
            let sw = GetSystemMetrics(SM_CXSCREEN).max(1);
            let sh = GetSystemMetrics(SM_CYSCREEN).max(1);
            let title_wide: Vec<u16> = "OpenSkydiveOverlay"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW,
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WS_POPUP,
                0,
                0,
                sw,
                sh,
                HWND::default(),
                HMENU::default(),
                HINSTANCE::default(),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;
            if hwnd.is_invalid() {
                return Err("CreateWindowExW returned invalid hwnd".into());
            }
            // Exclude from capture (Win10 2004+); ignore failure on older builds.
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            pump();
            Ok(WinOverlay {
                hwnd: hwnd.0 as usize,
                events: Vec::new(),
            })
        }
    }

    pub fn push(ov: &mut WinOverlay, e: OverlayEvent) {
        let is_stop = matches!(e, OverlayEvent::Stop);
        if let Ok(mut v) = EVENTS.lock() {
            v.push(e.clone());
        }
        ov.events.push(e);
        unsafe {
            let hwnd = HWND(ov.hwnd as *mut _);
            if !hwnd.is_invalid() {
                if is_stop {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    let _ = InvalidateRect(hwnd, None, BOOL(1));
                }
            }
        }
        pump();
    }

    impl Drop for WinOverlay {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                unsafe {
                    let hwnd = HWND(self.hwnd as *mut _);
                    if !hwnd.is_invalid() {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                self.hwnd = 0;
            }
        }
    }
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn headless_records() {
        let mut o = HeadlessOverlay::default();
        o.push(OverlayEvent::Caption("hi".into()));
        o.push(OverlayEvent::Highlight {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
            label: "l".into(),
        });
        o.push(OverlayEvent::Canvas(vec![
            (1.0, 1.0),
            (5.0, 5.0),
            (9.0, 1.0),
        ]));
        o.push(OverlayEvent::Stop);
        assert_eq!(o.events.len(), 4);
        assert!(matches!(o.events[2], OverlayEvent::Canvas(ref p) if p.len() == 3));
    }
    #[test]
    fn win_overlay_env_gated() {
        #[cfg(windows)]
        if std::env::var_os("OPEN_SKYDRIVE_TEST_OVERLAY").is_some() {
            let mut o = WinOverlay::new().expect("overlay new ok");
            o.push(OverlayEvent::Caption("hi".into()));
            o.push(OverlayEvent::Highlight {
                x: 10.0,
                y: 10.0,
                w: 50.0,
                h: 20.0,
                label: "l".into(),
            });
            o.push(OverlayEvent::Canvas(vec![(10.0, 40.0), (60.0, 40.0)]));
            o.push(OverlayEvent::Stop);
            assert_eq!(o.events.len(), 4);
        }
        #[cfg(not(windows))]
        if std::env::var_os("OPEN_SKYDRIVE_TEST_OVERLAY").is_some() {
            assert!(WinOverlay::new().is_err());
        }
    }
    #[test]
    fn confirm_times_out_none() {
        #[cfg(windows)]
        if std::env::var_os("OPEN_SKYDRIVE_TEST_OVERLAY").is_some() {
            let mut o = WinOverlay::new().expect("overlay new ok");
            assert_eq!(
                o.confirm("test?", std::time::Duration::from_millis(50)),
                None
            );
        }
    }
}
