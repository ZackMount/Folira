<div align="center">

<img src="assets/salt/salt.png" width="112" alt="Salt" />

<h1><sub><img src="assets/icon/Folira.png" width="37" height="37" alt="" /></sub>&nbsp;Folira</h1>

**Everything for macOS, and beyond.**

Folira 是一款原生 Mac 应用，用于搜索文件和查看磁盘占用。

[English](README.md) · **简体中文** · [安装](#安装) · [搜索语法](#搜索语法) · [MCP 接入指南](MCP.zh-CN.md) · [下载版本](https://github.com/ZackMount/Folira/releases/latest)

[![macOS 14+](https://img.shields.io/badge/macOS-14%2B-18181B?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases/latest)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release&color=18181B)](https://github.com/ZackMount/Folira/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-18181B)](LICENSE)

<picture>
  <source media="(max-width: 680px) and (prefers-color-scheme: dark)" srcset="assets/screenshots/mix-map-zh-compact-dark.webp" />
  <source media="(max-width: 680px)" srcset="assets/screenshots/mix-map-zh-compact.webp" />
  <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/mix-map-zh-dark.webp" />
  <img src="assets/screenshots/mix-map-zh.webp" width="100%" alt="搜索结果中选中了 Docker.raw 和 Docker.dmg。空间矩形图高亮显示这两个文件，状态栏显示总大小。" />
</picture>

</div>

---

## 功能

### 文件搜索

可同时搜索多个卷，也可只搜索一个文件夹。文件夹搜索默认包含子文件夹。切换文件类型时，搜索词和范围保持不变。

在“高级搜索”（⌥⌘A）中，可按名称、类型、大小和日期组合条件。更改条件时，查询表达式会随之更新。直接编辑表达式也会更新相应的条件。

以下示例查找最近 30 天内修改过、大小超过 100 MB 的 DMG、PKG 和 ZIP 文件。

```text
ext:dmg;pkg;zip size:>100mb dm:last30d
```

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/advanced-search-zh.webp" />
    <img src="assets/demos/advanced-search-zh.webp" width="714" alt="更改扩展名和日期范围时，高级搜索中的表达式随之更新。" />
  </picture>
</p>

### 搜索库

**智能筛选**保存搜索条件，可在不同文件夹中使用。**书签**保存完整的搜索，包括搜索词、位置、匹配选项和排序方式。

<p align="center">
  <img src="assets/screenshots/search-light-zh.webp" width="100%" alt="Downloads 文件夹中符合“近期大文件”筛选条件的文件。边栏显示对应的表达式。" />
</p>

在边栏中选取内置或自定义筛选，可查看、复制或编辑对应的表达式。

<p align="center">
  <img src="assets/screenshots/filter-editor-zh.webp" width="760" alt="筛选编辑器中的“近期大文件”及其查询表达式。" />
</p>

| 操作 | 默认快捷键 |
| :--- | :--- |
| 管理智能筛选或恢复内置筛选 | ⌘K |
| 将当前搜索存为书签 | ⌘D |
| 打开书签 | ⌘B |
| 查看搜索历史 | ⌘Y |

如果当前搜索已存为书签，按 ⌘D 会打开该书签。输入搜索词时，搜索框会按相关性列出历史记录。

### 磁盘空间与空间矩形图

目录树显示文件和文件夹的层级关系。矩形图中，色块面积表示文件的“逻辑大小”或“物理占用”。可缩放或平移视图。

选中搜索结果，点按检查器中的“磁盘分析”，可在目录树和矩形图中定位文件。

在目录树中选中文件夹，点按放大镜，可搜索该文件夹及其子文件夹。

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/search-to-disk-zh.webp" />
    <img src="assets/demos/search-to-disk-zh.webp" width="100%" alt="搜索结果、目录树和空间矩形图中选中的同一文件 Docker.dmg。" />
  </picture>
</p>

| 操作 | 默认快捷键 |
| :--- | :--- |
| 在磁盘目录树中定位所选结果 | ⇧⌘D |
| 在当前搜索结果中定位所选项目 | ⇧⌘G |
| 精确查找所选项目 | ⌥⌘G |
| 在所选文件夹内搜索 | ⇧⌘K |
| 按大小浏览文件夹中的文件 | ⌥⌘B |
| 导出列表 | ⌘E |

“扩展名”面板按文件类型汇总卷、文件夹或搜索结果中的空间占用。点按扩展名可在矩形图中高亮显示相应文件，连按两下可查看列表。

检查器分别统计搜索结果和所选项目的总大小。同时选中文件夹和其中的文件时，该文件只计一次。

搜索结果和所选项目可导出为 CSV 或纯文本路径列表。文件夹列表和扩展名统计可导出为 CSV。文件名、路径和大小以点按“导出列表”时的索引记录为准。

### 快速查看与废纸篓

在搜索结果或磁盘目录树中选中文件，按空格键可快速查看。

通过 Folira 移入废纸篓的项目仍显示在原位置，名称带红色删除线，矩形图中标有红框。选择“恢复到原位置”可还原项目。

批量移入废纸篓、恢复或永久删除时，可以继续浏览文件。点按“取消”可停止处理剩余项目。

移入废纸篓不会立即释放空间。永久删除后，实际释放的空间受硬链接、APFS 克隆和快照影响。

---

### 文件活动监控

“事件”面板记录文件的创建、修改、重命名和删除。图表显示最近 60 秒的事件频率。Folira 会过滤自身更新设置、日志和索引快照时产生的常规事件。

事件可按路径或正则表达式筛选，并导出为 CSV 或 JSON。I/O 追踪可显示各进程的读写记录，需要管理员授权。

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/events-live-zh.webp" />
    <img src="assets/demos/events-live-zh.webp" width="100%" alt="按路径 Folira/src 筛选后的文件活动和大小变化。" />
  </picture>
</p>

---

### 局域网文件共享

开始共享时，需使用触控 ID、Apple Watch 或 Mac 登录密码验证身份。

默认共享 10 分钟，访客凭 PIN 访问。可调整共享时长，或改用用户名和密码。上传默认关闭，需在服务器和共享文件夹两处同时启用。

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/screenshots/lan-share-zh.webp" />
    <img src="assets/demos/lan-share-zh.webp" width="100%" alt="左侧显示共享二维码、PIN 和剩余时间，右侧显示传输进度和访问日志。" />
  </picture>
</p>

同一局域网内的访客可通过链接或二维码在浏览器中打开共享文件夹。访客可以下载单个文件，也可以将所选文件或整个文件夹打包为 ZIP 下载。

<p align="center">
  <img src="assets/screenshots/lan-share-workbench-zh.png" width="834" alt="访客在 Installers 文件夹中选中 Docker.dmg 和 VSCode-darwin-arm64.zip，准备打包下载。" />
</p>

---

### AI 客户端（MCP）

Codex 等 MCP 客户端经授权后，可查找最近修改的文件或按大小列出文件夹。如果 Folira 未运行，客户端连接时会在后台启动 Folira。

在“偏好设置” > “MCP”中选择“启用并新建连接”。每个连接可访问一个指定文件夹或“全部已启用位置”。授权可随时更改或撤销。通用 JSON 和 Codex TOML 配置见 [MCP 接入指南](MCP.zh-CN.md)。

<p align="center">
  <img src="assets/screenshots/mcp-zh.webp" width="810" alt="Codex 和 Claude Desktop 分别获得不同文件夹的访问权限，均限于查询文件信息。" />
</p>

新建连接、复制配置、更换密钥、扩大权限或重新启用已有连接时，macOS 会验证身份。已授权的客户端可自动重连。

---

### 工作区与外观

面板可平铺、组合为标签页，或在独立窗口中打开。拖移分隔线可调整大小。在“偏好设置” > “布局管理”中可重命名、复制和排列布局。

按 ⌘T 新建布局，按 ⌘1 至 ⌘9 切换布局。在其他应用中按 ⌥空格键可显示 Folira。

默认使用“高对比度”黑白配色，明暗跟随系统。在“偏好设置”中可选定浅色或深色外观，自定义快捷键和界面颜色，或按扩展名设置矩形图颜色。

<p align="center">
  <img src="assets/screenshots/preferences-workbench-zh.png" width="812" alt="深色外观下的“高对比度”配色和空间矩形图颜色设置。" />
</p>

---

## 搜索语法

搜索位置和文件类型适用于整条查询。空格表示同时满足，`|` 表示满足任一条件，`!` 表示排除。用圆括号分组，用英文双引号查找完整短语，如 `"field report"`。

输入时，搜索框会提示可用的条件和取值，并标出语法错误。选择“相关”可按匹配程度排序。

| 搜索条件 | 示例 | 说明 |
| :--- | :--- | :--- |
| 关键词 | `invoice 2026` | 名称同时包含 `invoice` 和 `2026` |
| 通配符 | `*.gguf`、`report_??.pdf` | `*` 匹配任意数量的字符，`?` 匹配一个字符，`**` 可跨目录匹配 |
| 条件组合 | `(ext:mp4 \| ext:mov) !backup` | MP4 或 MOV 文件，名称中不含 `backup` |
| 扩展名 | `ext:png;jpg;webp` | PNG、JPG 或 WebP 文件。扩展名之间用分号或逗号分隔 |
| 逻辑大小 | `size:>100mb`、`size:10mb..1gb` | 大于 100 MB，或在 10 MB 至 1 GB 之间 |
| 物理占用 | `alloc:>500mb`、`disk:<100mb` | 已分配空间大于 500 MB 或小于 100 MB |
| 修改时间 | `dm:today`、`dm:last5min`、`dm:2026-01..2026-06` | 今天、过去 5 分钟或 2026 年 1 月至 6 月 |
| 创建时间 | `dc:today`、`dc:last7d`、`dc:unknown` | 今天、过去 7 天或创建时间未知 |
| 路径 | `path:DerivedData`、`parent:Downloads` | 完整路径或上级文件夹路径。含 `/` 的搜索词也按路径匹配 |
| 目录深度 | `depth:1`、`depth:<=3` | 搜索位置下的第一层或前三层 |
| 类型和状态 | `file:`、`folder:`、`empty:`、`dataless:`、`hidden:`、`symlink:`、`trashed:` | 文件、文件夹、空项目、云端占位文件、隐藏项目、符号链接或废纸篓中的项目 |
| 可能重复的文件 | `dup:name`、`dup:size` | 同一卷内名称或逻辑大小相同的文件 |
| 匹配方式 | `regex:^DSC\d{5}\.arw$`、`case:Makefile`、`ww:shader` | 正则表达式、区分大小写、整词匹配 |
| 拼音 | `fabufangan ext:pdf` | 开启“中文拼音与模糊搜索”后，可用全拼或首字母查找 `发布方案.pdf` |
| 拼写容错 | `typo:chorme` | 允许一处拼写错误，如 `chorme` 可匹配 `Chrome` |

KB、MB 和 GB 按 1024 进位。同一卷上指向同一文件的多个硬链接只计算一次物理占用。

相对时间范围会自动更新。`created:` 和 `birthtime:` 与 `dc:` 等效。

文件名匹配采用 Unicode 规范化形式（NFC）。在“偏好设置”中开启拼写容错后，搜索时可省略 `typo:`。

---

## 工作原理

Folira 在 Mac 上为已授权的卷和文件夹建立索引，并根据 macOS 文件系统事件更新索引和文件夹大小。

文件搜索、磁盘分析和已授权的 MCP 客户端共用这份索引。网页搜索仅限于共享文件夹。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/diagrams/architecture-zh-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="assets/diagrams/architecture-zh-light.svg" />
    <img src="assets/diagrams/architecture-zh-light.svg" width="100%" alt="本地索引和文件活动，以及 MCP 连接和局域网共享各自的访问范围" />
  </picture>
</p>

---

## 安装

需要 macOS Sonoma 14 或更高版本。

1. 从 [GitHub Releases](https://github.com/ZackMount/Folira/releases/latest) 下载 Folira。搭载 Apple 芯片的 Mac 选用 `arm64` 版本，Intel 机型选用 `x86_64` 版本。
2. 打开 `.dmg` 文件，将 **Folira.app** 拖到“应用程序”文件夹。

如需校验磁盘映像，请下载同一版本的 `SHA256SUMS.txt`，在两个文件所在的目录中运行以下命令。

```bash
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

### 权限与数据

#### 文件访问

可只索引指定的文件夹。若要包含受保护的位置，请在“系统设置”中开启“完全磁盘访问权限”。

在 macOS 27.3 或更高版本中，Folira 会在“系统设置”旁显示操作步骤。重新打开 Folira 时会自动检查权限。

在“卷与筛选”中点按“无权限的事件”，可查看跳过的路径。

#### 本地存储

| 数据 | 存储位置 |
| :--- | :--- |
| 智能筛选、书签和搜索历史 | `~/Library/Application Support/Folira/search.json` |
| 索引快照 | `~/Library/Caches/Folira/snapshots/` |

搜索历史默认开启，可在“偏好设置”中关闭。

#### 网络连接

- **局域网共享**使用未加密的 HTTP 连接，仅适用于可信网络。计时结束或退出 Folira 后，共享自动停止。
- **MCP 客户端**默认可查询文件名、路径、大小和时间。读取文件内容需单独授权。客户端可能会将结果发送给模型服务提供商。
- **更新检查**优先访问 GitHub 公开发布页面，必要时才使用 GitHub API。

---

## 从源码构建

需要 macOS 14 或更高版本，以及支持 Rust 2024 的稳定版工具链。打包需要 Python 3。

```bash
# 构建并运行 Folira
cargo run --release

# 在 dist/ 中生成 Folira.app 和磁盘映像
python3 scripts/package_macos.py
```

---

## 开源协议

基于 [GNU GPL-3.0-only](LICENSE) 开源。再分发与衍生作品须保留 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
