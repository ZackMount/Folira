use super::*;
use crate::tokens::{Palette, apply};
use egui::{Id, Rect, pos2};

fn context(reduce_motion: bool) -> Context {
    let ctx = Context::default();
    let l = Look {
        reduce_motion,
        ..Look::default()
    };
    apply(&ctx, l, Palette::new(true, l.accent));
    ctx
}

fn time(ctx: &Context, t: f64) {
    ctx.input_mut(|i| i.time = t);
}

#[test]
fn easing_is_monotone_and_reduced_motion_snaps() {
    for curve in [
        Easing::EaseOutQuint,
        Easing::EaseOutCubic,
        Easing::EaseInCubic,
    ] {
        let values: Vec<_> = (0..=100).map(|i| curve.at(i as f32 / 100.)).collect();
        assert!(values.is_sorted());
        assert!(values[0].abs() < f32::EPSILON && (values[100] - 1.).abs() < f32::EPSILON);
    }
    let ctx = context(true);
    assert!(
        (ScalarTrack::sample_from(
            &ctx,
            Id::NULL,
            0.,
            1.,
            DurationPreset::Slow,
            Easing::EaseOutQuint
        ) - 1.)
            .abs()
            < f32::EPSILON
    );
}

#[test]
fn presence_uses_distinct_exit_and_terminates() {
    let ctx = context(false);
    let sample = |t, on| {
        time(&ctx, t);
        Presence::sample(
            &ctx,
            Id::NULL,
            on,
            DurationPreset::Normal,
            DurationPreset::Normal,
            0.96,
            10.,
        )
    };
    assert!(sample(0., true).alive);
    let entering = sample(0.11, true);
    assert!(entering.opacity > 0.9);
    assert!(sample(1., false).alive);
    let leaving = sample(1.11, false);
    assert!(leaving.opacity > 0.4 && leaving.opacity < 0.9);
    assert!(!sample(2., false).alive);
}

#[test]
fn snap_cancels_pending_rect() {
    let ctx = context(false);
    let a = Rect::from_min_size(pos2(0., 0.), egui::Vec2::splat(20.));
    let b = a.translate(egui::vec2(90., 3.));
    let track = |r, on| RectTrack::sample(&ctx, Id::NULL, r, on, DurationPreset::Smooth);
    assert_eq!(track(a, true), a);
    assert_eq!(track(b, true), a);
    assert_eq!(track(b, false), b);
    assert_eq!(track(b, true), b);
}

#[test]
fn dwell_waits_full_delay_and_resets_on_target_change() {
    let ctx = context(false);
    let id = Id::new("dwell-test");
    time(&ctx, 1.0);
    assert_eq!(Presence::dwell(&ctx, id, Some(10), 0.45), None);
    time(&ctx, 1.30);
    assert_eq!(Presence::dwell(&ctx, id, Some(10), 0.45), None);
    time(&ctx, 1.46);
    assert_eq!(Presence::dwell(&ctx, id, Some(10), 0.45), Some(10));
    // Switching to a new target restarts the full delay (no instant flash).
    time(&ctx, 1.50);
    assert_eq!(Presence::dwell(&ctx, id, Some(20), 0.45), None);
    time(&ctx, 1.96);
    assert_eq!(Presence::dwell(&ctx, id, Some(20), 0.45), Some(20));
    // Clearing resets immediately.
    assert_eq!(Presence::dwell(&ctx, id, None, 0.45), None);
}

#[test]
fn scroll_spring_glides_full_zero_to_hundred_percent_and_settles() {
    let ctx = context(false);
    let id = Id::new("scroll-spring-test");
    time(&ctx, 0.0);
    ScalarTrack::start_scroll_spring(&ctx, id, 100., 600.);
    assert!((ScalarTrack::step_scroll_spring(&ctx, id).unwrap() - 100.).abs() < 0.01);
    let mut prev = 100.;
    for step in 1..=20 {
        time(&ctx, f64::from(step) * 0.03);
        if let Some(v) = ScalarTrack::step_scroll_spring(&ctx, id) {
            assert!(v >= prev && v <= 600.01, "step={step} prev={prev} v={v}");
            prev = v;
        }
    }
    for step in 21..=60 {
        time(&ctx, f64::from(step) * 0.03);
        if let Some(v) = ScalarTrack::step_scroll_spring(&ctx, id) {
            prev = v;
        }
    }
    assert!((prev - 600.).abs() < 0.01);
    assert_eq!(ScalarTrack::step_scroll_spring(&ctx, id), None);
}

