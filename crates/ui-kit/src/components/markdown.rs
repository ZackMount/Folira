use crate::{
    text,
    tokens::{Space, TextRole, palette},
};
use egui::{Align, Color32, CursorIcon, Rect, Sense, StrokeKind, Ui, pos2, vec2};

mod parse;

pub use parse::{MarkdownBlock, MarkdownSpan, parse_markdown};

#[derive(Clone, PartialEq, Eq)]
enum RunStyle {
    Plain,
    Bold,
    Italic,
    Code,
    Link(String),
}

struct Token {
    text: String,
    style: RunStyle,
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xAC00..=0xD7AF | 0xFF00..=0xFFEF
    )
}

fn tokenize_spans(spans: &[MarkdownSpan]) -> Vec<Token> {
    let mut tokens = Vec::new();
    for span in spans {
        match span {
            MarkdownSpan::Code(code) => tokens.push(Token {
                text: code.clone(),
                style: RunStyle::Code,
            }),
            MarkdownSpan::Text(s) => split_wrappable(s, &RunStyle::Plain, &mut tokens),
            MarkdownSpan::Bold(s) => split_wrappable(s, &RunStyle::Bold, &mut tokens),
            MarkdownSpan::Italic(s) => split_wrappable(s, &RunStyle::Italic, &mut tokens),
            MarkdownSpan::Link { label, url } => {
                split_wrappable(label, &RunStyle::Link(url.clone()), &mut tokens);
            }
        }
    }
    tokens
}

