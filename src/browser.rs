mod selection;
mod volume_set;
pub use selection::Selection;
pub use selection::Stamp;

use crate::{
    commands::Command,
    disk::{ExtSort, Metric, Object, Request, TreeSort},
    engine::{Filter, Loaded, VolumeFailure},
    i18n::Strings,
};
use egui::Vec2;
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
pub struct Card {
    pub mount: Mount,
    pub progress: Option<Arc<ScanProgress>>,
    pub failure: Option<VolumeFailure>,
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
    pub(crate) insights: crate::app::search::Insights,
    pub ticket: u64,
    pub disk: Option<Request>,
    pub history: DiskHistory,
    pub selected: Selection,
    pub(crate) item_issue: Option<(u64, Key, crate::unified::Unavailable)>,
    pub(crate) refreshing_item: Option<Key>,

    pub input_focus: InputFocus,
    pub auto_select_pending: bool,
    pub hover: Option<Key>,
    pub reset_scroll: bool,
}
impl Model {
    pub(crate) fn issue_for(&self, key: Key) -> Option<crate::unified::Unavailable> {
        let (selection, item, issue) = self.item_issue?;
        (item == key && selection == self.selected.revision()).then_some(issue)
    }

    pub fn request_for(&self, index: &Index) -> Request {
        let mut request = Request::new(index);
        if let Some(previous) = &self.disk {
            request.size = previous.size;
        }
        request
    }
}
pub enum Op {
    Search(Box<crate::app::search::Action>),
    ShowRecovery(bool),
    Share(crate::app::sharing::Action),
    Event(crate::app::events::Action),
    Run(Command),
    Text(String),
    Options(fs_query::parser::Options),
    Sort(SortColumn),
    SortRelevance,
    ToggleCreatedColumn(bool),
    Width(usize, f32),
    CreatedWidth(f32),
    TreeNameWidth(Option<crate::preferences::TreeNameWidth>),
    Focused,
    InputBlurred,
    Scrolled,
    SearchScrolled,
    ExtScrolled,
    Enable(VolumeId, bool),
    Rescan(VolumeId),
    InspectDenials(VolumeId),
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
    Extension(Option<Vec<u8>>),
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
impl Op {
    /// Read-only live selection and marquee updates that can run directly against the frame's
    /// already-held catalog read guard with zero lock contention.
    #[must_use]
    pub fn is_live_selection(&self) -> bool {
        matches!(
            self,
            Self::Select(..)
                | Self::SelectTree(..)
                | Self::SelectSearchRange { .. }
                | Self::SelectTreeRange { .. }
                | Self::SelectEntries { .. }
                | Self::EndMarquee
                | Self::Extension(_)
        )
    }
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
        path: loaded.disk_path(id),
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

fn strip_prefix_ignore_ascii_case<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let head = bytes.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &bytes[prefix.len()..])
}

fn mount_is_inside_trash(mount: &[u8]) -> bool {
    let trimmed = mount.strip_suffix(b"/").unwrap_or(mount);
    let normalized = strip_prefix_ignore_ascii_case(trimmed, b"/System/Volumes/Data")
        .filter(|rest| rest.is_empty() || rest.starts_with(b"/"))
        .unwrap_or(trimmed);
    if let Some(rest) = strip_prefix_ignore_ascii_case(normalized, b"/.Trashes")
        && (rest.is_empty() || rest.starts_with(b"/"))
    {
        return true;
    }
    if let Some(after_users) = strip_prefix_ignore_ascii_case(normalized, b"/Users/")
        && let Some(slash) = after_users.iter().position(|&b| b == b'/')
        && slash > 0
        && let Some(after_trash) = strip_prefix_ignore_ascii_case(&after_users[slash..], b"/.Trash")
        && (after_trash.is_empty() || after_trash.starts_with(b"/"))
    {
        return true;
    }
    if let Some(after_vols) = strip_prefix_ignore_ascii_case(normalized, b"/Volumes/")
        && let Some(slash) = after_vols.iter().position(|&b| b == b'/')
        && slash > 0
        && let Some(after_trashes) =
            strip_prefix_ignore_ascii_case(&after_vols[slash..], b"/.Trashes")
        && (after_trashes.is_empty() || after_trashes.starts_with(b"/"))
    {
        return true;
    }
    false
}

