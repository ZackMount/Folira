<div align="center">

<img src="assets/salt/salt.png" width="168" alt="Salt" />

<h1><sub><img src="assets/icon/Folira.png" width="37" height="37" alt="" /></sub>&nbsp;Folira</h1>

**Everything for macOS, and beyond.**

A macOS desktop app for file search, disk space analysis, file activity monitoring, and LAN file sharing.

**English** · [简体中文](README.zh-CN.md) · [MCP setup](MCP.md) · [Releases](https://github.com/ZackMount/Folira/releases/latest)

[![macOS 14+](https://img.shields.io/badge/macOS-14%2B-18181B?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases/latest)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release&color=2563EB)](https://github.com/ZackMount/Folira/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-16A34A)](LICENSE)

<br />

<img src="assets/screenshots/mix-map-en.webp" width="100%" alt="Custom Folira workspace with Search, Treemap, Extensions, and Inspector" />

</div>

---

## Features

### Search

Search across selected volumes or within a folder, with optional subfolders.

Switch file types while keeping your query and search scope.

Open **Advanced Search** (**⌥⌘A**) to combine rules for names, file types, sizes, and dates. Edit the rules or their expression, then apply the search. Save the conditions as a filter or bookmark the whole search, including its location and sort order.

<p align="center">
  <img src="assets/screenshots/scoped-search.webp" width="100%" alt="Videos larger than 1 GB in the Aurora folder, with file details and totals in Inspector" />
</p>

### Search Library

| Task | Default shortcut | What it does |
| :--- | :--- | :--- |
| Manage filters | **⌘K** | Create, edit, and reorder custom filters. |
| Bookmark a search | **⌘D** | Save the query, scope, filters, matching options, and sort order. |
| Open bookmarks | **⌘B** | Restore a saved search. |
| Open history | **⌘Y** | Reuse recent searches and manage history. |

Search history is saved automatically. The search field suggests recent queries by relevance.

Saving the same search again opens its existing bookmark.

### Disk Space & Treemap

Jump from a search result to its location on disk (**⇧⌘D**) or find a selected disk item in the results (**⇧⌘G**). **⌥⌘G** finds the exact item.

Search within a folder (**⇧⌘K**) or browse its files by size (**⌥⌘B**).

<p align="center">
  <img src="assets/demos/search-to-disk.webp" width="100%" alt="Choosing a recent video search, selecting Aurora Trailer.mov, and locating it in Disk Tree and Treemap" />
</p>

- **Treemap** shows the current disk or folder. Switch between **Size** and **Allocated** to change the area of each block. Zoom to inspect smaller files and pan to explore the map.
- **Extensions** compares file types across a volume, a folder, or search results. Select a type to highlight it on the map or double-click to list its files.
- **Inspector** shows matching file sizes and the total space covered by a selection, counting nested items once.
- **Export** (**⌘E**) saves results and selections as CSV or plain-text paths, and folder listings and extension summaries as CSV.

### Quick Look & Trash

Press **Space** on a file in Search or Disk Tree to preview it with Quick Look. Items moved to Trash in Folira keep their original position, with red strikethrough names and red outlines on the treemap. Use **Put Back** to restore an item. Permanent deletion is a separate action.

Moving files to Trash does not immediately free space. Hard links, APFS clones, and snapshots can affect how much space you recover.

---

### File Activity Monitor

Watch files being created, edited, renamed, and deleted in the **Events** panel. The chart shows the last 60 seconds of activity. Filter by path or regular expression, then export the matching events as CSV or JSON. Optional I/O tracking requires administrator approval and adds process-level reads and writes.

<p align="center">
  <img src="assets/demos/events-live.webp" width="100%" alt="Real-time filesystem activity monitor with rate sparkline and path filtering" />
</p>

---

### LAN File Sharing

Choose a folder and confirm **Start sharing** with Touch ID, Apple Watch, or your Mac login password. Guests open the HTTP link or scan the QR code. By default, they enter a PIN and sharing stops after 10 minutes.

You can also use a username and password, change the timer, download folders as ZIP archives, and review the transfer log. Uploads are off by default. To accept uploads, enable them both on the server and for the shared folder.

<p align="center">
  <img src="assets/demos/lan-share.webp" width="100%" alt="Built-in LAN file sharing server with QR code, PIN authentication, and transfer log" />
</p>

<p align="center">
  <img src="assets/screenshots/lan-share-workbench.png" width="100%" alt="LAN File Sharing panel with QR code, PIN, countdown timer, transfer log, and browser client" />
</p>

---

### AI Clients (MCP)

Ask Codex or another MCP client to find recently modified files, list the largest folders, or compare build and dependency sizes across projects. If Folira is closed, an authorized connection starts it in the background.

In **Preferences → MCP**, choose **Enable & add**, select a folder or **All enabled locations**, and copy the JSON or Codex TOML configuration into your client. You can edit or revoke each connection here.

macOS verifies your identity when you create a connection, copy its configuration, replace its key, expand access, or turn MCP back on with saved connections. Authorized clients reconnect automatically.

---

### Workspaces & Appearance

Split the workspace into panels, group them into tabs, or detach them into separate windows. Use **⌘1** through **⌘9** for the first nine layouts. **⌥Space** is the default global shortcut to bring up Folira.

Follow the system appearance or choose Light or Dark. Search Preferences to change shortcuts, customize interface colors, or assign treemap colors to file extensions.

<p align="center">
  <img src="assets/screenshots/preferences-workbench.png" width="100%" alt="Searching Preferences and editing the interface and treemap palettes" />
</p>

---

## Search Syntax

The location and file type apply to the whole query. Use a space for AND, `|` for OR, `!` to exclude matches, and parentheses to group conditions. For example, `(ext:mp4 | ext:mov) !backup` excludes “backup” from both video types. Use double quotes to keep words together, as in `"field report"`.

Folira supports Unicode normalization, Pinyin, fuzzy matching, and optional typo tolerance. Select **Best** to sort by relevance. The search field suggests filters and values as you type. Syntax errors appear beside the query.

| Filter | Example | Description |
| :--- | :--- | :--- |
| Keywords | `invoice 2026` | Match all space-separated terms |
| Wildcards | `*.gguf`, `report_??.pdf` | Supports `*`, `?`, and `**` |
| Logic | `(ext:mp4 \| ext:mov) !backup` | Group alternatives before adding an exclusion |
| Extension | `ext:png;jpg;webp` | Separate multiple extensions with `;` or `,` |
| Size | `size:>100mb`, `size:10mb..1gb` | Logical file or folder size. KB, MB, and GB use powers of 1024. |
| Disk allocation | `alloc:>500mb`, `disk:<100mb` | Indexed allocation. Hard links to the same file on a volume share one allocation. |
| Modified | `dm:today`, `dm:last5min`, `dm:2026-01..2026-06` | Presets, auto-refreshing relative windows, or calendar dates |
| Created | `dc:today`, `dc:last7d`, `dc:unknown` | Filesystem creation time (`dc:`, `created:`, `birthtime:`) or unknown birthtime |
| Path / Parent | `path:DerivedData`, `parent:Downloads` | Match the item’s path or its parent directory’s path. A plain term containing `/` also searches paths. |
| Depth | `depth:1`, `depth:<=3` | Count levels from the search root. Direct children are at depth 1. |
| Type & state | `file:`, `folder:`, `empty:`, `dataless:`, `hidden:`, `symlink:`, `trashed:` | Files, folders, empty items, cloud placeholders, hidden files, symlinks, or trashed items |
| Duplicate candidates | `dup:name`, `dup:size` | Find files with the same name or logical size within each volume’s search scope. |
| Regex / Case / Word | `regex:^DSC\d{5}\.arw$`, `case:Makefile`, `ww:shader` | Regular expression, case-sensitive (NFC), or whole-word match |
| Pinyin | `fabufangan ext:pdf` | Match Chinese names by full Pinyin or initials when Pinyin and fuzzy search are enabled. |
| Typo tolerance | `typo:chorme` | Allow a single edit. You can also enable typo tolerance in Preferences. |

---

## How It Works

Folira scans authorized locations in parallel and caches the index locally. Search, Disk Tree, Treemap, Extensions, and authorized MCP clients share that index. macOS file events update folder totals and feed the activity log. Browser searches stay within the shared folder.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/diagrams/architecture-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="assets/diagrams/architecture-light.svg" />
    <img src="assets/diagrams/architecture-light.svg" width="100%" alt="Folira workflow from macOS Storage through the Unified Live Index to Search, Disk & Treemap, Activity Monitor, and LAN Share" />
  </picture>
</p>

---

## Install

Requires macOS 14 Sonoma or later on Apple Silicon or Intel.

1. Download the Apple Silicon or Intel `.dmg` from [GitHub Releases](https://github.com/ZackMount/Folira/releases/latest).
2. Open the disk image and drag **Folira.app** into **Applications**.

For an optional integrity check, download `SHA256SUMS.txt` from the same release and run this command in the folder containing both downloads.

```bash
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

### Permissions & Data

- Choose specific folders to index or grant Full Disk Access to include protected locations. On macOS 27.3 and later, Folira guides you through System Settings and rechecks access when it reopens.
- Click **Denied events** under **Volumes & Filters** to review skipped paths.
- MCP clients can query file metadata by default. You can grant access to file contents per connection. Clients may send results to their model provider.
- Filters, bookmarks, and search history are stored locally in `~/Library/Application Support/Folira/search.json`. History recording is optional.
- Index snapshots are stored in `~/Library/Caches/Folira/snapshots/`. Folira checks for updates using a small file on GitHub Releases and falls back to the GitHub API when needed.
- LAN sharing uses unencrypted HTTP. Share only on trusted networks. Sharing stops when the timer expires or Folira quits.

---

## Build from Source

Use **macOS 14+** and a current stable Rust toolchain with **Rust 2024** support. Packaging also requires **Python 3**.

```bash
# Run locally
cargo run --release

# Package Folira.app and DMG into dist/
python3 scripts/package_macos.py
```

---

## License

Licensed under [GNU GPL-3.0-only](LICENSE). Redistributions and derivatives must preserve [LICENSE](LICENSE) and [NOTICE](NOTICE).
