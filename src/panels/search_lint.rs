use crate::{browser::Op, i18n::Strings};
use egui::{Align, Layout, Ui, vec2};
use fs_query::{
    lint::{Diagnostic, DiagnosticKind, LintReport, QuickFix, Severity, TokenKind, apply_text_fix},
    parser::Options,
};
use std::sync::Arc;
use ui_kit::{
    components as c,
    theme::{Space, TextRole, Tone, palette},
};

const MAX_SHOWN_DIAGNOSTICS: usize = 3;

pub(crate) struct CachedLint {
    text: String,
    options: Options,
    pub report: LintReport,
    pub highlights: Vec<c::InputHighlight>,
    pub border: Option<Tone>,
    checked: std::time::Instant,
}

pub(crate) fn cached_lint(ui: &Ui, text: &str, options: Options) -> Arc<CachedLint> {
    // Each input owns its report so an open filter editor never evicts
    // the toolbar's regex or highlight spans. Relative date ranges can
    // change order while the editor stays open.
    let key = ui.id().with("search-lint");
    if let Some(entry) = ui.ctx().data(|d| d.get_temp::<Arc<CachedLint>>(key))
        && entry.text == text
        && entry.options == options
        && (!text.contains("..") || entry.checked.elapsed().as_secs() == 0)
    {
        return entry;
    }
    let report = fs_query::lint::lint(text, options);
    let entry = Arc::new(CachedLint {
        text: text.to_owned(),
        options,
        highlights: input_highlights(&report),
        border: border_tone(&report),
        report,
        checked: std::time::Instant::now(),
    });
    ui.ctx()
        .data_mut(|d| d.insert_temp(key, Arc::clone(&entry)));
    entry
}

/// Convert `fs_query::lint` highlight spans into `ui_kit::components::InputHighlight` spans.
#[must_use]
fn input_highlights(report: &LintReport) -> Vec<c::InputHighlight> {
    report
        .tokens
        .iter()
        .map(|tok| c::InputHighlight {
            range: tok.span.clone(),
            kind: match tok.kind {
                TokenKind::Plain | TokenKind::Value => c::InputSpanKind::Normal,
                TokenKind::Modifier => c::InputSpanKind::Accent,
                TokenKind::Operator => c::InputSpanKind::Secondary,
                TokenKind::Warning => c::InputSpanKind::Warning,
                TokenKind::Error => c::InputSpanKind::Error,
            },
        })
        .collect()
}

/// Border tint tone for the search box when diagnostics are active.
#[must_use]
fn border_tone(report: &LintReport) -> Option<Tone> {
    if report.has_errors() {
        Some(Tone::Danger)
    } else if report.has_warnings() {
        Some(Tone::Warning)
    } else {
        None
    }
}

pub(crate) fn format_diagnostic_message(kind: &DiagnosticKind, s: &Strings) -> String {
    match kind {
        DiagnosticKind::MissingValue { modifier } => {
            s.lint_missing_value_tpl.replace("{name}", modifier)
        }
        DiagnosticKind::UnknownModifier {
            modifier,
            suggestion: Some(sug),
        } => s
            .lint_unknown_modifier_did_you_mean_tpl
            .replace("{name}", modifier)
            .replace("{suggestion}", sug),
        DiagnosticKind::UnknownModifier {
            modifier,
            suggestion: None,
        } => s.lint_unknown_modifier_tpl.replace("{name}", modifier),
        DiagnosticKind::InvalidSize => s.lint_invalid_size.into(),
        DiagnosticKind::InvalidDate => s.lint_invalid_date.into(),
        DiagnosticKind::InvalidDepth => s.lint_invalid_depth.into(),
        DiagnosticKind::InvalidRangeOrder => s.lint_invalid_range_order.into(),
        DiagnosticKind::InvalidDupMode => s.lint_invalid_dup.into(),
        DiagnosticKind::EmptyExtension => s.lint_empty_extension.into(),
        DiagnosticKind::UnterminatedQuote => s.lint_unterminated_quote.into(),
        DiagnosticKind::UnclosedParen => s.lint_unclosed_paren.into(),
        DiagnosticKind::UnexpectedCloseParen => s.lint_unexpected_close_paren.into(),
        DiagnosticKind::EmptyGroup => s.lint_empty_group.into(),
        DiagnosticKind::DanglingOperator { op } => s.lint_dangling_operator_tpl.replace("{op}", op),
        DiagnosticKind::InvalidRegex => s.lint_invalid_regex.into(),
        DiagnosticKind::NestingLimit => s.lint_nesting_limit.into(),
        DiagnosticKind::IgnoredInRawMode { modifier, mode } => s
            .lint_ignored_in_raw_mode_tpl
            .replace("{name}", modifier)
            .replace("{mode}", mode),
        DiagnosticKind::ConflictsWithFilesPill => s.lint_conflicts_files_pill.into(),
        DiagnosticKind::ConflictsWithFoldersPill => s.lint_conflicts_folders_pill.into(),
    }
}

