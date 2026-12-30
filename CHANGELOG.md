# Changelog

## v0.2.2 - 2026-12-30

### Improved

- Keep browsing while Folira moves items to the Trash, puts them back, or deletes them permanently. Cancel a batch to stop after the current item.
- Search results and Disk Tree update as files change, even when another app is active.
- Scrolling is smoother in wide windows, especially when search results include highlighted text in multiple languages.
- Exported lists reflect the files as they were when you started the export, even if they change while you save.
- Search and disk analysis now support more than 65,535 distinct file extensions per volume.

### Fixed

- Fixed a crash when a folder was deleted during a scan.
- Deleted items no longer leave blank rows in search results or Disk Tree.
- Keyboard navigation and drag selection stay aligned when rows move or disappear.
- Files that replace deleted items no longer inherit their selection or Trash status.
- Put Back now reports a failure when an item’s original location is unknown.
- The treemap returns smoothly to 1× after zooming or panning.

## v0.2.1 - 2026-12-23

### New

- Build grouped searches in Advanced Search (⌥⌘A) or edit the expression directly.
- Save conditions as a filter or bookmark the whole search. Edit both visually in Search Library.
- View, copy, or edit filter expressions from the sidebar.

### Improved

- Large lists scroll more smoothly, and sorting by name is faster.
- Disk analysis zooms directly to the selected item, including small files in crowded folders.
- New installations use high-contrast colors in both light and dark mode.
- Save and Cancel stay visible while you edit filters and bookmarks.
- The Events panel filters large logs faster and skips routine writes to Folira’s settings, logs, and snapshots.
- Update checks use the public GitHub Releases page and reuse recent results at startup.

### Fixed

- Opening a window no longer plays two animations at once.
- Searching from Disk Tree now uses the selected folder.
- Search results distinguish missing or replaced files from permission errors. After access is restored, disk analysis refreshes the folder’s size.
- Search suggestions preserve quoted text and avoid duplicate extensions.
- Panel dividers respond during layout changes. Adding or removing a workspace no longer makes the buttons jump.
- When GitHub limits update checks, Folira shows a retry time and a manual download link.
- Updates stop safely if Folira is still running or the app has changed during the download.

## v0.2.0 - 2026-12-19

### New

- Connect Codex and other MCP clients to Folira’s live index. Folira starts in the background when needed.
- Choose which folders and data each client can access. Edit permissions, copy configurations, or revoke access in Preferences.
- Ask for the largest folders or compare build outputs, dependencies, and caches by project.
- Confirm sensitive MCP changes and the start of LAN sharing with Touch ID, Apple Watch, or your Mac login password.

### Improved

- Large indexes load faster and use less memory at startup.
- On macOS 27.3 and later, follow the Full Disk Access guide alongside System Settings. Folira rechecks access after reopening.
- Closing System Settings brings back the choice between Full Disk Access and selected folders.
- Disk access and restart dialogs resize more smoothly and fit longer translations and larger text.

### Fixed

- The disk access guide opens in front of the main window with keyboard focus.
- Search Library opens at the right height, even with a long list of filters.
- Switching pages quickly no longer flashes an intermediate page.
- If a cut file is replaced before you paste, Folira leaves the new file untouched.
- Cross-volume moves keep both files intact if another file takes the destination name during the move.

## v0.1.9 - 2026-12-15

### New

- Search selected volumes, a folder and its subfolders, or just its direct children.
- Save custom filters and bookmark searches with their scope, options, and sort order.
- Pick recent searches from the search field, ranked by relevance.
- Jump between search results and their locations on disk.
- Compare file types across a volume, a folder, or search results.
- Export file lists and file type summaries as CSV, or save file paths as plain text.

### Improved

- Search Library supports keyboard navigation and smooth list transitions. Saving the same search reopens its bookmark.
- Inspector shows matching file sizes and counts nested selections once.
- The Disk Tree name column adapts to the available space.

### Fixed

- Disk views stay visible during frequent file changes.
- Finishing a file move preserves newer clipboard contents.
- Bulk selections stay accurate when files are deleted and replaced.

## v0.1.8 - 2026-12-10

### New

- Add smooth Treemap zoom and pan with trackpad pinch, mouse wheel, right/middle-drag inertial panning, customizable keyboard shortcuts, progressive detail expansion as you zoom in, and a draggable minimap with quick zoom reset
- Add a Denied Events inspector showing skipped protected directories per volume with a hover preview badge, category filters, detail view, and full keyboard navigation
- Add Relevance (`Best`) sorting in Search to rank exact, stem, prefix, acronym, Pinyin, fuzzy, and typo matches ahead of weak substring hits across single and multiple volumes
- Add creation time support across Search, Disk Tree, Inspector, and tooltips: toggle the Created column from the table header menu or Preferences, sort by Created date, and filter with `dc:`, `created:`, `birthtime:`, or `dc:unknown`
- Add Unicode NFC/NFD normalization across filename, path, wildcard, and case-sensitive search so accented Latin, Japanese, Korean, and mixed-form filenames match reliably while preserving exact on-disk paths and match highlights
- Add metadata flag filters (`hidden:`, `symlink:` / `link:`, `trashed:`) with autocomplete, inline syntax checks, and Inspector status badges
- Add opt-in single-edit typo tolerance via `typo:` (such as `typo:chorme`) or a Preferences toggle (off by default, searchable in Preferences Search)
- Automatically refresh relative time searches (`dm:today`, `dm:last5min`, `dc:last7d`, etc.) across calendar boundaries, clock or timezone changes, and system wake without losing focus, resetting scroll position, or waking the app while hidden