#[test]
fn appear_defaults_to_ninety_five_percent_and_respects_custom_enter_scale() {
    let ctx = context(false);
    let id = Id::new("appear-95-test");
    time(&ctx, 0.0);
    let first = Presence::appear(&ctx, id, true, Spring::Smooth, 6.);
    assert!((first.scale - 0.95).abs() < 0.01);
    assert!(first.alive);
    for step in 1..=35 {
        time(&ctx, f64::from(step) * 0.02);
        let _ = Presence::appear(&ctx, id, true, Spring::Smooth, 6.);
    }
    let settled = Presence::appear(&ctx, id, true, Spring::Smooth, 6.);
    assert!((settled.scale - 1.0).abs() < 0.01 && (settled.opacity - 1.0).abs() < 0.01);
    let mut alive = true;
    for step in 36..=80 {
        time(&ctx, f64::from(step) * 0.02);
        alive = Presence::appear(&ctx, id, false, Spring::Smooth, 6.).alive;
    }
    assert!(!alive);

    let custom = Context::default();
    let l = Look {
        enter_scale: 0.88,
        ..Look::default()
    };
    apply(&custom, l, Palette::new(true, l.accent));
    time(&custom, 0.0);
    let custom_first = Presence::appear(&custom, id, true, Spring::Smooth, 4.);
    assert!((custom_first.scale - 0.88).abs() < 0.01);

    let close = window_dismissal(l).expect("window close");
    assert!(close.duration_secs > 0.);
    assert!(
        window_dismissal(Look {
            reduce_motion: true,
            ..l
        })
        .is_none()
    );
}

#[test]
fn idle_spring_wakes_smoothly_instead_of_teleporting() {
    let ctx = context(false);
    let id = Id::new("idle-wake-test");
    time(&ctx, 1.0);
    assert!((ScalarTrack::spring(&ctx, id, 100., Spring::Layout) - 100.).abs() < 0.01);
    // After sitting idle for 10 seconds, a new target launches with at most one frame's
    // impulse rather than snapping directly to 200.
    time(&ctx, 11.0);
    let first = ScalarTrack::spring(&ctx, id, 200., Spring::Layout);
    assert!(
        (100. ..120.).contains(&first),
        "expected smooth launch near 100, got {first}"
    );
    time(&ctx, 11.05);
    let mid = ScalarTrack::spring(&ctx, id, 200., Spring::Layout);
    assert!(mid > 110. && mid < 190., "expected mid-glide, got {mid}");
    time(&ctx, 12.5);
    let end = ScalarTrack::spring(&ctx, id, 200., Spring::Layout);
    assert!((end - 200.).abs() < 0.01);
}

#[test]
fn chase_scroll_preserves_momentum_and_clamps_huge_jumps() {
    let ctx = context(false);
    let id = Id::new("chase-scroll-test");
    time(&ctx, 0.0);
    ScalarTrack::chase_scroll(&ctx, id, 0., 120., 600.);
    assert_eq!(ScalarTrack::scroll_spring_target(&ctx, id), Some(120.));
    let v0 = ScalarTrack::step_scroll_spring(&ctx, id).unwrap();
    assert!(v0.abs() < 0.01);
    time(&ctx, 0.04);
    let v1 = ScalarTrack::step_scroll_spring(&ctx, id).unwrap();
    assert!(v1 > 10. && v1 < 120.);
    // Retarget mid-flight (accelerated arrow hold): should keep progressing smoothly.
    ScalarTrack::chase_scroll(&ctx, id, v1, 300., 600.);
    assert_eq!(ScalarTrack::scroll_spring_target(&ctx, id), Some(300.));
    time(&ctx, 0.08);
    let v2 = ScalarTrack::step_scroll_spring(&ctx, id).unwrap();
    assert!(v2 > v1 && v2 < 300.);
    // Huge jump (e.g. pressing End on 3M rows) clamps within max_travel before gliding in.
    ScalarTrack::chase_scroll(&ctx, id, v2, 50_000., 600.);
    time(&ctx, 0.12);
    let v3 = ScalarTrack::step_scroll_spring(&ctx, id).unwrap();
    assert!((49_400. ..50_000.).contains(&v3), "v3={v3}");
    time(&ctx, 2.0);
    let end = ScalarTrack::step_scroll_spring(&ctx, id).unwrap();
    assert!((end - 50_000.).abs() < 0.01);
    assert_eq!(ScalarTrack::step_scroll_spring(&ctx, id), None);
}