fn format_fix_label(fix: &QuickFix, s: &Strings) -> String {
    match fix {
        QuickFix::ReplaceText { replacement, .. } => {
            s.lint_fix_replace_tpl.replace("{replacement}", replacement)
        }
        QuickFix::SwapRange { .. } => s.lint_fix_swap_range.into(),
        QuickFix::Insert { text, .. } if text == "\"" => s.lint_fix_close_quote.into(),
        QuickFix::Insert { .. } => s.lint_fix_close_paren.into(),
        QuickFix::Remove { .. } => s.lint_fix_remove.into(),
        QuickFix::DisableRawMode => s.lint_fix_disable_raw.into(),
        QuickFix::ClearTypePill => s.lint_fix_clear_type_pill.into(),
    }
}

fn apply_quick_fix(input: &str, options: Options, fix: &QuickFix, out: &mut Vec<Op>) {
    match fix {
        QuickFix::DisableRawMode => out.push(Op::Options(Options {
            case: false,
            regex: false,
            ..options
        })),
        QuickFix::ClearTypePill => out.push(Op::Options(Options {
            directories: None,
            ..options
        })),
        text_fix => {
            if let Some(patched) = apply_text_fix(input, text_fix) {
                out.push(Op::Text(patched));
            }
        }
    }
}

fn excerpt_for_span(input: &str, diag: &Diagnostic) -> Option<String> {
    let start = diag.span.start.min(input.len());
    let end = diag.span.end.min(input.len());
    if start >= end || !input.is_char_boundary(start) || !input.is_char_boundary(end) {
        return None;
    }
    let slice = input[start..end].trim();
    if slice.is_empty() {
        return None;
    }
    let mut chars = slice.chars();
    let short: String = chars.by_ref().take(24).collect();
    if chars.next().is_some() {
        Some(format!("{short}…"))
    } else {
        Some(short)
    }
}

fn diagnostic_row(
    ui: &mut Ui,
    input: &str,
    options: Options,
    diag: &Diagnostic,
    s: &Strings,
    out: &mut Vec<Op>,
) {
    let p = palette(ui.ctx());
    let tone = if diag.severity == Severity::Error {
        Tone::Danger
    } else {
        Tone::Warning
    };
    let style = p.tone(tone);
    let icon = if diag.severity == Severity::Error {
        c::Icon::AlertTriangle
    } else {
        c::Icon::Info
    };
    let message = format_diagnostic_message(&diag.kind, s);
    let excerpt = excerpt_for_span(input, diag);
    let badge_w = excerpt.as_deref().map_or(0_f32, |code| {
        ui_kit::text::measure_line(ui.ctx(), code, TextRole::MonoSmall, false)
            .width_pt
            .ceil()
            + 14.
            + Space::XS
    });
    let fix_label = diag.fix.as_ref().map(|f| format_fix_label(f, s));
    let fix_w = fix_label.as_deref().map_or(0_f32, |lbl| {
        ui_kit::text::measure_line(ui.ctx(), lbl, TextRole::Caption, true)
            .width_pt
            .ceil()
            + 20.
    });
    let total_w = ui.available_width().max(120.);
    let reserved =
        ui_kit::theme::ICON + Space::XS + badge_w + if fix_w > 0. { fix_w + Space::SM } else { 0. };
    let msg_w = (total_w - reserved).max(48.);
    let msg_h = ui_kit::text::measure_wrap(ui.ctx(), &message, TextRole::Caption, false, msg_w)
        .height_pt
        .ceil();
    let btn_h = (ui_kit::text::line_height(ui.ctx(), TextRole::Caption, true).ceil() + 8.).max(22.);
    let row_h = msg_h.max(btn_h);

    ui.allocate_ui_with_layout(
        vec2(total_w, row_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            c::glyph(ui, icon, style.fg);
            if let Some(code) = &excerpt {
                c::badge(ui, code, tone);
            }
            ui.allocate_ui_with_layout(
                vec2(msg_w, row_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(msg_w);
                    c::wrap_caption(ui, &message, p.text);
                },
            );
            if let (Some(fix), Some(lbl)) = (&diag.fix, &fix_label) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if c::button(
                        ui,
                        lbl,
                        c::ButtonSpec {
                            variant: c::Variant::Secondary,
                            size: c::Size::Sm,
                            ..c::ButtonSpec::default()
                        },
                    )
                    .clicked()
                    {
                        apply_quick_fix(input, options, fix, out);
                    }
                });
            }
        },
    );
}

