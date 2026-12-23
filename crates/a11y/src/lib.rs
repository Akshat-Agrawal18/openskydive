use open_skydive_ipc::A11yNode;
use std::collections::HashMap;

/// Normalized A11y extraction. Real backends: AXUIElement (macOS), UIA (Windows), AT-SPI2 (Linux).
/// Windows-first impl lands behind this trait; <5ms delta target verified in bench.
pub trait A11yProvider {
    fn snapshot(&self) -> Vec<A11yNode>;
    fn delta(&self, prev: &[A11yNode]) -> Vec<A11yNode>;
}
#[derive(Default)]
pub struct MockA11y {
    pub nodes: Vec<A11yNode>,
}
impl A11yProvider for MockA11y {
    fn snapshot(&self) -> Vec<A11yNode> {
        self.nodes.clone()
    }
    fn delta(&self, prev: &[A11yNode]) -> Vec<A11yNode> {
        delta_nodes(&self.nodes, prev)
    }
}
pub fn flatten<'a>(nodes: &'a [A11yNode], out: &mut Vec<&'a A11yNode>) {
    for n in nodes {
        out.push(n);
        flatten(&n.children, out);
    }
}

/// Nodes in `cur` (flattened) whose id is absent in `prev` (flattened) or whose
/// deep value differs from the prev node with same id. Removed nodes are simply absent.
pub fn delta_nodes(cur: &[A11yNode], prev: &[A11yNode]) -> Vec<A11yNode> {
    let mut prev_flat: Vec<&A11yNode> = Vec::new();
    flatten(prev, &mut prev_flat);
    let by_id: HashMap<&str, &A11yNode> = prev_flat.iter().map(|n| (n.id.as_str(), *n)).collect();
    let mut cur_flat: Vec<&A11yNode> = Vec::new();
    flatten(cur, &mut cur_flat);
    cur_flat
        .into_iter()
        .filter(|n| match by_id.get(n.id.as_str()) {
            None => true,
            Some(p) => *p != *n,
        })
        .cloned()
        .collect()
}

#[cfg(windows)]
#[derive(Default)]
pub struct WinUiaProvider;

#[cfg(windows)]
impl WinUiaProvider {
    pub fn new() -> Self {
        Self
    }

    /// Typed-error snapshot. Trait `snapshot()` swallows errors to empty tree.
    pub fn snapshot_result(&self) -> Result<Vec<A11yNode>, String> {
        win::snapshot_result()
    }
}

#[cfg(not(windows))]
#[derive(Default)]
pub struct WinUiaProvider;
#[cfg(not(windows))]
impl WinUiaProvider {
    pub fn new() -> Self {
        Self
    }
    pub fn snapshot_result(&self) -> Result<Vec<A11yNode>, String> {
        Err("UIA unsupported on this platform".into())
    }
}

impl A11yProvider for WinUiaProvider {
    fn snapshot(&self) -> Vec<A11yNode> {
        self.snapshot_result().unwrap_or_default()
    }
    fn delta(&self, prev: &[A11yNode]) -> Vec<A11yNode> {
        delta_nodes(&self.snapshot(), prev)
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use open_skydive_ipc::Rect;
    use std::cell::Cell;
    use windows::core::Interface;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
        IUIAutomationValuePattern, UIA_ExpandCollapsePatternId, UIA_InvokePatternId,
        UIA_SelectionItemPatternId, UIA_TogglePatternId, UIA_ValuePatternId, UIA_CONTROLTYPE_ID,
        UIA_PATTERN_ID,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};