#[test]
fn list_selection_glides_with_signed_velocity_and_relaxes_at_rest() {
    let ctx = context(false);
    let id = Id::new("glide-list-test");
    time(&ctx, 0.0);
    let init = ScalarTrack::glide_list_selection(&ctx, id, 48., 400.);
    assert!((init.y - 48.).abs() < 0.01 && init.velocity_norm.abs() < f32::EPSILON);
    // Move downward after idle pause: velocity_norm is positive while moving.
    time(&ctx, 5.0);
    let start = ScalarTrack::glide_list_selection(&ctx, id, 96., 400.);
    assert!((48. ..75.).contains(&start.y), "start={}", start.y);
    assert!(start.velocity_norm > 0.05, "v={}", start.velocity_norm);
    time(&ctx, 5.04);
    let mid = ScalarTrack::glide_list_selection(&ctx, id, 96., 400.);
    assert!(mid.y > start.y && mid.y < 95.5, "mid={}", mid.y);
    assert!(mid.velocity_norm > 0.05 && mid.velocity_norm <= 1.0);
    // Settles smoothly with zero overshoot and zero resting velocity.
    time(&ctx, 5.6);
    let settled = ScalarTrack::glide_list_selection(&ctx, id, 96., 400.);
    assert!((settled.y - 96.).abs() < 0.01);
    assert!(settled.velocity_norm.abs() < f32::EPSILON);
    // Moving upward yields negative velocity_norm.
    time(&ctx, 5.7);
    let up = ScalarTrack::glide_list_selection(&ctx, id, 48., 400.);
    assert!(up.velocity_norm < -0.05, "up v={}", up.velocity_norm);
    // Huge jump clamps within max_jump and glides cleanly.
    time(&ctx, 6.0);
    let jumped = ScalarTrack::glide_list_selection(&ctx, id, 240_000., 400.);
    assert!(
        (239_600. ..=240_000.).contains(&jumped.y),
        "jumped={}",
        jumped.y
    );
    let reduced = context(true);
    let r = ScalarTrack::glide_list_selection(&reduced, id, 960., 400.);
    assert!((r.y - 960.).abs() < 0.01 && r.velocity_norm.abs() < f32::EPSILON);

    // Multi-million-row content coordinates (~1.06e8 px, where f32 ULP is 8 px) still glide
    // and settle with exact sub-pixel accuracy without freezing half a row off.
    let deep_ctx = context(false);
    let deep_id = Id::new("glide-list-4m");
    let base_y = 4_099_000.0_f64 * 26.0;
    let next_y = 4_099_001.0_f64 * 26.0;
    time(&deep_ctx, 0.0);
    let d0 = ScalarTrack::glide_list_selection(&deep_ctx, deep_id, base_y, 400.);
    assert!((d0.y - base_y).abs() < 1e-6);
    let mut t = 1.0_f64;
    let mut last = d0;
    for _ in 0..40 {
        t += 0.016;
        time(&deep_ctx, t);
        last = ScalarTrack::glide_list_selection(&deep_ctx, deep_id, next_y, 400.);
    }
    assert!(
        (last.y - next_y).abs() < 0.01 && last.velocity_norm.abs() < f32::EPSILON,
        "4M-row glide failed to settle: diff={} vel={}",
        last.y - next_y,
        last.velocity_norm
    );
}

#[test]
fn selection_presence_animates_enter_exit_handoff_and_stays_bounded() {
    let ctx = context(false);
    let id = Id::new("sel-presence-test");

    // Frame 0: Single-row mode on item 10.
    time(&ctx, 0.0);
    let mut p = SelectionPresence::begin(&ctx, id, 1, Some(10));
    assert!(!p.sample(10, false).visible());
    assert!(!p.sample(11, false).visible());
    p.finish();

    // Frame 1: Marquee enters items 10 & 11 (rev 1 -> 2, single handoff -> None).
    // Item 10 stays settled at 1.0 (zero blink); newly swept item 11 blooms in from < 1.0.
    time(&ctx, 0.016);
    let mut p = SelectionPresence::begin(&ctx, id, 2, None);
    let s10 = p.sample(10, true);
    let s11 = p.sample(11, true);
    p.finish();
    assert!((s10.progress - 1.0).abs() < 0.001 && s10.entering);
    assert!(s11.progress > 0.05 && s11.progress < 0.95 && s11.entering);

    // Frame 2: Mid-flight reversal — marquee pulls back off item 11 (rev 2 -> 3).
    time(&ctx, 0.048);
    let mut p = SelectionPresence::begin(&ctx, id, 3, None);
    let mid_exit = p.sample(11, false);
    p.finish();
    assert!(
        mid_exit.progress > 0.1 && mid_exit.progress < 1.0 && !mid_exit.entering,
        "expected smooth exit from mid-enter, got {mid_exit:?}"
    );

    // Frame 3: After exit spring settles (~0.55s), item 11 reaches 0 and is pruned.
    time(&ctx, 0.65);
    let mut p = SelectionPresence::begin(&ctx, id, 3, None);
    let gone = p.sample(11, false);
    p.finish();
    assert!(!gone.visible());

    // Frame 4: Scrolling into an already-selected item with unchanged rev spawns settled at 1.0.
    time(&ctx, 0.70);
    let mut p = SelectionPresence::begin(&ctx, id, 3, None);
    let scrolled = p.sample(99, true);
    p.finish();
    assert!((scrolled.progress - 1.0).abs() < 0.001);

    // Reduced motion snaps enter & exit immediately.
    let reduced = context(true);
    time(&reduced, 0.0);
    let p = SelectionPresence::begin(&reduced, id, 1, None);
    p.finish();
    time(&reduced, 0.016);
    let mut p = SelectionPresence::begin(&reduced, id, 2, None);
    assert!((p.sample(5, true).progress - 1.0).abs() < 0.001);
    p.finish();
    time(&reduced, 0.032);
    let mut p = SelectionPresence::begin(&reduced, id, 3, None);
    assert!(!p.sample(5, false).visible());
    p.finish();
}