### Improved

- Refine blur-fade text transitions to animate only changed characters while keeping static prefixes sharp, add smooth native window exit animations, and add full keyboard navigation to the Permission Guide window
- Align switches, buttons, and segmented controls flush-right with dedicated scrollbar clearance in Preferences so long setting labels remain fully readable without truncation
- Speed up Name cold sorting by ~2x on realistic multi-million-item indexes and speed up index snapshot loading by ~17% while keeping 3M resident memory below 280 MB
- Expand Pinyin polyphone coverage and cleanly support filenames longer than 128 bytes in fuzzy and Pinyin search
- Harden file copy, cut, paste, Trash, Put Back, and permanent delete with parent-child deduplication, source-change detection during cross-volume moves, and clear partial-failure / cancellation notifications across all 8 languages
- Unify binary size and transfer-rate formatting across Search, Disk Tree, Inspector, status bar, and LAN File Sharing, with exact decimal arithmetic and overflow validation in size filters
- Automatically upgrade legacy v0.1.7 index caches on first launch so creation timestamps and Unicode search keys are rebuilt cleanly without touching preferences

### Fixed

- Fix launching in menu-bar background mode (`--background` / Launch at Login) failing argument validation on startup
- Fix stale ghost directories when renaming a directory and moving a child folder out of it in rapid succession
- Fix hardlink entries occasionally remaining indexed when multiple links to the same file are deleted together
- Fix OS hidden file flags being lost when a file is renamed
- Fix files without a filesystem creation date displaying 1970 or raw placeholder numbers instead of "Unknown" in Inspector and tooltips

## v0.1.7 - 2026-12-09

### New

- Add Pinyin and fuzzy matching in Search along with smart query autocomplete suggestions
- Add live Preferences search in the sidebar with Pinyin and typo tolerance, match highlighting, and spotlight focus on jump
- Add native macOS system file and `.app` bundle icons with a toggle to switch between macOS icons and custom icons
- Add unified optical blur transitions on fade-outs and granular per-category motion toggles and tuning controls in Motion preferences
- Add a resizable Name column with adaptive indentation and horizontal scrolling in Disk Tree

### Improved

- Replace separate folder filter buttons in Search with a single fixed-width cycle button (Show All / Show Files / Show Folders)
- Switch search match highlights to high-contrast yellow badges and keep Search inputs fixed-width regardless of text length
- Add smooth enter, exit, and empty-state transitions across Search results, Inspector, Volumes, and HTTP Sharing panels
- Align keyboard focus tooltips with pointer hover behavior across toolbar and panel controls
- Refine Treemap zoom, resize, and per-line strikethrough rendering while keeping GPU usage low at idle

### Fixed

- Fix intermittent failures to immediately summon the window via the global shortcut (`Option+Space`)
- Fix crashes when clicking items in Treemap while fade transitions or auxiliary windows are active
- Fix occasional freezes when opening Preferences and other auxiliary windows
- Fix list selection pill jitter when holding Arrow Down near the bottom edge of a list
- Fix partial fold/flip artifacts in Treemap when resizing the window
- Fix layout snap at the end of collapsing banners and expandable sections
- Fix horizontal shift glitches and close flashes in Preferences

## v0.1.6 - 2026-12-08

### New

- Add a guided disk access setup supporting Full Disk Access, per-folder authorization with select-all, and automatic re-authorization prompts after updates
- Add Copy, Cut, and Paste for files via right-click menus, the menu bar, and keyboard shortcuts (`Cmd+C`, `Cmd+X`, `Cmd+V`)
- Add an Exclude action (`Shift+Cmd+X`) to right-click menus for individual files, folders, and multi-item selections
- Add a Hide Folders toggle in Search to display files only
- Highlight trashed items in place with red strikethrough names and merged red Treemap outlines, add Put Back (`Shift+Cmd+R`) across all views, and prompt for confirmation before permanent deletion
- Add a Drag Transfer Mode option in General preferences, defaulting to dragging actual files so dropping into other apps works directly
- Add customizable Treemap file-type categories and extension lists in Color preferences
- Add inline search syntax diagnostics with one-click quick fixes
- Add automatic error logging with a View Log action on error notifications

### Improved

- Rebuild Quick Look integration using native macOS panels with built-in media playback and arrow-key switching
- Significantly lower GPU and power usage during active browsing and idle background states for smoother performance
- Apply exclusion changes incrementally in place so updates take effect right away
- Speed up folder and path searches and reduce on-disk index snapshot size
- Refine Treemap transitions with pure scale and fade animations, keep small files visible alongside very large ones, and enlarge the app icon for clearer Dock visibility
- Smooth out rapid arrow-key scrolling, scrollbar fade animations, window transitions, and right-click menu alignment

