use crate::{
    app::search::Action,
    browser::Op,
    panels::View,
    unified::{Library, SearchState},
};
use egui::{Context, Id, Key, Modifiers, Rect, Ui};
use fs_query::complete::{CompletionItem, apply_completion, complete_with};
use std::{ops::Range, sync::Arc};
use ui_kit::{components as c, layers};
mod row;
use row::paint_row;

const STATE_KEY: &str = "folira-search-autocomplete";
const POPOVER_KEY: &str = "folira-search-autocomplete-popover";

#[derive(Clone, Default)]
struct AutocompleteState {
    open: bool,
    selected: usize,
    user_selected: bool,
    dismissed_for: Option<(String, usize)>,
    last_query: String,
    last_menu: Option<Arc<[Suggestion]>>,
    history: Option<HistoryMatches>,
    extensions: Option<Arc<Extensions>>,
    recent: bool,
    composing: Option<Id>,
    pointer: Option<egui::Pos2>,
    menu_rect: Option<Rect>,
    pending_cursor: Option<(String, usize)>,
}

#[must_use]
pub(crate) fn is_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<AutocompleteState>(Id::new(STATE_KEY)))
        .is_some_and(|s| s.open)
}

#[must_use]
pub(crate) fn user_selected(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<AutocompleteState>(Id::new(STATE_KEY)))
        .is_some_and(|s| s.open && s.user_selected)
}

pub(crate) fn dismiss(ctx: &Context) {
    ctx.data_mut(|d| {
        let st = d.get_temp_mut_or_default::<AutocompleteState>(Id::new(STATE_KEY));
        st.open = false;
        st.recent = false;
        st.user_selected = false;
        st.dismissed_for = Some((st.last_query.clone(), st.last_query.len()));
    });
}

fn char_to_byte(text_str: &str, char_idx: usize) -> usize {
    text_str
        .char_indices()
        .nth(char_idx)
        .map_or(text_str.len(), |(byte, _)| byte)
}

fn byte_to_char(text_str: &str, byte_idx: usize) -> usize {
    let clamped = byte_idx.min(text_str.len());
    text_str[..clamped].chars().count()
}

struct Extensions {
    versions: Vec<(u64, u64)>,
    labels: Vec<String>,
}

impl Extensions {
    fn version(index: &fs_index::VolumeIndex) -> (u64, u64) {
        (index.revision().0, index.changes().entries)
    }
    fn ranked<'a>(indices: impl Iterator<Item = &'a fs_index::VolumeIndex>) -> Self {
        const LIMIT: usize = 12;
        let mut top: Vec<(u32, &str)> = Vec::with_capacity(LIMIT + 1);
        let mut versions = Vec::new();
        for index in indices {
            versions.push(Self::version(index));
            for (id, totals) in index.extension_stats().iter().enumerate().skip(1) {
                let files = totals.files;
                if files == 0 || (top.len() == LIMIT && files <= top[LIMIT - 1].0) {
                    continue;
                }
                let Ok(ext) = std::str::from_utf8(index.extension(id as u16)) else {
                    continue;
                };
                if ext.is_empty() || ext.contains([',', ';', '/']) {
                    continue;
                }
                if let Some(pos) = top.iter().position(|e| e.1 == ext) {
                    if top[pos].0 >= files {
                        continue;
                    }
                    top.remove(pos);
                }
                let at = top.partition_point(|e| e.0 >= files);
                top.insert(at, (files, ext));
                top.truncate(LIMIT);
            }
        }
        Self {
            versions,
            labels: top.into_iter().map(|(_, ext)| ext.to_owned()).collect(),
        }
    }
}

fn extensions<'a>(
    cache: &mut Option<Arc<Extensions>>,
    indices: impl Iterator<Item = &'a fs_index::VolumeIndex> + Clone,
) -> impl Iterator<Item = &str> {
    // Counts change with membership or names. Metadata-only writes leave
    // the ranking intact. An index replacement has its own identity.
    if cache.as_ref().is_none_or(|old| {
        !old.versions
            .iter()
            .copied()
            .eq(indices.clone().map(Extensions::version))
    }) {
        *cache = Some(Arc::new(Extensions::ranked(indices)));
    }
    cache
        .as_ref()
        .expect("extension ranking")
        .labels
        .iter()
        .map(String::as_str)
}