#[test]
fn bouncy_wave_overshoots_staggers_and_settles_cleanly() {
    assert_eq!(wave_spring(0.05, 0.10, Spring::Bouncy), 0.0);
    assert!(!wave_spring_settled(0.15, 0.10, Spring::Bouncy));

    let mut peak = 0.0_f32;
    for step in 1..=60 {
        let t = step as f32 * 0.01;
        let v = wave_spring(t, 0.0, Spring::Bouncy);
        peak = peak.max(v);
    }
    assert!(
        peak > 1.005 && peak < 1.025,
        "expected restrained cushion overshoot in 0.5%..2.5%, got {peak}"
    );
    let settled = wave_spring(0.80, 0.10, Spring::Bouncy);
    assert!((settled - 1.0).abs() < f32::EPSILON);
    assert!(wave_spring_settled(0.80, 0.10, Spring::Bouncy));

    let soft_peak = (1..=60)
        .map(|s| wave_spring(s as f32 * 0.01, 0.0, Spring::BouncySoft))
        .fold(0.0_f32, f32::max);
    assert!(
        soft_peak > 1.002 && soft_peak < peak,
        "expected whisper-soft overshoot below Bouncy peak, got soft_peak={soft_peak} peak={peak}"
    );

    let lut = wave_spring_lut::<32>(0.12, 0.085, Spring::Bouncy);
    for step in 0..=10 {
        let norm = step as f32 * 0.1;
        let exact = wave_spring(0.12, norm * 0.085, Spring::Bouncy);
        let approx = sample_lut(&lut, norm);
        assert!(
            (exact - approx).abs() < 0.008,
            "LUT mismatch at norm={norm}: exact={exact} approx={approx}"
        );
    }

    // Stagger ordering: earlier delay leads later delay during ramp-up.
    let lead = wave_spring(0.08, 0.0, Spring::Bouncy);
    let lag = wave_spring(0.08, 0.05, Spring::Bouncy);
    assert!(lead > lag && lag > 0.0);

    // WaveClock respects reduce_motion and motion_speed.
    let ctx = context(false);
    time(&ctx, 2.0);
    let clock = WaveClock::start(&ctx).expect("active clock");
    assert!(clock.elapsed(&ctx).unwrap() > 0.0);
    time(&ctx, 2.1);
    assert!((clock.elapsed(&ctx).unwrap() - (0.1 + 1.0 / 60.0)).abs() < 0.005);

    let reduced = context(true);
    assert!(WaveClock::start(&reduced).is_none());
    assert!(clock.elapsed(&reduced).is_none());
}

#[test]
fn keyed_fade_animates_switch_clear_reenter_and_resize_snap() {
    let ctx = context(false);
    let id = Id::new("keyed-fade-test");
    let ra = Rect::from_min_size(pos2(0., 0.), egui::vec2(50., 50.));
    let rb = Rect::from_min_size(pos2(60., 0.), egui::vec2(50., 50.));

    // Frame 0 starts empty -> marks tracker initialized.
    time(&ctx, 0.0);
    assert_eq!(
        KeyedFade::step(&ctx, id, None, true, Spring::Bouncy, Spring::Layout),
        []
    );

    // Frame 1: None -> A blooms in from < 1.0 with bouncy overshoot later.
    time(&ctx, 0.05);
    let f1 = KeyedFade::step(
        &ctx,
        id,
        Some((1, ra)),
        true,
        Spring::Bouncy,
        Spring::Layout,
    );
    assert_eq!(f1.len(), 1);
    assert!(f1[0].active && f1[0].alpha > 0.05 && f1[0].alpha < 0.95);

    // Settle A.
    time(&ctx, 0.65);
    let settled = KeyedFade::step(
        &ctx,
        id,
        Some((1, ra)),
        true,
        Spring::Bouncy,
        Spring::Layout,
    );
    assert_eq!(settled.len(), 1);
    assert!((settled[0].alpha - 1.0).abs() < 0.002);

    // Switch A -> B: A smoothly fades OUT while B pops IN (departing before active).
    time(&ctx, 0.70);
    let sw1 = KeyedFade::step(
        &ctx,
        id,
        Some((2, rb)),
        true,
        Spring::Bouncy,
        Spring::Layout,
    );
    assert_eq!(sw1.len(), 2);
    assert_eq!(sw1[0].key, 1);
    assert!(!sw1[0].active && sw1[0].alpha > 0.5 && sw1[0].alpha < 1.0);
    assert_eq!(sw1[1].key, 2);
    assert!(sw1[1].active && sw1[1].alpha > 0.05 && sw1[1].alpha < 0.95);

    // Mid-exit: A continues fading out cleanly.
    time(&ctx, 0.78);
    let sw2 = KeyedFade::step(
        &ctx,
        id,
        Some((2, rb)),
        true,
        Spring::Bouncy,
        Spring::Layout,
    );
    assert_eq!(sw2.len(), 2);
    assert!(sw2[0].alpha < sw1[0].alpha && sw2[0].alpha > 0.05);
    assert!(sw2[1].alpha > sw1[1].alpha);

    // After settle, A is pruned and only B remains.
    time(&ctx, 1.40);
    let only_b = KeyedFade::step(
        &ctx,
        id,
        Some((2, rb)),
        true,
        Spring::Bouncy,
        Spring::Layout,
    );
    assert_eq!(only_b.len(), 1);
    assert_eq!(only_b[0].key, 2);

    // Clear B -> None: B smoothly fades OUT instead of snapping off.
    time(&ctx, 1.45);
    let clearing = KeyedFade::step(&ctx, id, None, true, Spring::Bouncy, Spring::Layout);
    assert_eq!(clearing.len(), 1);
    assert!(!clearing[0].active && clearing[0].alpha > 0.5 && clearing[0].alpha < 1.0);

    // Live resize (`animate = false`) snaps immediately and drops departing ghosts.
    let snapped = KeyedFade::step(
        &ctx,
        id,
        Some((2, rb)),
        false,
        Spring::Bouncy,
        Spring::Layout,
    );
    assert_eq!(snapped.len(), 1);
    assert!(snapped[0].active && (snapped[0].alpha - 1.0).abs() < f32::EPSILON);
}

