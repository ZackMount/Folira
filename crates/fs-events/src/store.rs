use crate::{
    LiveEvent, Origin,
    packed::{BLOCK, Block},
};
use regex::bytes::{Regex, RegexBuilder};
use std::{collections::VecDeque, sync::Arc, time::Instant};
/// Default in-memory event log retention budget (256 MiB).
pub const DEFAULT_MAX_BYTES: usize = 256 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Both,
    Journal,
    Deep,
}
enum ProcessFilter {
    Pid(u32),
    Name(Regex),
}
#[derive(Default)]
pub struct Filter {
    source: Source,
    mask: u32,
    path: Option<Regex>,
    process: Option<ProcessFilter>,
}
fn pattern(text: &str, regex: bool) -> Result<Option<Regex>, regex::Error> {
    if text.is_empty() {
        return Ok(None);
    }
    let expr = if regex {
        text.to_owned()
    } else {
        regex::escape(text)
    };
    RegexBuilder::new(&expr)
        .case_insensitive(true)
        .size_limit(2 * 1024 * 1024)
        .build()
        .map(Some)
}
impl Filter {
    /// # Errors
    /// Rejects invalid or oversized path expressions before changing the active view.
    pub fn new(
        source: Source,
        mask: u32,
        path: &str,
        regex: bool,
        process: &str,
    ) -> Result<Self, regex::Error> {
        Ok(Self {
            source,
            mask,
            path: pattern(path, regex)?,
            process: match process.parse::<u32>() {
                Ok(id) => Some(ProcessFilter::Pid(id)),
                Err(_) => pattern(process, false)?.map(ProcessFilter::Name),
            },
        })
    }
    #[must_use]
    pub fn matches(&self, event: &LiveEvent) -> bool {
        if self.mask != 0 && self.mask & event.kind.bit() == 0 {
            return false;
        }
        match (&event.origin, self.source) {
            (Origin::Journal { .. }, Source::Deep) | (Origin::Deep(_), Source::Journal) => {
                return false;
            }
            _ => (),
        }
        if let Some(re) = &self.process {
            let Some(p) = event.process() else {
                return false;
            };
            if !match re {
                ProcessFilter::Pid(id) => p.pid == Some(*id),
                ProcessFilter::Name(re) => re.is_match(p.name.as_bytes()),
            } {
                return false;
            }
        }
        self.path
            .as_ref()
            .is_none_or(|re| re.is_match(event.path.as_os_str().as_encoded_bytes()))
    }
}
pub struct EventStore {
    blocks: VecDeque<Block>,
    count: usize,
    skipped: usize,
    first: u64,
    visible: VecDeque<u64>,
    filter: Filter,
    paused: Option<u64>,
    start: Instant,
    buckets: [u64; 60],
    second: u64,
    packed_bytes: usize,
    max_bytes: usize,
    pub evicted: u64,
}
impl Default for EventStore {
    fn default() -> Self {
        Self::with_max_bytes(DEFAULT_MAX_BYTES)
    }
}
impl EventStore {
    #[must_use]
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            blocks: VecDeque::new(),
            count: 0,
            skipped: 0,
            first: 0,
            visible: VecDeque::new(),
            filter: Filter::default(),
            paused: None,
            start: Instant::now(),
            buckets: [0; 60],
            second: 0,
            packed_bytes: 0,
            max_bytes: max_bytes.max(1),
            evicted: 0,
        }
    }
    #[must_use]
    pub fn used_bytes(&self) -> usize {
        self.packed_bytes + self.visible.len() * size_of::<u64>()
    }
    #[must_use]
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }
    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes.max(1);
        self.trim_to_limit();
        self.blocks.shrink_to_fit();
        self.visible.shrink_to_fit();
    }
    fn next(&self) -> u64 {
        self.first + self.count as u64
    }
    fn advance(&mut self, now: u64) {
        for i in self.second.saturating_add(1).max(now.saturating_sub(59))..=now {
            self.buckets[i as usize % 60] = 0;
        }
        self.second = now;
    }
    fn evict_oldest(&mut self) {
        let front = self.blocks.front().expect("nonempty store");
        let dropped = front.row_bytes(self.skipped);
        self.packed_bytes = self.packed_bytes.saturating_sub(dropped);
        self.skipped += 1;
        self.count -= 1;
        if self.skipped == BLOCK || self.count == 0 {
            self.blocks.pop_front();
            self.skipped = 0;
        }
        if self.visible.front() == Some(&self.first) {
            self.visible.pop_front();
        }
        self.first += 1;
        self.evicted += 1;
    }
    fn trim_to_limit(&mut self) {
        while self.count > 1 && self.used_bytes() > self.max_bytes {
            self.evict_oldest();
        }
    }
    /// # Panics
    /// A populated store always has an active block.
    pub fn push(&mut self, event: LiveEvent) {
        self.advance(self.start.elapsed().as_secs());
        self.buckets[self.second as usize % 60] += 1;
        if self.filter.matches(&event) {
            self.visible.push_back(self.next());
        }
        if self.blocks.back().is_none_or(|b| b.len() == BLOCK) {
            self.blocks.push_back(Block::default());
        }
        let added = self.blocks.back_mut().expect("active block").push(event);
        self.packed_bytes += added;
        self.count += 1;
        self.trim_to_limit();
    }
    /// Oldest second first. Empty seconds expire even when the input goes idle.
    #[must_use]
    pub fn rates(&self) -> [u64; 60] {
        self.rates_at(self.start.elapsed().as_secs())
    }
    fn rates_at(&self, now: u64) -> [u64; 60] {
        std::array::from_fn(|i| {
            let Some(t) = now.checked_sub(59 - i as u64) else {
                return 0;
            };
            if t > self.second || self.second - t >= 60 {
                0
            } else {
                self.buckets[t as usize % 60]
            }
        })
    }
    pub fn set_filter(&mut self, filter: Filter) {
        self.visible.clear();
        for i in 0..self.count {
            if filter.matches(&self.decode(i)) {
                self.visible.push_back(self.first + i as u64);
            }
        }
        self.filter = filter;
        self.trim_to_limit();
    }
    pub fn pause(&mut self, paused: bool) {
        self.paused = paused.then(|| self.next());
    }
    #[must_use]
    pub fn paused(&self) -> bool {
        self.paused.is_some()
    }
    #[must_use]
    pub fn pending(&self) -> u64 {
        self.paused.map_or(0, |cut| self.next() - cut)
    }
    #[must_use]
    pub fn len(&self) -> usize {
        self.paused.map_or(self.visible.len(), |cut| {
            self.visible.partition_point(|&seq| seq < cut)
        })
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    #[must_use]
    pub fn total(&self) -> usize {
        self.count
    }

    /// Retained sequence numbers independent of presentation filters and pause.
    #[must_use]
    pub fn retained(&self) -> std::ops::Range<u64> {
        self.first..self.next()
    }

    #[must_use]
    pub fn get(&self, sequence: u64) -> Option<LiveEvent> {
        self.retained()
            .contains(&sequence)
            .then(|| self.decode((sequence - self.first) as usize))
    }
    #[must_use]
    pub fn sequence(&self, i: usize) -> u64 {
        self.visible[i]
    }
    #[must_use]
    pub fn row(&self, i: usize) -> (u64, LiveEvent) {
        let seq = self.sequence(i);
        (seq, self.decode((seq - self.first) as usize))
    }
    fn decode(&self, i: usize) -> LiveEvent {
        let slot = self.skipped + i;
        self.blocks[slot / BLOCK].get(slot % BLOCK)
    }
    #[must_use]
    pub fn snapshot(&self) -> Vec<Arc<LiveEvent>> {
        self.visible
            .iter()
            .take(self.len())
            .map(|&seq| Arc::new(self.decode((seq - self.first) as usize)))
            .collect()
    }
    pub fn clear(&mut self) {
        self.first = self.next();
        self.blocks.clear();
        self.blocks.shrink_to_fit();
        self.count = 0;
        self.skipped = 0;
        self.packed_bytes = 0;
        self.visible.clear();
        self.visible.shrink_to_fit();
        self.buckets.fill(0);
        self.evicted = 0;
        if self.paused.is_some() {
            self.paused = Some(self.first);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EventKind as Kind, Format, ProcessInfo, write};
    fn journal(id: u64) -> LiveEvent {
        LiveEvent {
            timestamp_us: 123,
            kind: Kind::Removed,
            path: format!("/tmp/中文,{id}.txt").into(),
            origin: Origin::Journal {
                volume: 1,
                id,
                flags: 512,
                replay: false,
                ext_id: 2,
                before: Some(u64::MAX),
                after: None,
            },
        }
    }
    fn deep() -> LiveEvent {
        LiveEvent {
            timestamp_us: 124,
            kind: Kind::IoRead,
            path: "/tmp/中文,\"4\".txt".into(),
            origin: Origin::Deep(ProcessInfo {
                name: "Test Process".into(),
                pid: Some(123),
                thread_id: 456,
                syscall: "read".into(),
                descriptor: Some(4),
                io_bytes: Some(4096),
                elapsed_us: 17,
                errno: None,
                waited: false,
            }),
        }
    }
    #[test]
    fn pause_eviction_resume_and_clear() {
        let mut s = EventStore::with_max_bytes(4096);
        s.push(journal(0));
        s.pause(true);
        let mut pushed = 0u64;
        while s.evicted == 0 {
            pushed += 1;
            s.push(journal(pushed));
        }
        assert!(s.used_bytes() <= s.max_bytes());
        assert!(s.evicted >= 1);
        assert!(s.is_empty());
        assert_eq!(s.pending(), pushed);
        let first_retained = s.evicted;
        s.pause(false);
        assert_eq!(s.row(0).0, first_retained);
        assert_eq!(s.row(0).1.size_delta(), Some(-i128::from(u64::MAX)));
        s.clear();
        assert!(s.is_empty());
        assert_eq!(s.used_bytes(), 0);
        assert_eq!(s.rates(), [0; 60]);
        s.push(deep());
        assert_eq!(s.row(0).0, pushed + 1);
    }
    #[test]
    fn packed_retention_tracks_byte_budget_and_resizes_live() {
        assert_eq!(EventStore::default().max_bytes(), DEFAULT_MAX_BYTES);
        let budget = 2 * 1024 * 1024;
        let mut store = EventStore::with_max_bytes(budget);
        for id in 0..100_000 {
            let mut event = journal(id);
            event.path =
                format!("/Users/example/Library/Developer/BuildCache/tool-output-{id:07}.log")
                    .into();
            if id % 8 == 0 {
                event.origin = deep().origin;
            }
            store.push(event);
        }
        assert!(store.evicted > 0, "exceeding 2 MiB budget evicts oldest");
        assert!(store.used_bytes() <= budget);
        assert_eq!(store.sequence(0), store.evicted);
        let allocated = store.blocks.iter().map(Block::allocated).sum::<usize>()
            + store.visible.capacity() * size_of::<u64>()
            + store.blocks.capacity() * size_of::<Block>();
        assert!(
            allocated <= budget + 512 * 1024,
            "RSS stays tight: {allocated}"
        );

        // Lowering budget trims oldest events immediately without clearing retained tail.
        let smaller = 512 * 1024;
        let prev_total = store.total();
        store.set_max_bytes(smaller);
        assert!(store.used_bytes() <= smaller);
        assert!(store.total() < prev_total);
        assert_eq!(store.sequence(0), store.evicted);
    }
    #[test]
    fn idle_seconds_and_wrap() {
        let mut s = EventStore::default();
        s.push(journal(0));
        let start = s.second;
        assert_eq!(s.rates_at(start + 59)[0], 1);
        assert_eq!(s.rates_at(start + 60), [0; 60]);
        s.advance(start + 120);
        assert_eq!(s.rates_at(start + 120), [0; 60]);
    }
    #[test]
    fn source_type_regex_process_and_export_agree() -> Result<(), Box<dyn std::error::Error>> {
        let mut s = EventStore::default();
        s.push(journal(1));
        s.push(deep());
        s.pause(true);
        s.push(deep());
        s.set_filter(Filter::new(
            Source::Deep,
            Kind::IoRead.bit(),
            "中文.*txt$",
            true,
            "123",
        )?);
        assert_eq!(s.len(), 1);
        assert_eq!(s.pending(), 1);
        let snapshot = s.snapshot();
        s.pause(false);
        assert_eq!(s.len(), 2);
        s.set_filter(Filter::new(Source::Journal, 0, "中文", false, "")?);
        assert_eq!(s.len(), 1);
        assert!(Filter::new(Source::Both, 0, "[", true, "").is_err());
        let mut json = vec![];
        write(&mut json, Format::Json, &snapshot)?;
        let value: serde_json::Value = serde_json::from_slice(&json)?;
        assert_eq!(value[0]["process"]["pid"], 123);
        assert!(value[0]["size_delta"].is_null());
        assert_eq!(value[0]["process"]["io_bytes"], 4096);
        let mut csv = vec![];
        write(&mut csv, Format::Csv, &snapshot)?;
        assert!(String::from_utf8(csv)?.contains("\"/tmp/中文,\"\"4\"\".txt\""));
        Ok(())
    }
    #[test]
    fn atomic_export_and_non_utf8_paths() -> std::io::Result<()> {
        use std::os::unix::ffi::OsStringExt;
        let mut event = journal(1);
        event.path = std::ffi::OsString::from_vec(vec![47, 255]).into();
        let rows = [Arc::new(event)];
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("events.json");
        std::fs::write(&path, b"old")?;
        crate::export(&path, Format::Json, &rows)?;
        let text = std::fs::read_to_string(path)?;
        assert!(text.contains("\"path_hex\":\"2fff\""));
        assert!(text.contains("-18446744073709551615"));
        Ok(())
    }
}
