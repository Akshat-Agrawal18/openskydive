//! Tier1 sync gate: every action passes `check()` synchronously before
//! dispatch. Latency target <2ms (no I/O, no allocation beyond haystack).

pub use open_skydive_ipc::{Action, Decision, GuardVerdict, Verb};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Policy {
    pub deny_domains: Vec<String>,
    pub deny_apps: Vec<String>,
    pub allow_apps: Vec<String>,
}
/// `Ctx::app` when a live path could not tell which app receives the input.
pub const UNKNOWN_APP: &str = "<unknown>";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ctx {
    pub app: String,
    pub url: String,
    pub target_secure: bool,
    pub target_label: String,
}

pub struct Guardrails {
    pub policy: Policy,
    aborted: AtomicBool,
    last_escape: Mutex<Option<Instant>>,
}
impl Default for Guardrails {
    fn default() -> Self {
        Self::new(Policy::default())
    }
}
impl Guardrails {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            aborted: AtomicBool::new(false),
            last_escape: Mutex::new(None),
        }
    }
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst)
    }
    pub fn reset(&self) {
        self.aborted.store(false, Ordering::SeqCst);
        match self.last_escape.lock() {
            Ok(mut g) => *g = None,
            Err(p) => *p.into_inner() = None,
        }
    }
    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }
    /// Esc+Esc hook: user calls on each Esc key event. A single Esc never
    /// aborts; a second Esc within 500ms of the previous one aborts.
    pub fn on_escape(&self, now: Instant) {
        let prev = match self.last_escape.lock() {
            Ok(mut g) => {
                let p = *g;
                *g = Some(now);
                p
            }
            Err(p) => {
                let mut g = p.into_inner();
                let prev = *g;
                *g = Some(now);
                prev
            }
        };
        let within = prev.is_some_and(|p| {
            now.checked_duration_since(p)
                .is_none_or(|d| d <= Duration::from_millis(500))
        });
        if within {
            self.abort();
        }
    }

    /// Physical-input override hook: call from the host input listener with
    /// the pointer delta since the last synthetic dispatch. A delta larger
    /// than 5px on either axis aborts, so real user input always wins.
    pub fn on_physical_input(&self, dx: f64, dy: f64) {
        if dx.abs() > 5.0 || dy.abs() > 5.0 {
            self.abort();
        }
    }

    pub fn check(&self, a: &Action, ctx: &Ctx) -> GuardVerdict {
        if self.is_aborted() {
            return GuardVerdict::block("aborted", "hard-stop active (Esc+Esc)");
        }
        if ctx.target_secure {
            return GuardVerdict::block("secure-field", "password/secure field");
        }
        if ctx.app == UNKNOWN_APP && !self.policy.deny_apps.is_empty() {
            return GuardVerdict::block("unknown-app", "cannot identify target app");
        }
        // Policy entries may be written with or without ".exe".
        let is_app = |name: &String| {
            ctx.app
                .eq_ignore_ascii_case(name.to_ascii_lowercase().trim_end_matches(".exe"))
        };
        let allowlisted = self.policy.allow_apps.iter().any(is_app);
        let hay = format!(
            "{} {} {} {}",
            a.text.as_deref().unwrap_or(""),
            ctx.url,
            ctx.app,
            ctx.target_label
        )
        .to_lowercase();
        if !allowlisted {
            if self.policy.deny_apps.iter().any(is_app) {
                return GuardVerdict::block("deny-app", &ctx.app);
            }
            if self
                .policy
                .deny_domains
                .iter()
                .any(|d| hay.contains(&d.to_lowercase()))
            {
                return GuardVerdict::block("deny-domain", "denylisted domain");
            }
        }
        let collapsed = hay.split_whitespace().collect::<Vec<_>>().join(" ");
        if is_destructive(&collapsed) {
            return GuardVerdict::block("destructive-shell", "destructive command");
        }
        if !allowlisted
            && matches!(
                a.verb,
                Verb::Click | Verb::Hotkey | Verb::Type | Verb::Paste | Verb::Press
            )
        {
            let pay = ["checkout", "payment", "pay now", "banking", "wire transfer"];
            let send = ["send email", "send message", "send now"];
            if pay.iter().any(|p| hay.contains(p)) {
                return GuardVerdict::confirm("pay", "payment/checkout target");
            }
            if send.iter().any(|p| hay.contains(p)) {
                return GuardVerdict::confirm("send", "send target");
            }
            if ctx.target_label.to_lowercase().contains("delete") {
                return GuardVerdict::confirm("delete", "delete target");
            }
            if ctx.target_label.to_lowercase().contains("share") && hay.contains("public") {
                return GuardVerdict::confirm("share", "public share");
            }
        }
        GuardVerdict::allow()
    }
}

