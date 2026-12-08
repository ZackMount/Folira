use super::{protected_for_move, unique_dest_path, url};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardTypeString,
    NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSFileManager, NSString, NSURL};
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

const FILENAMES_PBOARD_TYPE: &str = "NSFilenamesPboardType";
const FOLIRA_CUT_PBOARD_TYPE: &str = "com.folira.clipboard.cut";

/// Files currently held on the macOS general pasteboard and whether they were cut inside Folira.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardFiles {
    pub paths: Vec<PathBuf>,
    pub is_cut: bool,
}

fn standardized_file_url_string(path: &Path) -> io::Result<Retained<NSString>> {
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let u = NSURL::fileURLWithPath_isDirectory(&ns_path, path.is_dir());
    let std_u = u.standardizedURL().unwrap_or(u);
    std_u
        .absoluteString()
        .ok_or_else(|| io::Error::other("invalid file URL"))
}

fn write_files_to_board(board: &NSPasteboard, paths: &[PathBuf], cut: bool) -> io::Result<()> {
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no files to write to pasteboard",
        ));
    }
    // SAFETY: `NSPasteboardTypeFileURL` and `NSPasteboardTypeString` are static AppKit constants.
    let (file_url_ty, str_ty) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypeString) };
    let mut writers = Vec::with_capacity(paths.len());
    for p in paths {
        let url_str = standardized_file_url_string(p)?;
        let item = NSPasteboardItem::new();
        if !item.setString_forType(&url_str, file_url_ty) {
            return Err(io::Error::other("pasteboard item file URL write failed"));
        }
        let name = p
            .file_name()
            .map_or_else(|| p.to_string_lossy(), OsStr::to_string_lossy);
        let _ = item.setString_forType(&NSString::from_str(&name), str_ty);
        writers.push(ProtocolObject::<dyn NSPasteboardWriting>::from_retained(
            item,
        ));
    }
    board.clearContents();
    if !board.writeObjects(&NSArray::from_retained_slice(&writers)) {
        return Err(io::Error::other("pasteboard write failed"));
    }
    let ns_paths: Vec<Retained<NSString>> = paths
        .iter()
        .map(|p| NSString::from_str(&p.to_string_lossy()))
        .collect();
    let arr = NSArray::from_retained_slice(&ns_paths);
    let filenames_ty = NSString::from_str(FILENAMES_PBOARD_TYPE);
    let cut_ty = NSString::from_str(FOLIRA_CUT_PBOARD_TYPE);
    let mut extra_types = vec![filenames_ty.clone()];
    if cut {
        extra_types.push(cut_ty.clone());
    }
    let extra_arr = NSArray::from_retained_slice(&extra_types);
    // SAFETY: `addTypes:owner:` and `setPropertyList:forType:` are standard `NSPasteboard`
    // methods; `NSArray<NSString>` is a valid property list for `NSFilenamesPboardType`.
    unsafe {
        let _ = board.addTypes_owner(&extra_arr, None);
        let _ = board.setPropertyList_forType(&arr, &filenames_ty);
    }
    if cut {
        let _ = board.setString_forType(&NSString::from_str("1"), &cut_ty);
    }
    Ok(())
}

fn board_has_files(board: &NSPasteboard) -> bool {
    // SAFETY: `NSPasteboardTypeFileURL` is an immutable process-lifetime AppKit constant.
    let file_url_ty = unsafe { NSPasteboardTypeFileURL };
    let file_types = NSArray::from_slice(&[file_url_ty]);
    if board.canReadItemWithDataConformingToTypes(&file_types) {
        return true;
    }
    let legacy = NSString::from_str(FILENAMES_PBOARD_TYPE);
    board
        .types()
        .is_some_and(|types| (0..types.count()).any(|i| *types.objectAtIndex(i) == *legacy))
}