    fn foreground_title() -> Option<String> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid() {
                return None;
            }
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf);
            if len <= 0 {
                return None;
            }
            let s = String::from_utf16_lossy(&buf[..len as usize])
                .trim()
                .to_string();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        }
    }

    fn role_for(ct: UIA_CONTROLTYPE_ID) -> String {
        // windows 0.58 has no CurrentControlTypeName(); map the control-type id
        // to the same "<Kind>ControlType" strings UIA would return.
        match ct.0 {
            50000 => "ButtonControlType",
            50001 => "CalendarControlType",
            50002 => "CheckBoxControlType",
            50003 => "ComboBoxControlType",
            50004 => "EditControlType",
            50005 => "HyperlinkControlType",
            50006 => "ImageControlType",
            50007 => "ListItemControlType",
            50008 => "ListControlType",
            50009 => "MenuControlType",
            50010 => "MenuBarControlType",
            50011 => "MenuItemControlType",
            50012 => "ProgressBarControlType",
            50013 => "RadioButtonControlType",
            50014 => "ScrollBarControlType",
            50015 => "SliderControlType",
            50016 => "SpinnerControlType",
            50017 => "StatusBarControlType",
            50018 => "TabControlType",
            50019 => "TabItemControlType",
            50020 => "TextControlType",
            50021 => "ToolBarControlType",
            50022 => "ToolTipControlType",
            50023 => "TreeControlType",
            50024 => "TreeItemControlType",
            50025 => "CustomControlType",
            50026 => "GroupControlType",
            50027 => "ThumbControlType",
            50028 => "DataGridControlType",
            50029 => "DataItemControlType",
            50030 => "DocumentControlType",
            50031 => "SplitButtonControlType",
            50032 => "WindowControlType",
            50033 => "PaneControlType",
            50034 => "HeaderControlType",
            50035 => "HeaderItemControlType",
            50036 => "TableControlType",
            50037 => "TitleBarControlType",
            50038 => "SeparatorControlType",
            n => return format!("ControlType({n})"),
        }
        .to_string()
    }

    const MAX_DEPTH: usize = 12;
    const MAX_NODES: usize = 2000;

    pub fn snapshot_result() -> Result<Vec<A11yNode>, String> {
        unsafe {
            // RPC_E_CHANGED_MODE = 0x80010106: another apartment mode already init'd; fine to proceed.
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_err() && hr.0 as u32 != 0x8001_0106 {
                // S_OK(0)/S_FALSE(1) are success; HRESULT success check via is_ok.
                // If Err and not changed-mode, surface it.
                if !hr.is_ok() && hr.0 as u32 != 0x8001_0106 {
                    return Err(format!("CoInitializeEx failed: {hr:?}"));
                }
            }
            let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("CoCreateInstance(CUIAutomation) failed: {e}"))?;
            let root = auto
                .GetRootElement()
                .map_err(|e| format!("GetRootElement failed: {e}"))?;
            let walker = auto
                .RawViewWalker()
                .map_err(|e| format!("RawViewWalker failed: {e}"))?;
            let counter = Cell::new(0usize);
            let mut node = walk(&root, &walker, "0".to_string(), 0, &counter)
                .map_err(|e| format!("UIA walk failed: {e}"))?;
            // Root name := foreground window title (app context for
            // guardrail deny/allow lists; the UIA root is usually unnamed).
            if let Some(title) = foreground_title() {
                node.name = Some(title);
            }
            Ok(vec![node])
        }
    }

    fn walk(
        el: &IUIAutomationElement,
        walker: &IUIAutomationTreeWalker,
        path: String,
        depth: usize,
        counter: &Cell<usize>,
    ) -> Result<A11yNode, String> {
        if counter.get() >= MAX_NODES {
            return Err("UIA node limit exceeded".into());
        }
        counter.set(counter.get() + 1);
        unsafe {
            let name_str = el.CurrentName().map(|v| v.to_string()).unwrap_or_default();
            let role = match el.CurrentControlType() {
                Ok(ct) => role_for(ct)
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect(),
                Err(_) => String::new(),
            };
            let auto_id = el
                .CurrentAutomationId()
                .map(|v| v.to_string())
                .unwrap_or_default();
            let id = if auto_id.is_empty() {
                format!("uia:{path}")
            } else {
                auto_id
            };
            let secure = el.CurrentIsPassword().unwrap_or_default().as_bool();
            let offscreen = el.CurrentIsOffscreen().unwrap_or_default().as_bool();
            let enabled_raw = el.CurrentIsEnabled().unwrap_or_default().as_bool();
            let enabled = enabled_raw && !offscreen;

            let (rect, _raw) = match el.CurrentBoundingRectangle() {
                Ok(r) => {
                    if r.left == i32::MIN
                        || r.top == i32::MIN
                        || r.right == i32::MAX
                        || r.bottom == i32::MAX
                    {
                        (
                            Rect {
                                x: 0.0,
                                y: 0.0,
                                w: 0.0,
                                h: 0.0,
                            },
                            r,
                        )
                    } else {
                        (
                            Rect {
                                x: r.left as f64,
                                y: r.top as f64,
                                w: ((r.right - r.left).max(0)) as f64,
                                h: ((r.bottom - r.top).max(0)) as f64,
                            },
                            r,
                        )
                    }
                }
                Err(_) => (
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                    },
                    windows::Win32::Foundation::RECT::default(),
                ),
            };

            // Pattern probes.
            let mut actions: Vec<String> = Vec::new();
            let mut value: Option<String> = None;
            let probes: Vec<(UIA_PATTERN_ID, &str)> = vec![
                (UIA_InvokePatternId, "Invoke"),
                (UIA_TogglePatternId, "Toggle"),
                (UIA_ExpandCollapsePatternId, "ExpandCollapse"),
                (UIA_SelectionItemPatternId, "Select"),
            ];
            for (pid, label) in &probes {
                if let Ok(obj) = el.GetCurrentPattern(*pid) {
                    if !obj.as_raw().is_null() {
                        actions.push((*label).to_string());
                    }
                }
            }
            if let Ok(obj) = el.GetCurrentPattern(UIA_ValuePatternId) {
                if !obj.as_raw().is_null() {
                    actions.push("Value".to_string());
                    if !secure {
                        if let Ok(vp) = obj.cast::<IUIAutomationValuePattern>() {
                            if let Ok(v) = vp.CurrentValue() {
                                value = Some(v.to_string());
                            }
                        }
                    }
                }
            }
            if secure {
                value = None;
            }

            let mut node = A11yNode {
                id,
                role,
                name: if name_str.is_empty() {
                    None
                } else {
                    Some(name_str)
                },
                value,
                rect,
                enabled,
                secure,
                actions,
                children: Vec::new(),
            };
            if depth < MAX_DEPTH {
                if let Ok(mut child) = walker.GetFirstChildElement(el) {
                    let mut idx = 0usize;
                    loop {
                        if counter.get() >= MAX_NODES {
                            break;
                        }
                        let child_path = format!("{path}/{idx}");
                        match walk(&child, walker, child_path, depth + 1, counter) {
                            Ok(cn) => node.children.push(cn),
                            Err(_) => break,
                        }
                        idx += 1;
                        match walker.GetNextSiblingElement(&child) {
                            Ok(next) => child = next,
                            Err(_) => break,
                        }
                    }
                }
            }
            Ok(node)
        }
    }
}

