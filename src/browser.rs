mod selection;
mod volume_set;
pub use selection::Selection;
#[cfg(test)]
pub use selection::Stamp;

use crate::{
    commands::Command,
    disk::{ExtSort, Metric, Object, Request, TreeSort},
    engine::{Filter, Loaded},
    i18n::Strings,
};
use egui::{Color32, Vec2};
use fs_index::{
    EntryFlags as F, EntryId as Id, GlobalEntryId as Key, VolumeId, VolumeIndex as Index,
    sort::SortColumn,
};
use fs_macos::{actions::Target, scanner::ScanProgress, volumes::Mount};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    sync::Arc,
};
use ui_kit::theme::Palette;
pub struct Card {
    pub mount: Mount,
    pub progress: Option<Arc<ScanProgress>>,
    pub failure: Option<String>,
}
const MAX_DISK_HISTORY: usize = 64;

#[derive(Default, Clone, Debug)]
pub struct DiskHistory {
    back: VecDeque<(VolumeId, Object)>,
    forward: VecDeque<(VolumeId, Object)>,
}

impl DiskHistory {
    pub fn push(&mut self, current: (VolumeId, Object)) {
        if self.back.back() == Some(&current) {
            return;
        }
        if self.back.len() >= MAX_DISK_HISTORY {
            self.back.pop_front();
        }
        self.back.push_back(current);
        self.forward.clear();
    }

    pub fn back(&mut self, current: (VolumeId, Object)) -> Option<(VolumeId, Object)> {
        let target = self.back.pop_back()?;
        if self.forward.len() >= MAX_DISK_HISTORY {
            self.forward.pop_front();
        }
        self.forward.push_back(current);
        Some(target)
    }

    pub fn forward(&mut self, current: (VolumeId, Object)) -> Option<(VolumeId, Object)> {
        let target = self.forward.pop_back()?;
        if self.back.len() >= MAX_DISK_HISTORY {
            self.back.pop_front();
        }
        self.back.push_back(current);
        Some(target)
    }

