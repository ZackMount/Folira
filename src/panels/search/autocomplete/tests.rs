use super::*;
use crate::{
    app::{events::Monitor, navigation::PanelFocus, sharing::Sharing},
    browser::{InputFocus, Model},
    i18n::EN,
    panels::{AccessState, events},
    preferences::DragConfig,
    unified::{Edit, FilterId, Store},
};
use egui::{Event, Pos2, RawInput, vec2};
use ui_kit::theme::{self, Look, Palette};

fn key(k: Key) -> Event {
    Event::Key {
        key: k,
        physical_key: Some(k),
        pressed: true,
        modifiers: Modifiers::NONE,
        repeat: false,
    }
}
struct Harness {
    _home: tempfile::TempDir,
    ctx: Context,
    model: Model,
    store: Store,
    share: Sharing,
    monitor: Monitor,
    time: f64,
}
impl Harness {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(home.path());
        let ctx = Context::default();
        let look = Look {
            reduce_motion: true,
            ..Default::default()
        };
        theme::apply(&ctx, look, Palette::new(false, look.accent));
        let model = Model::default();
        Self {
            _home: home,
            ctx,
            model,
            store,
            share: Sharing::new(),
            monitor: Monitor::default(),
            time: 0.,
        }
    }
    fn frame(&mut self, events: Vec<Event>) -> Vec<Op> {
        self.time += 0.1;
        let mut out = vec![];
        let view = View {
            sharing: &self.share,
            events: events::View {
                monitor: &self.monitor,
                store: None,
                drops: 0,
                exporting: false,
                strings: &EN,
                focused: false,
            },
            model: &self.model,
            widths: theme::COLUMNS,
            created_width: 140.,
            show_created_column: false,
            tree_name_width: None,
            catalog: None,
            strings: &EN,
            table: &[],
            access: AccessState::FullDisk,
            focus: PanelFocus::default(),
            drag: DragConfig::default(),
            library: Some(self.store.data()),
            can_paste_files: false,
        };
        drop(self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 500.))),
                events,
                time: Some(self.time),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| super::super::bar::input(&view, ui, &mut out));
            },
        ));
        self.model.input_focus = InputFocus::Idle;
        out
    }
    fn menu(&self) -> AutocompleteState {
        self.ctx
            .data(|d| d.get_temp::<AutocompleteState>(Id::new(STATE_KEY)))
            .unwrap()
    }
    fn query(&mut self, text: &str) {
        self.model.filter.state.text = text.to_owned();
        self.model.input_focus = InputFocus::FocusEnd;
        self.frame(vec![]);
        self.frame(vec![]);
    }
    fn record(&mut self, text: &str) -> SearchState {
        let mut v = SearchState {
            text: text.into(),
            sort: fs_query::SearchSort::Relevance,
            ..Default::default()
        };
        self.store
            .data()
            .activate(&mut v, FilterId::Documents)
            .unwrap();
        self.store.apply(Edit::Record(v.clone())).unwrap();
        v
    }
}
fn applied(ops: Vec<Op>) -> Option<SearchState> {
    ops.into_iter().find_map(|op| {
        if let Op::Search(action) = op
            && let Action::Apply(v) = *action
        {
            return Some(v);
        }
        None
    })
}
#[test]
fn ranked_history_accepts_first_down_and_return_as_one_query() {
    let mut h = Harness::new();
    let expected = h.record("report draft");
    h.record("annual report");
    h.query("rep");
    assert!(h.menu().open);
    assert_eq!(
        applied(h.frame(vec![key(Key::ArrowDown), key(Key::Enter)])),
        Some(expected.clone())
    );
    h.model.filter.state = expected;
    h.frame(vec![]);
    assert!(!h.menu().open);
}
#[test]
fn arrow_selection_tab_escape_and_history_privacy() {
    let mut h = Harness::new();
    let first = h.record("report draft");
    let second = h.record("annual report");
    h.query("rep");
    h.frame(vec![key(Key::ArrowUp)]);
    assert!(user_selected(&h.ctx));
    assert_eq!(applied(h.frame(vec![key(Key::Enter)])), Some(second));
    h.query("repo");
    assert_eq!(applied(h.frame(vec![key(Key::Tab)])), Some(first));
    h.query("repor");
    h.frame(vec![key(Key::Escape)]);
    h.frame(vec![]);
    assert!(!is_open(&h.ctx));
    h.store
        .apply(Edit::History {
            enabled: false,
            limit: 100,
        })
        .unwrap();
    h.query("rep");
    assert!(!h.menu().open && h.menu().last_menu.is_none());
    h.store
        .apply(Edit::History {
            enabled: true,
            limit: 100,
        })
        .unwrap();
    h.query("repo");
    assert!(h.menu().open);
    h.store.apply(Edit::ClearHistory).unwrap();
    h.frame(vec![]);
    assert!(!h.menu().open && h.menu().last_menu.is_none());
}
#[test]
fn syntax_and_history_coexist_without_replacing_the_wrong_range() {
    let mut h = Harness::new();
    h.record("ext:pdf draft");
    h.query("ex");
    let state = h.menu();
    let items = state.last_menu.unwrap();
    assert!(matches!(items.first(), Some(Suggestion::Syntax(..))));
    assert!(items.iter().any(|v| matches!(v, Suggestion::History(_))));
    let ops = h.frame(vec![key(Key::Tab)]);
    assert!(
        ops.iter()
            .any(|v| matches!(v,Op::Text(text) if text=="ext:"))
    );
    assert!(applied(ops).is_none());
}
#[test]
fn pointer_selects_a_history_entry_and_ime_does_not_accept_it() {
    let mut h = Harness::new();
    let expected = h.record("report 2026");
    h.query("rep");
    let target = h.menu().menu_rect.unwrap().center();
    h.frame(vec![Event::PointerMoved(target)]);
    let button = |pressed| Event::PointerButton {
        pos: target,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let press = applied(h.frame(vec![button(true)]));
    let release = applied(h.frame(vec![button(false)]));
    assert_eq!(press.or(release), Some(expected));
    h.query("repo");
    let events = vec![
        Event::Ime(egui::ImeEvent::Preedit("报".into())),
        key(Key::Enter),
    ];
    assert!(applied(h.frame(events)).is_none());
}

#[test]
fn clicking_empty_input_lists_recent_searches_with_saved_filters() {
    let mut h = Harness::new();
    let saved = h.record("Annual Report");
    h.record("Notes");
    h.query("");
    let id = h
        .ctx
        .data(|d| d.get_temp::<Id>(Id::new(crate::app::navigation::SEARCH_INPUT_ID_KEY)))
        .unwrap();
    let target = c::text_input_frame_rect(&h.ctx, id).unwrap().center();
    let button = |pressed| Event::PointerButton {
        pos: target,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![Event::PointerMoved(target), button(true)]);
    h.frame(vec![button(false)]);
    assert!(h.menu().open);
    let ops = h.frame(vec![
        key(Key::ArrowDown),
        key(Key::ArrowDown),
        key(Key::Enter),
    ]);
    assert_eq!(applied(ops), Some(saved));
}

#[test]
fn visual_history_ranks_the_readable_title_and_original_syntax() {
    let mut h = Harness::new();
    let visual = SearchState {
        advanced: "ext:jpg;png size:>33mb dm:last7d".into(),
        ..Default::default()
    };
    h.store.apply(Edit::Record(visual.clone())).unwrap();
    let mut ac = AutocompleteState::default();
    for query in ["last7d", "33 MB", EN.modified] {
        assert_eq!(
            ac.ranked(h.store.data(), query, &SearchState::default(), &EN),
            [0]
        );
    }
    h.store.apply(Edit::ClearHistory).unwrap();
    assert_eq!(
        ac.ranked(h.store.data(), "last7d", &SearchState::default(), &EN)
            .len(),
        0
    );
    h.store.apply(Edit::Record(visual.clone())).unwrap();
    h.query("last7");
    assert_eq!(
        applied(h.frame(vec![key(Key::ArrowDown), key(Key::Enter)])),
        Some(visual)
    );
}

#[test]
fn escape_after_arrow_selection_keeps_the_query_caret_and_does_not_reopen() {
    let mut h = Harness::new();
    h.record("2025");
    h.record("2026");
    h.query("20");
    h.frame(vec![key(Key::ArrowDown)]);
    h.frame(vec![key(Key::ArrowDown)]);
    let id = h.ctx.memory(egui::Memory::focused).unwrap();
    let caret = |ctx: &Context| {
        egui::TextEdit::load_state(ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap()
    };
    let before = caret(&h.ctx);
    assert!(h.menu().open && h.menu().user_selected);
    let result = h.frame(vec![key(Key::Escape)]);
    assert!(applied(result).is_none());
    assert_eq!(h.ctx.memory(egui::Memory::focused), Some(id));
    assert_eq!(caret(&h.ctx), before);
    assert_eq!(h.menu().dismissed_for, Some(("20".into(), 2)));
    for _ in 0..24 {
        h.frame(vec![]);
        assert!(!h.menu().open);
    }
    assert_eq!(h.model.filter.state.text, "20");
}
#[test]
fn extension_ranking_tracks_names_and_mounts_but_reuses_metadata_only_updates() -> anyhow::Result<()>
{
    use fs_index::{EntryId, Metadata, Volume, VolumeId, VolumeIndex};
    let volume = || Volume {
        id: VolumeId(1),
        name: "Synthetic".into(),
        mount: "/Example".into(),
        uuid: "001".into(),
    };
    let mut idx = VolumeIndex::new(volume(), Metadata::default())?;
    let mut original = Vec::new();
    for id in 1..=128 {
        original.push(idx.insert(
            EntryId::ROOT,
            format!("report.{id}").as_bytes(),
            Metadata {
                inode: id,
                ..Metadata::default()
            },
        )?);
    }
    let mut cache = None;
    let count = extensions(&mut cache, [&idx].into_iter()).count();
    assert_eq!(count, 12);
    let previous = cache.clone().unwrap();
    let mut metadata = idx.metadata(original[0]);
    metadata.modified += 1;
    idx.update(original[0], metadata);
    assert_eq!(extensions(&mut cache, [&idx].into_iter()).count(), count);
    assert!(Arc::ptr_eq(cache.as_ref().unwrap(), &previous));
    let mut ids = Vec::new();
    for id in 129..=131 {
        ids.push(idx.insert(
            EntryId::ROOT,
            format!("{id}.PDF").as_bytes(),
            Metadata {
                inode: id,
                ..Metadata::default()
            },
        )?);
    }
    assert_eq!(
        extensions(&mut cache, [&idx].into_iter()).next(),
        Some("pdf")
    );
    for id in ids {
        idx.remove(id);
    }
    assert!(!extensions(&mut cache, [&idx].into_iter()).any(|s| s == "pdf"));
    let other = VolumeIndex::new(volume(), Metadata::default())?;
    assert_eq!(extensions(&mut cache, [&other].into_iter()).count(), 0);
    assert_eq!(
        extensions(&mut cache, [&idx, &other].into_iter()).count(),
        12
    );
    assert_eq!(extensions(&mut cache, std::iter::empty()).count(), 0);
    Ok(())
}

#[test]
fn wide_extension_ranking_uses_visible_names_and_drops_recycled_spellings() -> anyhow::Result<()> {
    use fs_index::{EntryId, Metadata, Volume, VolumeId, VolumeIndex};
    let mut index = VolumeIndex::new(
        Volume {
            id: VolumeId(8),
            name: "x".into(),
            uuid: "8".into(),
            mount: "/x".into(),
        },
        Metadata::default(),
    )?;
    let first = crate::disk::seed_wide_extensions(&mut index)?;
    let second = index.insert(EntryId::ROOT, b"Program.swift", Metadata::default())?;
    let mut cache = None;
    assert_eq!(
        extensions(&mut cache, [&index].into_iter()).next(),
        Some("swift")
    );
    let old = index.ext(first);
    index.remove(second);
    index.move_entry(first, EntryId::ROOT, b"Kernel.metal")?;
    assert_eq!(index.ext(first), old);
    index.insert(EntryId::ROOT, b"Program.METAL", Metadata::default())?;
    let mut labels = extensions(&mut cache, [&index].into_iter());
    assert_eq!(labels.next(), Some("metal"));
    assert!(!labels.any(|label| label == "swift"));
    Ok(())
}
