use crate::{browser::grouped, engine::VolumeFailure, i18n::Strings};
use egui::{Align, Context, Layout};
use std::collections::VecDeque;
use ui_kit::{
    components::{self as c, NoticeCardSpec},
    layers::ToastStack,
    theme::{self, palette},
    tokens::{Space, Tone},
};

#[derive(Clone, Debug)]
pub struct ScanActivity {
    pub volume: String,
    pub scanned: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeAction {
    OpenUpdate,
    RevealLog,
    CancelFiles,
}

pub enum Message {
    Indexed(usize),
    AccessGranted,
    AccessDenied,
    Cancelled,
    Exported(usize),
    ListExported(usize),
    ExportCancelled,
    LayoutsExported(usize),
    LayoutsImported(usize),
    ColorsExported,
    ColorsImported,
    UpdateAvailable {
        version: String,
    },
    Saved,
    Copied,
    Cut(usize),
    Pasted {
        count: usize,
        moved: bool,
    },
    Excluded(usize),
    Trashed(usize),
    Restored(usize),
    DeletedPermanently(usize),
    ItemStatus(String),
    BatchPartial {
        summary: String,
        has_log: bool,
    },
    ShareExpired,
    Reset,
    VolumeFailed {
        volume: String,
        failure: VolumeFailure,
    },
    Error {
        summary: String,
        has_log: bool,
    },
}
impl Message {
    pub(crate) fn text(&self, s: &Strings) -> String {
        match self {
            Self::ListExported(n) => format!("{} · {}", s.export_done, grouped(*n)),
            Self::Exported(n) => format!("{} · {}", s.exported, grouped(*n)),
            Self::LayoutsExported(n) => format!("{} · {}", s.layouts_exported, grouped(*n)),
            Self::LayoutsImported(n) => format!("{} · {}", s.layouts_imported, grouped(*n)),
            Self::ColorsExported => s.colors_exported.into(),
            Self::ColorsImported => s.colors_imported.into(),
            Self::UpdateAvailable { version, .. } => {
                format!("{} · v{version}", s.update_available)
            }
            Self::Indexed(n) => format!("{} · {} {}", s.indexed_ready, grouped(*n), s.items),
            Self::AccessGranted => s.fda_granted_notice.into(),
            Self::AccessDenied => s.fda_denied_notice.into(),
            Self::Cancelled => s.auth_cancelled.into(),
            Self::ExportCancelled => s.export_cancelled.into(),
            Self::Saved => s.saved.into(),
            Self::Copied => s.copied.into(),
            Self::Cut(n) => format!("{} · {} {}", s.cut_ready, grouped(*n), s.items),
            Self::Pasted { count, moved } => {
                let verb = if *moved {
                    s.pasted_moved
                } else {
                    s.pasted_copied
                };
                format!("{verb} · {} {}", grouped(*count), s.items)
            }
            Self::Excluded(n) => format!("{} · {} {}", s.excluded_added, grouped(*n), s.items),
            Self::Trashed(n) => format!("{} · {} {}", s.trashed_notice, grouped(*n), s.items),
            Self::Restored(n) => format!("{} · {} {}", s.restored_notice, grouped(*n), s.items),
            Self::DeletedPermanently(n) => format!(
                "{} · {} {}",
                s.deleted_permanently_notice,
                grouped(*n),
                s.items
            ),
            Self::BatchPartial { summary, .. } | Self::ItemStatus(summary) => summary.clone(),
            Self::ShareExpired => s.share_expired.into(),
            Self::Reset => s.reset_done.into(),
            Self::VolumeFailed { volume, failure } => format!(
                "{volume} · {} — {}",
                failure.title(s),
                failure.description(s)
            ),
            Self::Error { summary, .. } => format!("{} · {summary}", s.error),
        }
    }
    fn tone(&self) -> Tone {
        match self {
            Self::Error { .. } | Self::VolumeFailed { .. } => Tone::Danger,
            Self::AccessDenied
            | Self::ItemStatus(_)
            | Self::Cancelled
            | Self::ExportCancelled
            | Self::BatchPartial { .. } => Tone::Warning,
            Self::UpdateAvailable { .. } | Self::ShareExpired => Tone::Info,
            _ => Tone::Success,
        }
    }
    fn icon(&self) -> c::Icon {
        match self {
            Self::VolumeFailed { .. } | Self::Error { .. } | Self::BatchPartial { .. } => {
                c::Icon::AlertTriangle
            }
            Self::AccessDenied
            | Self::ItemStatus(_)
            | Self::Cancelled
            | Self::ExportCancelled
            | Self::ShareExpired => c::Icon::Info,
            Self::AccessGranted => c::Icon::Shield,
            Self::UpdateAvailable { .. } => c::Icon::Refresh,
            _ => c::Icon::Check,
        }
    }
    pub fn action_kind(&self) -> Option<NoticeAction> {
        match self {
            Self::UpdateAvailable { .. } => Some(NoticeAction::OpenUpdate),
            Self::VolumeFailed { .. }
            | Self::Error { has_log: true, .. }
            | Self::BatchPartial { has_log: true, .. } => Some(NoticeAction::RevealLog),
            _ => None,
        }
    }
    fn action<'a>(&self, s: &'a Strings) -> Option<&'a str> {
        match self.action_kind()? {
            NoticeAction::OpenUpdate => Some(s.update_view_details),
            NoticeAction::RevealLog => Some(s.view_log),
            NoticeAction::CancelFiles => Some(s.cancel),
        }
    }
    fn sticky(&self) -> bool {
        matches!(
            self,
            Self::Error { .. }
                | Self::BatchPartial { .. }
                | Self::VolumeFailed { .. }
                | Self::UpdateAvailable { .. }
        )
    }
}

