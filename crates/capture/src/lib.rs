use open_skydive_ipc::Rect;

/// Backends: ScreenCaptureKit (macOS), WGC+DXGI (Windows), PipeWire/XShm (Linux). Exclude overlay window.
pub trait CaptureSource {
    /// `prev`/`cur` are 1-byte-per-pixel rows (length `w*h` for CPU diff slice use).
    fn dirty_rects(&self, prev: &[u8], cur: &[u8], w: usize, h: usize) -> Vec<Rect>;
}
#[derive(Default)]
pub struct CpuDiff;
impl CaptureSource for CpuDiff {
    fn dirty_rects(&self, prev: &[u8], cur: &[u8], w: usize, _h: usize) -> Vec<Rect> {
        if prev.len() != cur.len() || w == 0 {
            return vec![];
        }
        let mut min = (usize::MAX, usize::MAX);
        let mut max = (0usize, 0usize);
        let mut any = false;
        for (i, (a, b)) in prev.iter().zip(cur).enumerate() {
            if a != b {
                any = true;
                let (x, y) = (i % w, i / w);
                min.0 = min.0.min(x);
                min.1 = min.1.min(y);
                max.0 = max.0.max(x);
                max.1 = max.1.max(y);
            }
        }
        if any {
            vec![Rect {
                x: min.0 as f64,
                y: min.1 as f64,
                w: (max.0 - min.0 + 1) as f64,
                h: (max.1 - min.1 + 1) as f64,
            }]
        } else {
            vec![]
        }
    }
}

impl CpuDiff {
    /// Pixel-accurate diff over RGBA (4 bytes/px, length `w*h*4`).
    /// Returns single bounding Rect, or empty if identical / length mismatch.
    pub fn dirty_rects_rgba(&self, prev: &[u8], cur: &[u8], w: usize, h: usize) -> Vec<Rect> {
        if prev.len() != cur.len() || w == 0 || h == 0 {
            return vec![];
        }
        let Some(expected) = w.checked_mul(h).and_then(|n| n.checked_mul(4)) else {
            return vec![];
        };
        if prev.len() != expected {
            return vec![];
        }
        let mut min = (usize::MAX, usize::MAX);
        let mut max = (0usize, 0usize);
        let mut any = false;
        for px in 0..(w * h) {
            let base = px * 4;
            if prev[base..base + 4] != cur[base..base + 4] {
                any = true;
                let (x, y) = (px % w, px / w);
                min.0 = min.0.min(x);
                min.1 = min.1.min(y);
                max.0 = max.0.max(x);
                max.1 = max.1.max(y);
            }
        }
        if any {
            vec![Rect {
                x: min.0 as f64,
                y: min.1 as f64,
                w: (max.0 - min.0 + 1) as f64,
                h: (max.1 - min.1 + 1) as f64,
            }]
        } else {
            vec![]
        }
    }
}

/// Top-down RGBA frame, `rgba.len() == w*h*4`.
#[derive(Debug, Clone, PartialEq)]
pub struct CapturedFrame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}
impl CapturedFrame {
    pub fn new(w: u32, h: u32, rgba: Vec<u8>) -> Result<Self, String> {
        let expected = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| format!("CapturedFrame: dimensions overflow: {w}x{h}"))?;
        if rgba.len() != expected {
            return Err(format!(
                "CapturedFrame: rgba len {} != w*h*4 {} ({w}x{h})",
                rgba.len(),
                expected
            ));
        }
        Ok(Self { w, h, rgba })
    }
}

pub trait ScreenCapture {
    fn grab(&self) -> Result<CapturedFrame, String>;
}

/// Always available; on non-Windows it is the backend.
pub struct UnsupportedCapture;
impl ScreenCapture for UnsupportedCapture {
    fn grab(&self) -> Result<CapturedFrame, String> {
        Err(
            "screen capture unsupported on this platform (Windows GDI backend only in this slice)"
                .into(),
        )
    }
}

#[cfg(windows)]
pub struct WinGdiCapture;

