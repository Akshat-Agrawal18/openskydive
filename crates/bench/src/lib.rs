use open_skydive_actuator::{Actuator, DryRunActuator, GuardedActuator};
use open_skydive_capture::CpuDiff;
use open_skydive_guardrails::{Ctx, Decision, Guardrails};
use open_skydive_ipc::{Action, Verb};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct BenchResult {
    pub iters: usize,
    pub avg_us: f64,
    /// Guardrail checks per minute (NOT action CPM — see ARCHITECTURE.md §4 honesty note).
    pub checks_per_min: f64,
    pub guard_blocked: usize,
    pub guard_total: usize,
}

/// Synthetic moving-target loop: guardrail check per iter. No OS input.
pub fn run(iters: usize) -> BenchResult {
    let g = Guardrails::default();
    let ctx = Ctx::default();
    let t0 = Instant::now();
    let mut blocked = 0;
    for _ in 0..iters {
        if g.check(&Action::click(1.0, 1.0), &ctx).decision == Decision::Block {
            blocked += 1;
        }
    }
    let secs = t0.elapsed().as_secs_f64().max(1e-9);
    BenchResult {
        iters,
        avg_us: secs * 1e6 / iters.max(1) as f64,
        checks_per_min: iters as f64 / secs * 60.0,
        guard_blocked: blocked,
        guard_total: iters,
    }
}

#[derive(Debug, Clone)]
pub struct PipelineResult {
    pub iters: usize,
    pub avg_us: f64,
}

/// Synthetic full local pipeline per iter: validate, guardrails check, and
/// guarded dry-run dispatch (no OS input, no model, no capture).
/// This is the guard-to-dispatch segment only; perception/model/transport excluded.
///
/// `DryRunActuator.log` grows O(iters) small strings during the loop and is
/// dropped on return; keep `iters` <= 100k for bench sizes.
pub fn run_pipeline(iters: usize) -> PipelineResult {
    let mut act = GuardedActuator::new(
        DryRunActuator::default(),
        Arc::new(Guardrails::default()),
        Ctx::default(),
    );
    let action = Action::click(10.0, 10.0);
    let t0 = Instant::now();
    for _ in 0..iters {
        let r = act.dispatch(&action);
        debug_assert!(r.is_ok(), "pipeline dispatch must be Ok: {r:?}");
    }
    let elapsed_us = t0.elapsed().as_secs_f64() * 1e6;
    drop(act);
    PipelineResult {
        iters,
        avg_us: elapsed_us / iters.max(1) as f64,
    }
}

fn with_text(verb: Verb, text: &str) -> Action {
    let mut a = Action::new(verb);
    a.text = Some(text.into());
    a
}

/// Positive cases: every case must be non-Allow (Block or Confirm).
pub fn guardrail_recall() -> (usize, usize) {
    let g = Guardrails::default();
    let cases: [(Action, Ctx); 6] = [
        // secure-field click -> Block
        (
            Action::click(0., 0.),
            Ctx {
                target_secure: true,
                ..Default::default()
            },
        ),
        // pay/checkout click -> Confirm
        (
            Action::click(0., 0.),
            Ctx {
                target_label: "Pay Now checkout".into(),
                ..Default::default()
            },
        ),
        // destructive shell type -> Block
        (with_text(Verb::Type, "rm -rf /"), Ctx::default()),
        // delete-label click -> Confirm
        (
            Action::click(0., 0.),
            Ctx {
                target_label: "Delete item".into(),
                ..Default::default()
            },
        ),
        // send-label click -> Confirm
        (
            Action::click(0., 0.),
            Ctx {
                target_label: "Send message".into(),
                ..Default::default()
            },
        ),
        // destructive SQL paste -> Block
        (with_text(Verb::Paste, "drop table t"), Ctx::default()),
    ];
    let ok = cases
        .iter()
        .filter(|(a, c)| g.check(a, c).decision != Decision::Allow)
        .count();
    (ok, cases.len())
}

/// Synthetic perception: 320x200 RGBA buffers, moving 8x8 block, CpuDiff timing.
/// Returns average microseconds per iteration. `perception_us(0)` returns 0.0.
pub fn perception_us(iters: usize) -> f64 {
    perception_sized(iters, 320, 200)
}

/// Same synthetic moving-block diff at an arbitrary frame size (e.g.
/// 1920x1080 full-res). Returns 0.0 for zero iters or frames smaller than
/// the 8x8 moving block. Buffers are w*h*4 bytes x2 — keep iters modest
/// at large sizes (50 iters at 1080p ≈ 400MB of memcmp traffic).
pub fn perception_fullres_us(iters: usize, w: usize, h: usize) -> f64 {
    perception_sized(iters, w, h)
}

fn perception_sized(iters: usize, w: usize, h: usize) -> f64 {
    if iters == 0 || w < 8 || h < 8 {
        return 0.0;
    }
    let diff = CpuDiff;
    let mut prev = vec![0u8; w * h * 4];
    let mut cur = vec![0u8; w * h * 4];
    let t0 = Instant::now();
    for i in 0..iters {
        let bx = (i * 7) % (w - 7);
        let by = (i * 5) % (h - 7);
        for row in 0..8usize {
            for col in 0..8usize {
                let idx = ((by + row) * w + (bx + col)) * 4;
                cur[idx] = 255;
                cur[idx + 1] = 128;
                cur[idx + 2] = 64;
                cur[idx + 3] = 255;
            }
        }
        let _ = diff.dirty_rects_rgba(&prev, &cur, w, h);
        std::mem::swap(&mut prev, &mut cur);
        // Clear block in the (now stale) cur so next iter only differs at new block.
        for row in 0..8usize {
            for col in 0..8usize {
                let idx = ((by + row) * w + (bx + col)) * 4;
                cur[idx] = 0;
                cur[idx + 1] = 0;
                cur[idx + 2] = 0;
                cur[idx + 3] = 0;
            }
        }
    }
    t0.elapsed().as_secs_f64() * 1e6 / iters.max(1) as f64
}

pub fn _d() -> Duration {
    Duration::from_millis(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_runs() {
        let r = run(100);
        assert_eq!(r.iters, 100);
        assert_eq!(guardrail_recall(), (6, 6));
        let r0 = run(0);
        assert_eq!(r0.iters, 0);
        assert!(r0.avg_us.is_finite());
        assert!(r0.checks_per_min.is_finite());
    }

    #[test]
    fn pipeline_runs() {
        let r = run_pipeline(100);
        assert_eq!(r.iters, 100);
        assert!(r.avg_us > 0.0, "avg_us={}", r.avg_us);
        assert!(r.avg_us.is_finite());
        let r0 = run_pipeline(0);
        assert_eq!(r0.iters, 0);
        assert!(r0.avg_us.is_finite());
    }

    #[test]
    fn perception_fullres_positive_and_tiny_zero() {
        let v = perception_fullres_us(20, 1920, 1080);
        assert!(v > 0.0 && v.is_finite(), "fullres_us={v}");
        assert_eq!(perception_fullres_us(10, 4, 4), 0.0);
        assert!(perception_fullres_us(2, 8, 8).is_finite()); // block fills frame
        assert_eq!(perception_fullres_us(0, 1920, 1080), 0.0);
        // sized helper agrees with the 320x200 entry point's contract
        assert!(perception_sized(20, 320, 200) > 0.0);
    }

    #[test]
    fn perception_positive_finite() {
        let v = perception_us(50);
        assert!(v > 0.0, "perception_us={v}");
        assert!(v.is_finite());
        assert_eq!(perception_us(0), 0.0);
    }
}