#[test]
fn fade_blur_curve_and_per_category_motion_switches_behave_accurately() {
    let mut l = Look::default();
    assert_eq!(fade_blur_radius(l, 0.0), 0.0);
    assert_eq!(fade_blur_radius(l, 1.0), 0.0);
    let mid = fade_blur_radius(l, 0.5);
    let near_end = fade_blur_radius(l, 0.9);
    assert!(mid > near_end && near_end > 0.0);

    // Higher blur curve snaps sharper faster at the same mid opacity.
    l.motion.blur.curve = 2.2;
    assert!(fade_blur_radius(l, 0.5) < mid);

    // Disabling fade blur or enabling reduce_motion zeroes blur immediately.
    l.motion.blur.enabled = false;
    assert_eq!(fade_blur_radius(l, 0.5), 0.0);
    l.motion.blur.enabled = true;
    l.reduce_motion = true;
    assert_eq!(fade_blur_radius(l, 0.5), 0.0);

    // The close transition is independent of menus and tooltips.
    let mut win_look = Look::default();
    assert!(window_dismissal(win_look).is_some());
    win_look.motion.overlays.windows = false;
    assert!(window_dismissal(win_look).is_none());

    // Spring stiffness & bounce modulate omega/zeta while preserving critically damped springs.
    let def = Look::default();
    let (def_w, def_z) = Spring::Smooth.params_for(def);
    assert_eq!((def_w, def_z), Spring::Smooth.params());
    let mut bouncy = Look::default();
    bouncy.motion.spring_stiffness = 1.5;
    bouncy.motion.spring_bounce = 0.9;
    let (b_w, b_z) = Spring::Smooth.params_for(bouncy);
    assert!(b_w > def_w && b_z < def_z);
    let (s_w, s_z) = Spring::Scroll.params_for(bouncy);
    assert!(s_w > Spring::Scroll.params().0 && (s_z - 1.0).abs() < 1e-5);

    // Per-category switches snap overlays, reveals, hover, and selection immediately when off.
    let ctx = Context::default();
    let mut off = Look::default();
    off.motion.overlays.overlays = false;
    off.motion.pages.reveals = false;
    off.motion.lists.hover_transitions = false;
    off.motion.lists.smooth_scroll = false;
    off.motion.lists.selection_glide = false;
    apply(&ctx, off, Palette::new(true, off.accent));
    time(&ctx, 1.0);
    let ov = Presence::overlay(&ctx, Id::new("ov-off"), true, Spring::Smooth, 10.);
    assert_eq!(ov.opacity, 1.0);
    assert_eq!(ov.blur_radius, 0.0);
    let rv = Presence::reveal(&ctx, Id::new("rv-off"), true, Spring::Layout, 6.);
    assert_eq!(rv.progress, 1.0);
    assert_eq!(ScalarTrack::hover(&ctx, Id::new("hov-off"), true), 1.0);

    // Normalize clamps out-of-range and non-finite hand-edited values safely.
    let mut dirty = crate::tokens::MotionSettings {
        spring_stiffness: f32::NAN,
        ..Default::default()
    };
    dirty.blur.radius = 999.0;
    dirty.overlays.tooltip_delay = -5.0;
    dirty.normalize();
    assert!((dirty.spring_stiffness - 1.0).abs() < 1e-5);
    assert!((dirty.blur.radius - 24.0).abs() < 1e-5);
    assert!(dirty.overlays.tooltip_delay.abs() < 1e-5);
}

