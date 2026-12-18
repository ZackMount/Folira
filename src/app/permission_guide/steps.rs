use crate::i18n::Strings;
use ui_kit::macos::companion::{Page, Surfaces};

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub(super) enum Step {
    #[default]
    Open,
    List,
    Menu,
    Drag,
    Add,
    Scope,
    Review,
    Authenticate,
    Reopen,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Entry {
    #[default]
    List,
    Menu,
    Picker,
}

#[derive(Default)]
pub(super) struct Steps {
    current: Step,
    entry: Entry,
    dismissed_restart: bool,
    previous: Option<Surfaces>,
}

impl Steps {
    // Window geometry is only a hint for positioning and highlighting. It
    // must never be used to grant access, click a control, or start a scan.
    pub fn observe(&mut self, s: Surfaces) {
        let previous = self.previous.replace(s);
        if previous == Some(s) {
            return;
        }
        self.dismissed_restart = self.current == Step::Reopen
            && previous.is_some_and(|p| p.sheet.is_some())
            && !s.overlay();
        let nested =
            s.sheet.is_some_and(|v| v.x < 380.) && s.behind_sheet.is_some_and(|v| v.x >= 380.);
        if s.system_prompt || nested {
            self.current = Step::Authenticate;
        } else if s.picker {
            self.entry = Entry::Picker;
            if self.current != Step::Add {
                self.current = Step::Drag;
            }
        } else if let Some(size) = s.sheet {
            self.current = if size.x >= 400. && size.y >= 450. {
                Step::Review
            } else if size.x >= 380. {
                Step::Scope
            } else if size.y <= 230. || self.current == Step::Reopen {
                Step::Reopen
            } else {
                Step::Authenticate
            };
        } else if s.menu {
            self.entry = Entry::Menu;
            self.current = Step::Menu;
        } else {
            self.current = match self.current {
                Step::Reopen if self.dismissed_restart => Step::Reopen,
                _ => {
                    self.entry = Entry::List;
                    match s.page {
                        Some(Page::Detail) => Step::List,
                        None if previous.is_some_and(Surfaces::overlay) => Step::List,
                        Some(Page::Parent) | None => Step::Open,
                    }
                }
            };
        }
    }

    pub fn dropped(&mut self, accepted: bool) {
        self.entry = Entry::Picker;
        self.current = if accepted { Step::Add } else { Step::Drag };
    }

    pub fn rows(&self) -> &'static [Step] {
        use Step::{Add, Authenticate, Drag, List, Menu, Open, Reopen, Review, Scope};
        match self.entry {
            Entry::Picker => &[Open, List, Drag, Add, Scope, Review, Authenticate, Reopen],
            Entry::Menu => &[Open, List, Menu, Scope, Review, Authenticate, Reopen],
            Entry::List => &[Open, List, Scope, Review, Authenticate, Reopen],
        }
    }

    pub fn next_layout(&self) -> Option<Self> {
        let current = match self.current {
            Step::Open | Step::List | Step::Menu => Step::Drag,
            Step::Drag | Step::Add => Step::Scope,
            _ => return None,
        };
        Some(Self {
            entry: Entry::Picker,
            current,
            ..Self::default()
        })
    }

    pub fn choose(&mut self, index: usize) {
        if let Some(&step) = self.rows().get(index) {
            self.dismissed_restart = false;
            self.current = step;
        }
    }

    pub fn active(&self) -> usize {
        self.rows()
            .iter()
            .position(|i| *i == self.current)
            .expect("current instruction is visible")
    }

    pub fn proxy_row(&self) -> Option<usize> {
        if matches!(self.current, Step::Drag | Step::Add) {
            self.rows().iter().position(|s| *s == Step::Drag)
        } else {
            None
        }
    }

    pub fn finished_prompt(&self) -> bool {
        self.dismissed_restart
    }
}

fn control_name(name: &str) -> String {
    // CJK line breaking also permits breaks *within* words. Keep each
    // system label together without changing spaces in surrounding prose.
    let cjk = |ch: char| matches!(ch,'\u{3000}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}');
    let mut result = String::with_capacity(name.len());
    let mut previous = false;
    for ch in name.chars() {
        if !result.is_empty() && (previous || cjk(ch)) {
            result.push('\u{2060}');
        }
        result.push(if ch == ' ' { '\u{a0}' } else { ch });
        previous = cjk(ch);
    }
    result
}