#[must_use]
pub const fn failure_reason_label(
    reason: fs_macos::actions::FailureReason,
    s: &Strings,
) -> &'static str {
    use fs_macos::actions::FailureReason;
    match reason {
        FailureReason::PermissionDenied => s.fail_permission,
        FailureReason::NotFound => s.fail_not_found,
        FailureReason::OutOfSpace => s.fail_out_of_space,
        FailureReason::AlreadyExists => s.fail_conflict,
        FailureReason::TargetChanged => s.fail_target_changed,
        FailureReason::SourceChanged => s.fail_source_changed,
        FailureReason::InvalidCycle => s.fail_cycle,
        FailureReason::Other => s.fail_generic,
    }
}

/// Format a localized partial-success batch notification and log every failed item's detail.
pub fn batch_partial_notice(
    scope: &str,
    succeeded: usize,
    failed: &[fs_macos::actions::ItemFailure],
    s: &Strings,
) -> Message {
    let mut detail = String::new();
    for item in failed {
        use std::fmt::Write as _;
        let _ = writeln!(detail, "{}: {}", item.path.display(), item.message);
    }
    let has_log = crate::logging::record_error_detail(scope, detail.trim()).is_some();
    let reason = failed
        .first()
        .map_or(s.fail_generic, |f| failure_reason_label(f.reason, s));
    let summary = s
        .batch_partial_tpl
        .replace("{done}", &grouped(succeeded))
        .replace("{failed}", &grouped(failed.len()))
        .replace("{reason}", reason);
    Message::BatchPartial { summary, has_log }
}
struct Notice {
    message: Message,
    id: u64,
    time: String,
}
#[derive(Default)]
pub struct Notices {
    history: VecDeque<Notice>,
    next: u64,
    unread: usize,
    stack: ToastStack,
    scan_dismissed: bool,
    was_scanning: bool,
    last_scan: Option<ScanActivity>,
    files: Option<FileActivity>,
    last_files: Option<FileActivity>,
}
fn scan_card(ui: &mut egui::Ui, s: &Strings, activity: &ScanActivity, dismiss: bool) -> bool {
    let p = palette(ui.ctx());
    c::surface(
        ui,
        if dismiss {
            c::SurfaceKind::Elevated
        } else {
            c::SurfaceKind::Inset
        },
        Space::MD,
        |ui| {
            ui.set_width(ui.available_width());
            let row_h = (ui_kit::text::line_height(ui.ctx(), ui_kit::tokens::TextRole::Body, true)
                .ceil()
                + 6.)
                .max(ui_kit::tokens::BUTTON);
            let title = format!("{} · {}", s.indexing_title, activity.volume);
            let closed = ui
                .allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), row_h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        c::glyph(ui, c::Icon::HardDrive, p.accent[0]);
                        let close_w = if dismiss {
                            ui_kit::tokens::BUTTON + ui.spacing().item_spacing.x
                        } else {
                            0.
                        };
                        let label_w = (ui.available_width() - close_w).max(40.);
                        ui.allocate_ui_with_layout(
                            egui::vec2(label_w, row_h),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                c::truncate_label(ui, &title, p.text);
                            },
                        );
                        if dismiss {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                c::icon_button(ui, c::Icon::Close, s.dismiss, false).clicked()
                            })
                            .inner
                        } else {
                            false
                        }
                    },
                )
                .inner;
            c::caption(
                ui,
                format!("{} {} {}", s.scanning, grouped(activity.scanned), s.files),
                true,
            );
            c::progress_bar(ui, ui.id().with("live-scan-bar"), None, 5.);
            closed
        },
    )
    .inner
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum FileOperation {
    Trash,
    Delete,
    Restore,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FileActivity {
    pub kind: FileOperation,
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    pub stopping: bool,
}

fn file_card(ui: &mut egui::Ui, s: &Strings, activity: FileActivity, elevated: bool) -> bool {
    let p = palette(ui.ctx());
    let (icon, title) = match activity.kind {
        FileOperation::Trash => (c::Icon::Trash, s.trash),
        FileOperation::Delete => (c::Icon::Trash, s.delete_permanently),
        FileOperation::Restore => (c::Icon::PutBack, s.put_back),
    };
    let body = if elevated {
        c::SurfaceKind::Elevated
    } else {
        c::SurfaceKind::Inset
    };
    c::surface(ui, body, Space::MD, |ui| {
        ui.set_width(ui.available_width());
        let cancel = ui
            .horizontal(|ui| {
                c::glyph(ui, icon, p.accent[0]);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let clicked = c::button(
                        ui,
                        s.cancel,
                        c::ButtonSpec {
                            enabled: !activity.stopping,
                            ..c::ButtonSpec::default()
                        },
                    )
                    .clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        c::truncate_label(
                            ui,
                            if activity.stopping {
                                s.file_stopping
                            } else {
                                title
                            },
                            p.text,
                        );
                    });
                    clicked
                })
                .inner
            })
            .inner;
        let mut counts = format!(
            "{} / {}",
            grouped(activity.done + activity.failed),
            grouped(activity.total)
        );
        if activity.failed > 0 {
            use std::fmt::Write as _;
            write!(counts, " · {} {}", s.file_failed, grouped(activity.failed))
                .expect("formatting progress");
        }
        c::wrap_caption(ui, counts, p.subtext);
        let ratio = (activity.done + activity.failed) as f32 / activity.total as f32;
        c::progress_bar(ui, ui.id().with("file-progress"), Some(ratio), 5.);
        cancel
    })
    .inner
}

