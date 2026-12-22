mod bindings;
mod dispatch;
mod search;
mod table;
pub use search::SearchTool;

pub use bindings::{Binding, DEFAULT_HOTKEY, ShortcutMap, format_global_hotkey};
pub(crate) use dispatch::take_page;
pub use dispatch::{Spec, consume_command, pressed, spec_for};
pub use table::{capture_label, table, workspace_name};

use crate::i18n::Strings;
use serde::{Deserialize, Serialize};
use ui_kit::{
    components::Icon,
    tiles::{Axis, Node, Tiles},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Panel {
    Volumes,
    Search,
    Inspector,
    Tree,
    Extensions,
    Map,
    Events,
    Server,
    Transfers,
}

impl Panel {
    pub const ALL: [Self; 9] = [
        Self::Volumes,
        Self::Search,
        Self::Inspector,
        Self::Tree,
        Self::Extensions,
        Self::Map,
        Self::Events,
        Self::Server,
        Self::Transfers,
    ];
    pub fn describe(self, s: &Strings) -> (&'static str, Icon) {
        match self {
            Self::Volumes => (s.volumes, Icon::Stack),
            Self::Search => (s.search, Icon::Search),
            Self::Inspector => (s.inspector, Icon::Info),
            Self::Tree => (s.tree, Icon::Folder),
            Self::Extensions => (s.extensions, Icon::Stack),
            Self::Map => (s.map, Icon::Grid),
            Self::Events => (s.events, Icon::Pulse),
            Self::Server => (s.server, Icon::Globe),
            Self::Transfers => (s.transfers, Icon::Share),
        }
    }
}

pub fn defaults() -> Tiles<Panel> {
    use Axis::{Across, Down};
    use Panel::{Events, Extensions, Inspector, Map, Search, Server, Transfers, Tree, Volumes};
    let t = Node::tile;
    let split = Node::split;
    Tiles::new([
        (
            split(
                Across,
                0.165,
                t(Volumes),
                split(Across, 0.765, t(Search), t(Inspector)),
            ),
            Search,
        ),
        (
            split(
                Across,
                0.81,
                split(
                    Down,
                    0.48,
                    split(Across, 0.76, t(Tree), t(Extensions)),
                    t(Map),
                ),
                t(Inspector),
            ),
            Tree,
        ),
        (t(Events), Events),
        (split(Across, 0.36, t(Server), t(Transfers)), Server),
    ])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    SearchTool(SearchTool),
    ToggleHttpServer,
    ShareFolder,
    EventPause,
    EventFollow,
    EventClear,
    ExportCsv,
    ExportJson,
    Deep,
    FocusSearch,
    Rescan,
    DiskBack,
    DiskForward,
    DiskUp,
    JumpTop,
    JumpBottom,
    ExpandSubtree,
    FocusEventFilter,
    FocusPaneUp,
    FocusPaneDown,
    FocusPaneLeft,
    FocusPaneRight,
    NextPane,
    PrevPane,
    ResizePaneUp,
    ResizePaneDown,
    ResizePaneLeft,
    ResizePaneRight,
    PrevTab,
    NextTab,
    NextWorkspace,
    PrevWorkspace,
    SelectAll,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    MapZoomIn,
    MapZoomOut,
    MapZoomReset,
    MapPanUp,
    MapPanDown,
    MapPanLeft,
    MapPanRight,
    OpenItem,
    Reveal,
    CopyFiles,
    CutFiles,
    PasteFiles,
    CopyPaths,
    QuickLook,
    Exclude,
    RestoreFromTrash,
    Trash,
    Analyze,
    Summon,
    Hide,
    Quit,
    About,
    CheckUpdates,
    Preferences,
    Theme,
    Notifications,
    Clear,
    Workspace(usize),
    Open(Panel),
    Maximize,
    Detach,
    Close,
    DockAll,
    Reset,
    Probe,
    Privacy,
    PermissionGuide,
    NewWorkspace,
}

impl Command {
    pub const FILE: [Self; 12] = [
        Self::OpenItem,
        Self::QuickLook,
        Self::Reveal,
        Self::CopyFiles,
        Self::CutFiles,
        Self::PasteFiles,
        Self::CopyPaths,
        Self::Analyze,
        Self::ShareFolder,
        Self::Exclude,
        Self::RestoreFromTrash,
        Self::Trash,
    ];
    pub fn file(self) -> bool {
        Self::FILE.contains(&self) || matches!(self,Self::SearchTool(tool) if tool.needs_item())
    }
    pub fn is_pane_nav(self) -> bool {
        matches!(
            self,
            Self::FocusPaneUp
                | Self::FocusPaneDown
                | Self::FocusPaneLeft
                | Self::FocusPaneRight
                | Self::NextPane
                | Self::PrevPane
                | Self::ResizePaneUp
                | Self::ResizePaneDown
                | Self::ResizePaneLeft
                | Self::ResizePaneRight
                | Self::PrevTab
                | Self::NextTab
        )
    }
    pub fn is_map_camera(self) -> bool {
        matches!(
            self,
            Self::MapZoomIn
                | Self::MapZoomOut
                | Self::MapZoomReset
                | Self::MapPanUp
                | Self::MapPanDown
                | Self::MapPanLeft
                | Self::MapPanRight
        )
    }
    /// Commands dispatched directly by the context-aware keyboard navigator rather than the
    /// generic fallback pass in [`pressed`].
    pub fn handled_by_navigation(self) -> bool {
        self.is_pane_nav()
            || self.is_map_camera()
            || matches!(self, Self::JumpTop | Self::JumpBottom | Self::ExpandSubtree)
    }
    /// Commands whose shortcuts overlap standard macOS text-editing keys (`⌘A`, `⌘C`, `⌘↑`,
    /// `Enter`, `Space`, `⌘⌫`, `⌥Arrows`) and therefore yield whenever a text field has focus
    /// (and are not registered as `AppKit` menu bar accelerators).
    pub fn yields_to_text_input(self) -> bool {
        self.file()
            || self.is_pane_nav()
            || self.is_map_camera()
            || matches!(
                self,
                Self::SelectAll
                    | Self::DiskUp
                    | Self::JumpTop
                    | Self::JumpBottom
                    | Self::ExpandSubtree
            )
    }
    /// Whether this command may be bound to a bare key (or Shift+key without Cmd/Opt/Ctrl).
    pub fn allows_bare_key(self) -> bool {
        self.file()
            || self.is_map_camera()
            || matches!(
                self,
                Self::DiskUp
                    | Self::JumpTop
                    | Self::JumpBottom
                    | Self::ExpandSubtree
                    | Self::EventPause
            )
    }
    /// Whether two commands can fire in overlapping UI contexts and therefore cannot share a binding.
    pub fn conflicts_with(self, other: Self) -> bool {
        if self == other {
            return false;
        }
        if (self.is_map_camera() && other == Self::ExpandSubtree)
            || (other.is_map_camera() && self == Self::ExpandSubtree)
        {
            return false;
        }
        !matches!(
            (self, other),
            (Self::DiskUp, Self::JumpTop) | (Self::JumpTop, Self::DiskUp)
        )
    }
    pub fn shortcut_id(self) -> Option<String> {
        let name = match self {
            Self::SearchTool(tool) => tool.id(),
            Self::FocusSearch => "focus_search",
            Self::ToggleHttpServer => "toggle_http",
            Self::Rescan => "rescan",
            Self::DiskBack => "disk_back",
            Self::DiskForward => "disk_forward",
            Self::DiskUp => "disk_up",
            Self::JumpTop => "jump_top",
            Self::JumpBottom => "jump_bottom",
            Self::ExpandSubtree => "expand_subtree",
            Self::FocusEventFilter => "focus_event_filter",
            Self::FocusPaneUp => "focus_pane_up",
            Self::FocusPaneDown => "focus_pane_down",
            Self::FocusPaneLeft => "focus_pane_left",
            Self::FocusPaneRight => "focus_pane_right",
            Self::NextPane => "next_pane",
            Self::PrevPane => "prev_pane",
            Self::ResizePaneUp => "resize_pane_up",
            Self::ResizePaneDown => "resize_pane_down",
            Self::ResizePaneLeft => "resize_pane_left",
            Self::ResizePaneRight => "resize_pane_right",
            Self::PrevTab => "prev_tab",
            Self::NextTab => "next_tab",
            Self::NextWorkspace => "next_workspace",
            Self::PrevWorkspace => "prev_workspace",
            Self::SelectAll => "select_all",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ZoomReset => "zoom_reset",
            Self::MapZoomIn => "map_zoom_in",
            Self::MapZoomOut => "map_zoom_out",
            Self::MapZoomReset => "map_zoom_reset",
            Self::MapPanUp => "map_pan_up",
            Self::MapPanDown => "map_pan_down",
            Self::MapPanLeft => "map_pan_left",
            Self::MapPanRight => "map_pan_right",
            Self::OpenItem => "open_item",
            Self::Reveal => "reveal",
            Self::QuickLook => "quick_look",
            Self::CopyFiles => "copy_files",
            Self::CutFiles => "cut_files",
            Self::PasteFiles => "paste_files",
            Self::CopyPaths => "copy_paths",
            Self::ShareFolder => "share_folder",
            Self::Analyze => "analyze",
            Self::Exclude => "exclude_from_index",
            Self::RestoreFromTrash => "restore_from_trash",
            Self::Trash => "trash",
            Self::CheckUpdates => "check_updates",
            Self::Preferences => "preferences",
            Self::Theme => "theme",
            Self::Notifications => "notifications",
            Self::Clear => "clear_notices",
            Self::NewWorkspace => "new_workspace",
            Self::Probe => "probe_access",
            Self::Privacy => "privacy_settings",
            Self::PermissionGuide => "permission_guide",
            Self::Maximize => "maximize",
            Self::Detach => "detach",
            Self::Close => "close",
            Self::DockAll => "dock_all",
            Self::Reset => "reset_layouts",
            Self::EventPause => "event_pause",
            Self::EventFollow => "event_follow",
            Self::EventClear => "event_clear",
            Self::ExportCsv => "export_csv",
            Self::ExportJson => "export_json",
            Self::Deep => "deep_io",
            Self::Workspace(i) if i < 9 => return Some(format!("workspace_{}", i + 1)),
            Self::Open(panel) => {
                let suffix = match panel {
                    Panel::Volumes => "volumes",
                    Panel::Search => "search",
                    Panel::Inspector => "inspector",
                    Panel::Tree => "tree",
                    Panel::Extensions => "extensions",
                    Panel::Map => "map",
                    Panel::Events => "events",
                    Panel::Server => "server",
                    Panel::Transfers => "transfers",
                };
                return Some(format!("open_panel_{suffix}"));
            }
            _ => return None,
        };
        Some(name.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Navigation,
    Map,
    Monitor,
    App,
    File,
    View,
    Panels,
    Window,
}

impl Group {
    pub const ALL: [Self; 5] = [
        Self::App,
        Self::File,
        Self::View,
        Self::Panels,
        Self::Window,
    ];
    pub const SHORTCUT_GROUPS: [Self; 8] = [
        Self::View,
        Self::Navigation,
        Self::Map,
        Self::File,
        Self::Window,
        Self::Monitor,
        Self::Panels,
        Self::App,
    ];
    pub fn title(self, s: &Strings) -> &'static str {
        match self {
            Self::Navigation => s.nav_group,
            Self::Map => s.map,
            Self::Monitor => s.events,
            Self::App => crate::NAME,
            Self::File => s.files,
            Self::View => s.view,
            Self::Panels => s.panels,
            Self::Window => s.window,
        }
    }
}

#[cfg(test)]
mod tests;