    #[must_use]
    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    #[must_use]
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum MountVisibility {
    #[default]
    User,
    All,
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum InputFocus {
    #[default]
    Idle,
    Focus,
    FocusEnd,
    Blur,
}

#[derive(Default)]
pub struct Model {
    pub mounts: MountVisibility,
    pub cards: BTreeMap<VolumeId, Card>,
    pub filter: Filter,
    pub ticket: u64,
    pub disk: Option<Request>,
    pub history: DiskHistory,
    pub extension: Option<u16>,
    pub selected: Selection,

    pub input_focus: InputFocus,
    pub auto_select_pending: bool,
    pub fda_dismissed: bool,
    pub hover: Option<Key>,
    pub reset_scroll: bool,
}
impl Model {
    pub fn request_for(&self, index: &Index) -> Request {
        let mut request = Request::new(index);
        if let Some(previous) = &self.disk {
            request.size = previous.size;
        }
        request
    }
}
pub enum Op {
    ShowRecovery(bool),
    Share(crate::app::sharing::Action),
    Event(crate::app::events::Action),
    Run(Command),
    Text(String),
    Options(fs_query::parser::Options),
    Preset(&'static str),
    Sort(SortColumn),
    Width(usize, f32),
    Focused,
    InputBlurred,
    Scrolled,
    SearchScrolled,
    ExtScrolled,
    HideFda,
    Enable(VolumeId, bool),
    Rescan(VolumeId),
    Choose(VolumeId),
    Metric(Metric),
    TreeSort(TreeSort),
    ExtSort(ExtSort),
    Expand(Id),
    ExpandSubtree(Id),
    Drill(Id),
    DiskBack,
    DiskForward,
    DiskUp,
    JumpFolder(VolumeId, Id),
    MapSize(Vec2),
    Extension(Option<u16>),
    FindExtension(u16),
    Hover(Option<Key>),
    TreeScrolled,
    ClearSelection,
    Select(Key, Option<usize>, egui::Modifiers, bool),
    SelectTree(Key, Option<usize>, egui::Modifiers),
    SelectSearchRange {
        range: Option<(usize, usize)>,
        primary_row: usize,
        additive: bool,
        begin: bool,
    },
    SelectTreeRange {
        range: Option<(usize, usize)>,
        primary_row: usize,
        additive: bool,
        begin: bool,
    },
    SelectEntries {
        volume: VolumeId,
        entries: Vec<Id>,
        primary: Option<Id>,
        additive: bool,
        begin: bool,
    },
    EndMarquee,
    MiddleClickFile(Key),
    DragFiles(Key),
    Context(Key, Command),
    Confirm,
    Cancel,
}
pub fn path(v: &Index, id: Id) -> PathBuf {
    let mut buf = vec![];
    v.write_path(id, false, &mut buf);
    OsString::from_vec(buf).into()
}
pub fn target(loaded: &Loaded, id: Id) -> Target {
    let v = loaded.index();
    let m = v.metadata(id);
    Target {
        path: path(v, id),
        inode: m.inode,
        created: m.created,
        device: if m.flags.contains(F::DATA_DEVICE) {
            loaded.data_device
        } else {
            loaded.device
        },
    }
}
pub fn name(v: &Index, id: Id) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(v.name(id))
}
pub fn ext(v: &Index, id: u16, s: &Strings) -> String {
    if id == 0 {
        s.no_ext.into()
    } else {
        format!(".{}", String::from_utf8_lossy(v.extension(id)))
    }
}
pub fn grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut result = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(ch);
    }
    result
}
pub fn compact_count(n: u64) -> String {
    match n {
        0..=999_999 => grouped(n as usize),
        1_000_000..=999_999_999 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.1}B", n as f64 / 1e9),
    }
}
pub fn bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut x = n as f64;
    let mut unit = "B";
    for u in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        if x < 1024. {
            break;
        }
        x /= 1024.;
        unit = u;
    }
    format!("{x:.1} {unit}")
}
pub fn date(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0).map_or_else(
        || seconds.to_string(),
        |d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        },
    )
}
pub fn fraction(n: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (n as f32 / total as f32).clamp(0., 1.)
    }
}
pub fn color(p: Palette, ext: &[u8]) -> Color32 {
    // Index extensions are already folded and have no leading dot.
    match ext {
        b"" => p.treemap.other,
        b"qcow2" | b"dmg" | b"iso" | b"img" => p.treemap.disk_image,
        b"hds" | b"vmdk" | b"vdi" | b"sparseimage" | b"sparsebundle" | b"vhd" | b"vhdx" => {
            p.treemap.virtual_disk
        }
        b"gguf" | b"safetensors" | b"onnx" | b"pt" | b"pth" | b"ckpt" | b"mlmodel"
        | b"mlpackage" => p.treemap.ai_model,
        b"mp4" | b"mov" | b"mkv" | b"avi" | b"webm" | b"m4v" | b"mpeg" | b"mts" => p.treemap.video,
        b"zip" | b"7z" | b"tar" | b"gz" | b"rar" | b"xz" | b"bz2" | b"zst" => p.treemap.archive,
        b"pak" | b"vpk" | b"ucas" | b"utoc" | b"upk" => p.treemap.game_pack,
        b"bin" | b"app" | b"pkg" | b"framework" | b"dylib" | b"so" | b"dll" | b"exe" => {
            p.treemap.app_binary
        }
        b"png" | b"jpg" | b"jpeg" | b"heic" | b"webp" | b"gif" | b"psd" | b"tif" | b"tiff"
        | b"exr" | b"svg" => p.treemap.image,
        b"mp3" | b"wav" | b"flac" | b"m4a" | b"aac" | b"ogg" | b"aiff" => p.treemap.audio,
        b"rs" | b"rlib" | b"o" | b"a" | b"d" | b"ts" | b"js" | b"py" | b"swift" | b"cpp" | b"c"
        | b"h" | b"go" | b"java" => p.treemap.code,
        b"pdf" | b"md" | b"txt" | b"json" | b"csv" | b"sqlite" | b"db" | b"docx" | b"xlsx"
        | b"log" => p.treemap.document,
        _ => {
            let hash = ext.iter().fold(0x811c_9dc5_u32, |h, b| {
                (h ^ u32::from(*b)).wrapping_mul(0x0100_0193)
            });
            let ring = p.treemap.as_array();
            ring[hash as usize % ring.len()]
        }
    }
}
pub fn chain(v: &Index, mut id: Id) -> Vec<Id> {
    let mut ids = vec![];
    while id != Id::NONE {
        ids.push(id);
        id = v.parent(id);
    }
    ids.reverse();
    ids
}

pub fn signed_bytes(delta: i64) -> String {
    let sign = match delta.cmp(&0) {
        std::cmp::Ordering::Less => "-",
        std::cmp::Ordering::Equal => "",
        std::cmp::Ordering::Greater => "+",
    };
    format!("{sign}{}", bytes(delta.unsigned_abs()))
}
// A journal delta is the difference of two unsigned file sizes and can exceed i64.
pub fn journal_bytes(delta: i128) -> String {
    match i64::try_from(delta) {
        Ok(value) => signed_bytes(value),
        Err(_) => format!(
            "{}{}",
            if delta < 0 { "-" } else { "+" },
            bytes(u64::try_from(delta.unsigned_abs()).expect("difference of two u64 sizes"))
        ),
    }
}
#[cfg(test)]
mod byte_tests {
    #[test]
    fn signs_and_full_journal_range() {
        assert_eq!(super::signed_bytes(0), "0 B");
        assert_eq!(super::signed_bytes(1024), "+1.0 KB");
        assert_eq!(super::signed_bytes(i64::MIN), "-8.0 EB");
        assert_eq!(super::journal_bytes(i128::from(u64::MAX)), "+16.0 EB");
    }
}
