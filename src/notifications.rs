use crate::{browser::grouped, i18n::Strings};
use egui::{Align, Context, Id, Layout};
use std::collections::VecDeque;
use ui_kit::{
    components::{self as c, NoticeCardSpec},
    layers::ToastStack,
    motion::Presence,
    theme::palette,
    tokens::{Space, Tone},
};

#[derive(Clone, Debug)]
pub struct ScanActivity {
    pub volume: String,
    pub scanned: usize,
}

pub enum Message {
    Indexed(usize),
    AccessGranted,
    AccessDenied,
    Cancelled,
    Exported(usize),
    LayoutsExported(usize),
    LayoutsImported(usize),
    ColorsExported,
    ColorsImported,
    UpdateAvailable { version: String, url: String },
    Saved,
    Reset,
    Error(String),
}
impl Message {
    fn text(&self, s: &Strings) -> String {
        match self {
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
            Self::Saved => s.saved.into(),
            Self::Reset => s.reset_done.into(),
            Self::Error(e) => format!("{} · {e}", s.error),
        }
    }
    fn tone(&self) -> Tone {
        match self {
            Self::Error(_) => Tone::Danger,
            Self::AccessDenied | Self::Cancelled => Tone::Warning,
            Self::UpdateAvailable { .. } => Tone::Info,
            _ => Tone::Success,
        }
    }
    fn icon(&self) -> c::Icon {
        match self {
            Self::Error(_) | Self::AccessDenied | Self::Cancelled => c::Icon::Info,
            Self::AccessGranted => c::Icon::Shield,
            Self::UpdateAvailable { .. } => c::Icon::ExternalLink,
            _ => c::Icon::Check,
        }
    }
    fn action<'a>(&self, s: &'a Strings) -> Option<(&'a str, String)> {
        match self {
            Self::UpdateAvailable { url, .. } => Some((s.update_open_release, url.clone())),
            _ => None,
        }
    }
    fn sticky(&self) -> bool {
        matches!(self, Self::Error(_) | Self::UpdateAvailable { .. })
    }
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
            let closed = ui
                .horizontal(|ui| {
                    c::glyph(ui, c::Icon::HardDrive, p.accent[0]);
                    c::strong(ui, format!("{} · {}", s.indexing_title, activity.volume));
                    if dismiss {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            c::icon_button(ui, c::Icon::Close, s.dismiss, false).clicked()
                        })
                        .inner
                    } else {
                        false
                    }
                })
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
fn toast_card(ui: &mut egui::Ui, s: &Strings, n: &Notice) -> (bool, Option<String>) {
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
            action: action.as_ref().map(|(label, _)| *label),
            dismiss_tip: s.dismiss,
            elevated: true,
            divider: false,
        },
    );
    (
        out.dismissed || out.action_clicked,
        out.action_clicked.then(|| action.expect("action URL").1),
    )
}
fn drawer_card(
    ui: &mut egui::Ui,
    s: &Strings,
    n: &Notice,
    divider: bool,
) -> (bool, Option<String>) {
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
            action: action.as_ref().map(|(label, _)| *label),
            dismiss_tip: s.dismiss,
            elevated: false,
            divider,
        },
    );
    (
        out.dismissed,
        out.action_clicked.then(|| action.expect("action URL").1),
    )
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
    ) -> Option<String> {
        let _ = self.track_scan(scan);
        let live_visible = scan.is_some() && !self.scan_dismissed;
        let snapshot = scan.or(self.last_scan.as_ref()).cloned();
        let mut open_url = None;
        let dismissed = self.stack.show_live(
            ctx,
            live_visible,
            |ui| {
                ui.set_width(316.);
                snapshot
                    .as_ref()
                    .is_some_and(|activity| scan_card(ui, s, activity, true))
            },
            |ui, id| {
                ui.set_width(316.);
                let (close, url) = toast_card(
                    ui,
                    s,
                    self.history
                        .iter()
                        .find(|n| n.id == id)
                        .expect("recent toast"),
                );
                if url.is_some() {
                    open_url = url;
                }
                close
            },
        );
        if dismissed {
            self.scan_dismissed = true;
        }
        open_url
    }
    pub fn drawer(
        &mut self,
        ui: &mut egui::Ui,
        s: &Strings,
        scan: Option<&ScanActivity>,
    ) -> (bool, Option<String>) {
        self.unread = 0;
        self.stack.dismiss(ui.ctx());
        let width = 360.;
        ui.set_width(width);
        let height = (ui.ctx().content_rect().height() - 104.).max(240.);
        ui.set_min_height(height);
        let mut clear = false;
        let mut open_url = None;
        if let Some(activity) = scan {
            c::small(ui, s.active_tasks);
            scan_card(ui, s, activity, false);
            ui.add_space(Space::SM);
            ui.separator();
        }
        if !self.history.is_empty() {
            ui.horizontal(|ui| {
                c::small(
                    ui,
                    format!("{} {}", grouped(self.history.len()), s.notice_count),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    clear = c::ghost(ui, s.clear).clicked();
                });
            });
            ui.add_space(Space::XS);
        }
        if self.history.is_empty() && scan.is_none() {
            c::empty_state(ui, c::Icon::Bell, s.no_notices, "", None);
        } else {
            let mut remove_id = None;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height((height - if scan.is_some() { 154. } else { 44. }).max(100.))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.;
                    let len = self.history.len();
                    for (idx, n) in self.history.iter().enumerate() {
                        let enter =
                            Presence::item_enter(ui.ctx(), Id::new(("notice-row", n.id)), true, 6.);
                        ui.scope(|ui| {
                            ui.set_width(ui.available_width());
                            ui.multiply_opacity(enter.opacity);
                            let (dismissed, url) = drawer_card(ui, s, n, idx + 1 < len);
                            if dismissed {
                                remove_id = Some(n.id);
                            }
                            if url.is_some() {
                                open_url = url;
                            }
                        });
                    }
                });
            if let Some(id) = remove_id {
                self.history.retain(|n| n.id != id);
            }
        }
        (clear, open_url)
    }
}
#[cfg(test)]
mod tests {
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
            url: "https://github.com/ZackMount/Folira/releases/tag/v0.2.0".into(),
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
}