#[test]
fn crossfade_and_overlays_blur_only_on_fade_out() {
    let ctx = Context::default();
    let look = Look::default();
    apply(&ctx, look, Palette::new(false, look.accent));
    let overlay_id = Id::new("ov-dir");
    time(&ctx, 1.0);
    let (clock, travel) = Crossfade::page(
        &ctx,
        PageChange::between(0, 1).unwrap(),
        egui::vec2(1000., 0.),
    );
    let e0 = clock.enter(&ctx, travel.x);
    let d0 = clock.depart(&ctx, 1., -travel.x);
    assert!((e0.opacity + d0.opacity - 1.0).abs() < 1e-4);
    assert_eq!(e0.blur_radius, 0.0);

    // Sample mid-transition: entering stays razor-sharp (blur == 0), departing melts into blur.
    for dt in [0.09, 0.15] {
        time(&ctx, 1.0 + dt);
        let e = clock.enter(&ctx, travel.x);
        let d = clock.depart(&ctx, 1., -travel.x);
        assert!(
            (e.opacity + d.opacity - 1.0).abs() < 1e-4,
            "dt={dt}: opacity sum {} != 1.0",
            e.opacity + d.opacity
        );
        assert_eq!(e.blur_radius, 0.0, "dt={dt}: fade-in must never blur");
        assert!(
            d.blur_radius >= 3.0,
            "dt={dt}: expected visible optical blur on departing frame, got {}",
            d.blur_radius
        );
    }

    // Overlays / popups: fade-in has 0 blur, fade-out blurs smoothly.
    time(&ctx, 2.0);
    let _ = Presence::overlay(&ctx, overlay_id, true, Spring::Smooth, -8.0);
    time(&ctx, 2.04);
    let ov_in = Presence::overlay(&ctx, overlay_id, true, Spring::Smooth, -8.0);
    assert!(ov_in.opacity > 0.0 && ov_in.opacity < 1.0);
    assert_eq!(ov_in.blur_radius, 0.0, "overlay fade-in must stay crisp");
    time(&ctx, 3.0);
    let _ = Presence::overlay(&ctx, overlay_id, true, Spring::Smooth, -8.0);
    let mut ov_out = Presence::overlay(&ctx, overlay_id, false, Spring::Smooth, -8.0);
    for step in 1..=3 {
        time(&ctx, 3.0 + f64::from(step) * 0.04);
        ov_out = Presence::overlay(&ctx, overlay_id, false, Spring::Smooth, -8.0);
    }
    assert!(
        ov_out.alive && ov_out.blur_radius > 2.0,
        "overlay fade-out must blur: {ov_out:?}"
    );

    time(&ctx, 4.0);
    let e_done = clock.enter(&ctx, travel.x);
    let d_done = clock.depart(&ctx, 1., -travel.x);
    assert_eq!(e_done.opacity, 1.0);
    assert_eq!(e_done.blur_radius, 0.0);
    assert!(!d_done.alive);
}

#[test]
fn replacing_text_never_double_exposes_different_labels() {
    for n in 0_u16..=100 {
        let progress = f32::from(n) / 100.;
        let old = super::replacement_alpha(progress, false);
        let new = super::replacement_alpha(progress, true);
        assert!((0.0..=1.).contains(&old) && (0.0..=1.).contains(&new));
        assert!(old * new < f32::EPSILON);
    }
    assert!(super::replacement_alpha(0., false) > 0.999);
    assert!(super::replacement_alpha(1., true) > 0.999);
}

#[test]
fn display_sample_matches_the_existing_frame_marker_and_opacity_curves() {
    let a = Rect::from_min_size(pos2(640., 338.), egui::vec2(500., 82.));
    let b = Rect::from_min_size(pos2(256., 224.), egui::vec2(360., 491.));
    for speed in [0.5, 1., 1.5, 2.] {
        for duration in [DurationPreset::Normal, DurationPreset::Smooth] {
            let look = Look {
                motion_speed: speed,
                ..Look::default()
            };
            let ctx = Context::default();
            apply(&ctx, look, Palette::new(false, look.accent));
            time(&ctx, 10.);
            let key = Id::new("rect");
            let mut native = DisplayRect::fixed(a);
            let phase = Phase::start(10., duration, look);
            native.retarget(10., b, phase);
            assert_eq!(RectTrack::sample(&ctx, key, a, false, duration), a);
            assert_eq!(RectTrack::sample(&ctx, key, b, true, duration), a);
            let fade = |ctx: &Context| {
                ScalarTrack::sample_from(
                    ctx,
                    key.with("alpha"),
                    0.,
                    1.,
                    duration,
                    Easing::EaseInOut,
                )
            };
            assert!(fade(&ctx).abs() < f32::EPSILON);
            for frame in 0..=98 {
                let t = 10. + f64::from(frame) / 120.;
                time(&ctx, t);
                let ours = native.sample(t);
                let expected = RectTrack::sample(&ctx, key, b, true, duration);
                assert!((ours.min - expected.min).length() < 0.01);
                assert!((ours.max - expected.max).length() < 0.01);
                assert!((fade(&ctx) - phase.value(t, Easing::EaseInOut)).abs() < 0.0001);
            }
            assert_eq!(native.sample(native.end()), b);
        }
    }
}

