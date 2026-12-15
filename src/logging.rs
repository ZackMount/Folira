//! Commercial-grade rotating disk logger and panic hook for Folira.
//!
//! Writes structured diagnostic records to `~/Library/Logs/Folira/folira.log` with bounded
//! size rotation (`5 MB × 3` files). Release builds emit warnings, errors, and panics only
//! (with full error cause chains and captured backtraces) unless `FOLIRA_LOG=info|debug` is set.

use std::{
    backtrace::Backtrace,
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, Once, OnceLock},
};

const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_ROTATED_FILES: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
}

impl Level {
    const fn tag(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }

    fn default_level() -> Self {
        if let Ok(raw) = std::env::var("FOLIRA_LOG") {
            match raw.trim().to_ascii_lowercase().as_str() {
                "debug" | "trace" => return Self::Debug,
                "info" => return Self::Info,
                "warn" | "warning" => return Self::Warn,
                "error" => return Self::Error,
                _ => {}
            }
        }
        if cfg!(debug_assertions) {
            Self::Debug
        } else {
            Self::Warn
        }
    }
}

struct LoggerInner {
    path: PathBuf,
    max_bytes: u64,
    level: Level,
    header_written: bool,
}

impl LoggerInner {
    fn new(dir: &Path, max_bytes: u64, level: Level) -> Self {
        Self {
            path: dir.join("folira.log"),
            max_bytes,
            level,
            header_written: false,
        }
    }

    fn rotate_if_needed(&self, incoming: u64) -> io::Result<()> {
        let current_len = fs::metadata(&self.path).map_or(0, |m| m.len());
        if current_len == 0 || current_len.saturating_add(incoming) <= self.max_bytes {
            return Ok(());
        }
        for idx in (1..=MAX_ROTATED_FILES).rev() {
            let dst = rotated_path(&self.path, idx);
            let src = if idx == 1 {
                self.path.clone()
            } else {
                rotated_path(&self.path, idx - 1)
            };
            if src.exists() {
                let _ = fs::remove_file(&dst);
                fs::rename(&src, &dst)?;
            }
        }
        Ok(())
    }

    fn open_append(&self) -> io::Result<File> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&self.path)
    }

    fn write_record(&mut self, level: Level, scope: &str, message: &str, trace: Option<&str>) {
        if level > self.level {
            return;
        }
        let mut buf = String::with_capacity(256 + message.len() + trace.map_or(0, str::len));
        let now = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
        if !self.header_written {
            let _ = writeln!(
                buf,
                "=== Folira v{} (arch={}, os={}, pid={}, started={now}) ===",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::ARCH,
                std::env::consts::OS,
                std::process::id(),
            );
            self.header_written = true;
        }
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let _ = writeln!(
            buf,
            "[{now}] [{}] [{scope}] ({thread_name}) {message}",
            level.tag()
        );
        if let Some(bt) = trace
            && !bt.trim().is_empty()
        {
            let _ = writeln!(buf, "Backtrace:\n{}", bt.trim_end());
        }

        if cfg!(debug_assertions) || level <= Level::Error {
            let _ = io::stderr().write_all(buf.as_bytes());
        }
        if self.rotate_if_needed(buf.len() as u64).is_ok()
            && let Ok(mut file) = self.open_append()
        {
            let _ = file.write_all(buf.as_bytes());
            let _ = file.flush();
        }
    }
}

fn rotated_path(base: &Path, index: usize) -> PathBuf {
    let name = base
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("folira.log");
    base.with_file_name(format!("{name}.{index}"))
}

static LOGGER: OnceLock<Mutex<LoggerInner>> = OnceLock::new();
static PANIC_HOOK: Once = Once::new();