fn set_edit_cursor(ctx: &Context, edit_id: Id, char_pos: usize) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, edit_id) {
        let cur = egui::text::CCursor::new(char_pos);
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(cur)));
        state.store(ctx, edit_id);
    }
}

#[derive(Clone)]
enum Suggestion {
    Syntax(CompletionItem, Range<usize>),
    History(Box<SearchState>),
}
#[derive(Clone)]
struct HistoryMatches {
    revision: u64,
    query: String,
    active: SearchState,
    locale: &'static str,
    indices: Vec<usize>,
    titles: Arc<[String]>,
}
fn history_title<'a>(
    state: &'a SearchState,
    strings: &crate::i18n::Strings,
) -> std::borrow::Cow<'a, str> {
    if state.text.trim().is_empty() && !state.advanced.is_empty() {
        crate::app::search::advanced::labels::chips(state, strings)
            .title
            .clone()
            .into()
    } else if state.text.trim().is_empty() {
        crate::app::search::description(state, strings).into()
    } else {
        state.text.as_str().into()
    }
}
impl AutocompleteState {
    fn ranked(
        &mut self,
        lib: &Library,
        text: &str,
        active: &SearchState,
        strings: &crate::i18n::Strings,
    ) -> &[usize] {
        let revision = lib.history_revision();
        let options = active.options;
        if self.history.as_ref().is_none_or(|h| {
            h.revision != revision
                || h.query != text
                || &h.active != active
                || h.locale != strings.recent_searches
        }) {
            // Parse the visual summaries once per library revision. Typing
            // more characters re-ranks the same labels and original syntax.
            let titles: Arc<[String]> = if let Some(cache) = &self.history
                && cache.revision == revision
                && cache.locale == strings.recent_searches
            {
                cache.titles.clone()
            } else {
                lib.history()
                    .iter()
                    .map(|entry| {
                        let mut title = history_title(entry, strings).into_owned();
                        if !entry.conditions().is_empty() {
                            title.push(' ');
                            title.push_str(entry.conditions());
                        }
                        title
                    })
                    .collect()
            };
            let candidates = titles
                .iter()
                .enumerate()
                .map(|(i, label)| (i, label.as_str()));
            let mut query = active.clone();
            text.clone_into(&mut query.text);
            let key = query.library_key();
            let mut indices = fs_query::rank_text(text, options, candidates, 9);
            indices.retain(|&i| lib.history()[i].library_key() != key);
            self.history = Some(HistoryMatches {
                revision,
                query: text.to_owned(),
                active: active.clone(),
                locale: strings.recent_searches,
                indices,
                titles,
            });
        }
        &self.history.as_ref().expect("ranked").indices
    }
    fn suggestions(&mut self, view: &View<'_>, text: &str, cursor: usize) -> Vec<Suggestion> {
        let active = &view.model.filter.state;
        let mut items = vec![];
        if let Some(menu) = complete_with(text, cursor, active.options, || {
            let indices = view
                .catalog
                .into_iter()
                .flat_map(|c| c.volumes.values())
                .map(crate::engine::Loaded::index);
            extensions(&mut self.extensions, indices)
        }) {
            items.extend(
                menu.items
                    .into_iter()
                    .map(|v| Suggestion::Syntax(v, menu.replace_range.clone())),
            );
        }
        if (!text.is_empty() || self.recent)
            && cursor == text.len()
            && let Some(lib) = view.library
            && lib.history_settings().0
        {
            let ranked = self
                .ranked(lib, text, active, view.strings)
                .iter()
                .map(|&i| &lib.history()[i]);
            let reserve = if items.is_empty() { 8 } else { 3 };
            let records: Vec<_> = ranked
                .take(reserve)
                .cloned()
                .map(Box::new)
                .map(Suggestion::History)
                .collect();
            items.truncate(8 - records.len());
            items.extend(records);
        }
        items
    }
}

