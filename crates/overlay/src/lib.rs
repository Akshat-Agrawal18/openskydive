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
    use std::sync::Mutex;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        GetLastError, BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    static EVENTS: Mutex<Vec<OverlayEvent>> = Mutex::new(Vec::new());
    const CLASS_NAME: &str = "OpenSkydiveOverlay";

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

    unsafe fn paint(hdc: HDC) {
        // SAFETY: hdc is a live paint DC; all GDI objects created here are deleted/restored.
        let snapshot: Vec<OverlayEvent> = EVENTS.lock().map(|v| v.clone()).unwrap_or_default();
        let hollow = GetStockObject(HOLLOW_BRUSH);
        for ev in &snapshot {
            match ev {
                OverlayEvent::Highlight { x, y, w, h, .. } => {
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
        o.push(OverlayEvent::Stop);
        assert_eq!(o.events.len(), 3);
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
            o.push(OverlayEvent::Stop);
            assert_eq!(o.events.len(), 3);
        }
        #[cfg(not(windows))]
        if std::env::var_os("OPEN_SKYDRIVE_TEST_OVERLAY").is_some() {
            assert!(WinOverlay::new().is_err());
        }
    }
}
