<div align="center">

<img src="assets/salt/salt.png" width="168" alt="Salt" />

<h1><sub><img src="assets/icon/Folira.png" width="37" height="37" alt="" /></sub>&nbsp;Folira</h1>

**Everything for macOS, and beyond.**

原生 macOS 桌面应用，提供文件搜索、磁盘空间分析、文件活动监控与局域网文件共享。

[English](README.md) · **简体中文** · [下载版本](https://github.com/ZackMount/Folira/releases/latest)

[![macOS 14+](https://img.shields.io/badge/macOS-14%2B-18181B?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases/latest)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release&color=2563EB)](https://github.com/ZackMount/Folira/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-16A34A)](LICENSE)

<br />

<img src="assets/screenshots/hero.png" width="100%" alt="Folira 桌面工作区：文件搜索、目录树与 Metal 矩形树图" />

</div>

---

## 功能

### 文件搜索

实时检索本机与外置卷中的文件及应用程序，支持 Unicode NFC/NFD 等价匹配、中文拼音与词边界模糊匹配、可选拼写容错，以及相关性（「最相关」）与按列排序。提供智能筛选标签、语法自动补全、行内错误提示与相对时间自动刷新。

<p align="center">
  <img src="assets/demos/search.webp" width="100%" alt="跨数百万索引条目的文件与应用实时检索" />
</p>

<p align="center">
  <img src="assets/screenshots/search-intelligence-zh.png" width="100%" alt="搜索栏语法诊断、自动补全菜单与中文拼音匹配" />
</p>

---

### 磁盘空间与矩形树图

目录树、扩展名统计、Metal 矩形树图与检查器保持同步。可切换查看逻辑大小与 APFS 物理占用，点击扩展名高亮对应区块，支持树图无级缩放、惯性平移与可拖拽小地图定位，双击目录进入下级层级。

<p align="center">
  <img src="assets/demos/disk-treemap.webp" width="100%" alt="目录树、扩展名统计与 Metal 矩形树图联动浏览" />
</p>

<table>
  <tr>
    <td width="50%">
      <img src="assets/screenshots/disk-treemap-dark.png" width="100%" alt="深色主题下的目录树、扩展名与 Metal 矩形树图" />
      <p align="center"><sub>深色主题</sub></p>
    </td>
    <td width="50%">
      <img src="assets/screenshots/disk-treemap-catppuccin.png" width="100%" alt="Catppuccin 主题下的多卷目录树与 Metal 矩形树图" />
      <p align="center"><sub>Catppuccin 主题</sub></p>
    </td>
  </tr>
</table>

---

### 快速查看与废纸篓

在搜索列表或目录树中按空格键调用系统快速查看预览文件。移入废纸篓前会提示预估占用；已移入项以红色删除线与树图红框保留在原位，支持放回或永久删除。

<p align="center">
  <img src="assets/demos/trash-quicklook.webp" width="100%" alt="快速查看预览与废纸篓原位标记及放回" />
</p>

---

### 文件活动监控

实时记录文件创建、修改、重命名与删除事件，附带 60 秒变化速率曲线、路径与正则过滤，支持导出 CSV 或 JSON。启用管理员模式后可结合系统 I/O 追踪查看进程读写记录。

<p align="center">
  <img src="assets/demos/events-live.webp" width="100%" alt="实时文件系统活动监控、速率曲线与路径过滤" />
</p>

---

### 局域网文件共享

将选定目录通过内置网页在局域网内共享。提供二维码、PIN 或账号密码验证、定时自动关闭、目录打包 ZIP 下载、上传收件箱与实时传输日志。

<p align="center">
  <img src="assets/demos/lan-share.webp" width="100%" alt="内置局域网文件共享服务、二维码、PIN 验证与传输日志" />
</p>

<p align="center">
  <img src="assets/screenshots/lan-share-workbench.png" width="100%" alt="局域网共享面板、二维码、倒计时、传输日志与浏览器访问界面" />
</p>

---

### 工作区与外观

支持二叉平铺多布局工作区、面板最大化、键盘方向切焦与独立窗口拆出。内置跟随系统、深色、浅色及 Catppuccin 配色，可自定义界面与树图色表，支持设置搜索、菜单栏常驻、全局快捷键与多种界面语言。

<p align="center">
  <img src="assets/demos/workspaces-themes.webp" width="100%" alt="多工作区平铺、主题切换与偏好设置实时搜索" />
</p>

<table>
  <tr>
    <td width="50%">
      <img src="assets/screenshots/search-light.png" width="100%" alt="浅色主题下的搜索界面" />
      <p align="center"><sub>浅色主题</sub></p>
    </td>
    <td width="50%">
      <img src="assets/screenshots/preferences-workbench.png" width="100%" alt="偏好设置搜索与自定义界面及树图色表" />
      <p align="center"><sub>偏好设置与自定义色表</sub></p>
    </td>
  </tr>
</table>

---

## 搜索语法

空格表示逻辑与，`|` 表示逻辑或，`!` 表示逻辑非，括号用于分组，引号用于匹配精确短语。包含 `/` 的词条匹配完整路径；未加引号的普通词条支持模糊匹配与中文拼音检索。

| 类型 | 示例 | 说明 |
| :--- | :--- | :--- |
| 关键词 | `invoice 2026` | 匹配所有空格分隔的条件 |
| 通配符 | `*.gguf`、`report_??.pdf` | 支持 `*`、`?` 与 `**` |
| 逻辑运算 | `ext:mp4 \| ext:mov !backup` | `\|` 或、`!` 非、括号分组 |
| 扩展名 | `ext:png;jpg;webp` | 多个扩展名用 `;` 或 `,` 分隔 |
| 逻辑大小 | `size:>100mb`、`size:10mb..1gb` | 按文件或目录逻辑大小筛选 |
| 磁盘占用 | `alloc:>500mb`、`disk:<100mb` | 按 APFS 实际物理磁盘占用筛选 |
| 修改时间 | `dm:today`、`dm:last5min`、`dm:2026-01..2026-06` | 支持预设、自动刷新的相对时间与日历区间 |
| 创建时间 | `dc:today`、`dc:last7d`、`dc:unknown` | 按文件创建时间（`dc:`、`created:`、`birthtime:`）或未知创建时间筛选 |
| 路径 / 父目录 | `path:DerivedData`、`parent:Downloads` | 匹配完整路径或直接父目录 |
| 类型与状态 | `file:`、`folder:`、`empty:`、`dataless:`、`hidden:`、`symlink:`、`trashed:` | 文件、目录、空条目、iCloud 占位项、隐藏项、符号链接或废纸篓项目 |
| 重复项 | `dup:name`、`dup:size` | 查找同名文件或相同大小的文件 |
| 正则 / 大小写 / 整词 | `regex:^DSC\d{5}\.arw$`、`case:Makefile`、`ww:shader` | 正则、区分大小写（NFC）或整词匹配 |
| 中文拼音 | `fabufangan ext:pdf` | 支持全拼或拼音首字母匹配中文文件名 |
| 拼写容错 | `typo:chorme` | 按需启用单字符拼写容错（亦可在偏好设置中全局开启） |

---

## 工作原理

Folira 并行扫描已挂载的存储卷，在本地保存索引缓存以加快启动，并监听 macOS 文件系统事件保持目录统计同步。搜索、目录树、Metal 矩形树图、活动监控与局域网共享共用同一份索引。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/diagrams/architecture-zh-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="assets/diagrams/architecture-zh-light.svg" />
    <img src="assets/diagrams/architecture-zh-light.svg" width="100%" alt="Folira 工作流程：macOS 存储卷经由统一实时索引驱动文件搜索、磁盘与矩形树图、活动监控与局域网共享" />
  </picture>
</p>

---

## 安装

需要 macOS 14 Sonoma 及以上系统，支持 Apple Silicon 与 Intel 芯片。

1. 前往 [GitHub Releases](https://github.com/ZackMount/Folira/releases/latest) 下载对应芯片的 `.dmg` 安装镜像。
2. 打开磁盘镜像，将 **Folira.app** 拖入 **应用程序**。

对照发布页附带的 `SHA256SUMS.txt` 校验文件：

```bash
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

发布构建使用 ad-hoc 签名。首次启动时如遇 macOS 安全拦截，请在 **系统设置 → 隐私与安全性** 中点击 **仍要打开**，或清除隔离属性：

```bash
xattr -dr com.apple.quarantine /Applications/Folira.app
```

### 权限与数据

- 在系统设置中授予 **完全磁盘访问权限** 后，可索引系统缓存、邮件、Safari 与应用容器等受保护目录；也可仅添加指定文件夹或外置卷。
- 索引缓存保存在本机 `~/Library/Caches/Folira/` 目录，检查更新时会请求 GitHub Releases API。
- 局域网共享使用明文 HTTP，适用于可信局域网，计时结束或退出应用后自动停止。

---

## 从源码构建

需要 **macOS 14+**、**Rust 2024 edition** 及 **Python 3**。

```bash
# 本地运行
cargo run --release

# 打包 Folira.app 与 DMG 至 dist/
python3 scripts/package_macos.py
```

---

## 开源协议

基于 [GNU GPL-3.0-only](LICENSE) 开源。再分发与衍生作品须保留 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