fn accept_item(
    ctx: &Context,
    edit: &egui::Response,
    text: &str,
    item: &Suggestion,
    state: &mut AutocompleteState,
    out: &mut Vec<Op>,
) {
    let (next, pos) = match item {
        Suggestion::Syntax(item, range) => {
            let (value, byte) = apply_completion(text, range.clone(), item);
            let pos = byte_to_char(&value, byte);
            out.push(Op::Text(value.clone()));
            (value, pos)
        }
        Suggestion::History(saved) => {
            out.push(Action::Apply((**saved).clone()).op());
            (saved.text.clone(), saved.text.chars().count())
        }
    };
    set_edit_cursor(ctx, edit.id, pos);
    edit.request_focus();
    state.open = false;
    state.recent = false;
    state.selected = 0;
    state.user_selected = false;
    state.last_query.clone_from(&next);
    state.dismissed_for =
        matches!(item, Suggestion::History(_)).then(|| (next.clone(), next.len()));
    state.pending_cursor = Some((next, pos));
    ctx.request_repaint();
}

#[derive(Default, Clone, Copy)]
pub(super) struct PopupKey {
    delta: isize,
    accept: bool,
    dismiss: bool,
}

// A single-line TextEdit consumes Return and may move the caret on arrows.
// Route keys before drawing it, only for an already visible, focused menu.
pub(super) fn before_input(ctx: &Context) -> PopupKey {
    let input_id =
        ctx.data(|d| d.get_temp::<Id>(Id::new(crate::app::navigation::SEARCH_INPUT_ID_KEY)));
    let focused = input_id.is_some() && ctx.memory(egui::Memory::focused) == input_id;
    let (open, selected, mut composing) = ctx
        .data(|d| d.get_temp::<AutocompleteState>(Id::new(STATE_KEY)))
        .map_or((false, false, false), |s| {
            (s.open, s.user_selected, s.composing.is_some())
        });
    let ime = ctx.input(|i| {
        let mut active = false;
        for event in &i.events {
            if let egui::Event::Ime(e) = event {
                match e {
                    egui::ImeEvent::Preedit(text) => {
                        composing = !text.is_empty();
                        active = true;
                    }
                    egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled => {
                        composing = false;
                        active = true;
                    }
                    egui::ImeEvent::Enabled => (),
                }
            }
        }
        active
    });
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<AutocompleteState>(Id::new(STATE_KEY))
            .composing = input_id.filter(|_| composing && focused);
    });
    if !open || ime || composing || !focused || egui::Popup::is_any_open(ctx) {
        return PopupKey::default();
    }
    let keys = ctx.input_mut(|i| {
        let mut delta = 0;
        i.events.retain(|e| {
            if let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = e
                && modifiers.is_none()
            {
                match key {
                    Key::ArrowUp => delta -= 1,
                    Key::ArrowDown => delta += 1,
                    _ => return true,
                }
                return false;
            }
            true
        });
        let dismiss = i.consume_key(Modifiers::NONE, Key::Escape);
        let accept = c::take_tab(i, false)
            || ((selected || delta != 0) && i.consume_key(Modifiers::NONE, Key::Enter));
        PopupKey {
            delta,
            accept,
            dismiss,
        }
    });
    if keys.delta != 0 || keys.accept || keys.dismiss {
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    }
    keys
}

fn choose(
    state: &mut AutocompleteState,
    key: PopupKey,
    items: &[Suggestion],
    cursor: usize,
) -> bool {
    let n = items.len();
    state.selected = state.selected.min(n - 1);
    if key.dismiss {
        state.dismissed_for = Some((state.last_query.clone(), cursor));
        state.user_selected = false;
        state.recent = false;
        return false;
    }
    if key.delta != 0 {
        let base = if state.user_selected {
            state.selected.cast_signed()
        } else if key.delta > 0 {
            -1
        } else {
            0
        };
        state.selected = (base + key.delta)
            .rem_euclid(n.cast_signed())
            .cast_unsigned();
        state.user_selected = true;
    }
    key.accept
}

