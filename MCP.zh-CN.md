# Folira MCP 接入指南

[English](MCP.md) · **简体中文** · [Folira](README.zh-CN.md) · [工具参考](#工具参考)

在 Codex 或 Claude Desktop 中搜索文件、查看项目占用的磁盘空间。客户端共用这台 Mac 上的 Folira 索引，各自只能查询获准访问的位置。Folira 未运行时会在后台启动。

## 创建连接

1. 打开 Folira，确认能搜到项目中的文件。
2. 打开 **偏好设置 > MCP**，点按 **启用并新建连接**。服务已开启时，点按 **新建连接**。
3. 选择配置格式。Codex 使用 **Codex (TOML)**，Claude Desktop 使用 **通用 JSON**。
4. 在 **搜索范围** 中选择 **指定文件夹**，点按 **选择文件夹…**，选取项目目录。也可选择 **全部已启用位置**。
5. 点按 **创建并复制配置**，通过触控 ID、Apple Watch 或 Mac 登录密码验证身份。首次连接时，服务随即开启。

<p align="center">
  <img src="assets/screenshots/mcp-setup-zh.webp" width="810" alt="为 Codex 新建连接，搜索范围为 /Users/alex/Developer/Folira，访问权限为仅文件信息。" />
</p>

Folira 将密钥保存在本机钥匙串中。配置也含有密钥，请保存在客户端的本机配置文件中。

## 添加到客户端

### Codex

1. 打开 [Codex 配置文件](https://developers.openai.com/codex/mcp/) `~/.codex/config.toml`，将复制的内容粘贴到末尾。已有 Folira 配置时，替换原来的 `[mcp_servers.folira]` 和 `[mcp_servers.folira.env]` 两段。
2. 保存后重新启动 Codex，输入 `/mcp` 查看连接。

### Claude Desktop

1. 从菜单栏打开 **Claude > Settings…**，在 **Developer** 中点按 **Edit Config**。[配置文件](https://modelcontextprotocol.io/docs/develop/connect-local-servers)位于 `~/Library/Application Support/Claude/claude_desktop_config.json`。
2. 文件为空时粘贴完整的 JSON。已有配置时，保留其他设置，将 `folira` 条目添加到 `mcpServers` 对象中。需要时新建这个对象。
3. 保存后按 ⌘Q 退出 Claude Desktop，再重新打开。

其他支持本机 stdio 和 `mcpServers` 的客户端也可使用通用 JSON。

## 确认连接

> 用 Folira 查看你能搜索哪些文件夹，再列出最近 7 天修改过的 Rust 源文件，按修改时间倒序显示前 10 个。

返回的授权路径应包含所选项目，例如 `/Users/alex/Developer/Folira`。`folira_status` 中的 `ready: true` 表示可以搜索。`incomplete: true` 表示部分位置尚未同步或未完整索引。

使用默认的 **仅文件信息** 权限也能查询磁盘占用。

> 项目中哪 5 个子文件夹的物理占用最大？同时列出逻辑大小。

> 这个项目的 Cargo 调试产物共占用多少空间？

## 管理访问权限

在 **偏好设置 > MCP** 的 **已授权连接** 中，点按铅笔编辑连接，或点按复制图标获取配置。更改权限后需重新连接。

<p align="center">
  <img src="assets/screenshots/mcp-zh.webp" width="810" alt="Codex 可以搜索 Folira 项目，Claude Desktop 可以搜索 Notes 文件夹。两个连接都只允许查询文件信息。" />
</p>

默认可查询文件名、路径、大小和时间。展开 **访问权限** 可开启更多选项。

| 权限 | 用途 |
| --- | --- |
| 读取文件内容 | 读取本机已索引的普通文件、计算摘要或逐字节比较两个文件 |
| 读取文件事件 | 查看近期文件变更和 Folira 已记录的进程 I/O |
| 在 Folira 中显示搜索结果 | 将 Folira 带到前台，显示指定查询 |
| 读取当前选择、搜索、书签和历史 | 查看 Folira 中的选择、查询和自定义筛选。仅适用于“全部已启用位置” |
| 添加搜索书签 | 需先允许读取搜索库。保存相同查询时返回已有书签 |

MCP 对文件的访问为只读。客户端可能将查询结果或获准读取的文件内容发送给模型服务商。

- **暂停所有连接**　关闭“本机 MCP 服务”。重新开启时，验证一次即可恢复已有授权。
- **撤销单个连接**　点按该行的垃圾桶并确认。此连接的配置立即失效。

再次复制配置、更换密钥或扩大权限时，macOS 会验证身份。

## 连接与索引状态

| 情况 | 处理方式 |
| --- | --- |
| 移动应用或更改配置格式 | 重新复制配置，替换客户端中的 Folira 条目。使用 `--root`、`--exclude` 或 `--allow-content` 的旧配置也需要更换 |
| 钥匙串中没有原密钥 | 选择 **换用新密钥并复制**，更新客户端配置。旧密钥随即失效 |
| `index_state` 为 `discovering` 或 `scanning` | Folira 正在准备索引。稍后再检查状态 |
| `paused` | 在 Folira 中选择可访问的文件夹，或为当前应用开启完全磁盘访问权限。按 macOS 提示重新打开应用 |
| `unavailable` | 确认磁盘已连接、位置已启用。授权文件夹移走或被替换后，在连接中重新选择 |
| 搜索结果不全 | 检查排除项和 `folira_denied_paths`。若 `coverage_known` 为 `false`，可在 Folira 中按 ⌘R 重新扫描当前卷 |

## 工具参考

通过 `tools/list` 查看当前连接可用的工具和参数。需要路径时，使用 `folira_status` 或搜索结果返回的绝对路径。

| 操作 | 工具 |
| --- | --- |
| 查看索引和权限 | `folira_status`、`folira_denied_paths` |
| 查询语法、校验表达式、列出筛选器 | `folira_query_help`、`folira_validate_query`、`folira_filters` |
| 搜索、浏览目录、查看详情（最多 100 个路径） | `folira_search`、`folira_list_directory`、`folira_inspect` |
| 统计空间、按扩展名汇总 | `folira_space`、`folira_extensions` |
| 查找大文件夹和开发产物 | `folira_largest_folders`、`folira_development_artifacts` |
| 获取 CSV 或路径列表 | `folira_export` |
| 读取、计算摘要、比较内容 | `folira_read_file`、`folira_hash_file`、`folira_compare_files` |
| 查看文件活动 | `folira_events` |
| 读取选择和搜索库 | `folira_selection`、`folira_current_search`、`folira_bookmarks`、`folira_history` |
| 显示查询、保存书签 | `folira_show_search`、`folira_save_bookmark` |

### 搜索 Rust 源文件

`folira_search` 使用 Folira 的[搜索语法](README.zh-CN.md#搜索语法)。省略 `folder` 时，搜索所有授权位置。

```json
{
  "query": "file: ext:rs dm:last7d",
  "sort": "modified",
  "order": "desc",
  "limit": 10
}
```

允许读取搜索库后，可用 `bookmark_id`、`history_id` 或 `current: true` 代替搜索条件，沿用原有范围和选项。

### 按项目统计构建产物

`folira_development_artifacts` 可按项目汇总 Cargo 调试产物。要比较多个项目，可授权它们的共同上级目录。

```json
{
  "toolchain": "cargo",
  "profile": "debug",
  "group_by": "project",
  "metric": "allocated",
  "limit": 10
}
```

- `group_by` 也可选 `folder` 或 `category`。文件夹明细包含识别依据。无法确定所属项目时，`project` 为 `null`。
- `inactive_days` 按 UTC 日期检查产物和项目输入文件的修改时间，跳过时间未知或索引不完整的项目。它无法判断项目上次运行的时间。

`folira_largest_folders` 按大小列出互不重叠的目录。`max_depth: 1` 只查看直接子目录。两个工具均支持 `min_bytes` 和 `metric`，默认按物理占用（`allocated`）排序，也可选择逻辑大小（`logical`）。

### 读取结果

| 项目 | 说明 |
| --- | --- |
| 索引 | `roots` 列出授权位置。通过 `desktop_pid` 和各位置的 `index_instance` 可核对多个客户端是否共用索引 |
| 卷容量 | 授权“全部已启用位置”后，`folira_status` 每次向 macOS 查询 `capacity_bytes` 和 `available_bytes`。卷不可用时返回 `null`，原因见 `volume.error`。仅授权文件夹时省略卷信息 |
| 空间统计 | `folira_space` 的 `direct` 只统计匹配的文件。`covered` 还计入匹配目录的内容，嵌套路径只计一次。硬链接、APFS 克隆和快照会影响实际可释放空间 |
| 目录报告 | `summary.covered` 汇总所有符合条件的目录，`summary.other` 为其余索引空间 |
| 分页 | 默认每页 25 条，上限 200 条。将 `next_offset` 传给下一页的 `offset`。若工具支持 `snapshot`，可传回上一页的值以检测变化。快照失效时从第一页重新查询 |
| 文件事件 | 将 `next_before` 传给 `before` 查看更早的事件，用 `after` 获取新事件 |
| 文件内容 | 每次最多读取 64 KiB，以 `next_offset` 续读。二进制文件可选 `format: "base64"`。计算 BLAKE3 摘要或比较内容时，每个文件上限为 4 GiB |

MCP 资源包括 `folira://index/status`、`folira://reference/search` 和 `folira://reference/metadata`。`prompts/list` 列出搜索、磁盘分析、重复文件核对和近期变化等可用模板。