#[derive(Default)]
pub(super) struct Captions {
    pub pane_title: String,
    control_width: f32,
    open: String,
    menu: String,
    add: String,
    scope: String,
    review: String,
    authenticate: String,
    reopen: String,
}

impl Captions {
    pub fn new(s: &Strings) -> Self {
        // The verbs follow Folira's language. Quoted controls match the actual
        // System Settings language even when the two apps use different locales.
        Self::localized(
            s,
            crate::i18n::Locale::system().strings(),
            ui_kit::macos::workspace::privacy_label,
        )
    }

    fn localized(s: &Strings, system: &Strings, lookup: impl Fn(&str, &str) -> String) -> Self {
        use ui_kit::macos::text::{FontStyle, measure_line};

        let width = |name: &str| measure_line(name, FontStyle::Regular, 14., true).width_pt;
        let pane_title = lookup("ALL_FILES", "Full Disk Access");
        let mut widest = width(&pane_title)
            .max(width(system.fda_password_button))
            .max(width(system.fda_modify_button));
        let mut label = |key: &str, fallback: &str| {
            let name = lookup(key, fallback);
            widest = widest.max(width(&name));
            control_name(&name)
        };
        Self {
            open: s
                .fda_open_list
                .replace("{pane}", &control_name(&pane_title)),
            pane_title,
            menu: s
                .fda_menu
                .replace(
                    "{recent}",
                    &label(
                        "ACCESSIBILITY_ADD_MENU_RECENTLY_REQUESTED",
                        "Recently Requested",
                    ),
                )
                .replace(
                    "{choose}",
                    &label("ACCESSIBILITY_ADD_MENU_CHOOSE_APP", "Choose App…"),
                ),
            add: s.fda_add.replace("{add}", &label("APP_PICKER_ADD", "Add")),
            scope: s.fda_choose_access.replace(
                "{scope}",
                &label("FDA_ASK_BYPASS", "Bypass System Protections"),
            ),
            review: s
                .fda_review_steps
                .replace("{ok}", &label("BYPASS_APPROVAL_OK", "OK"))
                .replace(
                    "{enable}",
                    &label("FDA_REVIEW_ALLOW", "Turn On Full Disk Access"),
                ),
            authenticate: s
                .fda_authenticate
                .replace("{password}", &control_name(system.fda_password_button))
                .replace("{modify}", &control_name(system.fda_modify_button)),
            reopen: s
                .fda_restart_tip
                .replace("{reopen}", &label("QUIT_APP", "Quit & Reopen")),
            control_width: widest,
        }
    }

    pub fn widths(&self, font: f32) -> std::ops::RangeInclusive<f32> {
        // Reserve the number column, punctuation and both quotation marks.
        let minimum = (72. + ((self.control_width / 14. + 3.) * font).ceil()).clamp(320., 452.);
        let preferred = 360. + (font - 14.).max(0.) * 18.;
        minimum..=preferred.max(minimum)
    }