fn read_files_from_board(board: &NSPasteboard) -> ClipboardFiles {
    let is_cut = board
        .stringForType(&NSString::from_str(FOLIRA_CUT_PBOARD_TYPE))
        .is_some();
    let mut paths = Vec::new();
    let push_unique = |paths: &mut Vec<PathBuf>, path: PathBuf| {
        if !path.as_os_str().is_empty() && !paths.contains(&path) {
            paths.push(path);
        }
    };
    // SAFETY: `NSPasteboardTypeFileURL` is an immutable process-lifetime AppKit constant.
    let file_url_ty = unsafe { NSPasteboardTypeFileURL };
    if let Some(items) = board.pasteboardItems() {
        for i in 0..items.count() {
            let item = items.objectAtIndex(i);
            if let Some(raw) = item.stringForType(file_url_ty)
                && let Some(parsed) = NSURL::URLWithString(&raw)
                && let Some(resolved) = parsed.filePathURL().or(Some(parsed))
                && resolved.isFileURL()
                && let Some(p) = resolved.path()
            {
                push_unique(&mut paths, PathBuf::from(p.to_string()));
            }
        }
    }
    if paths.is_empty()
        && let Some(plist) = board.propertyListForType(&NSString::from_str(FILENAMES_PBOARD_TYPE))
        && let Some(arr) = plist.downcast_ref::<NSArray>()
    {
        for i in 0..arr.count() {
            let obj = arr.objectAtIndex(i);
            if let Some(s) = obj.downcast_ref::<NSString>() {
                push_unique(&mut paths, PathBuf::from(s.to_string()));
            }
        }
    }
    ClipboardFiles { paths, is_cut }
}

/// Write real files to the macOS general pasteboard (`public.file-url`, `NSFilenamesPboardType`,
/// and Finder-style filename plain text) so pasting works in Finder, QQ, `WeChat`, and Folira.
///
/// # Errors
/// Reports invalid paths or a rejected pasteboard write.
pub fn copy_files_to_pasteboard(paths: &[PathBuf]) -> io::Result<()> {
    write_files_to_board(&NSPasteboard::generalPasteboard(), paths, false)
}

/// Write files to the macOS general pasteboard marked for move-on-paste inside Folira while
/// remaining pasteable as normal files in Finder, QQ, `WeChat`, and other macOS apps.
///
/// # Errors
/// Reports invalid paths or a rejected pasteboard write.
pub fn cut_files_to_pasteboard(paths: &[PathBuf]) -> io::Result<()> {
    write_files_to_board(&NSPasteboard::generalPasteboard(), paths, true)
}

/// Clear the general pasteboard if it still holds Folira's active cut marker after a move completes.
pub fn clear_cut_marker() {
    let board = NSPasteboard::generalPasteboard();
    if board
        .stringForType(&NSString::from_str(FOLIRA_CUT_PBOARD_TYPE))
        .is_some()
    {
        board.clearContents();
    }
}

/// Fast check for whether the macOS general pasteboard currently carries file items.
#[must_use]
pub fn has_pasteboard_files() -> bool {
    board_has_files(&NSPasteboard::generalPasteboard())
}

/// Read file paths and cut state from the macOS general pasteboard (resolving Finder's
/// `file:///.file/id=...` reference URLs into standard POSIX paths automatically).
#[must_use]
pub fn read_files_from_pasteboard() -> ClipboardFiles {
    read_files_from_board(&NSPasteboard::generalPasteboard())
}