fn mount_is_user_home(mount: &[u8]) -> bool {
    let trimmed = mount.strip_suffix(b"/").unwrap_or(mount);
    let normalized = strip_prefix_ignore_ascii_case(trimmed, b"/System/Volumes/Data")
        .filter(|rest| rest.starts_with(b"/"))
        .unwrap_or(trimmed);
    strip_prefix_ignore_ascii_case(normalized, b"/Users/")
        .is_some_and(|rest| !rest.is_empty() && !rest.contains(&b'/'))
}

/// Zero-allocation `O(depth)` check for macOS Trash locations (`~/.Trash`, `<mount>/.Trashes`,
/// and folder-scoped mounts rooted inside or directly containing Trash).
#[must_use]
pub fn is_in_trash(v: &Index, id: Id) -> bool {
    if v.is_trashed(id) {
        return true;
    }
    let mount = v.volume.mount.as_os_str().as_encoded_bytes();
    if mount_is_inside_trash(mount) {
        return true;
    }
    let trimmed = mount.strip_suffix(b"/").unwrap_or(mount);
    let mount_is_root = trimmed.is_empty() || trimmed.eq_ignore_ascii_case(b"/System/Volumes/Data");
    let mount_is_users = trimmed.eq_ignore_ascii_case(b"/Users")
        || trimmed.eq_ignore_ascii_case(b"/System/Volumes/Data/Users");
    let mount_is_home = mount_is_user_home(mount);

    let mut cur = id;
    while cur != Id::NONE && cur != Id::ROOT {
        let parent = v.parent(cur);
        let entry_name = v.name(cur);
        if entry_name.eq_ignore_ascii_case(b".Trashes") && parent == Id::ROOT {
            return true;
        }
        if entry_name.eq_ignore_ascii_case(b".Trash") {
            if mount_is_home && parent == Id::ROOT {
                return true;
            }
            if mount_is_users
                && parent != Id::ROOT
                && parent != Id::NONE
                && v.parent(parent) == Id::ROOT
            {
                return true;
            }
            if mount_is_root && parent != Id::ROOT && parent != Id::NONE {
                let gp = v.parent(parent);
                if gp != Id::ROOT
                    && gp != Id::NONE
                    && v.name(gp).eq_ignore_ascii_case(b"Users")
                    && v.parent(gp) == Id::ROOT
                {
                    return true;
                }
            }
        }
        cur = parent;
    }
    false
}
pub fn ext(v: &Index, id: u32, s: &Strings) -> String {
    if id == 0 {
        s.no_ext.into()
    } else {
        format!(".{}", String::from_utf8_lossy(v.extension(id)))
    }
}
pub fn grouped(value: usize) -> String {
    let digits = value.to_string();
    if value < 1000 {
        return digits;
    }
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
    use chrono::Timelike;
    let Some(utc) = chrono::DateTime::from_timestamp(seconds, 0) else {
        return seconds.to_string();
    };
    let local = utc.with_timezone(&chrono::Local);
    // Avoid parsing a format string for every table cell. A local offset can
    // cross chrono's date range for a valid UTC timestamp at either extreme.
    let Some(time) = utc.naive_utc().checked_add_offset(*local.offset()) else {
        return local.format("%Y-%m-%d %H:%M").to_string();
    };
    format!("{} {:02}:{:02}", time.date(), time.hour(), time.minute())
}
pub fn created_date(seconds: i64, s: &Strings) -> String {
    if seconds == fs_index::CREATED_UNKNOWN {
        s.unknown.into()
    } else {
        date(seconds)
    }
}
pub fn fraction(n: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (n as f32 / total as f32).clamp(0., 1.)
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
    fn table_dates_and_small_counts_keep_their_original_format() {
        for seconds in [
            i64::MIN,
            -62_167_219_200,
            -1,
            0,
            1,
            1_711_846_800,
            1_761_440_400,
            253_402_300_800,
            i64::MAX,
        ] {
            let formatted = chrono::DateTime::from_timestamp(seconds, 0).map_or_else(
                || seconds.to_string(),
                |utc| {
                    utc.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                },
            );
            assert_eq!(super::date(seconds), formatted);
        }
        for (n, expected) in [
            (0, "0"),
            (19, "19"),
            (999, "999"),
            (1000, "1,000"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(super::grouped(n), expected);
        }
    }

    #[test]
    fn signs_and_full_journal_range() {
        assert_eq!(super::signed_bytes(0), "0 B");
        assert_eq!(super::signed_bytes(1024), "+1.0 KB");
        assert_eq!(super::signed_bytes(i64::MIN), "-8.0 EB");
        assert_eq!(super::journal_bytes(i128::from(u64::MAX)), "+16.0 EB");
    }

    #[test]
    fn detects_macos_trash_on_boot_external_and_scoped_volumes() {
        use fs_index::{EntryFlags, EntryId, Metadata, Volume, VolumeId, VolumeIndex};
        let meta = |inode, dir| Metadata {
            inode,
            logical: 0,
            allocated: 0,
            modified: 0,
            created: 0,
            flags: if dir {
                EntryFlags::IS_DIR
            } else {
                EntryFlags::empty()
            },
        };
        let vol = |id, name: &str, mount: &str| Volume {
            id: VolumeId(id),
            mount: std::path::PathBuf::from(mount),
            name: name.into(),
            uuid: format!("u-{id}"),
        };
        let mut boot = VolumeIndex::new(vol(1, "Macintosh HD", "/"), meta(1, true)).expect("boot");
        let users = boot.insert(EntryId::ROOT, b"Users", meta(2, true)).unwrap();
        let zack = boot.insert(users, b"zack", meta(3, true)).unwrap();
        let trash = boot.insert(zack, b".Trash", meta(4, true)).unwrap();
        let trashed_dir = boot.insert(trash, b"old", meta(5, true)).unwrap();
        let trashed_file = boot
            .insert(trashed_dir, b"video.mp4", meta(6, false))
            .unwrap();
        let docs = boot.insert(zack, b"Documents", meta(7, true)).unwrap();
        let fake_trash = boot.insert(docs, b".Trash", meta(8, true)).unwrap();
        let fake_file = boot
            .insert(fake_trash, b"keep.txt", meta(9, false))
            .unwrap();
        let root_trashes = boot
            .insert(EntryId::ROOT, b".Trashes", meta(10, true))
            .unwrap();
        let uid_trash = boot.insert(root_trashes, b"501", meta(11, true)).unwrap();
        let uid_file = boot
            .insert(uid_trash, b"gone.bin", meta(12, false))
            .unwrap();

        assert!(!super::is_in_trash(&boot, EntryId::ROOT));
        assert!(!super::is_in_trash(&boot, zack));
        assert!(!super::is_in_trash(&boot, docs));
        assert!(!super::is_in_trash(&boot, fake_trash));
        assert!(!super::is_in_trash(&boot, fake_file));
        assert!(super::is_in_trash(&boot, trash));
        assert!(super::is_in_trash(&boot, trashed_dir));
        assert!(super::is_in_trash(&boot, trashed_file));
        assert!(super::is_in_trash(&boot, root_trashes));
        assert!(super::is_in_trash(&boot, uid_file));

        let mut ext =
            VolumeIndex::new(vol(2, "USB", "/Volumes/USB"), meta(1, true)).expect("ext index");
        let ext_trashes = ext
            .insert(EntryId::ROOT, b".Trashes", meta(2, true))
            .unwrap();
        let ext_501 = ext.insert(ext_trashes, b"501", meta(3, true)).unwrap();
        let ext_del = ext.insert(ext_501, b"clip.mov", meta(4, false)).unwrap();
        let ext_ok = ext
            .insert(EntryId::ROOT, b"normal.mov", meta(5, false))
            .unwrap();
        assert!(super::is_in_trash(&ext, ext_trashes));
        assert!(super::is_in_trash(&ext, ext_del));
        assert!(!super::is_in_trash(&ext, ext_ok));

        let mut home =
            VolumeIndex::new(vol(3, "zack", "/Users/zack"), meta(1, true)).expect("home index");
        let h_trash = home
            .insert(EntryId::ROOT, b".Trash", meta(2, true))
            .unwrap();
        let h_item = home.insert(h_trash, b"a.zip", meta(3, false)).unwrap();
        let h_desk = home
            .insert(EntryId::ROOT, b"Desktop", meta(4, true))
            .unwrap();
        assert!(super::is_in_trash(&home, h_trash));
        assert!(super::is_in_trash(&home, h_item));
        assert!(!super::is_in_trash(&home, h_desk));

        let mut scoped_trash =
            VolumeIndex::new(vol(4, ".Trash", "/Users/zack/.Trash"), meta(1, true))
                .expect("trash root index");
        let s_item = scoped_trash
            .insert(EntryId::ROOT, b"direct.dmg", meta(2, false))
            .unwrap();
        assert!(super::is_in_trash(&scoped_trash, s_item));
    }
}
