# Changelog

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
