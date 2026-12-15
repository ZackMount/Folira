use super::{SearchState, Suggestion};
use crate::i18n::Strings;
use egui::Ui;
use fs_query::complete::{CompletionKind, DescKey};
use ui_kit::{components as c, theme::palette};
fn desc_text(key: DescKey, s: &Strings) -> &'static str {
    match key {
        DescKey::Ext => s.ac_ext,
        DescKey::Dm => s.ac_dm,
        DescKey::Dc => s.ac_dc,
        DescKey::Size => s.ac_size,
        DescKey::Alloc => s.ac_alloc,
        DescKey::Path => s.ac_path,
        DescKey::Parent => s.ac_parent,
        DescKey::File => s.ac_file,
        DescKey::Folder => s.ac_folder,
        DescKey::Empty => s.ac_empty,
        DescKey::Dataless => s.ac_dataless,
        DescKey::Hidden => s.ac_hidden,
        DescKey::Symlink => s.ac_symlink,
        DescKey::Trashed => s.ac_trashed,
        DescKey::Depth => s.ac_depth,
        DescKey::Dup => s.ac_dup,
        DescKey::Regex => s.ac_regex,
        DescKey::Case => s.ac_case,
        DescKey::WholeWord => s.ac_ww,
        DescKey::Typo => s.ac_typo,
        DescKey::DateToday => s.ac_today,
        DescKey::DateYesterday => s.ac_yesterday,
        DescKey::DateLast24h => s.ac_24h,
        DescKey::DateLast7d => s.ac_7d,
        DescKey::DateLast30d => s.ac_30d,
        DescKey::DateThisWeek => s.ac_thisweek,
        DescKey::DateThisMonth => s.ac_thismonth,
        DescKey::DateThisYear => s.ac_thisyear,
        DescKey::DateRange => s.ac_date_range,
        DescKey::DateUnknown => s.ac_date_unknown,
        DescKey::SizeGt100mb => s.ac_size_100mb,
        DescKey::SizeGt1gb => s.ac_size_1gb,
        DescKey::SizeGt10mb => s.ac_size_10mb,
        DescKey::SizeLt1mb => s.ac_size_lt_1mb,
        DescKey::SizeRange => s.ac_size_range,
        DescKey::SizeEmpty => s.ac_size_empty,
        DescKey::SizeUnit => s.ac_size_unit,
        DescKey::DupName => s.ac_dup_name,
        DescKey::DupSize => s.ac_dup_size,
        DescKey::DepthLevel => s.ac_depth_level,
        DescKey::Extension => s.ac_extension,
        DescKey::PathExample => s.ac_path_example,
    }
}

fn details(saved: &SearchState, s: &Strings) -> String {
    format!(
        "{} · {}",
        s.recent_searches,
        crate::app::search::saved_details(saved, s, false, false)
    )
}
pub(super) fn paint_row(
    ui: &mut Ui,
    item: &Suggestion,
    s: &Strings,
    hint: Option<c::Icon>,
) -> egui::Response {
    let p = palette(ui.ctx());
    let (label, desc, color) = match item {
        Suggestion::Syntax(v, _) => (
            std::borrow::Cow::Borrowed(v.label.as_str()),
            desc_text(v.desc, s).to_owned(),
            match v.kind {
                CompletionKind::Modifier => p.accent[0],
                CompletionKind::Value => p.text,
            },
        ),
        Suggestion::History(saved) => (super::history_title(saved, s), details(saved, s), p.text),
    };
    let icon = matches!(item, Suggestion::History(_)).then_some(c::Icon::History);
    c::suggestion_row(ui, &label, &desc, color, icon, hint)
}
