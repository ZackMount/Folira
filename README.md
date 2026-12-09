<div align="center">

<img src="assets/salt/salt.png" width="168" alt="Salt" />

<h1><sub><img src="assets/icon/Folira.png" width="37" height="37" alt="" /></sub>&nbsp;Folira</h1>

**Everything for macOS, and beyond.**

A macOS desktop app for file search, disk space analysis, file activity monitoring, and LAN file sharing.

**English** · [简体中文](README.zh-CN.md) · [Releases](https://github.com/ZackMount/Folira/releases/latest)

[![macOS 14+](https://img.shields.io/badge/macOS-14%2B-18181B?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases/latest)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release&color=2563EB)](https://github.com/ZackMount/Folira/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-16A34A)](LICENSE)

<br />

<img src="assets/screenshots/hero.png" width="100%" alt="Folira desktop workspace showing file search alongside the Disk Tree and Metal Treemap" />

</div>

---

## Features

### Search

Search files and applications across internal and external volumes with Unicode NFC/NFD equivalence, Pinyin and word-boundary fuzzy matching, optional typo tolerance, and relevance (`Best`) or column sorting. Includes smart filter chips, syntax autocomplete, inline query diagnostics, and live auto-refreshing relative time windows.

<p align="center">
  <img src="assets/demos/search.webp" width="100%" alt="Live file and application search across millions of indexed items" />
</p>

<p align="center">
  <img src="assets/screenshots/search-intelligence-en.png" width="100%" alt="Inline syntax diagnostics with quick fix and context-aware autocomplete" />
</p>

---

### Disk Space & Treemap

Disk Tree, Extensions, Metal Treemap, and Inspector stay synchronized. Switch between logical file size and APFS disk allocation, highlight any extension across the treemap, zoom and pan deep into subdirectories with a draggable minimap, and double-click folders to drill down.

<p align="center">
  <img src="assets/demos/disk-treemap.webp" width="100%" alt="Synchronized Disk Tree, Extensions, and Metal Treemap navigation" />
</p>

<table>
  <tr>
    <td width="50%">
      <img src="assets/screenshots/disk-treemap-dark.png" width="100%" alt="Disk Tree, Extensions, and Metal Treemap in Dark theme" />
      <p align="center"><sub>Dark</sub></p>
    </td>
    <td width="50%">
      <img src="assets/screenshots/disk-treemap-catppuccin.png" width="100%" alt="Multi-volume Disk Tree and Metal Treemap in Catppuccin theme" />
      <p align="center"><sub>Catppuccin</sub></p>
    </td>
  </tr>
</table>

---

### Quick Look & Trash

Press Space in Search or Disk Tree to preview files with macOS Quick Look. Moving items to Trash shows an estimated disk allocation and keeps them marked in place with red strikethrough and treemap outlines until restored or deleted permanently.

<p align="center">
  <img src="assets/demos/trash-quicklook.webp" width="100%" alt="Quick Look preview and in-place Trash staging with restore support" />
</p>

---

### File Activity Monitor

Record file creations, modifications, renames, and deletions in real time alongside a 60-second rate chart, path and regex filters, and CSV or JSON export. Administrator mode adds process-level read and write tracking.

<p align="center">
  <img src="assets/demos/events-live.webp" width="100%" alt="Real-time filesystem activity monitor with rate sparkline and path filtering" />
</p>

---

### LAN File Sharing

Share selected folders over your local network through a built-in web interface. Supports QR codes, PIN or Basic authentication, automatic expiration timers, folder ZIP downloads, an upload inbox, and a transfer log.

<p align="center">
  <img src="assets/demos/lan-share.webp" width="100%" alt="Built-in LAN file sharing server with QR code, PIN authentication, and transfer log" />
</p>

<p align="center">
  <img src="assets/screenshots/lan-share-workbench.png" width="100%" alt="LAN File Sharing panel with QR code, PIN, countdown timer, transfer log, and browser client" />
</p>

---

### Workspaces & Appearance

Arrange panels in binary tiling layouts with pane maximization, keyboard pane navigation, and detachable windows. Includes System, Dark, Light, and Catppuccin color themes, editable interface and treemap color tables, live Preferences search, a menu bar icon with a global shortcut, and multiple interface languages.

<p align="center">
  <img src="assets/demos/workspaces-themes.webp" width="100%" alt="Multi-workspace tiling, theme switching, and live Preferences search" />
</p>

<table>
  <tr>
    <td width="50%">
      <img src="assets/screenshots/search-light.png" width="100%" alt="Folira in Light theme" />
      <p align="center"><sub>Light theme</sub></p>
    </td>
    <td width="50%">
      <img src="assets/screenshots/preferences-workbench.png" width="100%" alt="Preferences search and custom interface and treemap color tables" />
      <p align="center"><sub>Preferences & custom palettes</sub></p>
    </td>
  </tr>
</table>

---

## Search Syntax

Spaces combine terms with AND. Use `|` for OR, `!` for NOT, parentheses for grouping, and quotes for exact phrases. Terms containing `/` match full paths.

| Filter | Example | Description |
| :--- | :--- | :--- |
| Keywords | `invoice 2026` | Match all space-separated terms |
| Wildcards | `*.gguf`, `report_??.pdf` | Supports `*`, `?`, and `**` |
| Logic | `ext:mp4 \| ext:mov !backup` | `\|` OR, `!` NOT, parentheses for grouping |
| Extension | `ext:png;jpg;webp` | Separate multiple extensions with `;` or `,` |
| Size | `size:>100mb`, `size:10mb..1gb` | Logical file or folder size |
| Disk allocation | `alloc:>500mb`, `disk:<100mb` | Physical APFS allocated bytes on disk |
| Modified | `dm:today`, `dm:last5min`, `dm:2026-01..2026-06` | Presets, auto-refreshing relative windows, or calendar dates |
| Created | `dc:today`, `dc:last7d`, `dc:unknown` | Filesystem creation time (`dc:`, `created:`, `birthtime:`) or unknown birthtime |
| Path / Parent | `path:DerivedData`, `parent:Downloads` | Match full path or immediate parent folder |
| Type & state | `file:`, `folder:`, `empty:`, `dataless:`, `hidden:`, `symlink:`, `trashed:` | Files, folders, empty items, iCloud placeholders, hidden files, symlinks, or trashed items |
| Duplicates | `dup:name`, `dup:size` | Find duplicate filenames or identical sizes |
| Regex / Case / Word | `regex:^DSC\d{5}\.arw$`, `case:Makefile`, `ww:shader` | Regular expression, case-sensitive (NFC), or whole-word match |
| Typo tolerance | `typo:chorme` | Opt-in 1-edit typo matching (also available globally in Preferences) |

---

## How It Works

Folira scans mounted volumes in parallel, keeps a local index cache for fast startup, and listens to macOS filesystem events to keep folder totals current. Search, Disk Tree, Metal Treemap, Activity Monitor, and LAN Sharing all read from the same index.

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

To verify a release download against `SHA256SUMS.txt`:

```bash
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

Release builds use ad-hoc signing. If macOS Gatekeeper blocks the first launch, allow Folira under **System Settings → Privacy & Security → Open Anyway**, or clear the quarantine flag:

```bash
xattr -dr com.apple.quarantine /Applications/Folira.app
```

### Permissions & Data

- Granting **Full Disk Access** in System Settings allows Folira to index protected directories such as caches, Mail, Safari, and app containers. Individual folders and external volumes can also be indexed directly.
- Index caches are stored locally under `~/Library/Caches/Folira/`. Update checks query the GitHub Releases API.
- LAN Sharing uses plain HTTP for local networks and stops when the timer expires or the app quits.

---

## Build from Source

Requires **macOS 14+**, **Rust 2024 edition**, and **Python 3** for macOS packaging.

```bash
# Run locally
cargo run --release

# Package Folira.app and DMG into dist/
python3 scripts/package_macos.py
```

---

## License

Licensed under [GNU GPL-3.0-only](LICENSE). Redistributions and derivatives must preserve [LICENSE](LICENSE) and [NOTICE](NOTICE).
