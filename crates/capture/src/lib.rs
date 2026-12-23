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
        // Row-slice compare first (memcmp-fast skip of clean rows); only
        // dirty rows scan per byte. Bounding-box result is unchanged.
        for (y, (prow, crow)) in prev.chunks(w).zip(cur.chunks(w)).enumerate() {
            if prow == crow {
                continue;
            }
            for (x, (a, b)) in prow.iter().zip(crow).enumerate() {
                if a != b {
                    any = true;
                    min.0 = min.0.min(x);
                    min.1 = min.1.min(y);
                    max.0 = max.0.max(x);
                    max.1 = max.1.max(y);
                }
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
        // Row-slice compare skips clean rows at memcmp speed; dirty rows
        // scan per pixel. Same single bounding rect as the naive scan.
        let row = w * 4;
        for y in 0..h {
            let s = y * row;
            let (prow, crow) = (&prev[s..s + row], &cur[s..s + row]);
            if prow == crow {
                continue;
            }
            for x in 0..w {
                let b = x * 4;
                if prow[b..b + 4] != crow[b..b + 4] {
                    any = true;
                    min.0 = min.0.min(x);
                    min.1 = min.1.min(y);
                    max.0 = max.0.max(x);
                    max.1 = max.1.max(y);
                }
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

/// Encode a frame as a 32bpp BMP (BITMAPFILEHEADER+BITMAPINFOHEADER,
/// bottom-up rows, BGRA bytes, alpha forced to 255 for viewer compat).
/// Pure; used by the CLI Screenshot action. BMP is uncompressed, so the
/// output size is exactly `54 + w*h*4`.
/// Fields of CapturedFrame are pub, so callers can bypass `new()`: this
/// re-validates dimensions/length and returns an empty Vec on any
/// mismatch or >4GiB overflow instead of panicking/truncating.
pub fn frame_to_bmp(frame: &CapturedFrame) -> Vec<u8> {
    let (w, h) = (frame.w, frame.h);
    let Some(pixel_bytes) = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return Vec::new();
    };
    if frame.rgba.len() != pixel_bytes || pixel_bytes > (u32::MAX as usize) - 54 {
        return Vec::new();
    }
    let file_size = 54u32 + pixel_bytes as u32;
    let mut out = Vec::with_capacity(file_size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    out.extend_from_slice(&54u32.to_le_bytes()); // bfOffBits
    out.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER size
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes()); // positive = bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bit count
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB, no compression
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes()); // ~72 DPI
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // colors used
    out.extend_from_slice(&0u32.to_le_bytes()); // important colors
    for row in (0..h as usize).rev() {
        let base = row * w as usize * 4;
        for px in frame.rgba[base..base + w as usize * 4].as_chunks::<4>().0 {
            out.push(px[2]); // B
            out.push(px[1]); // G
            out.push(px[0]); // R
            out.push(255); // A (forced; capture alpha unreliable)
        }
    }
    out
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
                // Guard dropped here on return paths below; BGRA -> RGBA swap
                // in place (no second full-frame allocation/copy).
                for i in (0..rgba_bgra.len()).step_by(4) {
                    rgba_bgra.swap(i, i + 2);
                }
                let rgba = rgba_bgra;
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
    fn dirty_rgba_bbox_across_rows_skips_clean() {
        let c = CpuDiff;
        // 4x4, changes at (3,0) and (1,3) -> bbox x=1,y=0,w=3,h=4
        let prev = vec![0u8; 4 * 4 * 4];
        let mut cur = prev.clone();
        cur[12] = 9; // pixel (3,0) byte 0: (0*4+3)*4
        cur[54] = 7; // pixel (1,3) byte 2: (3*4+1)*4+2
        let r = c.dirty_rects_rgba(&prev, &cur, 4, 4);
        assert_eq!(
            r,
            vec![Rect {
                x: 1.0,
                y: 0.0,
                w: 3.0,
                h: 4.0
            }]
        );
        // 1-byte diff path: same bbox logic over rows
        let p1 = vec![0u8; 16];
        let mut c1 = p1.clone();
        c1[3] = 1; // (3,0) at w=4
        c1[13] = 1; // (1,3)
        assert_eq!(
            c.dirty_rects(&p1, &c1, 4, 4),
            vec![Rect {
                x: 1.0,
                y: 0.0,
                w: 3.0,
                h: 4.0
            }]
        );
    }
    #[test]
    fn captured_frame_bad_len() {
        assert!(CapturedFrame::new(2, 2, vec![0u8; 3]).is_err());
        assert!(CapturedFrame::new(2, 2, vec![0u8; 16]).is_ok());
    }
    #[test]
    fn frame_to_bmp_layout() {
        // 2x2 RGBA pixels: row0: red, green; row1: blue, white
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // top row
            0, 0, 255, 255, 255, 255, 255, 255, // bottom row
        ];
        let f = CapturedFrame::new(2, 2, rgba).unwrap();
        let bmp = frame_to_bmp(&f);
        assert_eq!(bmp.len(), 54 + 16);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 70);
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().unwrap()), 32);
        // bottom-up: first stored pixel is bottom-left (blue) as BGRA+255
        assert_eq!(&bmp[54..58], &[255, 0, 0, 255]);
        // second stored is bottom-right (white)
        assert_eq!(&bmp[58..62], &[255, 255, 255, 255]);
        // then top-left (red) as BGRA
        assert_eq!(&bmp[62..66], &[0, 0, 255, 255]);
    }
    #[test]
    fn frame_to_bmp_rejects_invalid_frame() {
        // pub-field bypass of CapturedFrame::new with short buffer
        let bad = CapturedFrame {
            w: 2,
            h: 2,
            rgba: vec![0u8; 3],
        };
        assert!(frame_to_bmp(&bad).is_empty());
        let zero = CapturedFrame {
            w: 0,
            h: 0,
            rgba: vec![],
        };
        // 0x0 encodes a header-only BMP (54 bytes) — len consistent, no panic
        assert_eq!(frame_to_bmp(&zero).len(), 54);
    }
    #[test]
    fn grab_smoke_env_gated() {
        // Only run on Windows in a desktop session.
        #[cfg(windows)]
        if std::env::var_os("OPEN_SKYDRIVE_TEST_GRAB").is_some() {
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