/// Initialize the process-wide disk logger under `<home>/Library/Logs/Folira/folira.log`
/// and install a panic hook so unhandled crashes capture their full backtrace to disk.
pub fn init(home: &Path) {
    let dir = home.join("Library/Logs/Folira");
    let level = Level::default_level();
    let _ = LOGGER.set(Mutex::new(LoggerInner::new(&dir, MAX_FILE_BYTES, level)));
    PANIC_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("non-string panic payload");
            let loc = info.location().map_or_else(
                || "unknown location".to_owned(),
                |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
            );
            let bt = Backtrace::force_capture().to_string();
            if let Some(lock) = LOGGER.get()
                && let Ok(mut inner) = lock.lock()
            {
                inner.write_record(
                    Level::Error,
                    "panic",
                    &format!("{payload} at {loc}"),
                    Some(&bt),
                );
            }
            prev(info);
        }));
    });
}

/// Active error log file path (`~/Library/Logs/Folira/folira.log`), if initialized.
#[must_use]
pub fn log_path() -> Option<PathBuf> {
    LOGGER
        .get()
        .and_then(|lock| lock.lock().ok().map(|l| l.path.clone()))
}

/// Record an application error with its full cause chain and captured stack trace to disk.
/// Returns the log file path when successfully initialized.
pub fn record_error(scope: &str, err: &anyhow::Error) -> Option<PathBuf> {
    let bt = Backtrace::force_capture().to_string();
    let detail = format!("{err:#}\nDebug chain: {err:?}");
    let lock = LOGGER.get()?;
    let mut inner = lock.lock().ok()?;
    inner.write_record(Level::Error, scope, &detail, Some(&bt));
    Some(inner.path.clone())
}

/// Record a non-anyhow error detail string with a captured stack trace to disk.
pub fn record_error_detail(scope: &str, detail: &str) -> Option<PathBuf> {
    let bt = Backtrace::force_capture().to_string();
    let lock = LOGGER.get()?;
    let mut inner = lock.lock().ok()?;
    inner.write_record(Level::Error, scope, detail, Some(&bt));
    Some(inner.path.clone())
}

/// Record a warning (emitted in both release and debug builds).
pub fn warn(scope: &str, message: &str) {
    if let Some(lock) = LOGGER.get()
        && let Ok(mut inner) = lock.lock()
    {
        inner.write_record(Level::Warn, scope, message, None);
    }
}

/// Record an informational event (debug builds or `FOLIRA_LOG=info|debug` only).
pub fn info(scope: &str, message: &str) {
    if let Some(lock) = LOGGER.get()
        && let Ok(mut inner) = lock.lock()
    {
        inner.write_record(Level::Info, scope, message, None);
    }
}