fn split_wrappable(text: &str, style: &RunStyle, out: &mut Vec<Token>) {
    let mut cur = String::new();
    for ch in text.chars() {
        if ch == ' ' {
            cur.push(ch);
            out.push(Token {
                text: std::mem::take(&mut cur),
                style: style.clone(),
            });
        } else if is_cjk(ch) {
            if !cur.is_empty() {
                out.push(Token {
                    text: std::mem::take(&mut cur),
                    style: style.clone(),
                });
            }
            out.push(Token {
                text: ch.to_string(),
                style: style.clone(),
            });
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(Token {
            text: cur,
            style: style.clone(),
        });
    }
}

struct PlacedRun {
    text: String,
    style: RunStyle,
    width: f32,
}

const CODE_PAD_X: f32 = 4.5;

fn measure_token(ctx: &egui::Context, tok: &Token, base_strong: bool, max_width: f32) -> f32 {
    match &tok.style {
        RunStyle::Code => (text::measure_line(ctx, &tok.text, TextRole::MonoSmall, false)
            .width_pt
            .ceil()
            + CODE_PAD_X * 2.)
            .min(max_width),
        RunStyle::Bold => text::measure_line(ctx, &tok.text, TextRole::Body, true).width_pt,
        RunStyle::Plain | RunStyle::Italic | RunStyle::Link(_) => {
            text::measure_line(ctx, &tok.text, TextRole::Body, base_strong).width_pt
        }
    }
}

fn layout_lines(
    ctx: &egui::Context,
    spans: &[MarkdownSpan],
    max_width: f32,
    base_strong: bool,
) -> Vec<Vec<PlacedRun>> {
    let tokens = tokenize_spans(spans);
    let mut lines: Vec<Vec<PlacedRun>> = Vec::new();
    let mut cur_line: Vec<PlacedRun> = Vec::new();
    let mut cur_w = 0.0_f32;

    for mut tok in tokens {
        if cur_line.is_empty() {
            let lead = tok.text.len() - tok.text.trim_start_matches(' ').len();
            if lead == tok.text.len() {
                continue;
            }
            if lead > 0 {
                tok.text.drain(..lead);
            }
        }
        let w = measure_token(ctx, &tok, base_strong, max_width);
        if !cur_line.is_empty() && cur_w + w > max_width {
            lines.push(coalesce_line(ctx, cur_line, base_strong, max_width));
            cur_line = Vec::new();
            cur_w = 0.0;
            let lead = tok.text.len() - tok.text.trim_start_matches(' ').len();
            if lead == tok.text.len() {
                continue;
            }
            if lead > 0 {
                tok.text.drain(..lead);
            }
        }
        let w = measure_token(ctx, &tok, base_strong, max_width);
        cur_w += w;
        cur_line.push(PlacedRun {
            text: tok.text,
            style: tok.style,
            width: w,
        });
    }
    if !cur_line.is_empty() {
        lines.push(coalesce_line(ctx, cur_line, base_strong, max_width));
    }
    lines
}

fn coalesce_line(
    ctx: &egui::Context,
    runs: Vec<PlacedRun>,
    base_strong: bool,
    max_width: f32,
) -> Vec<PlacedRun> {
    let mut merged: Vec<PlacedRun> = Vec::with_capacity(runs.len());
    for run in runs {
        if run.style != RunStyle::Code
            && let Some(prev) = merged.last_mut()
            && prev.style == run.style
        {
            prev.text.push_str(&run.text);
            continue;
        }
        merged.push(run);
    }
    if let Some(last) = merged.last_mut()
        && last.style != RunStyle::Code
    {
        let trimmed = last.text.trim_end_matches(' ');
        if trimmed.len() != last.text.len() {
            last.text.truncate(trimmed.len());
        }
    }
    merged.retain(|r| !r.text.is_empty());
    for run in &mut merged {
        run.width = match &run.style {
            RunStyle::Code => (text::measure_line(ctx, &run.text, TextRole::MonoSmall, false)
                .width_pt
                .ceil()
                + CODE_PAD_X * 2.)
                .min(max_width),
            RunStyle::Bold => text::measure_line(ctx, &run.text, TextRole::Body, true).width_pt,
            RunStyle::Plain | RunStyle::Italic | RunStyle::Link(_) => {
                text::measure_line(ctx, &run.text, TextRole::Body, base_strong).width_pt
            }
        };
    }
    merged
}

#[derive(Clone, Copy)]
struct LineMetrics {
    line_top: f32,
    line_h: f32,
    baseline_y: f32,
    cap_height: f32,
    descent: f32,
    base_strong: bool,
    base_color: Color32,
}

fn paint_run(
    ui: &mut Ui,
    paint: &egui::Painter,
    run_id: egui::Id,
    run: &PlacedRun,
    run_rect: Rect,
    m: LineMetrics,
) -> Option<String> {
    let p = palette(ui.ctx());
    match &run.style {
        RunStyle::Code => {
            let pill_top = (m.baseline_y - m.cap_height - 2.5).max(m.line_top);
            let pill_bot = (m.baseline_y + m.descent.min(3.5) + 1.5).min(m.line_top + m.line_h);
            let pill_rect = Rect::from_min_max(
                pos2(run_rect.left(), pill_top),
                pos2(run_rect.right(), pill_bot),
            );
            paint.rect(
                pill_rect,
                4.0,
                p.surface0.gamma_multiply(if p.dark { 0.88 } else { 0.72 }),
                (1.0, p.surface1.gamma_multiply(0.55)),
                StrokeKind::Inside,
            );
            let inner = Rect::from_min_max(
                pos2(run_rect.left() + CODE_PAD_X, m.line_top),
                pos2(
                    (run_rect.right() - CODE_PAD_X).max(run_rect.left() + CODE_PAD_X + 1.0),
                    m.line_top + m.line_h,
                ),
            );
            text::paint_on_baseline(
                paint,
                inner,
                Align::Min,
                &run.text,
                text::BaselineSpec {
                    baseline_y: m.baseline_y,
                    role: TextRole::MonoSmall,
                    strong: false,
                    color: p.text,
                    truncate: true,
                },
            );
            None
        }
        RunStyle::Bold => {
            text::paint_on_baseline(
                paint,
                run_rect,
                Align::Min,
                &run.text,
                text::BaselineSpec {
                    baseline_y: m.baseline_y,
                    role: TextRole::Body,
                    strong: true,
                    color: m.base_color,
                    truncate: false,
                },
            );
            None
        }
        RunStyle::Plain | RunStyle::Italic => {
            text::paint_on_baseline(
                paint,
                run_rect,
                Align::Min,
                &run.text,
                text::BaselineSpec {
                    baseline_y: m.baseline_y,
                    role: TextRole::Body,
                    strong: m.base_strong,
                    color: m.base_color,
                    truncate: false,
                },
            );
            None
        }
        RunStyle::Link(url) => {
            let link_res = ui
                .interact(run_rect, run_id, Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            text::paint_on_baseline(
                paint,
                run_rect,
                Align::Min,
                &run.text,
                text::BaselineSpec {
                    baseline_y: m.baseline_y,
                    role: TextRole::Body,
                    strong: m.base_strong,
                    color: p.accent[0],
                    truncate: false,
                },
            );
            if link_res.hovered() {
                let uy = m.baseline_y + 2.0;
                paint.line_segment(
                    [pos2(run_rect.left(), uy), pos2(run_rect.right(), uy)],
                    (1.0, p.accent[0].gamma_multiply(0.8)),
                );
            }
            (link_res.clicked() && url.starts_with("https://")).then(|| url.clone())
        }
    }
}

/// Paint rich inline Markdown spans wrapped cleanly to `max_width` on shared CoreText baselines.
/// Returns `(first_line_cap_center_y, clicked_url)`.
fn paint_rich_spans(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    spans: &[MarkdownSpan],
    max_width: f32,
    base_strong: bool,
    base_color: Color32,
) -> (f32, Option<String>) {
    let ctx = ui.ctx().clone();
    let max_w = max_width.max(48.);
    let lines = layout_lines(&ctx, spans, max_w, base_strong);
    let bm = text::role_metrics(&ctx, TextRole::Body, base_strong);
    let line_h = bm.line_height.max(18.0);
    let line_gap = 2.0_f32;
    let row_step = line_h + line_gap;
    let count = lines.len().max(1);
    let total_h = count as f32 * line_h + (count - 1) as f32 * line_gap;
    let (rect, _) = ui.allocate_exact_size(vec2(max_w, total_h), Sense::hover());
    let scale = ctx.pixels_per_point().max(1.0);
    let paint = ui.painter_at(rect.expand(1.0));
    let mut clicked_url = None;
    let base_id = ui.id().with(id_salt);
    let first_baseline =
        ((rect.top() + bm.ascent + (line_h - bm.line_height) * 0.5) * scale).round() / scale;
    let first_cap_center_y = first_baseline - bm.cap_height * 0.5;

    for (line_idx, line) in lines.iter().enumerate() {
        let line_top = rect.top() + line_idx as f32 * row_step;
        let baseline_y =
            ((line_top + bm.ascent + (line_h - bm.line_height) * 0.5) * scale).round() / scale;
        let m = LineMetrics {
            line_top,
            line_h,
            baseline_y,
            cap_height: bm.cap_height,
            descent: bm.descent,
            base_strong,
            base_color,
        };
        let mut x = rect.left();
        for (run_idx, run) in line.iter().enumerate() {
            let avail = (rect.right() - x).max(1.0);
            let run_w = run.width.min(avail);
            let run_rect = Rect::from_min_size(pos2(x, line_top), vec2(run_w, line_h));
            if let Some(url) = paint_run(
                ui,
                &paint,
                base_id.with((line_idx, run_idx)),
                run,
                run_rect,
                m,
            ) {
                clicked_url = Some(url);
            }
            x += run_w;
        }
    }
    (first_cap_center_y, clicked_url)
}

/// Render parsed lightweight Markdown blocks using native CoreText typography and inline code pills.
/// Returns `Some(url)` if the user clicked an `https://` Markdown link.
pub fn markdown_blocks(ui: &mut Ui, blocks: &[MarkdownBlock]) -> Option<String> {
    let p = palette(ui.ctx());
    let width = ui.available_width().min(ui.max_rect().width()).max(64.);
    let mut clicked = None;
    ui.spacing_mut().item_spacing.y = 6.0;

    for (idx, block) in blocks.iter().enumerate() {
        match block {
            MarkdownBlock::Heading { spans, .. } => {
                if idx > 0 {
                    ui.add_space(4.0);
                }
                let (_, url) = paint_rich_spans(ui, ("md-h", idx), spans, width, true, p.text);
                if url.is_some() {
                    clicked = url;
                }
            }
            MarkdownBlock::Bullet(spans) => {
                let gutter = 8.0 + Space::SM;
                let text_w = (width - gutter).max(48.);
                let res = ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::SM;
                    let (dot_r, _) = ui.allocate_exact_size(vec2(8.0, 1.0), Sense::hover());
                    let (cap_y, url) =
                        paint_rich_spans(ui, ("md-b", idx), spans, text_w, false, p.text);
                    ui.painter()
                        .circle_filled(pos2(dot_r.center().x, cap_y), 2.5, p.accent[0]);
                    url
                });
                if res.inner.is_some() {
                    clicked = res.inner;
                }
            }
            MarkdownBlock::Numbered { marker, spans } => {
                let marker_w = text::measure_line(ui.ctx(), marker, TextRole::MonoSmall, false)
                    .width_pt
                    .ceil()
                    .max(16.0);
                let gutter = marker_w + Space::SM;
                let text_w = (width - gutter).max(48.);
                let bm = text::role_metrics(ui.ctx(), TextRole::Body, false);
                let line_h = bm.line_height.max(18.0);
                let scale = ui.ctx().pixels_per_point().max(1.0);
                let res = ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::SM;
                    let (num_r, _) = ui.allocate_exact_size(vec2(marker_w, line_h), Sense::hover());
                    let baseline_y = ((num_r.top() + bm.ascent + (line_h - bm.line_height) * 0.5)
                        * scale)
                        .round()
                        / scale;
                    text::paint_on_baseline(
                        ui.painter(),
                        num_r,
                        Align::Max,
                        marker,
                        text::BaselineSpec {
                            baseline_y,
                            role: TextRole::MonoSmall,
                            strong: false,
                            color: p.subtext,
                            truncate: false,
                        },
                    );
                    let (_, url) =
                        paint_rich_spans(ui, ("md-n", idx), spans, text_w, false, p.text);
                    url
                });
                if res.inner.is_some() {
                    clicked = res.inner;
                }
            }
            MarkdownBlock::Paragraph(spans) => {
                let (_, url) = paint_rich_spans(ui, ("md-p", idx), spans, width, false, p.text);
                if url.is_some() {
                    clicked = url;
                }
            }
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::{MarkdownBlock, MarkdownSpan, markdown_blocks, parse_markdown};
    use crate::tokens;
    use egui::{Rect, vec2};

    #[test]
    fn parse_markdown_handles_headings_bullets_code_bold_links_and_strips_boilerplate() {
        let raw = "\n### Highlights\n- Faster `Cmd+A` selection with **instant** response\n* See [Release](https://github.com/ZackMount/Folira)\n1. Smooth animations\n---\n**Full Changelog**: https://github.com/ZackMount/Folira/compare/v0.1.4...v0.1.5\n";
        let blocks = parse_markdown(raw);
        assert_eq!(
            blocks,
            vec![
                MarkdownBlock::Heading {
                    level: 3,
                    spans: vec![MarkdownSpan::Text("Highlights".into())],
                },
                MarkdownBlock::Bullet(vec![
                    MarkdownSpan::Text("Faster ".into()),
                    MarkdownSpan::Code("Cmd+A".into()),
                    MarkdownSpan::Text(" selection with ".into()),
                    MarkdownSpan::Bold("instant".into()),
                    MarkdownSpan::Text(" response".into()),
                ]),
                MarkdownBlock::Bullet(vec![
                    MarkdownSpan::Text("See ".into()),
                    MarkdownSpan::Link {
                        label: "Release".into(),
                        url: "https://github.com/ZackMount/Folira".into(),
                    },
                ]),
                MarkdownBlock::Numbered {
                    marker: "1.".into(),
                    spans: vec![MarkdownSpan::Text("Smooth animations".into())],
                },
            ]
        );
    }

    #[test]
    fn markdown_blocks_renders_without_raw_backticks_or_width_overflow() {
        let ctx = egui::Context::default();
        let p = tokens::Palette::new(true, tokens::Accent::Aurora);
        tokens::apply(&ctx, tokens::Look::default(), p);
        let blocks = parse_markdown(
            "### 更新内容\n- 支持 `Cmd+A` 无限全选与 **框选** 拖拽\n- 修复 `Control+drag` 拖拽文件问题",
        );

        crate::text::begin_capture(&ctx);
        let mut used_w = 0.0_f32;
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(420., 400.))),
                ..egui::RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        ui.allocate_ui(vec2(340., 380.), |ui| {
                            let r = ui.scope(|ui| {
                                let _ = markdown_blocks(ui, &blocks);
                            });
                            used_w = r.response.rect.width();
                        });
                    });
            },
        );
        let captured = crate::text::take_captured(&ctx).join(" ");
        assert!(used_w <= 341.0, "markdown overflowed: {used_w}");
        assert!(captured.contains("Cmd+A") && captured.contains("框选"));
        assert!(!captured.contains('`') && !captured.contains("**") && !captured.contains("###"));
        // Inline code chips paint rounded pill containers.
        let code_pills = out
            .shapes
            .iter()
            .filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.width > 0.))
            .count();
        assert!(
            code_pills >= 2,
            "expected inline code pills, got {code_pills}"
        );
    }
}
