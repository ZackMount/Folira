<div align="center">

<img src="assets/salt/salt.png" width="112" alt="Salt" />

<h1><sub><img src="assets/icon/Folira.png" width="37" height="37" alt="" /></sub>&nbsp;Folira</h1>

**Everything for macOS, and beyond.**

A native Mac app for file search and disk space analysis.

**English** · [简体中文](README.zh-CN.md) · [Install](#install) · [Search&nbsp;syntax](#search-syntax) · [MCP&nbsp;setup](MCP.md) · [Releases](https://github.com/ZackMount/Folira/releases/latest)

[![macOS 14+](https://img.shields.io/badge/macOS-14%2B-18181B?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases/latest)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release&color=18181B)](https://github.com/ZackMount/Folira/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-18181B)](LICENSE)

<picture>
  <source media="(max-width: 680px) and (prefers-color-scheme: dark)" srcset="assets/screenshots/mix-map-en-compact-dark.webp" />
  <source media="(max-width: 680px)" srcset="assets/screenshots/mix-map-en-compact.webp" />
  <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/mix-map-en-dark.webp" />
  <img src="assets/screenshots/mix-map-en.webp" width="100%" alt="Docker.raw and Docker.dmg selected in Search and highlighted on the treemap. The status bar shows their combined size." />
</picture>

</div>

---

## Features

### Search

Search across volumes or within a folder. Subfolders are included by default. Switching file types preserves the query and location.

**Advanced Search** (⌥⌘A) combines rules for name, type, size, and date. Changes to the rules appear in the search expression. Editing the expression updates the rules.

This example finds DMG, PKG, and ZIP files over 100 MB modified in the last 30 days.

```text
ext:dmg;pkg;zip size:>100mb dm:last30d
```

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/advanced-search.webp" />
    <img src="assets/demos/advanced-search.webp" width="714" alt="Advanced Search updates the expression as the file extensions and date range change." />
  </picture>
</p>

### Search Library

A **smart filter** saves criteria for use across folders. A **bookmark** saves the full search, including its location, matching options, and sort order.

<p align="center">
  <img src="assets/screenshots/scoped-search.webp" width="100%" alt="The Large downloads filter applied to the Downloads folder. The sidebar shows the filter’s expression." />
</p>

Select a built-in or custom filter in the sidebar to view, copy, or edit its expression.

<p align="center">
  <img src="assets/screenshots/filter-editor.webp" width="760" alt="The Large downloads filter and its query expression in the filter editor." />
</p>

| Action | Default shortcut |
| :--- | :--- |
| Create, edit, reorder, or restore filters | ⌘K |
| Bookmark the current search | ⌘D |
| Open bookmarks | ⌘B |
| View search history | ⌘Y |

If the current search is already bookmarked, ⌘D opens that bookmark. As you type, the search field suggests recent searches in order of relevance.

### Disk Space & Treemap

**Disk Tree** shows the folder hierarchy. On the treemap, each rectangle’s area represents file size (**Size**) or disk space used (**Allocated**). You can zoom and pan to see details.

In Inspector, click **Disk Tree** to locate a result in both views. To search a folder and its subfolders, select it in Disk Tree and click the magnifying glass.

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/search-to-disk.webp" />
    <img src="assets/demos/search-to-disk.webp" width="100%" alt="Docker.dmg selected in Search, Disk Tree, and Treemap." />
  </picture>
</p>

| Action | Default shortcut |
| :--- | :--- |
| Show a search result in Disk Tree | ⇧⌘D |
| Locate the selected item in the current results | ⇧⌘G |
| Start a new search for that exact item | ⌥⌘G |
| Search in the selected folder | ⇧⌘K |
| Browse files in the folder by size | ⌥⌘B |
| Export a list | ⌘E |

**Extensions** shows disk usage by file type for a volume, folder, or search. Click an extension to highlight its files on the treemap. Double-click to list them.

**Inspector** totals the results and the selection separately. A file selected along with its folder counts only once.

Export results, selections, folder listings, and extension summaries as CSV. Results and selections also support plain-text path lists. Folira uses the names, paths, and sizes recorded when you choose **Export list**.

### Quick Look & Trash

Select a file in Search or Disk Tree and press the Space bar to preview it.

Items moved to the Trash in Folira remain visible in their original folders, with a red line through each name. A red outline marks them on the treemap. Choose **Put Back** to restore an item.

You can continue browsing while Folira moves items to the Trash, puts them back, or deletes them permanently. Choose **Cancel** to stop processing the remaining items.

Moving files to the Trash doesn’t free space. After permanent deletion, hard links, APFS clones, and snapshots can affect how much space you recover.

---

### File Activity Monitor

**Events** records file creation, changes, renames, and deletions. The graph shows events per second over the last minute. Routine writes to Folira’s settings, logs, and index snapshots are filtered out.

Filter by path or regular expression and export matches as CSV or JSON. With administrator approval, I/O tracking identifies the processes reading and writing files.

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/events-live.webp" />
    <img src="assets/demos/events-live.webp" width="100%" alt="File activity and size changes filtered by the path Folira/src." />
  </picture>
</p>

---

### LAN File Sharing

To start sharing, confirm your identity with Touch ID, Apple Watch, or your Mac login password.

The default session lasts 10 minutes and requires a PIN. You can change the duration or use a username and password. Uploads are off unless enabled for both the server and the folder.

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/lan-share.webp" />
    <img src="assets/demos/lan-share.webp" width="100%" alt="A shared folder’s QR code, PIN, and remaining time alongside the transfer progress and access log." />
  </picture>
</p>

Guests on the same network can open a shared folder in a browser using a link or QR code. They can download a single file or save selected files or a folder as a ZIP archive.

<p align="center">
  <img src="assets/screenshots/lan-share-workbench.png" width="834" alt="A guest selects Docker.dmg and VSCode-darwin-arm64.zip in the Installers folder for a ZIP download." />
</p>

---

### AI Clients (MCP)

Codex and other authorized MCP clients can find recently modified files or list folders by size. Connecting starts Folira in the background if needed.

In **Preferences > MCP**, choose **Enable & add**. Limit access to one folder or choose **All enabled locations**. You can edit or revoke each connection. See [MCP setup](MCP.md) for JSON and Codex TOML configurations.

<p align="center">
  <img src="assets/screenshots/mcp.webp" width="810" alt="Codex and Claude Desktop each have access to file metadata in a different folder." />
</p>

macOS verifies your identity when you create a connection, copy its configuration, replace a key, expand access, or reactivate saved connections. Authorized clients reconnect automatically.

---

### Workspaces & Appearance

Tile panels, group them in tabs, or open them in separate windows. Drag dividers to resize panels. Rename, duplicate, and reorder workspaces in **Preferences > Layouts**.

Press ⌘T for a new workspace, ⌘1 through ⌘9 to switch workspaces, or ⌥Space to show Folira from another app.

The default **High Contrast** theme uses black and white and follows your Mac’s appearance. In Preferences, you can choose Light or Dark, customize shortcuts and interface colors, and set treemap colors by file extension.

<p align="center">
  <img src="assets/screenshots/preferences-workbench.png" width="812" alt="Appearance preferences in dark mode with High Contrast selected and separate colors for the treemap" />
</p>

---

## Search Syntax

Location and file type apply to the entire query. A space means AND, `|` means OR, and `!` excludes a term. Parentheses group terms. Double quotes match a phrase, such as `"field report"`.

As you type, the search field suggests filters and values and marks syntax errors. Select **Best** to sort by relevance.

| Search by | Example | Description |
| :--- | :--- | :--- |
| Keywords | `invoice 2026` | Names containing both `invoice` and `2026` |
| Wildcards | `*.gguf`, `report_??.pdf` | `*` matches any number of characters, `?` matches one, and `**` can span folders |
| Combined criteria | `(ext:mp4 \| ext:mov) !backup` | MP4 or MOV files without `backup` in the name |
| Extension | `ext:png;jpg;webp` | PNG, JPG, or WebP files. Use a semicolon or comma between extensions. |
| Size | `size:>100mb`, `size:10mb..1gb` | Logical size over 100 MB or from 10 MB to 1 GB |
| Allocated space | `alloc:>500mb`, `disk:<100mb` | More than 500 MB or less than 100 MB allocated on disk |
| Date modified | `dm:today`, `dm:last5min`, `dm:2026-01..2026-06` | Today, the last 5 minutes, or January through June 2026 |
| Date created | `dc:today`, `dc:last7d`, `dc:unknown` | Today, the last 7 days, or an unknown creation date |
| Path | `path:DerivedData`, `parent:Downloads` | Full path or enclosing folder’s path. Terms containing `/` also match paths. |
| Folder depth | `depth:1`, `depth:<=3` | Direct children or items up to three levels deep |
| Type and status | `file:`, `folder:`, `empty:`, `dataless:`, `hidden:`, `symlink:`, `trashed:` | Files, folders, empty items, cloud placeholders, hidden items, symbolic links, or items in the Trash |
| Possible duplicates | `dup:name`, `dup:size` | Files with the same name or logical size, grouped by volume |
| Matching options | `regex:^DSC\d{5}\.arw$`, `case:Makefile`, `ww:shader` | Regular expression, case-sensitive match, or whole word |
| Pinyin | `fabufangan ext:pdf` | With Pinyin and fuzzy search on, use full Pinyin or initials to find `发布方案.pdf` |
| Typo tolerance | `typo:chorme` | One spelling error allowed. `chorme` matches `Chrome`. |

KB, MB, and GB use powers of 1,024. Folira counts allocated space once per file, even for multiple hard links on the same volume.

Relative dates update automatically. `created:` and `birthtime:` are aliases for `dc:`.

Filenames use Unicode normalization (NFC) for matching. Enabling typo tolerance in Preferences makes `typo:` optional.

---

## How It Works

Folira indexes authorized volumes and folders on your Mac. File system events from macOS keep the index and folder sizes up to date.

Search, disk analysis, and authorized MCP clients share the index. Browser searches are limited to shared folders.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/diagrams/architecture-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="assets/diagrams/architecture-light.svg" />
    <img src="assets/diagrams/architecture-light.svg" width="100%" alt="Local indexing and file activity, with access limited to authorized MCP connections and shared folders" />
  </picture>
</p>

---

## Install

Requires macOS Sonoma 14 or later.

1. Download Folira from [GitHub Releases](https://github.com/ZackMount/Folira/releases/latest). Choose `arm64` for Apple silicon or `x86_64` for Intel.
2. Open the `.dmg` file and drag **Folira.app** to the **Applications** folder.

To verify the disk image, download `SHA256SUMS.txt` from the same release. Run this command in the folder containing both files.

```bash
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

### Permissions & Data

#### File access

Index specific folders, or turn on Full Disk Access in System Settings to include protected locations.

On macOS 27.3 or later, Folira displays instructions alongside System Settings and checks access on relaunch.

In **Volumes & Filters**, select **Denied events** to see which paths Folira couldn’t access.

#### Local storage

| Data | Location |
| :--- | :--- |
| Smart filters, bookmarks, and search history | `~/Library/Application Support/Folira/search.json` |
| Index snapshots | `~/Library/Caches/Folira/snapshots/` |

Search history is on by default. You can turn it off in Preferences.

#### Network connections

- **LAN sharing** uses unencrypted HTTP. Use a trusted network. Sharing ends when the timer expires or Folira quits.
- **MCP clients** have access to names, paths, sizes, and dates by default. Reading file contents requires permission per connection. Clients may send results to their model provider.
- **Update checks** use the public GitHub Releases page first, then the GitHub API if needed.

---

## Build from Source

Requires macOS 14 or later and a stable Rust toolchain with 2024 edition support. Packaging requires Python 3.

```bash
# Build and run Folira
cargo run --release

# Create Folira.app and the disk image in dist/
python3 scripts/package_macos.py
```

---

## License

Licensed under [GNU GPL-3.0-only](LICENSE). Redistributions and derivatives must preserve [LICENSE](LICENSE) and [NOTICE](NOTICE).
