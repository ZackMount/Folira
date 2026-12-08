use crate::{
    motion::ScalarTrack,
    text,
    tokens::{Radius, TextRole, mix, palette},
};
use egui::{Align, Context, CursorIcon, Rect, Response, Sense, StrokeKind, Ui, pos2, vec2};

const KEY_HEIGHT: f32 = 20.;
const KEY_RADIUS: f32 = 5.;
const KEY_GAP: f32 = 3.;
const SEP_GAP: f32 = 6.;

enum Token<'a> {
    Cap(&'a str),
    Separator,
}

fn display_key(raw: &str) -> &str {
    match raw {
        "Enter" => "↩",
        "Backspace" => "⌫",
        "Escape" | "Esc" => "⎋",
        "Tab" => "⇥",
        "ArrowUp" => "↑",
        "ArrowDown" => "↓",
        "ArrowLeft" => "←",
        "ArrowRight" => "→",
        "Home" => "↖",
        "End" => "↘",
        "PageUp" => "⇞",
        "PageDown" => "⇟",
        other => other,
    }
}

fn parse_tokens(hint: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let trimmed = hint.trim();
    if trimmed.is_empty() {
        return out;
    }
    for (idx, part) in trimmed.split(" / ").enumerate() {
        if idx > 0 {
            out.push(Token::Separator);
        }
        let mut rest = part.trim();
        while let Some(ch) = rest.chars().next() {
            if matches!(ch, '⌘' | '⇧' | '⌥' | '⌃') {
                let len = ch.len_utf8();
                out.push(Token::Cap(&rest[..len]));
                rest = &rest[len..];
            } else {
                break;
            }
        }
        if !rest.is_empty() {
            out.push(Token::Cap(display_key(rest)));
        }
    }
    out
}

fn key_height(ctx: &Context) -> f32 {
    (text::line_height(ctx, TextRole::Caption, false).ceil() + 4.).max(KEY_HEIGHT)
}

fn cap_width(ctx: &Context, label: &str) -> f32 {
    let w = text::measure_line(ctx, label, TextRole::Caption, false)
        .width_pt
        .ceil();
    (w + 10.).max(key_height(ctx))
}

#[must_use]
pub fn measure_shortcut_keys(ctx: &Context, hint: &str) -> f32 {
    let tokens = parse_tokens(hint);
    if tokens.is_empty() {
        return 0.;
    }
    let mut total = 0_f32;
    for (idx, token) in tokens.iter().enumerate() {
        if idx > 0 {
            total += match token {
                Token::Separator => SEP_GAP,
                Token::Cap(_) if matches!(tokens[idx - 1], Token::Separator) => SEP_GAP,
                Token::Cap(_) => KEY_GAP,
            };
        }
        total += match token {
            Token::Cap(k) => cap_width(ctx, k),
            Token::Separator => text::measure_line(ctx, "/", TextRole::Caption, false)
                .width_pt
                .ceil(),
        };
    }
    total
}

pub fn shortcut_keys_at(ui: &Ui, rect: Rect, hint: &str) {
    let ctx = ui.ctx();
    let tokens = parse_tokens(hint);
    if tokens.is_empty() {
        return;
    }
    let p = palette(ctx);
    let paint = ui.painter_at(rect.expand(1.));
    let fill = if p.dark {
        mix(p.surface0, p.base, 0.35)
    } else {
        p.elevated_control
    };
    let border = if p.dark { p.surface1 } else { p.surface0 };
    let bottom_edge = if p.dark {
        p.crust.gamma_multiply(0.8)
    } else {
        p.surface1.gamma_multiply(0.85)
    };
    let key_h = key_height(ctx);
    let mut x = rect.left();
    for (idx, token) in tokens.iter().enumerate() {
        if idx > 0 {
            x += match token {
                Token::Separator => SEP_GAP,
                Token::Cap(_) if matches!(tokens[idx - 1], Token::Separator) => SEP_GAP,
                Token::Cap(_) => KEY_GAP,
            };
        }
        match token {
            Token::Separator => {
                let w = text::measure_line(ctx, "/", TextRole::Caption, false)
                    .width_pt
                    .ceil();
                let sep_r =
                    Rect::from_center_size(pos2(x + w * 0.5, rect.center().y), vec2(w + 2., key_h));
                text::paint_line(
                    &paint,
                    sep_r,
                    Align::Center,
                    "/",
                    TextRole::Caption,
                    false,
                    p.overlay,
                );
                x += w;
            }
            Token::Cap(label) => {
                let w = cap_width(ctx, label);
                let cap =
                    Rect::from_center_size(pos2(x + w * 0.5, rect.center().y), vec2(w, key_h));
                paint.rect_filled(cap.translate(vec2(0., 1.)), KEY_RADIUS, bottom_edge);
                paint.rect(cap, KEY_RADIUS, fill, (1., border), StrokeKind::Inside);
                text::paint_line(
                    &paint,
                    cap,
                    Align::Center,
                    label,
                    TextRole::Caption,
                    false,
                    p.text,
                );
                x += w;
            }
        }
    }
}

pub fn shortcut_keys(ui: &mut Ui, hint: &str) {
    let w = measure_shortcut_keys(ui.ctx(), hint);
    if w <= 0. {
        return;
    }
    let h = key_height(ui.ctx()) + 2.;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    shortcut_keys_at(ui, rect, hint);
}

/// Interactive macOS shortcut keycap recorder button used in Preferences -> Shortcuts.
pub fn shortcut_recorder(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    hint: &str,
    recording: bool,
    record_prompt: &str,
    unset_label: &str,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let content_w = if recording {
        text::measure_line(&ctx, record_prompt, TextRole::Caption, true)
            .width_pt
            .ceil()
            + 20.
    } else if hint.is_empty() {
        text::measure_line(&ctx, unset_label, TextRole::Caption, false)
            .width_pt
            .ceil()
            + 20.
    } else {
        measure_shortcut_keys(&ctx, hint) + 16.
    };
    let key_h = key_height(&ctx);
    let rec_h = (key_h + 6.).max(26.);
    let w = content_w.max(96.);
    let (rect, res) = ui.allocate_exact_size(vec2(w, rec_h), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let id = ui.id().with(id_salt);
    let hover = ScalarTrack::hover(&ctx, id.with("hover"), res.hovered());
    let active = ScalarTrack::hover(&ctx, id.with("rec"), recording);
    let paint = ui.painter_at(rect.expand(1.));
    let idle_bg = mix(p.mantle, p.surface0, hover * 0.65);
    let rec_bg = p.accent[0].gamma_multiply(if p.dark { 0.18 } else { 0.12 });
    let bg = mix(idle_bg, rec_bg, active);
    let edge = mix(mix(p.surface0, p.surface1, hover), p.accent[0], active);
    paint.rect(
        rect.shrink(0.5),
        Radius::CONTROL,
        bg,
        (1. + 0.5 * active, edge),
        StrokeKind::Inside,
    );
    if recording {
        text::paint_line(
            &paint,
            rect,
            Align::Center,
            record_prompt,
            TextRole::Caption,
            true,
            p.accent[0],
        );
    } else if hint.is_empty() {
        text::paint_line(
            &paint,
            rect,
            Align::Center,
            unset_label,
            TextRole::Caption,
            false,
            p.overlay,
        );
    } else {
        let keys_w = measure_shortcut_keys(&ctx, hint);
        let keys_rect = Rect::from_center_size(rect.center(), vec2(keys_w, key_h));
        shortcut_keys_at(ui, keys_rect, hint);
    }
    res
}