fn retire_history(ctx: &Context, state: &mut AutocompleteState, library: Option<&Library>) {
    let Some(h) = &state.history else { return };
    if let Some(lib) = library
        && lib.history_settings().0
        && !lib.history().is_empty()
    {
        if lib.history_revision() != h.revision {
            state.history = None;
        }
        return;
    }
    state.history = None;
    // Clearing history must also release any fading, non-interactive copy.
    layers::discard_popover(ctx, Id::new(POPOVER_KEY));
}

pub(super) fn show(
    view: &View<'_>,
    ui: &Ui,
    edit: &egui::Response,
    text: &str,
    key: PopupKey,
    out: &mut Vec<Op>,
) {
    let ctx = ui.ctx().clone();
    let id = Id::new(STATE_KEY);
    let mut state =
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<AutocompleteState>(id)));
    if let Some((expected, pos)) = state.pending_cursor.take()
        && expected == text
    {
        set_edit_cursor(&ctx, edit.id, pos);
        edit.request_focus();
    }
    let cursor = egui::TextEdit::load_state(&ctx, edit.id)
        .and_then(|s| s.cursor.char_range())
        .map_or(text.len(), |r| char_to_byte(text, r.primary.index));
    let (pointer, press) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_pressed()));
    let inside =
        state.open && pointer.is_some_and(|p| state.menu_rect.is_some_and(|r| r.contains(p)));
    let focus = edit.has_focus() || inside && press;
    let moved = pointer != state.pointer;
    state.pointer = pointer;
    if state.last_query != text || edit.clicked() {
        text.clone_into(&mut state.last_query);
        state.selected = 0;
        state.user_selected = false;
        state.dismissed_for = None;
        state.recent = text.is_empty() && edit.clicked();
    }
    let dismissed = state
        .dismissed_for
        .as_ref()
        .is_some_and(|(s, c)| s == text && *c == cursor);
    let live =
        if focus && state.composing.is_none() && !dismissed && !egui::Popup::is_any_open(&ctx) {
            state.suggestions(view, text, cursor)
        } else {
            vec![]
        };
    let mut visible = !live.is_empty();
    if visible {
        if choose(&mut state, key, &live, cursor) {
            accept_item(&ctx, edit, text, &live[state.selected], &mut state, out);
            visible = false;
        } else if key.dismiss {
            visible = false;
        }
    }
    state.open = visible;
    state.last_menu = visible.then(|| live.into());
    state.menu_rect = None;
    if !visible {
        retire_history(&ctx, &mut state, view.library);
    }
    if let Some(menu) = state.last_menu.clone() {
        let anchor = c::text_input_frame_rect(&ctx, edit.id).unwrap_or(edit.rect);
        let size = anchor.width().clamp(300., 520.);
        let mut clicked = None;
        let mut rect = None;
        layers::popover(&ctx, Id::new(POPOVER_KEY), anchor, size, |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            for (i, item) in menu.iter().enumerate() {
                let key_hint = (i == state.selected).then_some(if state.user_selected {
                    c::Icon::Return
                } else {
                    c::Icon::Tab
                });
                let res = paint_row(ui, item, view.strings, key_hint);
                if key.delta != 0 && i == state.selected {
                    res.scroll_to_me(None);
                }
                if res.hovered() {
                    if moved && key.delta == 0 && state.selected != i {
                        state.selected = i;
                        ctx.request_repaint();
                    }
                    if press || res.clicked() {
                        clicked = Some(i);
                    }
                }
            }
            rect = Some(ui.min_rect().intersect(ui.clip_rect()));
        });
        state.menu_rect = rect;
        if rect.is_none() {
            state.last_menu = None;
        }
        if let Some(i) = clicked {
            accept_item(&ctx, edit, text, &menu[i], &mut state, out);
        }
    }
    if !focus {
        state.selected = 0;
        state.user_selected = false;
        state.recent = false;
    }
    ctx.data_mut(|d| d.insert_temp(id, state));
}

#[cfg(test)]
mod tests;