#[test]
fn display_reverses_without_restarting_unchanged_targets_and_snaps_after_sleep() {
    let a = Rect::from_min_size(pos2(20., 30.), egui::vec2(260., 60.));
    let b = a.translate(egui::vec2(300., 300.));
    let mut native = DisplayRect::fixed(a);
    let phase = |time| Phase::start(time, DurationPreset::Normal, Look::default());
    native.retarget(1., b, phase(1.));
    let mid = native.sample(1.06);
    assert!(mid != a && mid != b);
    native.retarget(1.06, b, phase(1.06));
    assert_eq!(native.end().to_bits(), phase(1.).end().to_bits());
    native.retarget(1.06, a, phase(1.06));
    assert_eq!(native.sample(1.06), mid);
    assert_eq!(native.sample(9100.), a);
    native.retarget(
        9200.,
        b,
        Phase::start(
            9200.,
            DurationPreset::Smooth,
            Look {
                reduce_motion: true,
                ..Look::default()
            },
        ),
    );
    assert_eq!(native.sample(9200.), b);
}

#[test]
fn frame_rate_changes_neither_the_easing_nor_completion_time() {
    let a = Rect::from_min_size(pos2(20., 40.), egui::vec2(360., 357.));
    let b = Rect::from_min_size(pos2(-256., 185.), egui::vec2(360., 491.));
    for rate in [60, 120, 144, 160, 240, 300, 360] {
        let start = 63259.5;
        let movement = Phase::start(start, DurationPreset::Smooth, Look::default());
        let fade = Phase::start(start, DurationPreset::Normal, Look::default());
        let mut r = DisplayRect::fixed(a);
        r.retarget(start, b, movement);
        let mut last = a;
        let mut alpha = 0.;
        for i in 0..=rate / 2 {
            let t = start + f64::from(i) / f64::from(rate);
            let current = r.sample(t);
            let opacity = fade.value(t, Easing::EaseInOut);
            assert!(current.left() <= last.left() && current.top() >= last.top());
            assert!(opacity >= alpha && opacity <= 1.);
            if t >= movement.end() {
                assert_eq!(current, b);
            }
            if t >= fade.end() {
                assert!((1. - opacity).abs() < f32::EPSILON);
            }
            last = current;
            alpha = opacity;
        }
        assert_eq!(last, b);
    }
    let mut track = DisplayRect::fixed(a);
    let segment = Phase::start(0., DurationPreset::Smooth, Look::default());
    track.retarget(0., b, segment);
    let mut t = 0.;
    for (frames, rate) in [(12, 120.), (16, 160.), (30, 300.)] {
        for _ in 0..frames {
            t += 1. / rate;
            let sampled = track.sample(t);
            track.retarget(
                t,
                b,
                Phase::start(t, DurationPreset::Smooth, Look::default()),
            );
            assert_eq!(track.sample(t), sampled);
        }
    }
    assert!((t - 0.30).abs() < 1e-6);
    assert_eq!(track.end().to_bits(), segment.end().to_bits());
    assert_eq!(track.sample(0.35), b);
}

#[test]
fn reversing_the_card_preserves_opacity_and_finishes_the_existing_flight() {
    let look = Look::default();
    let fade = Phase::start(1., DurationPreset::Normal, look);
    for step in 0..=100 {
        let now = 1. + (fade.end() - 1.) * f64::from(step) * 0.01;
        let reverse = fade.reversed(now);
        let forward = fade.value(now, Easing::EaseInOut);
        let backward = reverse.value(now, Easing::EaseInOut);
        assert!((forward + backward - 1.).abs() < 0.0001);
        assert!(
            (replacement_alpha(forward, false) - replacement_alpha(backward, true)).abs() < 0.0001
        );
        assert!((reverse.end() - now - (now - 1.)).abs() < 1e-9);
    }
    let mut flight = DisplayRect::fixed(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(500., 82.),
    ));
    flight.retarget(
        1.,
        flight.target.translate(egui::vec2(114., 190.)),
        Phase::start(1., DurationPreset::Smooth, look),
    );
    let mut alpha = 1.;
    for i in 0..=102 {
        let next = flight.handoff_opacity(1. + f64::from(i) / 300.);
        assert!(next <= alpha);
        alpha = next;
    }
    assert!(flight.handoff_opacity(flight.end()) < f32::EPSILON);
}