/// Smoothly animated diagnostic strip displayed right beneath the Search input box whenever
/// syntax errors or semantic warnings are present.
pub(crate) fn diagnostic_strip(
    ui: &mut Ui,
    entry: &Arc<CachedLint>,
    s: &Strings,
    out: &mut Vec<Op>,
) {
    let visible = !entry.report.diagnostics.is_empty();
    let cache_key = ui.id().with("last-lint-strip");
    let shown = if visible {
        ui.ctx()
            .data_mut(|d| d.insert_temp(cache_key, Arc::clone(entry)));
        Some(Arc::clone(entry))
    } else {
        ui.ctx().data(|d| d.get_temp::<Arc<CachedLint>>(cache_key))
    };

    c::animated_reveal(ui, "search-lint-strip", visible, |ui| {
        let Some(snap) = &shown else {
            return;
        };
        let tone = if snap.report.has_errors() {
            Tone::Danger
        } else {
            Tone::Warning
        };
        c::animated_height(ui, "search-lint-rows", |ui| {
            c::surface(ui, c::SurfaceKind::Tinted(tone), Space::SM, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = Space::XS;
                let ordered =
                    [Severity::Error, Severity::Warning]
                        .into_iter()
                        .flat_map(|severity| {
                            snap.report
                                .diagnostics
                                .iter()
                                .filter(move |d| d.severity == severity)
                        });
                for diag in ordered.take(MAX_SHOWN_DIAGNOSTICS) {
                    diagnostic_row(ui, &snap.text, snap.options, diag, s, out);
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;

    #[test]
    fn reports_follow_each_editor_and_change_with_its_matching_options() {
        let ctx = egui::Context::default();
        drop(ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let query = "ext:pdf dm:last7d";
                let first = cached_lint(ui, query, Options::default());
                ui.push_id("filter", |ui| {
                    let other = cached_lint(ui, "size:>bad", Options::default());
                    assert!(other.report.has_errors());
                });
                let same = cached_lint(ui, query, Options::default());
                assert!(Arc::ptr_eq(&first, &same));
                let literal = cached_lint(
                    ui,
                    query,
                    Options {
                        case: true,
                        ..Options::default()
                    },
                );
                assert!(!Arc::ptr_eq(&literal, &first));
                assert!(literal.report.has_warnings());
            });
        }));
    }

    #[test]
    fn diagnostic_strip_renders_cleanly_in_all_locales_without_raw_parser_strings() {
        let ctx = egui::Context::default();
        ui_kit::theme::apply(
            &ctx,
            ui_kit::theme::Look::default(),
            ui_kit::theme::Palette::new(false, ui_kit::theme::Accent::Aurora),
        );
        let query = "1file: size:>mb";
        let report = fs_query::lint::lint(query, Options::default());
        assert_eq!(report.diagnostics.len(), 2);

        for locale in Locale::ALL {
            let s = locale.strings();
            ui_kit::text::begin_capture(&ctx);
            let mut ops = Vec::new();
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(1.0),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(720., 260.),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let entry = cached_lint(ui, query, Options::default());
                        diagnostic_strip(ui, &entry, s, &mut ops);
                    });
                },
            );
            let rendered = ui_kit::text::take_captured(&ctx).join(" ");
            assert!(
                rendered.contains("1file:"),
                "{}: expected token badge in {rendered}",
                locale.code()
            );
            assert!(
                rendered.contains(s.lint_invalid_size),
                "{}: expected localized size hint in {rendered}",
                locale.code()
            );
            assert!(
                !rendered.contains("byte 6:"),
                "{}: must never show raw parser offset string: {rendered}",
                locale.code()
            );
        }
    }

    #[test]
    fn quick_fix_actions_patch_query_and_options_cleanly() {
        let mut ops = Vec::new();
        let report = fs_query::lint::lint("1file: size:>mb", Options::default());
        apply_quick_fix(
            "1file: size:>mb",
            Options::default(),
            report.diagnostics[0].fix.as_ref().unwrap(),
            &mut ops,
        );
        assert!(matches!(ops.as_slice(), [Op::Text(t)] if t == "file: size:>mb"));

        ops.clear();
        let raw_opts = Options {
            regex: true,
            case: true,
            directories: Some(false),
            fuzzy: false,
            ..Options::default()
        };
        apply_quick_fix("size:>10mb", raw_opts, &QuickFix::DisableRawMode, &mut ops);
        assert!(matches!(
            ops.as_slice(),
            [Op::Options(o)] if !o.regex && !o.case && o.directories == Some(false)
        ));

        ops.clear();
        apply_quick_fix("folder:", raw_opts, &QuickFix::ClearTypePill, &mut ops);
        assert!(matches!(
            ops.as_slice(),
            [Op::Options(o)] if o.directories.is_none()
        ));
    }
}