#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    // RAII: restores selected object and deletes all GDI handles on drop (all paths).
    struct DcGuard {
        screen_dc: HDC,
        mem_dc: HDC,
        hbm: HBITMAP,
        prev: HGDIOBJ,
    }
    impl Drop for DcGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.mem_dc.is_invalid() && !self.prev.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.prev);
                }
                if !self.hbm.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(self.hbm.0));
                }
                if !self.screen_dc.is_invalid() {
                    let _ = ReleaseDC(HWND::default(), self.screen_dc);
                }
                if !self.mem_dc.is_invalid() {
                    let _ = DeleteDC(self.mem_dc);
                }
            }
        }
    }

    impl ScreenCapture for WinGdiCapture {
        fn grab(&self) -> Result<CapturedFrame, String> {
            unsafe {
                let screen_w = GetSystemMetrics(SM_CXSCREEN);
                let screen_h = GetSystemMetrics(SM_CYSCREEN);
                if screen_w <= 0 || screen_h <= 0 {
                    return Err(format!("GetSystemMetrics failed: {screen_w}x{screen_h}"));
                }
                let screen_dc = GetDC(HWND::default());
                if screen_dc.is_invalid() {
                    return Err("GetDC(NULL) returned invalid handle".into());
                }
                // Placeholder handles; guard cleans up whatever becomes valid.
                let mut guard = DcGuard {
                    screen_dc,
                    mem_dc: HDC::default(),
                    hbm: HBITMAP::default(),
                    prev: HGDIOBJ::default(),
                };
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_invalid() {
                    return Err("CreateCompatibleDC failed".into());
                }
                guard.mem_dc = mem_dc;

                let hbm = CreateCompatibleBitmap(screen_dc, screen_w, screen_h);
                if hbm.is_invalid() {
                    return Err("CreateCompatibleBitmap failed".into());
                }
                guard.hbm = hbm;

                let prev = SelectObject(mem_dc, HGDIOBJ(hbm.0));
                if prev.is_invalid() {
                    return Err("SelectObject(bitmap) failed".into());
                }
                guard.prev = prev;

                BitBlt(
                    mem_dc,
                    0,
                    0,
                    screen_w,
                    screen_h,
                    screen_dc,
                    0,
                    0,
                    SRCCOPY | CAPTUREBLT,
                )
                .map_err(|e| format!("BitBlt(SRCCOPY|CAPTUREBLT) failed: {e}"))?;

                let mut bmi: BITMAPINFO = std::mem::zeroed();
                bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = screen_w;
                bmi.bmiHeader.biHeight = -screen_h; // top-down
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB.0;

                let w = screen_w as usize;
                let h = screen_h as usize;
                let mut rgba_bgra = vec![0u8; w * h * 4];
                let lines = GetDIBits(
                    mem_dc,
                    hbm,
                    0,
                    screen_h as u32,
                    Some(rgba_bgra.as_mut_ptr() as *mut _),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if lines == 0 {
                    return Err("GetDIBits failed (0 lines)".into());
                }
                // Guard dropped here on return paths below; BGRA -> RGBA swap.
                let mut rgba = vec![0u8; rgba_bgra.len()];
                for i in (0..rgba_bgra.len()).step_by(4) {
                    rgba[i] = rgba_bgra[i + 2];
                    rgba[i + 1] = rgba_bgra[i + 1];
                    rgba[i + 2] = rgba_bgra[i];
                    rgba[i + 3] = rgba_bgra[i + 3];
                }
                CapturedFrame::new(screen_w as u32, screen_h as u32, rgba)
            }
        }
    }
}

/// Platform backend: WinGDI on Windows, unsupported elsewhere.
pub fn platform_capture() -> Box<dyn ScreenCapture> {
    #[cfg(windows)]
    {
        Box::new(WinGdiCapture)
    }
    #[cfg(not(windows))]
    {
        Box::new(UnsupportedCapture)
    }
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn diff() {
        let c = CpuDiff;
        assert_eq!(c.dirty_rects(&[0, 0, 0, 0], &[0, 0, 9, 0], 2, 2).len(), 1);
        assert!(c.dirty_rects(&[1], &[1], 1, 1).is_empty());
    }
    #[test]
    fn dirty_rgba_identical_and_one_pixel() {
        let c = CpuDiff;
        let prev = vec![0u8; 3 * 2 * 4];
        let cur = prev.clone();
        assert!(c.dirty_rects_rgba(&prev, &cur, 3, 2).is_empty());
        let mut cur2 = prev.clone();
        // pixel (2,1): byte offset (1*3+2)*4 = 20
        cur2[20] = 255;
        let r = c.dirty_rects_rgba(&prev, &cur2, 3, 2);
        assert_eq!(r.len(), 1);
        assert_eq!(
            r[0],
            Rect {
                x: 2.0,
                y: 1.0,
                w: 1.0,
                h: 1.0
            }
        );
        // length mismatch
        assert!(c.dirty_rects_rgba(&prev, &[0u8; 4], 3, 2).is_empty());
    }
    #[test]
    fn captured_frame_bad_len() {
        assert!(CapturedFrame::new(2, 2, vec![0u8; 3]).is_err());
        assert!(CapturedFrame::new(2, 2, vec![0u8; 16]).is_ok());
    }
    #[test]
    fn grab_smoke_env_gated() {
        if std::env::var_os("OPEN_SKYDRIVE_TEST_GRAB").is_none() {
            return;
        }
        // Only run on Windows in a desktop session.
        #[cfg(windows)]
        {
            let cap = WinGdiCapture;
            let frame = cap.grab().expect("grab ok");
            assert!(frame.w > 0 && frame.h > 0);
            assert_eq!(
                frame.rgba.len(),
                (frame.w as usize) * (frame.h as usize) * 4
            );
            let boxed = platform_capture();
            assert!(boxed.grab().is_ok());
        }
        #[cfg(not(windows))]
        {
            assert!(platform_capture().grab().is_err());
        }
    }
}