#[test]
fn a_panel_morph_keeps_clear_rows_visible_without_double_painting_text() {
    let center = Rect::from_center_size(pos2(150., 180.), egui::vec2(280., 28.));
    let above = center.translate(egui::vec2(0., -110.));
    let below = center.translate(egui::vec2(0., 110.));
    for i in 0..=100 {
        let progress = i as f32 / 100.;
        let alpha = |row| progress * handoff_row_alpha(progress, 360., 82., row);
        let card = replacement_alpha(progress, false);
        assert!(alpha(center) * card < f32::EPSILON);
        assert!((alpha(above) - progress).abs() < f32::EPSILON);
        assert!((alpha(below) - progress).abs() < f32::EPSILON);
        assert!(card + alpha(above) >= 0.5);
    }
}

#[test]
fn list_overlay_blurs_both_directions_and_reversals_preserve_the_sample() {
    for rate in [60, 120, 160, 300] {
        let ctx = context(false);
        let id = Id::new("menu");
        time(&ctx, 0.);
        let mut last = 0.;
        for step in 0..=rate {
            time(&ctx, f64::from(step) / f64::from(rate));
            let frame = popup_frame(&ctx, id, true, true);
            assert!(frame.opacity >= last && frame.progress >= frame.opacity - 0.001);
            if step == 1 {
                assert!(frame.blur_radius > 0. && frame.scale < 1. && frame.slide_y > 0.);
            }
            last = frame.opacity;
        }
        assert_eq!(last.to_bits(), 1f32.to_bits());
        let end = popup_frame(&ctx, id, false, true);
        assert_eq!(end.opacity.to_bits(), last.to_bits());
        time(&ctx, 1.06);
        let mid = popup_frame(&ctx, id, false, true);
        assert!(mid.blur_radius > 0. && mid.opacity > 0. && mid.opacity < 1.);
        let back = popup_frame(&ctx, id, true, true);
        assert_eq!(mid.opacity.to_bits(), back.opacity.to_bits());
        let mut look = crate::tokens::look(&ctx);
        look.motion.blur.enabled = false;
        apply(&ctx, look, Palette::new(false, look.accent));
        time(&ctx, 1.07);
        let sharp = popup_frame(&ctx, id, true, true);
        assert_eq!(sharp.blur_radius.to_bits(), 0f32.to_bits());
        assert!(sharp.opacity > back.opacity && sharp.opacity < 1.);
    }
}

#[test]
fn page_reversals_preserve_pose_then_clear_blur_and_decelerate() {
    let ctx = context(false);
    for hz in [60, 120, 160, 300] {
        time(&ctx, 1.);
        let (mut clock, _) = Crossfade::page(
            &ctx,
            PageChange::between(0, 1).unwrap(),
            egui::vec2(640., 0.),
        );
        let mut now = 1.;
        for gap in [0.155, 0.045, 0.067, 0.075, 0.033] {
            now += gap;
            time(&ctx, now);
            let out = clock.depart(&ctx, 1., 1.);
            let inside = clock.enter(&ctx, 1.);
            clock = clock.reverse(&ctx);
            let same = |a: PresenceFrame, b: PresenceFrame| {
                assert!((a.opacity - b.opacity).abs() < 0.0001);
                assert!((a.slide_y - b.slide_y).abs() < 0.0001);
                assert!((a.blur_radius - b.blur_radius).abs() < 0.0001);
            };
            same(clock.enter(&ctx, 1.), out);
            same(clock.depart(&ctx, 1., 1.), inside);
            let mut last = clock.enter(&ctx, 1.);
            let until = clock.phase.end().min(now + 0.032);
            let mut t = now + 1. / f64::from(hz);
            while t < until {
                time(&ctx, t);
                let sample = clock.enter(&ctx, 1.);
                assert!(sample.opacity >= last.opacity && sample.slide_y <= last.slide_y);
                assert!(sample.blur_radius <= last.blur_radius);
                assert!((sample.opacity + clock.depart(&ctx, 1., 1.).opacity - 1.).abs() < 0.0001);
                last = sample;
                t += 1. / f64::from(hz);
            }
        }
        time(&ctx, now + clock.phase.span * 0.51);
        let mid = clock.enter(&ctx, 1.);
        assert!(mid.opacity >= 0.75 && mid.slide_y < 0.1 && mid.blur_radius.abs() < 0.01);
        time(&ctx, now + 0.221);
        let end = clock.enter(&ctx, 1.);
        assert_eq!((end.opacity, end.slide_y, end.blur_radius), (1., 0., 0.));
    }
}