#[cfg(test)]
mod t {
    use super::*;
    use open_skydive_ipc::Rect;
    fn node(id: &str, value: Option<&str>) -> A11yNode {
        A11yNode {
            id: id.into(),
            role: "Button".into(),
            name: Some(id.into()),
            value: value.map(|v| v.into()),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            enabled: true,
            secure: false,
            actions: vec![],
            children: vec![],
        }
    }
    #[test]
    fn delta_cases() {
        let prev = vec![node("a", Some("1")), node("b", Some("2"))];
        // unchanged
        assert!(delta_nodes(&prev, &prev).is_empty());
        // new
        let mut cur = prev.clone();
        cur.push(node("c", None));
        let d = delta_nodes(&cur, &prev);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].id, "c");
        // changed value
        let mut cur = prev.clone();
        cur[0].value = Some("changed".into());
        let d = delta_nodes(&cur, &prev);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].id, "a");
        // changed rect
        let mut cur = prev.clone();
        cur[1].rect.x = 99.0;
        let d = delta_nodes(&cur, &prev);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].id, "b");
        // removed simply absent
        let cur = vec![prev[0].clone()];
        assert!(delta_nodes(&cur, &prev).is_empty());
    }
    #[test]
    fn mock_delta_uses_delta_nodes() {
        let prev = vec![node("a", Some("1"))];
        let mut m = MockA11y {
            nodes: vec![node("a", Some("2")), node("n", None)],
        };
        let d = m.delta(&prev);
        assert_eq!(d.len(), 2);
        m.nodes = prev.clone();
        assert!(m.delta(&prev).is_empty());
    }
    #[test]
    fn uia_smoke_env_gated() {
        #[cfg(windows)]
        if std::env::var_os("OPEN_SKYDRIVE_TEST_UIA").is_some() {
            let p = WinUiaProvider::new();
            let snap = p.snapshot_result().expect("UIA snapshot ok");
            assert!(!snap.is_empty());
        }
    }
}
