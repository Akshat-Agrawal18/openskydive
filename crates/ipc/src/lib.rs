use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verb {
    Click,
    Drag,
    Move,
    Scroll,
    Type,
    Press,
    Hotkey,
    Paste,
    Wait,
    Screenshot,
    Launch,
    Spotlight,
    SpaceLeft,
    SpaceRight,
    Canvas,
    Confirm,
    Hangup,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub verb: Verb,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub x2: Option<f64>,
    #[serde(default)]
    pub y2: Option<f64>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub ms: Option<u64>,
    #[serde(default)]
    pub target_id: Option<String>,
}
impl Action {
    pub fn new(verb: Verb) -> Self {
        Self {
            verb,
            x: None,
            y: None,
            x2: None,
            y2: None,
            text: None,
            keys: vec![],
            ms: None,
            target_id: None,
        }
    }
    pub fn click(x: f64, y: f64) -> Self {
        let mut a = Self::new(Verb::Click);
        a.x = Some(x);
        a.y = Some(y);
        a
    }

    pub fn validate(&self) -> Result<(), String> {
        // Bounds first: untrusted wire/provider input must not smuggle
        // unbounded text, key lists, or absurd coordinates.
        if let Some(t) = &self.text {
            if t.chars().count() > 10_000 {
                return Err("text exceeds 10000 characters".to_string());
            }
        }
        if self.keys.len() > 8 {
            return Err(format!("keys exceeds 8 entries (got {})", self.keys.len()));
        }
        if self
            .keys
            .iter()
            .any(|k| k.is_empty() || k.chars().count() > 32)
        {
            return Err("keys entries must be 1..32 chars".to_string());
        }
        if let Some(id) = &self.target_id {
            if id.chars().count() > 128 {
                return Err("target_id exceeds 128 characters".to_string());
            }
        }
        for (name, v) in [
            ("x", self.x),
            ("y", self.y),
            ("x2", self.x2),
            ("y2", self.y2),
        ] {
            if let Some(v) = v {
                if !v.is_finite() {
                    return Err(format!("{name} must be finite (got {v})"));
                }
                if v.abs() > 32_768.0 {
                    return Err(format!("{name} out of sane range (got {v})"));
                }
            }
        }
        if let Some(ms) = self.ms {
            if ms > 60_000 {
                return Err(format!("ms must be <= 60000 (got {ms})"));
            }
        }
        match self.verb {
            Verb::Click => {
                if self.x.is_none() {
                    return Err("click: missing x coordinate".to_string());
                }
                if self.y.is_none() {
                    return Err("click: missing y coordinate".to_string());
                }
            }
            Verb::Drag => {
                if self.x.is_none() {
                    return Err("drag: missing x coordinate".to_string());
                }
                if self.y.is_none() {
                    return Err("drag: missing y coordinate".to_string());
                }
                if self.x2.is_none() {
                    return Err("drag: missing x2 coordinate".to_string());
                }
                if self.y2.is_none() {
                    return Err("drag: missing y2 coordinate".to_string());
                }
            }
            Verb::Type => {
                if self.text.as_deref().is_none_or(|t| t.is_empty()) {
                    return Err("type: text is required and must be non-empty".to_string());
                }
            }
            Verb::Paste => {
                if self.text.as_deref().is_none_or(|t| t.is_empty()) {
                    return Err("paste: text is required and must be non-empty".to_string());
                }
            }
            Verb::Hotkey => {
                if self.keys.is_empty() {
                    return Err("hotkey: keys must be non-empty".to_string());
                }
            }
            Verb::Press if self.keys.is_empty() => {
                return Err("press: keys must be non-empty".to_string());
            }
            Verb::Move => {
                if self.x.is_none() || self.y.is_none() {
                    return Err("move: missing x/y coordinate".to_string());
                }
            }
            Verb::Scroll => {
                if self.x.is_none() || self.y.is_none() {
                    return Err("scroll: missing x/y coordinate".to_string());
                }
            }
            Verb::Launch if self.text.as_deref().is_none_or(|t| t.is_empty()) => {
                return Err("launch: text (target) is required".to_string());
            }
            _ => {}
        }
        Ok(())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("Action serialization must not fail")
    }