/// Reveal `folira.log` in Finder (creating the log directory/file if needed).
///
/// # Errors
/// Reports filesystem creation or Finder activation errors.
pub fn reveal_log() -> io::Result<()> {
    let path = log_path().ok_or_else(|| io::Error::other("logger not initialized"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if !path.exists() {
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)?;
    }
    ui_kit::macos::workspace::reveal_in_finder(&[path])
}

/// Convert any internal `anyhow::Error` into a clean, localized user-facing message.
/// Known localized domain messages pass through verbatim; OS/FFI/parse/runtime errors
/// map to concise localized copy while full details + stack traces live in `folira.log`.
#[must_use]
pub fn user_message(scope: &str, err: &anyhow::Error, s: &crate::i18n::Strings) -> String {
    let raw = err.to_string();
    let known_localized = [
        s.changed,
        s.no_volume,
        s.selection,
        s.updating,
        s.protected,
        s.offline,
        s.stop_first,
        s.need_folder,
        s.confirm_share,
        s.filter_error,
        s.media_key,
        s.modifier_required,
        s.conflict,
        s.clipboard_empty,
        s.settings_recovered,
        s.update_no_asset,
        s.update_move_to_apps,
        s.err_action_failed,
        s.err_permission_denied,
        s.err_not_found,
        s.err_read_only,
        s.err_invalid_input,
        s.err_invalid_path,
        s.err_index_sync,
        s.err_permission_probe,
        s.err_quicklook_failed,
        s.err_hotkey_failed,
        s.err_share_failed,
        s.err_import_export,
        s.err_file_paste,
    ];
    if known_localized.contains(&raw.as_str()) {
        return raw;
    }
    if let Some(io_err) = err.chain().find_map(|c| c.downcast_ref::<io::Error>()) {
        match io_err.kind() {
            io::ErrorKind::PermissionDenied => return s.err_permission_denied.into(),
            io::ErrorKind::NotFound => return s.err_not_found.into(),
            io::ErrorKind::ReadOnlyFilesystem => return s.err_read_only.into(),
            io::ErrorKind::InvalidInput => return s.err_invalid_input.into(),
            _ => {}
        }
    }
    match scope {
        "quicklook" => s.err_quicklook_failed,
        "hotkey" => s.err_hotkey_failed,
        "share" => s.err_share_failed,
        "import_export" => s.err_import_export,
        "paste" => s.err_file_paste,
        "permission" => s.err_permission_probe,
        "engine" | "index" => s.err_index_sync,
        _ => s.err_action_failed,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_level_filters_info_and_captures_error_backtrace() {
        let dir = tempfile::tempdir().unwrap();
        let mut logger = LoggerInner::new(dir.path(), 1024 * 1024, Level::Warn);
        logger.write_record(Level::Info, "boot", "should be skipped", None);
        assert!(!logger.path.exists());

        logger.write_record(
            Level::Error,
            "quicklook",
            "QLPreviewPanel failed",
            Some("  0: folira::test_frame"),
        );
        let content = fs::read_to_string(&logger.path).unwrap();
        assert!(content.contains("=== Folira v"));
        assert!(content.contains("[ERROR] [quicklook]"));
        assert!(content.contains("QLPreviewPanel failed"));
        assert!(content.contains("folira::test_frame"));
        assert!(!content.contains("should be skipped"));
    }

    #[test]
    fn logger_rotates_bounded_files_when_size_limit_exceeded() {
        let dir = tempfile::tempdir().unwrap();
        let mut logger = LoggerInner::new(dir.path(), 220, Level::Error);
        for i in 0..8 {
            logger.write_record(
                Level::Error,
                "test",
                &format!("record-{i}-{}", "x".repeat(120)),
                None,
            );
        }
        assert!(logger.path.exists());
        assert!(rotated_path(&logger.path, 1).exists());
        assert!(rotated_path(&logger.path, 2).exists());
        assert!(!rotated_path(&logger.path, 3).exists());
    }

    #[test]
    fn user_message_localizes_io_and_scope_errors_without_raw_details() {
        for locale in crate::i18n::Locale::ALL {
            let s = locale.strings();
            let raw_signal = anyhow::anyhow!("Quick Look exited signal: 6 (SIGABRT)");
            let ql = user_message("quicklook", &raw_signal, s);
            assert_eq!(ql, s.err_quicklook_failed);
            assert!(!ql.contains("SIGABRT"));

            let raw_perm = anyhow::Error::new(io::Error::from(io::ErrorKind::PermissionDenied));
            assert_eq!(user_message("app", &raw_perm, s), s.err_permission_denied);

            let raw_missing = anyhow::Error::new(io::Error::from(io::ErrorKind::NotFound));
            assert_eq!(user_message("app", &raw_missing, s), s.err_not_found);

            let raw_hotkey = anyhow::anyhow!("RegisterEventHotKey (Alt+Space) failed");
            let hk = user_message("hotkey", &raw_hotkey, s);
            assert_eq!(hk, s.err_hotkey_failed);
            assert!(!hk.contains("RegisterEventHotKey"));

            // Known localized domain errors pass through untouched.
            let known = anyhow::anyhow!(s.changed);
            assert_eq!(user_message("app", &known, s), s.changed);
        }
    }
}
