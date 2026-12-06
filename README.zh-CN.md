<div align="center">

<img src="assets/mascot/mascot.png" width="168" alt="Folira" />

# Folira

**面向 macOS 的高效文件检索、磁盘空间分析、文件动态监控与局域网共享工具。**

[English](README.md) · **简体中文** · [下载 Release](https://github.com/ZackMount/Folira/releases)

[![macOS](https://img.shields.io/badge/macOS-14%2B-000000?logo=apple&logoColor=white)](https://github.com/ZackMount/Folira/releases)
[![Release](https://img.shields.io/github/v/release/ZackMount/Folira?label=Release)](https://github.com/ZackMount/Folira/releases)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](LICENSE)

<br />

<img src="assets/screenshots/preview.png" width="100%" alt="Folira 界面预览" />

</div>

---

## 功能简介

- **极速文件搜索**：按名称、通配符、正则、大小、时间和扩展名快速检索磁盘文件，支持多列即时排序。
- **磁盘空间分析**：提供目录占用树、扩展名统计和交互式 Treemap，支持逻辑大小与物理占用切换查看。
- **文件活动监控**：通过 `FSEvents` 实时记录文件变动，可选开启进程级读写追踪，并提供可导出的日志。
- **局域网共享**：将指定目录通过 HTTP 分享给局域网设备，支持 PIN / 密码验证、直接下载、目录打包、文件上传与扫码访问。
- **可定制工作区**：支持多套平铺布局、独立分离窗口、主题配色与快捷键自定义、原生快速查看与多语言界面。

---

## 搜索语法

| 类型 | 示例 | 说明 |
| :--- | :--- | :--- |
| 关键词 | `invoice 2026` | 空格分隔，同时匹配多个词 |
| 通配符 | `*.png`、`report_??.pdf` | 支持 `*`、`?`、`[...]` 与 `**` |
| 逻辑组合 | `*.mp4 \| *.mov !backup` | `\|` 或，`!` 非，`(...)` 分组 |
| 扩展名 | `ext:png;jpg;webp` | 多个扩展名可用 `;` 或 `,` 分隔 |
| 文件大小 | `size:>100mb`、`alloc:>500mb` | `size:` 逻辑大小，`alloc:` 物理占用 |
| 修改时间 | `dm:today`、`dm:last7d` | 按修改日期筛选 |
| 路径筛选 | `path:Desktop`、`parent:Downloads` | 匹配完整路径或上级目录名 |
| 类型筛选 | `file:`、`folder:`、`dataless:` | 仅文件、仅文件夹或云端占位文件 |
| 重复文件 | `dup:name`、`dup:size` | 查找重名或相同大小的文件 |
| 正则 / 大小写 | `regex:^IMG_\d+`、`case:Makefile` | 正则匹配或区分大小写 |

---

## 从源码构建

需要 **macOS 14+**、**Rust (2024 edition)** 与 **Python 3**（打包 `.app` 使用）。

```bash
# 本地运行
cargo run --release

# 打包 Folira.app 与 Folira-<version>-<arch>.dmg（输出到 dist/）
python3 scripts/package_macos.py
```

在 macOS「系统设置 → 隐私与安全性 → 完全磁盘访问权限」中授权后，可完整索引受保护目录。

---

## 开源协议

本项目基于 [GNU GPL-3.0](LICENSE) 开源。二次开发与再分发请保留 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