/// Copy (APFS copy-on-write clone) or move `sources` into `dest_dir`, resolving filename collisions
/// cleanly in Finder style (`name copy.ext`, `name copy 2.ext`) without overwriting existing items.
///
/// # Errors
/// Rejects missing sources, non-directory destinations, directory self-containment cycles,
/// moving protected macOS system paths, or filesystem copy/move errors.
pub fn paste_files_into_dir(
    sources: &[PathBuf],
    dest_dir: &Path,
    move_items: bool,
) -> io::Result<Vec<PathBuf>> {
    if sources.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no source files to paste",
        ));
    }
    let dest_canon = dest_dir.canonicalize()?;
    if !dest_canon.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "paste destination is not a directory",
        ));
    }
    let mut plan = Vec::with_capacity(sources.len());
    for src in sources {
        let meta = fs::symlink_metadata(src)?;
        let is_dir = meta.is_dir();
        let file_name = src.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::PermissionDenied, src.display().to_string())
        })?;
        let parent_canon = src
            .parent()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::PermissionDenied, src.display().to_string())
            })?
            .canonicalize()?;
        let src_canon = parent_canon.join(file_name);
        if move_items && (protected_for_move(src) || protected_for_move(&src_canon)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                src.display().to_string(),
            ));
        }
        if is_dir {
            let dir_canon = src.canonicalize()?;
            if dest_canon == dir_canon || dest_canon.starts_with(&dir_canon) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "cannot paste directory {} into itself or a descendant",
                        src.display()
                    ),
                ));
            }
        }
        // Moving an item into the exact directory it already lives in is a clean no-op like Finder.
        if move_items && parent_canon == dest_canon {
            continue;
        }
        plan.push((src.clone(), file_name.to_os_string(), is_dir));
    }
    let manager = NSFileManager::defaultManager();
    let mut results = Vec::with_capacity(plan.len());
    for (src, file_name, is_dir) in plan {
        let dst = unique_dest_path(&dest_canon, &file_name, is_dir);
        let src_url = url(&src)?;
        let dst_url = url(&dst)?;
        let res = if move_items {
            manager.moveItemAtURL_toURL_error(&src_url, &dst_url)
        } else {
            manager.copyItemAtURL_toURL_error(&src_url, &dst_url)
        };
        res.map_err(|e| io::Error::other(format!("{} -> {}: {e}", src.display(), dst.display())))?;
        results.push(dst);
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::{
        FILENAMES_PBOARD_TYPE, board_has_files, paste_files_into_dir, read_files_from_board,
        write_files_to_board,
    };
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    use std::{fs, io};

    #[test]
    fn pasteboard_copy_and_cut_round_trip_standardized_urls_and_filenames() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let a = root.join("report final.pdf");
        let b = root.join("附件.zip");
        fs::write(&a, b"pdf")?;
        fs::write(&b, b"zip")?;

        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        assert!(!board_has_files(&board));

        write_files_to_board(&board, &[a.clone(), b.clone()], false)?;
        assert!(board_has_files(&board));
        // SAFETY: Static AppKit pasteboard type constants.
        let (file_ty, str_ty) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypeString) };
        let items = board.pasteboardItems().expect("items");
        assert_eq!(items.count(), 2);
        for i in 0..items.count() {
            let item = items.objectAtIndex(i);
            let u = item.stringForType(file_ty).expect("file url").to_string();
            assert!(u.starts_with("file:///"), "expected path URL: {u}");
            assert!(!u.contains("/.file/id="), "reference URL leaked: {u}");
        }
        assert!(board.stringForType(str_ty).is_some());
        assert!(
            board
                .propertyListForType(&NSString::from_str(FILENAMES_PBOARD_TYPE))
                .is_some()
        );
        let copied = read_files_from_board(&board);
        assert!(!copied.is_cut);
        assert_eq!(copied.paths, vec![a.clone(), b.clone()]);

        write_files_to_board(&board, std::slice::from_ref(&a), true)?;
        let cut = read_files_from_board(&board);
        assert!(cut.is_cut);
        assert_eq!(cut.paths, vec![a]);
        Ok(())
    }

    #[test]
    fn paste_copy_resolves_collisions_and_move_relocates_safely() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir)?;
        fs::create_dir_all(&dst_dir)?;

        let doc = src_dir.join("notes.txt");
        let dot = src_dir.join(".env");
        let folder = src_dir.join("bundle");
        fs::write(&doc, b"hello")?;
        fs::write(&dot, b"KEY=1")?;
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("nested.bin"), b"123")?;

        // 1. Copy into same directory generates Finder-style `copy` names.
        let dup1 =
            paste_files_into_dir(&[doc.clone(), dot.clone(), folder.clone()], &src_dir, false)?;
        assert_eq!(
            dup1[0].file_name().and_then(|n| n.to_str()),
            Some("notes copy.txt")
        );
        assert_eq!(
            dup1[1].file_name().and_then(|n| n.to_str()),
            Some(".env copy")
        );
        assert_eq!(
            dup1[2].file_name().and_then(|n| n.to_str()),
            Some("bundle copy")
        );
        assert_eq!(fs::read(&dup1[0])?, b"hello");
        assert_eq!(fs::read(dup1[2].join("nested.bin"))?, b"123");

        let dup2 = paste_files_into_dir(std::slice::from_ref(&doc), &src_dir, false)?;
        assert_eq!(
            dup2[0].file_name().and_then(|n| n.to_str()),
            Some("notes copy 2.txt")
        );

        // 2. Cutting and pasting into the exact same directory is a clean no-op.
        let same_move = paste_files_into_dir(std::slice::from_ref(&doc), &src_dir, true)?;
        assert_eq!(same_move, Vec::<std::path::PathBuf>::new());
        assert!(doc.exists());

        // 3. Moving into another directory relocates the original without duplicating.
        let moved = paste_files_into_dir(std::slice::from_ref(&doc), &dst_dir, true)?;
        assert_eq!(moved, vec![dst_dir.join("notes.txt")]);
        assert!(!doc.exists());
        assert_eq!(fs::read(&moved[0])?, b"hello");

        // 4. Pasting a directory into itself or its descendant is rejected before any mutation.
        let child = folder.join("sub");
        fs::create_dir_all(&child)?;
        assert!(paste_files_into_dir(std::slice::from_ref(&folder), &folder, false).is_err());
        assert!(paste_files_into_dir(std::slice::from_ref(&folder), &child, false).is_err());
        Ok(())
    }
}