fn is_destructive(collapsed: &str) -> bool {
    const PATTERNS: &[&str] = &[
        "rm -rf",
        "rm -fr",
        "rm -r -f",
        "rm -f -r",
        "rm --recursive",
        "del /s",
        "rd /s",
        "rmdir /s",
        "format c:",
        "mkfs",
        "dd if=",
        "drop table",
        "truncate table",
        ":(){",
    ];
    if PATTERNS.iter().any(|p| collapsed.contains(p)) {
        return true;
    }
    if collapsed.contains("remove-item") && collapsed.contains("-recurse") {
        return true;
    }
    // Token scan: an `rm` segment whose (single-dash) flags include both
    // `r` and `f` across the following tokens until a shell separator.
    let tokens: Vec<&str> = collapsed.split(' ').filter(|t| !t.is_empty()).collect();
    for (i, tok) in tokens.iter().enumerate() {
        if tok.rsplit('/').next() != Some("rm") {
            continue;
        }
        let mut has_r = false;
        let mut has_f = false;
        for flag in &tokens[i + 1..] {
            if matches!(*flag, ";" | "&&" | "||" | "|" | "&") {
                break;
            }
            if flag.starts_with("--") {
                if *flag == "--recursive" {
                    return true;
                }
                continue;
            }
            if let Some(rest) = flag.strip_prefix('-') {
                if rest.contains('r') {
                    has_r = true;
                }
                if rest.contains('f') {
                    has_f = true;
                }
            }
        }
        if has_r && has_f {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod t {
    use super::*;
    fn ctx(label: &str) -> Ctx {
        Ctx {
            app: "x".into(),
            url: "".into(),
            target_secure: false,
            target_label: label.into(),
        }
    }
    fn typed(verb: Verb, text: &str) -> Action {
        let mut a = Action::new(verb);
        a.text = Some(text.into());
        a
    }

    #[test]
    fn blocks_secure_and_rmrf() {
        let g = Guardrails::default();
        assert_eq!(
            g.check(
                &Action::click(0., 0.),
                &Ctx {
                    target_secure: true,
                    ..ctx("")
                }
            )
            .decision,
            Decision::Block
        );
        let mut a = Action::new(Verb::Type);
        a.text = Some("rm -rf /".into());
        assert_eq!(g.check(&a, &ctx("")).decision, Decision::Block);
    }
    #[test]
    fn confirms_pay_aborts() {
        let g = Guardrails::default();
        assert_eq!(
            g.check(&Action::click(0., 0.), &ctx("Pay Now checkout"))
                .decision,
            Decision::Confirm
        );
        g.abort();
        assert_eq!(
            g.check(&Action::click(0., 0.), &ctx("ok")).decision,
            Decision::Block
        );
    }

    #[test]
    fn plain_click_allowed() {
        let g = Guardrails::default();
        assert_eq!(
            g.check(&Action::click(0., 0.), &ctx("ok")).decision,
            Decision::Allow
        );
    }

    #[test]
    fn double_escape_within_500ms_aborts_single_does_not() {
        let g = Guardrails::default();
        let t = Instant::now();
        g.on_escape(t);
        assert!(!g.is_aborted(), "single Esc must not abort");
        g.on_escape(t + Duration::from_millis(200));
        assert!(g.is_aborted(), "second Esc within 500ms must abort");
    }

    #[test]
    fn second_escape_after_600ms_does_not_abort() {
        let g = Guardrails::default();
        let t = Instant::now();
        g.on_escape(t);
        g.on_escape(t + Duration::from_millis(600));
        assert!(!g.is_aborted(), "Esc +600ms Esc must not abort");
    }

    #[test]
    fn reset_clears_escape_memory() {
        let g = Guardrails::default();
        let t = Instant::now();
        g.on_escape(t);
        g.on_escape(t + Duration::from_millis(100));
        assert!(g.is_aborted());
        g.reset();
        assert!(!g.is_aborted());
        // After reset, a single Esc near the old timestamps must not abort.
        g.on_escape(t + Duration::from_millis(150));
        assert!(!g.is_aborted());
    }

    #[test]
    fn physical_input_threshold() {
        let g = Guardrails::default();
        g.on_physical_input(5.0, 0.0);
        assert!(!g.is_aborted(), "5px must not abort");
        g.on_physical_input(0.0, 5.0);
        assert!(!g.is_aborted(), "5px must not abort");
        g.on_physical_input(6.0, 0.0);
        assert!(g.is_aborted(), "6px must abort");

        let g2 = Guardrails::default();
        g2.on_physical_input(0.0, -6.0);
        assert!(g2.is_aborted(), "-6px dy must abort");
    }

    #[test]
    fn allowlist_bypasses_pay_confirm_but_not_secure_or_destructive() {
        let g = Guardrails::new(Policy {
            allow_apps: vec!["MyApp".into()],
            ..Default::default()
        });
        let mut c = ctx("Pay Now checkout");
        c.app = "myapp".into();
        assert_eq!(
            g.check(&Action::click(0., 0.), &c).decision,
            Decision::Allow,
            "allowlisted app must skip pay confirm"
        );
        // secure field still blocks even when allowlisted
        let secure = Ctx {
            target_secure: true,
            ..c.clone()
        };
        assert_eq!(
            g.check(&Action::click(0., 0.), &secure).decision,
            Decision::Block
        );
        // rm -rf still blocks even when allowlisted
        assert_eq!(
            g.check(&typed(Verb::Type, "rm -rf /"), &c).decision,
            Decision::Block
        );
    }

    #[test]
    fn allowlist_bypasses_deny_app_and_domain() {
        let g = Guardrails::new(Policy {
            allow_apps: vec!["good".into()],
            deny_apps: vec!["good".into()],
            deny_domains: vec!["evil.example".into()],
        });
        let mut c = ctx("ok");
        c.app = "GOOD".into();
        c.url = "https://evil.example/x".into();
        assert_eq!(
            g.check(&Action::click(0., 0.), &c).decision,
            Decision::Allow
        );
    }

    #[test]
    fn type_rm_r_f_blocks() {
        let g = Guardrails::default();
        assert_eq!(
            g.check(&typed(Verb::Type, "rm -r -f /"), &ctx("")).decision,
            Decision::Block
        );
        assert_eq!(
            g.check(&typed(Verb::Type, "sudo   rm\t-rf   /tmp/x"), &ctx(""))
                .decision,
            Decision::Block
        );
        assert_eq!(
            g.check(&typed(Verb::Type, "rm --recursive /tmp/x"), &ctx(""))
                .decision,
            Decision::Block
        );
    }

    #[test]
    fn paste_drop_table_blocks() {
        let g = Guardrails::default();
        assert_eq!(
            g.check(&typed(Verb::Paste, "drop table users"), &ctx(""))
                .decision,
            Decision::Block
        );
    }

    #[test]
    fn other_destructive_patterns_block() {
        let g = Guardrails::default();
        for text in [
            "del /s C:\\x",
            "rd /s C:\\x",
            "rmdir /s C:\\x",
            "format c: /q",
            "mkfs.ext4 /dev/sda",
            "dd if=/dev/zero of=/dev/sda",
            "truncate table users",
            "Remove-Item -Recurse C:\\x",
            ":(){ :|:& };:",
            "rm -f -r /",
            "/bin/rm -v -rf /tmp/x",
        ] {
            assert_eq!(
                g.check(&typed(Verb::Type, text), &ctx("")).decision,
                Decision::Block,
                "{text:?} must block"
            );
        }
    }

    #[test]
    fn deny_domain_still_blocks() {
        let g = Guardrails::new(Policy {
            deny_domains: vec!["evil.example".into()],
            ..Default::default()
        });
        let mut c = ctx("ok");
        c.url = "https://evil.example/phish".into();
        assert_eq!(
            g.check(&Action::click(0., 0.), &c).decision,
            Decision::Block
        );
    }

    #[test]
    fn deny_app_blocks_case_insensitive() {
        let g = Guardrails::new(Policy {
            deny_apps: vec!["BadApp".into()],
            ..Default::default()
        });
        let mut c = ctx("ok");
        c.app = "badapp".into();
        assert_eq!(
            g.check(&Action::click(0., 0.), &c).decision,
            Decision::Block
        );
    }

    #[test]
    fn unknown_app_blocks_only_with_deny_apps() {
        let mut c = ctx("ok");
        c.app = UNKNOWN_APP.into();
        let click = Action::click(0., 0.);
        assert_eq!(
            Guardrails::default().check(&click, &c).decision,
            Decision::Allow
        );
        let g = Guardrails::new(Policy {
            deny_apps: vec!["KeePass.exe".into()],
            ..Default::default()
        });
        assert_eq!(g.check(&click, &c).rule.as_deref(), Some("unknown-app"));
        c.app = "keepass".into();
        assert_eq!(g.check(&click, &c).rule.as_deref(), Some("deny-app"));
    }

    #[test]
    fn confirm_verbs_expanded_and_move_excluded() {
        let g = Guardrails::default();
        for verb in [
            Verb::Click,
            Verb::Hotkey,
            Verb::Type,
            Verb::Paste,
            Verb::Press,
        ] {
            let mut a = Action::new(verb);
            if verb == Verb::Type || verb == Verb::Paste {
                a.text = Some("checkout".into());
            }
            assert_eq!(
                g.check(&a, &ctx("checkout payment")).decision,
                Decision::Confirm,
                "{verb:?} with pay target must confirm"
            );
        }
        for verb in [Verb::Move, Verb::Wait, Verb::Screenshot] {
            let a = Action::new(verb);
            assert_eq!(
                g.check(&a, &ctx("checkout payment")).decision,
                Decision::Allow,
                "{verb:?} must not confirm"
            );
        }
    }
}
