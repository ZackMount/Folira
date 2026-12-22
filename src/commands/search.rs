use super::{
    Binding,
    bindings::{binding, binding_cmd_alt},
};
use crate::i18n::Strings;
use egui::Key;

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy)]
pub enum SearchTool {
    Folder,
    Global,
    Filters,
    Advanced,
    History,
    Bookmarks,
    Save,
    Export,
    Inside,
    Browse,
    Locate,
    Exact,
}
impl SearchTool {
    pub const ALL: [Self; 12] = [
        Self::Folder,
        Self::Global,
        Self::Filters,
        Self::Advanced,
        Self::History,
        Self::Bookmarks,
        Self::Save,
        Self::Export,
        Self::Inside,
        Self::Browse,
        Self::Locate,
        Self::Exact,
    ];
    pub fn label(self, s: &Strings) -> &'static str {
        match self {
            Self::Folder => s.choose_search_folder,
            Self::Global => s.everywhere,
            Self::Filters => s.presets,
            Self::Advanced => s.advanced_search,
            Self::History => s.recent_searches,
            Self::Bookmarks => s.bookmarks,
            Self::Save => s.save_search,
            Self::Export => s.export_list,
            Self::Inside => s.search_inside,
            Self::Browse => s.browse_files,
            Self::Locate => s.locate_result,
            Self::Exact => s.exact_search,
        }
    }
    pub fn needs_item(self) -> bool {
        matches!(
            self,
            Self::Inside | Self::Browse | Self::Locate | Self::Exact
        )
    }
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Folder => "scope_folder",
            Self::Global => "scope_all",
            Self::Filters => "filters",
            Self::Advanced => "advanced_search",
            Self::History => "search_history",
            Self::Bookmarks => "bookmarks",
            Self::Save => "bookmark_search",
            Self::Export => "export_list",
            Self::Inside => "search_inside",
            Self::Browse => "browse_files",
            Self::Locate => "locate_result",
            Self::Exact => "exact_search",
        }
    }
    pub(super) fn binding(self) -> Binding {
        let cmd = |k| binding(k, false, true);
        let shift = |k| binding(k, true, true);
        match self {
            Self::Folder => cmd(Key::L),
            Self::Global => shift(Key::L),
            Self::Filters => cmd(Key::K),
            Self::Advanced => binding_cmd_alt(Key::A),
            Self::History => cmd(Key::Y),
            Self::Bookmarks => cmd(Key::B),
            Self::Save => cmd(Key::D),
            Self::Export => cmd(Key::E),
            Self::Inside => shift(Key::K),
            Self::Browse => binding_cmd_alt(Key::B),
            Self::Locate => shift(Key::G),
            Self::Exact => binding_cmd_alt(Key::G),
        }
    }
}