fn toast_card(ui: &mut egui::Ui, s: &Strings, n: &Notice) -> (bool, Option<NoticeAction>) {
    let text = n.message.text(s);
    let action = n.message.action(s);
    let out = c::notice_card(
        ui,
        ("toast-notice", n.id),
        NoticeCardSpec {
            icon: n.message.icon(),
            tone: n.message.tone(),
            message: &text,
            time: None,
            action,
            dismiss_tip: s.dismiss,
            elevated: true,
            divider: false,
        },
    );
    let triggered = out
        .action_clicked
        .then(|| n.message.action_kind())
        .flatten();
    (out.dismissed || out.action_clicked, triggered)
}
fn drawer_card(
    ui: &mut egui::Ui,
    s: &Strings,
    n: &Notice,
    divider: bool,
) -> (bool, Option<NoticeAction>) {
    let text = n.message.text(s);
    let action = n.message.action(s);
    let out = c::notice_card(
        ui,
        ("drawer-notice", n.id),
        NoticeCardSpec {
            icon: n.message.icon(),
            tone: n.message.tone(),
            message: &text,
            time: Some(&n.time),
            action,
            dismiss_tip: s.dismiss,
            elevated: false,
            divider,
        },
    );
    let triggered = out
        .action_clicked
        .then(|| n.message.action_kind())
        .flatten();
    (out.dismissed, triggered)
}
impl Notices {
    pub fn push(&mut self, ctx: &Context, message: Message) {
        self.next += 1;
        self.stack.push(ctx, self.next, message.sticky());
        let time = chrono::Local::now().format("%H:%M").to_string();
        self.history.push_front(Notice {
            message,
            id: self.next,
            time,
        });
        self.history.truncate(100);
        self.unread += 1;
    }
    pub fn unread(&self) -> bool {
        self.unread > 0
    }
    pub fn clear(&mut self) {
        self.history.clear();
        self.stack = ToastStack::default();
        self.unread = 0;
    }
    pub(crate) fn track_files(&mut self, files: Option<FileActivity>) {
        self.files = files;
        if files.is_some() {
            self.last_files = files;
        }
    }
    pub fn track_scan(&mut self, scan: Option<&ScanActivity>) -> bool {
        let finished = self.was_scanning && scan.is_none();
        if scan.is_some() {
            if !self.was_scanning {
                self.scan_dismissed = false;
            }
            self.last_scan = scan.cloned();
        }
        self.was_scanning = scan.is_some();
        finished
    }
    pub fn toasts(
        &mut self,
        ctx: &Context,
        s: &Strings,
        scan: Option<&ScanActivity>,
    ) -> Option<NoticeAction> {
        let _ = self.track_scan(scan);
        let live_visible = self.files.is_some() || scan.is_some() && !self.scan_dismissed;
        if self.files.is_none() && live_visible {
            self.last_files = None;
        }
        let mut cancel_files = false;
        let snapshot = scan.or(self.last_scan.as_ref()).cloned();
        let mut triggered_action = None;
        let dismissed = self.stack.show_live(
            ctx,
            live_visible,
            |ui| {
                ui.set_width(316.);
                if let Some(files) = self.last_files {
                    cancel_files = file_card(ui, s, files, true);
                    return false;
                }
                snapshot
                    .as_ref()
                    .is_some_and(|activity| scan_card(ui, s, activity, true))
            },
            |ui, id| {
                ui.set_width(316.);
                let Some(notice) = self.history.iter().find(|n| n.id == id) else {
                    return true;
                };
                let (close, triggered) = toast_card(ui, s, notice);
                if triggered.is_some() {
                    triggered_action = triggered;
                }
                close
            },
        );
        if cancel_files && self.files.is_some() {
            return Some(NoticeAction::CancelFiles);
        }
        if dismissed {
            self.scan_dismissed = true;
        }
        triggered_action
    }
    pub fn drawer(
        &mut self,
        ui: &mut egui::Ui,
        s: &Strings,
        scan: Option<&ScanActivity>,
    ) -> (bool, Option<NoticeAction>) {
        self.unread = 0;
        self.stack.dismiss(ui.ctx());
        let width = 360.;
        ui.set_width(width);
        let height = (ui.ctx().content_rect().height() - 104.).max(240.);
        ui.set_min_height(height);
        let mut clear = false;
        let mut triggered_action = None;
        if scan.is_some() || self.files.is_some() {
            c::small(ui, s.active_tasks);
            if let Some(files) = self.files
                && file_card(ui, s, files, false)
            {
                triggered_action = Some(NoticeAction::CancelFiles);
            }
            if let Some(activity) = scan {
                scan_card(ui, s, activity, false);
            }
            ui.add_space(Space::SM);
            ui.separator();
        }
        let stage = ui.available_rect_before_wrap();
        let mut remove_id = None;
        c::animated_list(ui, ui.id().with("notice-history"), stage, |ui| {
            let len = self.history.len();
            if len == 0 {
                if scan.is_none() && self.files.is_none() {
                    c::empty_state(ui, c::Icon::Bell, s.no_notices, "", None);
                }
                return (0, ());
            }
            ui.horizontal(|ui| {
                c::small(ui, format!("{} {}", grouped(len), s.notice_count));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    clear = c::ghost(ui, s.clear).clicked();
                });
            });
            ui.add_space(Space::XS);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height((stage.height() - 44.).max(60.))
                .show(ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::same(theme::FOCUS_RING_BLEED as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 0.;
                            c::animated_rows(
                                ui,
                                "notices",
                                self.history.iter().map(|n| n.id),
                                true,
                                |ui, idx| {
                                    let n = &self.history[idx];
                                    let (dismissed, triggered) =
                                        drawer_card(ui, s, n, idx + 1 < len);
                                    if dismissed {
                                        remove_id = Some(n.id);
                                    }
                                    if triggered.is_some() {
                                        triggered_action = triggered;
                                    }
                                },
                            );
                        });
                });
            (1, ())
        });
        if let Some(id) = remove_id {
            self.history.retain(|n| n.id != id);
        }
        (clear, triggered_action)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn file_activity_is_cancellable_in_every_locale_and_stays_within_toast() {
        use super::{FileActivity, FileOperation, file_card};
        use egui::{Event, Modifiers, PointerButton, Rect, pos2, vec2};
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(true, look.accent));
        let pos = pos2(285., 24.);
        let pointer = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for locale in crate::i18n::Locale::ALL {
            let render = |events, stopping| {
                let mut action = false;
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(640., 360.))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(ctx, |ui| {
                                ui.scope(|ui| {
                                    ui.set_width(316.);
                                    action = file_card(
                                        ui,
                                        locale.strings(),
                                        FileActivity {
                                            kind: FileOperation::Delete,
                                            total: 5_000_000,
                                            done: 4_000_000,
                                            failed: 999_999,
                                            stopping,
                                        },
                                        true,
                                    );
                                    assert!(
                                        ui.min_rect().width() < 317.,
                                        "{:?} {:?}",
                                        locale,
                                        ui.min_rect()
                                    );
                                });
                            });
                    },
                );
                drop(out);
                action
            };
            assert!(!render(vec![Event::PointerMoved(pos)], false));
            assert!(!render(vec![pointer(true)], false));
            assert!(render(vec![pointer(false)], false));
            assert!(!render(vec![pointer(true)], true));
            assert!(!render(vec![pointer(false)], true));
        }
    }

    #[test]
    fn history_is_bounded_and_clear_resets_unread() {
        let ctx = egui::Context::default();
        let mut notices = super::Notices::default();
        for _ in 0..105 {
            notices.push(&ctx, super::Message::Saved);
        }
        assert!(notices.unread());
        assert_eq!(notices.history.len(), 100);
        notices.clear();
        assert!(!notices.unread());
        assert_eq!(notices.history.len(), 0);
    }
    #[test]
    fn access_messages_render_in_both_locales_and_preserve_timestamps() {
        let ctx = egui::Context::default();
        let mut notices = super::Notices::default();
        notices.push(&ctx, super::Message::AccessGranted);
        notices.push(&ctx, super::Message::AccessDenied);
        assert_eq!(notices.history.len(), 2);
        for locale in crate::i18n::Locale::ALL {
            let s = locale.strings();
            for item in &notices.history {
                assert_ne!(item.message.text(s), "");
                assert_eq!(item.time.len(), 5);
            }
        }
    }
    #[test]
    fn update_available_renders_with_action_and_sticky_flag() {
        let ctx = egui::Context::default();
        let mut notices = super::Notices::default();
        let available = super::Message::UpdateAvailable {
            version: "0.2.0".into(),
        };
        assert!(available.sticky());
        notices.push(&ctx, available);
        for locale in crate::i18n::Locale::ALL {
            let s = locale.strings();
            let first = notices.history.front().expect("available notice");
            assert!(first.message.action(s).is_some());
            assert_ne!(first.message.text(s), "");
        }
    }
    #[test]
    fn volume_failed_message_is_localized_without_raw_os_error() {
        let ctx = egui::Context::default();
        let mut notices = super::Notices::default();
        let raw = anyhow::Error::new(std::io::Error::from_raw_os_error(22));
        let failure = crate::engine::VolumeFailure::from_error(&raw);
        let msg = super::Message::VolumeFailed {
            volume: "esd2iso.BF302DE0".into(),
            failure,
        };
        assert!(msg.sticky());
        notices.push(&ctx, msg);
        let item = notices.history.front().expect("volume error notice");
        for locale in crate::i18n::Locale::ALL {
            let s = locale.strings();
            let rendered = item.message.text(s);
            assert!(rendered.contains("esd2iso.BF302DE0"));
            assert!(rendered.contains(s.vol_err_unsupported));
            assert!(rendered.contains(s.vol_err_unsupported_desc));
            assert!(!rendered.contains("os error 22"), "{rendered}");
            assert_eq!(
                item.message.action_kind(),
                Some(super::NoticeAction::RevealLog)
            );
            assert_eq!(item.message.action(s), Some(s.view_log));
        }
    }

    #[test]
    fn error_notice_exposes_reveal_log_action_in_all_locales() {
        let ctx = egui::Context::default();
        let mut notices = super::Notices::default();
        notices.push(
            &ctx,
            super::Message::Error {
                summary: "localized summary".into(),
                has_log: true,
            },
        );
        let item = notices.history.front().expect("error notice");
        assert!(item.message.sticky());
        assert_eq!(
            item.message.action_kind(),
            Some(super::NoticeAction::RevealLog)
        );
        for locale in crate::i18n::Locale::ALL {
            let s = locale.strings();
            assert_eq!(item.message.action(s), Some(s.view_log));
            assert!(item.message.text(s).contains("localized summary"));
        }
    }

    #[test]
    fn batch_partial_and_cancelled_notices_localize_across_all_locales() {
        let partial = super::Message::BatchPartial {
            summary: "3 succeeded, 2 failed · Permission denied".into(),
            has_log: true,
        };
        assert!(partial.sticky());
        assert_eq!(partial.tone(), ui_kit::tokens::Tone::Warning);
        assert_eq!(partial.action_kind(), Some(super::NoticeAction::RevealLog));

        let cancelled = super::Message::Cancelled;
        assert!(!cancelled.sticky());
        assert_eq!(cancelled.tone(), ui_kit::tokens::Tone::Warning);

        let trashed = super::Message::Trashed(4);
        assert!(!trashed.sticky());

        for locale in crate::i18n::Locale::ALL {
            let s = locale.strings();
            let p_text = partial.text(s);
            assert!(p_text.contains("Permission denied"), "{p_text}");
            assert_eq!(partial.action(s), Some(s.view_log));
            assert_eq!(cancelled.text(s), s.auth_cancelled);
            assert!(trashed.text(s).contains('4'));
        }
    }
}