    pub fn from_json(s: &str) -> Result<Self, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    pub fn area(&self) -> f64 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        let x2 = (self.x + self.w.max(0.0)).max(o.x + o.w.max(0.0));
        let y2 = (self.y + self.h.max(0.0)).max(o.y + o.h.max(0.0));
        Rect {
            x,
            y,
            w: x2 - x,
            h: y2 - y,
        }
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        if self.w < 0.0 || self.h < 0.0 || o.w < 0.0 || o.h < 0.0 {
            return false;
        }
        self.x <= o.x + o.w
            && o.x <= self.x + self.w
            && self.y <= o.y + o.h
            && o.y <= self.y + self.h
    }

    pub fn contains_point(&self, x: f64, y: f64) -> bool {
        if self.w < 0.0 || self.h < 0.0 {
            return false;
        }
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct A11yNode {
    pub id: String,
    pub role: String,
    pub name: Option<String>,
    pub value: Option<String>,
    pub rect: Rect,
    pub enabled: bool,
    pub secure: bool,
    pub actions: Vec<String>,
    pub children: Vec<A11yNode>,
}
impl A11yNode {
    /// Iterative search with a depth cap: trees come from untrusted apps,
    /// a pathological nest must not overflow the stack.
    pub fn find_by_id(&self, id: &str) -> Option<&A11yNode> {
        const MAX_DEPTH: usize = 64;
        let mut stack: Vec<(&A11yNode, usize)> = vec![(self, 0)];
        while let Some((node, depth)) = stack.pop() {
            if node.id == id {
                return Some(node);
            }
            if depth < MAX_DEPTH {
                for c in node.children.iter().rev() {
                    stack.push((c, depth + 1));
                }
            }
        }
        None
    }

    pub fn subtree_has_secure(&self) -> bool {
        const MAX_DEPTH: usize = 64;
        let mut stack: Vec<(&A11yNode, usize)> = vec![(self, 0)];
        while let Some((node, depth)) = stack.pop() {
            if node.secure {
                return true;
            }
            if depth < MAX_DEPTH {
                for c in node.children.iter().rev() {
                    stack.push((c, depth + 1));
                }
            }
        }
        false
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameMeta {
    pub seq: u64,
    pub ts_us: u64,
    pub dirty: Vec<Rect>,
    pub keyframe: bool,
    pub a11y_delta: Vec<A11yNode>,
}
impl FrameMeta {
    pub const KEYFRAME_DIRTY_FRACTION: f64 = 0.35;

    pub fn needs_keyframe(&self, frame_w: f64, frame_h: f64) -> bool {
        if self.keyframe {
            return true;
        }
        let frame_area = frame_w * frame_h;
        if frame_area <= 0.0 {
            return false;
        }
        let dirty_area: f64 = self.dirty.iter().map(Rect::area).sum();
        dirty_area >= Self::KEYFRAME_DIRTY_FRACTION * frame_area
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Block,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuardVerdict {
    pub decision: Decision,
    pub reason: Option<String>,
    pub rule: Option<String>,
}
impl GuardVerdict {
    pub fn allow() -> Self {
        Self {
            decision: Decision::Allow,
            reason: None,
            rule: None,
        }
    }
    pub fn block(rule: &str, reason: &str) -> Self {
        Self {
            decision: Decision::Block,
            reason: Some(reason.into()),
            rule: Some(rule.into()),
        }
    }
    pub fn confirm(rule: &str, reason: &str) -> Self {
        Self {
            decision: Decision::Confirm,
            reason: Some(reason.into()),
            rule: Some(rule.into()),
        }
    }
}

/// Client -> serve loop request: one Action per line (NDJSON).
/// Bare Action JSON is also accepted by the server (envelope confirmed=false).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionEnvelope {
    pub action: Action,
    #[serde(default)]
    pub confirmed: bool,
    /// Optional per-boot serve token (required when serving --live;
    /// see cli serve_cmd). Never logged. Absent on old clients = None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}
impl ActionEnvelope {
    pub fn new(action: Action) -> Self {
        Self {
            action,
            confirmed: false,
            token: None,
        }
    }
    pub fn confirmed(action: Action) -> Self {
        Self {
            action,
            confirmed: true,
            token: None,
        }
    }
    pub fn with_token(action: Action, token: impl Into<String>) -> Self {
        Self {
            action,
            confirmed: false,
            token: Some(token.into()),
        }
    }
}

/// Serve loop -> client response: verdict plus whether anything was dispatched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionResponse {
    pub verdict: GuardVerdict,
    pub dispatched: bool,
}
impl ActionResponse {
    pub fn blocked(rule: &str, reason: &str) -> Self {
        Self {
            verdict: GuardVerdict::block(rule, reason),
            dispatched: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, secure: bool, children: Vec<A11yNode>) -> A11yNode {
        A11yNode {
            id: id.into(),
            role: "button".into(),
            name: None,
            value: None,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            enabled: true,
            secure,
            actions: vec![],
            children,
        }
    }

    #[test]
    fn serde_round_trip_action_click() {
        let a = Action::click(10.0, 20.0);
        let json = a.to_json();
        assert!(json.contains("\"click\""), "{json}");
        assert_eq!(Action::from_json(&json), Ok(a));
    }

    #[test]
    fn verb_wire_strings() {
        assert_eq!(
            serde_json::to_string(&Verb::SpaceLeft).unwrap(),
            "\"space_left\""
        );
        assert_eq!(
            serde_json::to_string(&Verb::SpaceRight).unwrap(),
            "\"space_right\""
        );
        assert_eq!(serde_json::to_string(&Verb::Hotkey).unwrap(), "\"hotkey\"");
        assert_eq!(serde_json::to_string(&Verb::Click).unwrap(), "\"click\"");
        assert_eq!(
            serde_json::from_str::<Verb>("\"space_left\"").unwrap(),
            Verb::SpaceLeft
        );
    }

    #[test]
    fn validate_pass_cases() {
        assert!(Action::click(1.0, 2.0).validate().is_ok());
        let mut t = Action::new(Verb::Type);
        t.text = Some("hello".into());
        assert!(t.validate().is_ok());
        let mut h = Action::new(Verb::Hotkey);
        h.keys = vec!["ctrl".into(), "c".into()];
        assert!(h.validate().is_ok());
        let mut d = Action::click(0.0, 0.0);
        d.verb = Verb::Drag;
        d.x2 = Some(5.0);
        d.y2 = Some(6.0);
        assert!(d.validate().is_ok());
        let mut w = Action::new(Verb::Wait);
        w.ms = Some(60_000);
        assert!(w.validate().is_ok());
    }

    #[test]
    fn validate_fail_cases() {
        // NaN coord
        let e = Action::click(f64::NAN, 0.0).validate().unwrap_err();
        assert!(e.contains("finite"), "{e}");
        // click missing y
        let mut c = Action::new(Verb::Click);
        c.x = Some(1.0);
        let e = c.validate().unwrap_err();
        assert!(e.contains("click") && e.contains('y'), "{e}");
        // type empty text
        let mut t = Action::new(Verb::Type);
        t.text = Some(String::new());
        let e = t.validate().unwrap_err();
        assert!(e.contains("type") && e.contains("text"), "{e}");
        let t2 = Action::new(Verb::Type);
        assert!(t2.validate().unwrap_err().contains("type"));
        // hotkey no keys
        let e = Action::new(Verb::Hotkey).validate().unwrap_err();
        assert!(e.contains("hotkey") && e.contains("keys"), "{e}");
        // extras: press no keys, drag missing x2, ms too large, infinite coord
        assert!(Action::new(Verb::Press).validate().is_err());
        let mut d = Action::click(0.0, 0.0);
        d.verb = Verb::Drag;
        assert!(d.validate().unwrap_err().contains("x2"));
        let mut w = Action::new(Verb::Wait);
        w.ms = Some(60_001);
        assert!(w.validate().unwrap_err().contains("ms"));
        let mut p = Action::new(Verb::Paste);
        p.text = Some("x".into());
        p.x = Some(f64::INFINITY);
        assert!(p.validate().unwrap_err().contains("finite"));
    }

    #[test]
    fn validate_bounds_and_new_required_fields() {
        // oversized text
        let mut t = Action::new(Verb::Type);
        t.text = Some("x".repeat(10_001));
        assert!(t.validate().unwrap_err().contains("text exceeds"));
        // too many / too-long keys
        let mut h = Action::new(Verb::Hotkey);
        h.keys = (0..9).map(|_| "a".to_string()).collect();
        assert!(h.validate().unwrap_err().contains("keys exceeds"));
        let mut h = Action::new(Verb::Hotkey);
        h.keys = vec!["x".repeat(33)];
        assert!(h.validate().unwrap_err().contains("1..32"));
        // absurd coordinate magnitude (finite but out of sane range)
        assert!(Action::click(1e9, 0.0)
            .validate()
            .unwrap_err()
            .contains("sane range"));
        // move/scroll/launch now require their payloads
        assert!(Action::new(Verb::Move)
            .validate()
            .unwrap_err()
            .contains("move"));
        assert!(Action::new(Verb::Scroll)
            .validate()
            .unwrap_err()
            .contains("scroll"));
        assert!(Action::new(Verb::Launch)
            .validate()
            .unwrap_err()
            .contains("launch"));
        let mut m = Action::new(Verb::Move);
        m.x = Some(1.0);
        m.y = Some(2.0);
        assert!(m.validate().is_ok());
        let mut l = Action::new(Verb::Launch);
        l.text = Some("notepad".into());
        assert!(l.validate().is_ok());
        // oversized target_id
        let mut c = Action::click(1.0, 1.0);
        c.target_id = Some("x".repeat(129));
        assert!(c.validate().unwrap_err().contains("target_id"));
    }

    #[test]
    fn envelope_token_roundtrip_and_legacy() {
        let e = ActionEnvelope::with_token(Action::click(1.0, 2.0), "tok-123");
        let j = serde_json::to_string(&e).unwrap();
        assert!(j.contains("tok-123"), "{j}");
        let back: ActionEnvelope = serde_json::from_str(&j).unwrap();
        assert_eq!(back.token.as_deref(), Some("tok-123"));
        // legacy payload without token still parses
        let legacy: ActionEnvelope =
            serde_json::from_str(r#"{"action":{"verb":"click","x":1,"y":2}}"#).unwrap();
        assert!(legacy.token.is_none() && !legacy.confirmed);
        // token None is omitted on the wire
        let j2 = serde_json::to_string(&ActionEnvelope::new(Action::click(1.0, 2.0))).unwrap();
        assert!(!j2.contains("token"), "{j2}");
    }

    #[test]
    fn deep_tree_search_is_capped_not_recursive() {
        // Depth-200 nest: search must terminate (cap 64) without overflow.
        fn nest(depth: usize) -> A11yNode {
            let mut n = A11yNode {
                id: format!("n{depth}"),
                role: "Pane".into(),
                name: None,
                value: None,
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 1.0,
                    h: 1.0,
                },
                enabled: true,
                secure: false,
                actions: vec![],
                children: vec![],
            };
            if depth > 0 {
                n.children = vec![nest(depth - 1)];
            }
            n
        }
        let root = nest(200);
        assert!(root.find_by_id("n200").is_some());
        assert!(root.find_by_id("n0").is_none(), "beyond depth cap");
        assert!(!root.subtree_has_secure());
    }

    #[test]
    fn rect_union_intersects_contains() {
        let a = Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        let b = Rect {
            x: 5.0,
            y: 20.0,
            w: 10.0,
            h: 10.0,
        };
        assert_eq!(
            a.union(&b),
            Rect {
                x: 0.0,
                y: 0.0,
                w: 15.0,
                h: 30.0
            }
        );
        assert!(a.intersects(&Rect {
            x: 5.0,
            y: 5.0,
            w: 10.0,
            h: 10.0
        }));
        assert!(!a.intersects(&Rect {
            x: 20.0,
            y: 20.0,
            w: 10.0,
            h: 10.0
        }));
        assert!(a.contains_point(0.0, 0.0));
        assert!(a.contains_point(10.0, 10.0));
        assert!(a.contains_point(5.0, 5.0));
        assert!(!a.contains_point(10.5, 5.0));
        let neg = Rect {
            x: 0.0,
            y: 0.0,
            w: -10.0,
            h: 10.0,
        };
        assert!(!neg.contains_point(0.0, 0.0));
        assert!(!neg.intersects(&a));
    }

    #[test]
    fn a11y_find_by_id_nested_and_secure() {
        let tree = node(
            "root",
            false,
            vec![
                node("a", false, vec![node("deep", true, vec![])]),
                node("b", false, vec![]),
            ],
        );
        assert_eq!(tree.find_by_id("root").map(|n| n.id.as_str()), Some("root"));
        assert_eq!(tree.find_by_id("deep").map(|n| n.id.as_str()), Some("deep"));
        assert_eq!(tree.find_by_id("a").map(|n| n.id.as_str()), Some("a"));
        assert!(tree.find_by_id("missing").is_none());
        assert!(tree.subtree_has_secure());
        let plain = node("root", false, vec![node("a", false, vec![])]);
        assert!(!plain.subtree_has_secure());
        assert!(node("s", true, vec![]).subtree_has_secure());
    }

    #[test]
    fn needs_keyframe_threshold() {
        assert_eq!(FrameMeta::KEYFRAME_DIRTY_FRACTION, 0.35);
        let mk = |dirty: Vec<Rect>, keyframe: bool| FrameMeta {
            seq: 1,
            ts_us: 0,
            dirty,
            keyframe,
            a11y_delta: vec![],
        };
        // frame 100x100 = 10000, threshold 3500
        let below = mk(
            vec![Rect {
                x: 0.0,
                y: 0.0,
                w: 34.0,
                h: 100.0,
            }],
            false,
        );
        assert!(!below.needs_keyframe(100.0, 100.0));
        let at = mk(
            vec![Rect {
                x: 0.0,
                y: 0.0,
                w: 35.0,
                h: 100.0,
            }],
            false,
        );
        assert!(at.needs_keyframe(100.0, 100.0));
        let above = mk(
            vec![
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 20.0,
                    h: 100.0,
                },
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 20.0,
                    h: 100.0,
                },
            ],
            false,
        );
        assert!(above.needs_keyframe(100.0, 100.0));
        // keyframe flag alone
        assert!(mk(vec![], true).needs_keyframe(100.0, 100.0));
        // non-positive frame area -> flag only
        assert!(!below.needs_keyframe(0.0, 100.0));
        assert!(!below.needs_keyframe(100.0, 0.0));
        assert!(!below.needs_keyframe(-1.0, 100.0));
        assert!(mk(vec![], true).needs_keyframe(0.0, 0.0));
    }

    #[test]
    fn from_json_minimal_model_output() {
        // Models emit minimal JSON; absent fields must default, not error.
        let a = Action::from_json(r#"{"verb":"click","x":10,"y":20}"#).unwrap();
        assert_eq!(a, Action::click(10.0, 20.0));
        let t = Action::from_json(r#"{"verb":"type","text":"hi"}"#).unwrap();
        assert_eq!(t.verb, Verb::Type);
        assert_eq!(t.text.as_deref(), Some("hi"));
        assert!(t.keys.is_empty() && t.x.is_none() && t.ms.is_none());
    }

    #[test]
    fn from_json_error_is_string() {
        assert!(Action::from_json("not json").is_err());
        assert!(Action::from_json("{}").is_err());
    }

    #[test]
    fn envelope_round_trip_confirmed_states() {
        let unconfirmed = ActionEnvelope::new(Action::click(1.0, 2.0));
        assert!(!unconfirmed.confirmed);
        let json = serde_json::to_string(&unconfirmed).unwrap();
        assert_eq!(
            serde_json::from_str::<ActionEnvelope>(&json).unwrap(),
            unconfirmed
        );
        let confirmed = ActionEnvelope::confirmed(Action::click(1.0, 2.0));
        assert!(confirmed.confirmed);
        let json = serde_json::to_string(&confirmed).unwrap();
        assert_eq!(
            serde_json::from_str::<ActionEnvelope>(&json).unwrap(),
            confirmed
        );
    }

    #[test]
    fn envelope_minimal_defaults_confirmed_false() {
        let e: ActionEnvelope =
            serde_json::from_str(r#"{"action":{"verb":"click","x":1,"y":2}}"#).unwrap();
        assert!(!e.confirmed);
        assert_eq!(e.action, Action::click(1.0, 2.0));
    }

    #[test]
    fn bare_action_still_parses() {
        let a = Action::from_json(r#"{"verb":"click","x":1,"y":2}"#).unwrap();
        assert_eq!(a, Action::click(1.0, 2.0));
    }

    #[test]
    fn action_response_blocked_shape() {
        let r = ActionResponse::blocked("no-secure", "secure field");
        assert_eq!(r.verdict.decision, Decision::Block);
        assert!(!r.dispatched);
        assert_eq!(r.verdict.rule.as_deref(), Some("no-secure"));
        assert_eq!(r.verdict.reason.as_deref(), Some("secure field"));
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<ActionResponse>(&json).unwrap(), r);
        assert!(json.contains("\"block\""), "{json}");
    }

    #[test]
    fn envelope_confirmed_true_wire_key() {
        let e = ActionEnvelope::confirmed(Action::click(1.0, 2.0));
        let json = serde_json::to_string(&e).unwrap();
        assert!(json.contains("\"confirmed\":true"), "{json}");
    }
}
