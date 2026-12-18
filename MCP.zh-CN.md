# 在 AI 客户端中使用 Folira

[English](MCP.md) · 简体中文

在支持本机 MCP 的客户端里，可以让 AI 找文件、分析磁盘占用，或查看你在 Folira 中选中的项目。

## 连接桌面端

1. 将 Folira 放在准备长期使用的位置，启动一次，等要搜索的目录完成索引。
2. 在 **偏好设置 → MCP** 选择 **启用并新建连接**。服务已开启时，点 **新建连接**。
3. 填写可选的连接名称，选择 **通用 JSON** 或 **Codex (TOML)**。选择已索引的文件夹或 **全部已启用位置**。默认可查文件名、路径、大小和时间，其他权限可在 **访问权限** 中开启。
4. 点击 **创建并复制配置**，通过触控 ID、Apple Watch 或 Mac 登录密码验证身份。使用 JSON 时，将 `folira` 条目合并到客户端的 `mcpServers` 中。使用 Codex 时，将复制的内容加入 [Codex 配置文件](https://developers.openai.com/codex/mcp/)。
5. 重新加载客户端的 MCP 配置。已授权的客户端会连接 Folira 的实时索引。若应用尚未运行，首次连接会在后台启动它，主窗口保持隐藏。

可以先问 **“用 Folira 查看我授权了哪些目录，再找出最近 7 天修改过的 10 个最大视频。”**

在 **已授权连接** 中，点复制图标可再次复制配置，点铅笔可修改名称、配置格式、搜索范围和权限。修改权限后，受影响的客户端需重新连接。移动 Folira 或更改配置格式后，请重新复制配置并更新客户端。

新连接的密钥保存在这台 Mac 的钥匙串中。旧版连接或钥匙串中缺少密钥的连接，需确认 **换用新密钥并复制**。原配置会在更换后失效。

再次复制配置、更换密钥、增加权限或改选原范围之外的目录时，macOS 也会验证身份。已授权的客户端可在后台自动重连和搜索。

点垃圾桶并确认可立即撤销当前连接。关闭 MCP 服务会断开所有客户端并保留授权。重新开启服务时，只需验证一次即可恢复所有已保留的授权。

### 额外权限

| 权限 | 客户端能做什么 |
| --- | --- |
| 读取文件内容 | 分段读取文本或二进制文件，计算摘要，逐字节比较文件 |
| 读取文件事件 | 查看授权位置的近期文件变化，含 Folira 已捕获的进程 I/O 记录 |
| 读取当前选择、搜索、书签和历史 | 读取桌面上下文及自定义筛选器，按原范围复用搜索。仅在全部已启用位置下可选 |
| 添加搜索书签 | 将查询保存到搜索库。相同查询会返回已有书签 |
| 在 Folira 中显示搜索结果 | 将 Folira 带到前台并切换搜索面板的查询 |

连接在本机通过 [stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio) 通信。客户端可将返回的信息发送给它使用的模型。文件操作限于读取，导出内容直接返回客户端。

## 共享索引

所有客户端复用同一份桌面索引。搜索范围取决于 Folira 已启用的位置、排除项和每条连接的授权。关闭客户端后，Folira 继续接收文件变化。退出应用也会断开当前会话，客户端重新连接即可再次唤起应用。

旧配置中有 `--mcp --root`、`--exclude` 或 `--allow-content` 时，请从 **偏好设置 → MCP** 重新选择范围和权限，复制配置替换旧的 Folira 条目。新配置使用 `--mcp` 和专属密钥。

用 `folira_status` 查看连接状态。`desktop_pid` 和每个位置的 `index_instance` 可以用来核对两个客户端是否连接到同一进程和索引。

授权全部已启用位置时，`folira_status` 和 `folira://index/status` 每次查询都会从 macOS 读取卷总容量和可用空间，后台运行时也一样。卷不可用时，该卷的 `capacity_bytes` 和 `available_bytes` 返回 `null`，原因见 `volume.error`。仅授权单个文件夹的连接不返回卷信息。

- `discovering` 或 `scanning` 表示正在准备索引。查询会等待可用索引。
- `paused` 表示索引已暂停。可在 Folira 中选择允许访问的文件夹，或在 macOS 中为当前版本的 Folira 授予完全磁盘访问权限。授权后再查一次状态或执行搜索，后台应用会重新检查权限。
- `unavailable` 表示授权位置当前不可用。已移动或被替换的授权文件夹需要重新选择。
- `ready` 表示可以查询。`incomplete` 提示部分数据尚未同步或存在缺口。`excluded_standard_folders` 列出索引策略跳过的常用目录类别，`permission_denials` 记录扫描时被拒绝的路径数。
- `coverage_known: false` 表示当前快照缺少扫描覆盖记录。仍可搜索。需要核实覆盖范围或筛选久未修改的开发目录时，在 Folira 中按 ⌘R 重新扫描一次。之后的快照会保留访问受限的路径。

## 分析磁盘和开发目录

直接问 **“按磁盘占用列出最大的十个目录，父子目录只算一次。”** `folira_largest_folders` 会拆开以子目录为主的容器，保留项目、应用包和虚拟机边界。用 `folder` 下钻，用 `max_depth: 1` 只看直接子目录。默认按已分配空间降序排列。

**“哪些项目的 Rust 调试产物最大？”** 可用 `folira_development_artifacts`，参数如下。

```json
{
  "toolchain": "cargo",
  "profile": "debug",
  "group_by": "project",
  "limit": 10
}
```

按 `folder`、`project` 或 `category` 分组。类别包括编译输出、依赖、环境和缓存。识别只依赖索引中的清单、工具标记和目录结构，支持非默认路径。目录明细带有识别依据。无法确定所属项目时，`project` 为 `null`。

`inactive_days` 同时检查产物子树和已识别项目输入的最近修改时间，使用 UTC 日期边界。缺少证据或存在已知覆盖缺口的项目不会进入久未修改的结果。修改时间不能证明上次运行时间。

两个分析工具均可设置 `min_bytes`，并用 `metric` 选择 `allocated` 或 `logical`。`summary.covered` 汇总所有符合条件的目录，`summary.other` 为其余索引空间。结构识别结果供核对，实际可回收空间受共享块和快照影响。

## 工具

通过 `tools/list` 获取当前连接可用的工具和参数。选定文件夹后，搜索和统计均以该范围为界。使用 `folira_status` 或查询结果返回的绝对路径。

| 工具 | 用途 |
| --- | --- |
| `folira_status` | 获取授权范围、索引状态、容量及可用权限 |
| `folira_query_help`、`folira_validate_query` | 查看搜索语法，检查表达式、纠错和补全 |
| `folira_filters`、`folira_search` | 列出可用筛选器，按名称、路径、类型、大小和时间等条件搜索 |
| `folira_list_directory`、`folira_inspect` | 浏览直接子项，查看最多 100 个路径的详情和去重合计 |
| `folira_space`、`folira_extensions` | 统计匹配项的空间占用，按扩展名分组 |
| `folira_export` | 分页获取 CSV 或路径数组 |
| `folira_denied_paths`、`folira_events` | 查看权限缺口，按路径、事件类型或进程筛选活动 |
| `folira_read_file`、`folira_hash_file`、`folira_compare_files` | 读取本地普通文件，计算 BLAKE3 摘要或比较内容 |
| `folira_bookmarks`、`folira_history`、`folira_current_search` | 查看书签、历史和当前查询 |
| `folira_selection` | 分页查看桌面端选中项及主选项 |
| `folira_show_search`、`folira_save_bookmark` | 在桌面端显示查询或保存书签 |
| `folira_largest_folders` | 查看互不重叠的大目录排名 |
| `folira_development_artifacts` | 按项目、目录或类别统计开发产物 |

### 调用示例

用 `folira_search` 查找最近 7 天修改、逻辑大小超过 1 GiB 的视频。将 `folder` 替换为已授权目录。

```json
{
  "folder": "/Users/me/Projects",
  "query": "file: ext:mov;mp4;m4v dm:last7d size:>1gb",
  "sort": "size",
  "order": "desc",
  "limit": 10
}
```

- **翻页**　默认每页 25 条，上限 200 条。将 `next_offset` 传入下一页的 `offset`。带上 `snapshot` 可检测查询或索引变化。如果快照失效，从第一页重新获取。事件使用 `next_before` 和 `after`。
- **复用查询**　用 `bookmark_id`、`history_id` 或 `current: true` 代替查询条件。搜索库和当前选择可能涉及多个目录，需单独授权。
- **读取文件**　用 `offset`、`max_bytes` 分段读取，以 `next_offset` 续读。单次最多 64 KiB。二进制内容使用 `format: "base64"`。摘要和比较最多读取每个文件 4 GiB。仅支持已索引、本地可用的普通文件。
- **空间占用**　`direct` 只合计直接匹配的文件。`covered` 计入匹配目录中的文件，并对嵌套路径去重。硬链接、APFS 克隆与快照都会影响实际可释放空间。同名、同大小仅用于寻找候选项。

支持 MCP 资源 `folira://reference/search`、`folira://reference/metadata`、`folira://index/status`，以及文件搜索、磁盘分析、重复候选复核和近期变化提示模板。
