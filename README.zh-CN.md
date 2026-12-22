<div align="center">

<img src="assets/salt/salt.png" width="168" alt="Salt" />

<h1><sub><img src="assets/icon/Folira.png" width="37" height="37" alt="" /></sub>&nbsp;Folira</h1>

**Everything for macOS, and beyond.**

原生 macOS 桌面应用，提供文件搜索、磁盘空间分析、文件活动监控与局域网文件共享。

[English](README.md) · **简体中文** · [MCP 接入指南](MCP.zh-CN.md) · [下载版本](https://github.com/ZackMount/Folira/releases/latest)

[![macOS 14+](https://img.shields.io/badge/macOS-14%2B-18181B?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases/latest)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release&color=2563EB)](https://github.com/ZackMount/Folira/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-16A34A)](LICENSE)

<br />

<img src="assets/screenshots/mix-map-zh.webp" width="100%" alt="Folira 自定义工作区中的搜索、空间矩形图、扩展名与检查器" />

</div>

---

## 功能

### 文件搜索

支持跨卷搜索，也可限定在指定文件夹内，选择是否包含子文件夹。

切换文件类型时保留关键词和搜索范围。

打开**高级搜索**（**⌥⌘A**），按名称、类型、大小和日期组合条件。可直接编辑条件或对应的表达式，再应用搜索。将条件保存为过滤器，或用书签一并保存搜索范围和排序。

<p align="center">
  <img src="assets/screenshots/search-light-zh.webp" width="100%" alt="在 Aurora 文件夹中查找大于 1 GB 的视频，并在检查器中查看文件详情和统计" />
</p>

### 搜索库

| 操作 | 默认快捷键 | 用途 |
| :--- | :--- | :--- |
| 管理过滤器 | **⌘K** | 创建、编辑和排序自定义过滤器。 |
| 保存搜索书签 | **⌘D** | 保存查询、范围、过滤条件、匹配选项和排序。 |
| 打开书签 | **⌘B** | 恢复已保存的搜索。 |
| 打开搜索历史 | **⌘Y** | 复用最近的搜索，管理历史记录。 |

搜索历史自动保存，输入时按匹配度推荐历史查询。

重复保存同一搜索时，直接打开已有书签。

### 磁盘空间与空间矩形图

支持从搜索结果跳转到磁盘位置（**⇧⌘D**），也可在当前结果中定位选中项（**⇧⌘G**）或精确查找该项（**⌥⌘G**）。

可在指定文件夹内搜索（**⇧⌘K**），也可按大小浏览其中的文件（**⌥⌘B**）。

<p align="center">
  <img src="assets/demos/search-to-disk-zh.webp" width="100%" alt="从历史候选恢复视频搜索，选中 Aurora Trailer.mov，再到磁盘目录树和空间矩形图中查看" />
</p>

- **空间矩形图** 展示当前卷或文件夹。切换「逻辑大小」与「物理占用」会改变图块面积。放大可查看较小的文件，平移可浏览其他区域。
- **扩展名**　按卷、文件夹或搜索结果统计文件类型。单击可在图中高亮该类型，双击可查看对应文件。
- **检查器**　显示命中文件的大小和所选项目的总占用，嵌套选择只计一次。
- **导出**（**⌘E**）　搜索结果和选中项支持 CSV 或纯文本路径清单，文件夹清单和扩展名统计支持 CSV。

### 快速查看与废纸篓

在搜索列表或磁盘目录树中选中文件，按空格键调用系统快速查看。在 Folira 中移入废纸篓的项目会保留在原位置，名称显示红色删除线，矩形图中的对应区域带有红框。可以选择「恢复到原位置」或永久删除。

移入废纸篓不会立即释放空间。硬链接、APFS 克隆和快照都会影响最终可回收的空间。

---

### 文件活动监控

实时查看文件创建、修改、重命名和删除事件。图表展示最近 60 秒的活动速率。可按路径或正则表达式筛选，将匹配的事件导出为 CSV 或 JSON。经管理员授权后，可开启 I/O 追踪，查看进程的读写记录。

<p align="center">
  <img src="assets/demos/events-live.webp" width="100%" alt="实时文件系统活动监控、速率曲线与路径过滤" />
</p>

---

### 局域网文件共享

选择文件夹，点「开始共享」，通过触控 ID、Apple Watch 或 Mac 登录密码验证身份。其他设备可打开 HTTP 链接或扫描二维码访问。默认使用 PIN 验证访客，10 分钟后自动停止共享。

也可设置用户名和密码、调整共享时长、将文件夹打包为 ZIP 下载，并查看传输日志。上传默认关闭，接收文件时需同时开启服务器和对应共享文件夹的上传权限。

<p align="center">
  <img src="assets/demos/lan-share.webp" width="100%" alt="内置局域网文件共享服务、二维码、PIN 验证与传输日志" />
</p>

<p align="center">
  <img src="assets/screenshots/lan-share-workbench.png" width="100%" alt="局域网共享面板、二维码、倒计时、传输日志与浏览器访问界面" />
</p>

---

### AI 客户端（MCP）

让 Codex 等支持 MCP 的客户端查找最近修改的文件、列出占用空间最大的文件夹，或按项目统计构建产物和依赖的占用空间。若 Folira 未运行，已授权的客户端连接时会在后台启动它。

在 **偏好设置 → MCP** 中选择「启用并新建连接」，指定一个文件夹或选择「全部已启用位置」，再将通用 JSON 或 Codex 的 TOML 配置复制到客户端。每条连接都可以单独编辑或撤销。

新建连接、复制配置、更换密钥、扩大权限或手动恢复已有连接时，macOS 会验证你的身份。已授权的客户端可自动重连。

---

### 工作区与外观

面板可以平铺、合并为标签页或拆成独立窗口。按 **⌘1** 至 **⌘9** 可切换前九个布局。默认全局快捷键为 **⌥空格**，可随时唤出 Folira。

外观可跟随系统，或固定为浅色、深色。在偏好设置中搜索相应选项，可以调整快捷键、自定义界面配色，或为不同扩展名指定矩形图颜色。

<p align="center">
  <img src="assets/screenshots/preferences-workbench.png" width="100%" alt="搜索偏好设置并编辑界面与空间矩形图配色" />
</p>

---

## 搜索语法

搜索范围和文件类型对整条查询生效。空格表示同时满足，`|` 表示满足其一，`!` 用于排除，括号用于分组。例如，`(ext:mp4 | ext:mov) !backup` 会从两类视频中都排除名称匹配「backup」的项目。双引号可将多个词作为一个短语搜索，例如 `"field report"`。

支持 Unicode 等价匹配、中文拼音、模糊匹配和可选的拼写容错。点击「相关」可按匹配度排序。搜索框会在输入时提示可用的条件和取值，并标出语法错误。

| 类型 | 示例 | 说明 |
| :--- | :--- | :--- |
| 关键词 | `invoice 2026` | 匹配所有空格分隔的条件 |
| 通配符 | `*.gguf`、`report_??.pdf` | 支持 `*`、`?` 与 `**` |
| 逻辑运算 | `(ext:mp4 \| ext:mov) !backup` | 先将两类视频分组，再排除不需要的项目 |
| 扩展名 | `ext:png;jpg;webp` | 多个扩展名用 `;` 或 `,` 分隔 |
| 逻辑大小 | `size:>100mb`、`size:10mb..1gb` | 按文件或文件夹逻辑大小筛选。KB、MB 和 GB 按 1024 进位 |
| 磁盘占用 | `alloc:>500mb`、`disk:<100mb` | 按索引计入的分配大小筛选，同一卷内的硬链接组只计一次 |
| 修改时间 | `dm:today`、`dm:last5min`、`dm:2026-01..2026-06` | 支持预设、自动刷新的相对时间与日历区间 |
| 创建时间 | `dc:today`、`dc:last7d`、`dc:unknown` | 按文件创建时间（`dc:`、`created:`、`birthtime:`）或未知创建时间筛选 |
| 路径 / 父目录 | `path:DerivedData`、`parent:Downloads` | 匹配项目路径或父目录的路径。包含 `/` 的普通关键词也按路径匹配 |
| 目录深度 | `depth:1`、`depth:<=3` | 从搜索根目录计算层级，直接子项的深度为 1 |
| 类型与状态 | `file:`、`folder:`、`empty:`、`dataless:`、`hidden:`、`symlink:`、`trashed:` | 文件、目录、空条目、云端占位文件、隐藏项、符号链接或废纸篓项目 |
| 重复候选 | `dup:name`、`dup:size` | 在搜索范围内按卷查找同名或逻辑大小相同的文件 |
| 正则 / 大小写 / 整词 | `regex:^DSC\d{5}\.arw$`、`case:Makefile`、`ww:shader` | 正则、区分大小写（NFC）或整词匹配 |
| 中文拼音 | `fabufangan ext:pdf` | 开启「中文拼音与模糊搜索」后，可用全拼或首字母匹配中文文件名 |
| 拼写容错 | `typo:chorme` | 按需启用单字符拼写容错（亦可在偏好设置中全局开启） |

---

## 工作原理

Folira 并行扫描已获授权的位置，在本地缓存索引。搜索、磁盘目录树、空间矩形图、扩展名统计和已授权的 MCP 客户端共用这份索引。macOS 文件系统事件用于更新目录统计和记录文件活动。共享网页的搜索范围限于共享文件夹。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/diagrams/architecture-zh-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="assets/diagrams/architecture-zh-light.svg" />
    <img src="assets/diagrams/architecture-zh-light.svg" width="100%" alt="Folira 的本地索引、文件系统事件与工作区各面板之间的关系" />
  </picture>
</p>

---

## 安装

需要 macOS 14 Sonoma 及以上系统，支持 Apple Silicon 与 Intel 芯片。

1. 前往 [GitHub Releases](https://github.com/ZackMount/Folira/releases/latest) 下载对应芯片的 `.dmg` 安装镜像。
2. 打开磁盘镜像，将 **Folira.app** 拖入 **应用程序**。

如需校验，从同一版本的发布页下载 `SHA256SUMS.txt`，在它与安装镜像所在的目录中运行以下命令。

```bash
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

### 权限与数据

- 可仅索引指定文件夹，或开启「完全磁盘访问权限」以覆盖受保护的位置。在 macOS 27.3 及以上版本中，Folira 会在系统设置旁显示引导，重新打开后自动检查权限。
- 在「卷与筛选」中点「无权限的事件」，可查看跳过的路径。
- MCP 客户端默认可查询文件名、路径、大小和时间。读取文件内容需单独授权。客户端可能会将结果发送给模型服务商。
- 过滤器、书签和搜索历史保存在本机 `~/Library/Application Support/Folira/search.json`，可在偏好设置中关闭历史记录。
- 索引快照保存在 `~/Library/Caches/Folira/snapshots/`。Folira 优先从 GitHub Releases 读取更新清单，必要时通过 GitHub API 检查版本。
- 局域网共享使用明文 HTTP，适用于可信网络。计时结束或退出 Folira 后，共享会自动停止。

---

## 从源码构建

需要 **macOS 14+** 和支持 **Rust 2024** 的近期稳定版 Rust 工具链。打包还需要 **Python 3**。

```bash
# 本地运行
cargo run --release

# 打包 Folira.app 与 DMG 至 dist/
python3 scripts/package_macos.py
```

---

## 开源协议

基于 [GNU GPL-3.0-only](LICENSE) 开源。再分发与衍生作品须保留 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
