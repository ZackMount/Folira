<div align="center">

<img src="assets/mascot/mascot.png" width="168" alt="Folira" />

# Folira

**A fast macOS desktop tool for file search, disk space analysis, file activity monitoring, and LAN file sharing.**

**English** · [简体中文](README.zh-CN.md) · [Releases](https://github.com/ZackMount/Folira/releases)

[![macOS](https://img.shields.io/badge/macOS-14%2B-000000?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release)](https://github.com/ZackMount/Folira/releases)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](LICENSE)

<br />

<img src="assets/screenshots/preview.png" width="100%" alt="Folira Preview" />

</div>

---

## Features

- **Instant File Search** — Quickly locate files across mounted volumes with wildcards, regex, size/date filters, and fast sorting.
- **Disk Space Analysis** — Inspect folder sizes, extension breakdowns, and an interactive Treemap with both logical and physical disk usage.
- **File Activity Monitor** — Watch live filesystem changes via `FSEvents`, with optional process-level I/O tracing and exportable logs.
- **LAN HTTP Sharing** — Share selected folders on your local network with PIN or password auth, direct downloads, folder ZIP packaging, upload inbox, and QR code access.
- **Flexible Workspace** — Tiling multi-layout windowing, detachable panels, customizable themes and shortcuts, Quick Look integration, and multiple interface languages.

---

## Search Syntax

| Type | Example | Notes |
| :--- | :--- | :--- |
| Keywords | `invoice 2026` | Matches all space-separated terms |
| Wildcards | `*.png`, `report_??.pdf` | Supports `*`, `?`, `[...]`, and `**` |
| Logic | `*.mp4 \| *.mov !backup` | `\|` OR, `!` NOT, `(...)` grouping |
| Extension | `ext:png;jpg;webp` | Separate multiple extensions with `;` or `,` |
| Size | `size:>100mb`, `alloc:>500mb` | Logical (`size:`) or physical (`alloc:`) size |
| Modified | `dm:today`, `dm:last7d` | Filter by modification date |
| Path | `path:Desktop`, `parent:Downloads` | Match full path or parent folder |
| Type | `file:`, `folder:`, `dataless:` | Files, folders, or cloud placeholders |
| Duplicates | `dup:name`, `dup:size` | Find duplicate names or identical sizes |
| Regex / Case | `regex:^IMG_\d+`, `case:Makefile` | Regular expression or case-sensitive match |

---

## Build from Source

Requires **macOS 14+**, **Rust (2024 edition)**, and **Python 3** (for `.app` packaging).

```bash
# Run locally
cargo run --release

# Build Folira.app and Folira-<version>-<arch>.dmg (outputs to dist/)
python3 scripts/package_macos.py
```

Granting **Full Disk Access** in macOS System Settings allows Folira to index protected directories.

---

## License

Licensed under [GNU GPL-3.0](LICENSE). Derivatives and redistributions must keep [LICENSE](LICENSE) and [NOTICE](NOTICE) intact.