### Fixed

- Fix crashes when launching Quick Look or system file pickers from the main window
- Fix `Cmd+C`, `Cmd+X`, `Cmd+V`, and `Cmd+A` handling while editing text inputs and Preferences
- Fix drag-selection auto-scrolling stalling on long lists during live index updates
- Fix dragging files to external apps sending file references instead of the actual files
- Fix missing text in background panels when repeatedly maximizing and restoring tiles
- Fix empty Treemap state centering, Volumes panel folder icons, and localized error messages

## v0.1.5 - 2026-12-07

- Remove the 10,000-item Select All (`Cmd+A`) cap with a compact `O(1)` full-volume and `1-bit/slot` bitset selection architecture, supporting multi-million-item selection, bulk `Shift+Click` ranges, O(1) `Cmd+Click` toggles, deduplicated status-bar byte totals, and top-level Trash pruning
- Add rubber-band marquee drag selection across Search, Disk Tree, and Treemap with edge auto-scroll and `Command+drag` additive selection, paired with `Control+drag` native macOS file dragging and a new General preference (`Left-drag action`, defaulting to marquee selection)
- Add native GPU-composited window open/close fade & scale transitions (`95% → 100%` default, customizable enter scale in Motion preferences), smooth keyboard split-resize springs, gliding list selection pills, and decoupled Treemap hover/selection animations
- Fix `Cmd+W` Dock reopen reliability, add a Clash-style "Hide Dock icon when closed" option with serialized cooldown protection against duplicate Dock icons on rapid close/reopen bursts, and preserve the native macOS `.icns` Dock icon in packaged `.app` bundles
- Improve Disk Tree & Treemap synchronization (mouse, keyboard arrows/Tab, and Analyze), raise synced selection contrast without overlapping icons, align breadcrumb/row icons and text optically, and replace rigid exclusion toggles with an open multi-line exclusion path editor + master toggle
- Optimize core index, parallel radix sort, packed event storage, and `fs_usage` parsing throughput and memory footprint across `fs-index`, `fs-events`, `fs-macos`, `fs-query`, and `fs-http`

## v0.1.4 - 2026-12-07

- Full keyboard & mouse navigation across all panels: spatial 2D pane focus (`Option+Arrows`), keyboard split resizing (`Option+Shift+Arrows`), 2D spatial control grids, type-to-search (including CJK IME) from results and filter pills, `Command+Up/Down` list top/bottom jump, Treemap block navigation, middle-click Quick Look/open, back/forward mouse buttons, and dynamic `Command+1–9` layout shortcuts
- Unified grouped Shortcuts preferences with 25 newly configurable bindings (all pane/tab navigation & split resizing, list top/bottom jump, subtree expand/collapse, event filter focus, and all 9 panel toggles) plus `Home`/`End`/`PageUp`/`PageDown` key recording
- Eliminate high background CPU, FSEvents backpressure stalls, and 120 FPS lock-contention repaints via non-blocking coalescing FSEvents inbox, off-lock asynchronous Utility-QoS subtree repairs with ancestor coalescing & backoff, immutable multi-volume sort merging, and periodic snapshot checkpoints
- Cut steady-state index RSS and eliminate multi-GB rescan memory spikes with streaming cold scan merges, incremental directory diffing, automatic name-arena compaction, bounded LRU sort caches, and custom `excluded_paths` / optional `FOLIRA_LOG` diagnostics
- Fix macOS APFS firmlink inode mismatches between `getattrlistbulk(2)` and `lstat(2)` (including in-place migration of existing snapshots) so boot-volume FSEvents never trigger spurious `/Users` or root subtree rebuild loops
- Fix workspace strip overflow edge-fade clipping, Treemap concentric corner adaptation up to 20pt rounding, tight match-highlight pill spacing, default Search table width, unclipped keyboard focus rings in scrolled panels, duplicate Launch Services open alerts, and clean up redundant controls in the Volumes panel

## v0.1.3 - 2026-12-06

- Add High-Contrast Black & White color preset and set it as the default theme
- Save color edits automatically as new custom presets without modifying built-in presets
- Clip Treemap bottom corners smoothly to match the rounded frame and remove the bottom gap
- Refine vertical alignment between icons and text across all supported languages
- Update the Dock and app icon to match macOS's rounded-square icon style

## v0.1.2 - 2026-12-06

- Add in-app release notes viewer and one-click self-update with automatic restart
- Make `Option+Space` toggle instant and cleanly close the window when hiding
- Add General preferences tab with Launch at Login, Dock icon toggle, and system language auto-follow
- Stop macOS "Data access blocked" alerts when Full Disk Access is not yet granted
- Fix dark-mode off switches, icon vertical alignment, warning banner right border, and language menu width

## v0.1.1 - 2026-12-06

- Fix right-click menus conflicting with hover tooltips and closing unexpectedly
- Fix right-edge clipping in Volumes panel and bottom breadcrumb alignment
- Reduce idle/background CPU usage to ~0% and cut memory footprint by ~50%

## v0.1.0 - 2026-12-06

- Initial release of Folira for macOS