    pub fn label(&self, step: Step, s: &Strings) -> &str {
        match step {
            Step::Open => &self.open,
            Step::List => s.fda_list_ready,
            Step::Menu => &self.menu,
            Step::Drag => s.fda_picker_hint,
            Step::Add => &self.add,
            Step::Scope => &self.scope,
            Step::Review => &self.review,
            Step::Authenticate => &self.authenticate,
            Step::Reopen => &self.reopen,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Step, Steps, Surfaces};
    use egui::vec2;
    fn sheet(w: f32, h: f32) -> Surfaces {
        Surfaces {
            sheet: Some(vec2(w, h)),
            ..Default::default()
        }
    }

    #[test]
    fn preparing_the_next_layout_does_not_advance_or_complete_the_live_guide() {
        let mut steps = Steps::default();
        let picker = steps.next_layout().expect("prepare picker");
        assert_eq!(picker.proxy_row(), Some(2));
        assert_eq!(steps.current, Step::Open);
        assert_eq!(steps.rows().len(), 6);
        assert!(steps.proxy_row().is_none());

        steps.observe(Surfaces {
            picker: true,
            ..Default::default()
        });
        steps.dropped(true);
        let scope = steps
            .next_layout()
            .expect("prepare review without drag tile");
        assert_eq!(scope.rows(), steps.rows());
        assert!(scope.proxy_row().is_none());
        assert_eq!(steps.proxy_row(), Some(2));
        assert_eq!(steps.current, Step::Add);
        assert!(!steps.finished_prompt());
        steps.observe(sheet(540., 770.));
        assert!(steps.next_layout().is_none());
    }

    #[test]
    fn follow_picker_drop_review_and_reopen() {
        let mut state = Steps::default();
        state.observe(Surfaces::default());
        assert_eq!(state.current, Step::Open);
        assert_eq!(state.rows().len(), 6);
        state.observe(Surfaces {
            menu: true,
            ..Default::default()
        });
        assert_eq!(state.current, Step::Menu);
        assert_eq!(state.rows().len(), 7);
        assert!(state.proxy_row().is_none());
        let picker = Surfaces {
            picker: true,
            ..Default::default()
        };
        state.observe(picker);
        assert_eq!(state.rows().len(), 8);
        assert_eq!(state.current, Step::Drag);
        assert!(state.proxy_row().is_some());
        state.dropped(false);
        assert_eq!(state.current, Step::Drag);
        state.dropped(true);
        state.observe(picker);
        assert_eq!(state.current, Step::Add);
        assert!(state.proxy_row().is_some());
        assert_eq!(state.active(), 3);
        state.observe(sheet(540., 342.));
        assert_eq!(state.current, Step::Scope);
        state.observe(sheet(540., 770.));
        assert_eq!(state.current, Step::Review);
        state.observe(Surfaces {
            system_prompt: true,
            ..Default::default()
        });
        assert_eq!(state.current, Step::Authenticate);
        assert!(!state.finished_prompt());
        state.observe(sheet(260., 203.));
        assert_eq!(state.current, Step::Reopen);
        assert!(!state.finished_prompt());
        state.observe(Surfaces::default());
        assert!(state.finished_prompt());
    }

    #[test]
    fn cancelled_chooser_or_authentication_never_implies_restart() {
        let mut s = Steps::default();
        s.observe(Surfaces {
            picker: true,
            ..Default::default()
        });
        s.dropped(true);
        s.observe(Surfaces::default());
        assert_eq!(s.current, Step::List);
        assert!(s.proxy_row().is_none());
        s.observe(Surfaces {
            system_prompt: true,
            ..Default::default()
        });
        s.observe(Surfaces::default());
        assert_eq!(s.current, Step::List);
        assert!(!s.finished_prompt());
        s.choose(5);
        assert!(!s.finished_prompt());
    }

    #[test]
    fn existing_toggle_skips_picker_and_cancel_returns_to_list() {
        let mut state = Steps::default();
        state.observe(sheet(540., 756.));
        assert_eq!(state.current, Step::Review);
        assert_eq!(state.active(), 3);
        assert!(state.proxy_row().is_none());
        state.observe(Surfaces::default());
        assert_eq!(state.current, Step::List);
        assert!(!state.finished_prompt());
        state.observe(Surfaces {
            picker: true,
            ..Default::default()
        });
        state.observe(Surfaces::default());
        assert_eq!(state.rows().len(), 6);
        assert!(state.proxy_row().is_none());
        state.choose(0);
        assert_eq!(state.current, Step::Open);
        state.choose(1);
        state.choose(99);
        assert_eq!(state.current, Step::List);
        assert!(state.proxy_row().is_none());
        state.observe(sheet(480., 294.));
        assert_eq!(state.current, Step::Scope);
    }
}

#[cfg(test)]
mod paths {
    use super::*;
    use egui::vec2;
    #[test]
    fn real_add_picker_does_not_require_a_recent_apps_menu() {
        let mut s = Steps::default();
        s.observe(Surfaces::default());
        assert!(!s.rows().contains(&Step::Menu));
        assert_eq!(s.current, Step::Open);
        s.observe(Surfaces {
            picker: true,
            ..Default::default()
        });
        assert_eq!(s.active(), 2);
        assert!(s.proxy_row().is_some());
        s.dropped(true);
        assert_eq!(s.active(), 3);
        s.observe(Surfaces {
            sheet: Some(vec2(540., 318.)),
            ..Default::default()
        });
        assert_eq!(s.current, Step::Scope);
        s.observe(Surfaces {
            sheet: Some(vec2(540., 770.)),
            ..Default::default()
        });
        assert_eq!(s.current, Step::Review);
        s.observe(Surfaces {
            sheet: Some(vec2(260., 210.)),
            behind_sheet: Some(vec2(540., 770.)),
            ..Default::default()
        });
        assert_eq!(s.current, Step::Authenticate);
        assert!(!s.finished_prompt());
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::*;
    use crate::i18n::Locale;
    use egui::vec2;

    fn page(page: Page) -> Surfaces {
        Surfaces {
            page: Some(page),
            ..Default::default()
        }
    }

    #[test]
    fn opens_the_list_before_scope_and_goes_back_without_granting() {
        let mut steps = Steps::default();
        steps.observe(page(Page::Parent));
        assert_eq!(steps.active(), 0);
        assert_eq!(steps.rows()[..2], [Step::Open, Step::List]);
        steps.observe(page(Page::Detail));
        assert_eq!(steps.active(), 1);
        assert_eq!(steps.current, Step::List);
        steps.observe(page(Page::Detail));
        assert_eq!(steps.active(), 1);
        steps.observe(page(Page::Parent));
        assert_eq!(steps.active(), 0);
        steps.observe(page(Page::Detail));
        let mut picker = page(Page::Detail);
        picker.picker = true;
        steps.observe(picker);
        assert_eq!(steps.active(), 2);
        steps.dropped(true);
        assert_eq!(steps.active(), 3);
        steps.observe(page(Page::Detail));
        assert_eq!(steps.active(), 1);
        assert_eq!(steps.current, Step::List);
        steps.observe(Surfaces {
            sheet: Some(vec2(550., 330.)),
            ..page(Page::Detail)
        });
        assert_eq!(steps.current, Step::Scope);
        steps.observe(page(Page::Detail));
        assert_eq!(steps.active(), 1);
        assert!(!steps.finished_prompt());
    }

    #[test]
    fn manually_selecting_a_step_never_manufactures_a_picker_or_quit() {
        let mut steps = Steps::default();
        steps.observe(Surfaces::default());
        for i in 0..6 {
            steps.choose(i);
            steps.observe(Surfaces::default());
            assert_eq!(steps.active(), i);
            assert!(steps.proxy_row().is_none());
            assert!(!steps.finished_prompt());
        }
    }

    #[test]
    fn each_ui_and_system_language_pair_keeps_control_names_together() {
        for &folira in Locale::ALL {
            for &mac in Locale::ALL {
                let s = folira.strings();
                let sys = mac.strings();
                let captions = Captions::localized(s, sys, |key, default| match key {
                    "ALL_FILES" => sys.perm_mode_full.to_owned(),
                    "APP_PICKER_ADD" => "Add Item".to_owned(),
                    _ => default.to_owned(),
                });
                assert_eq!(captions.pane_title, sys.perm_mode_full);
                for (step, button) in [
                    (Step::Open, sys.perm_mode_full),
                    (Step::Add, "Add Item"),
                    (Step::Authenticate, sys.fda_password_button),
                    (Step::Authenticate, sys.fda_modify_button),
                    (Step::Review, "Turn On Full Disk Access"),
                    (Step::Scope, "Bypass System Protections"),
                    (Step::Reopen, "Quit & Reopen"),
                ] {
                    let text = captions.label(step, s);
                    assert!(
                        text.contains(&control_name(button)),
                        "{} / {} {text}",
                        folira.code(),
                        mac.code()
                    );
                    assert!(!text.contains(['{', '}']));
                }
                assert_eq!(captions.label(Step::List, s), s.fda_list_ready);
            }
        }
    }
}
