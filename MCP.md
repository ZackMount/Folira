# Connect to Folira with MCP

**English** · [简体中文](MCP.zh-CN.md) · [Folira](README.md) · [Tool reference](#tool-reference)

Use Codex or Claude Desktop to find files and check disk usage on your Mac. Clients share Folira’s local index, each with its own scope. If Folira is closed, it starts in the background when a client connects.

## Create a connection

1. Open Folira and check that you can find files in your project.
2. In **Preferences > MCP**, click **Enable & add**. If the service is on, click **New connection**.
3. Choose **Codex (TOML)** for Codex or **Standard JSON** for Claude Desktop.
4. Under **Search scope**, select **Folder**, then click **Choose Folder…** and select your project. You can also choose **All enabled locations**.
5. Click **Create & copy config** and confirm with Touch ID, Apple Watch, or your Mac login password. Folira turns on the service when you create your first connection.

<p align="center">
  <img src="assets/screenshots/mcp-setup.webp" width="810" alt="A new Codex connection with metadata access to /Users/alex/Developer/Folira." />
</p>

Folira saves the key in this Mac’s Keychain. The configuration also contains the key. Keep it in the client’s local configuration file.

## Add Folira to your client

### Codex

1. Open the [Codex configuration file](https://developers.openai.com/codex/mcp/) at `~/.codex/config.toml`. Paste the configuration at the end. If Folira is already configured, replace both `[mcp_servers.folira]` and `[mcp_servers.folira.env]`.
2. Save the file and restart Codex. Enter `/mcp` to check the connection.

### Claude Desktop

1. From the menu bar, choose **Claude > Settings…**. Under **Developer**, click **Edit Config**. The [configuration file](https://modelcontextprotocol.io/docs/develop/connect-local-servers) is at `~/Library/Application Support/Claude/claude_desktop_config.json`.
2. If the file is empty, paste the complete JSON. Otherwise, keep your existing settings and add the `folira` entry to `mcpServers`. Create that object if needed.
3. Save the file, quit Claude Desktop with ⌘Q, and reopen it.

Other local clients that support stdio and `mcpServers` can use Standard JSON.

## Check the connection

> Use Folira to list the folders you can access. Show up to 10 Rust source files modified in the last seven days, newest first.

The authorized paths should include your project, such as `/Users/alex/Developer/Folira`. In `folira_status`, `ready: true` means you can search. `incomplete: true` indicates pending changes or gaps in coverage.

The default **Metadata only** permission also covers disk usage.

> Which five subfolders use the most disk space? Show both logical and allocated size.

> How much space do Cargo debug builds take up in this project?

## Manage access

In **Preferences > MCP**, find the client under **Authorized connections**. Click the pencil to edit or the copy icon to get the configuration. Reconnect after changing permissions.

<p align="center">
  <img src="assets/screenshots/mcp.webp" width="810" alt="Codex can search the Folira project and Claude Desktop can search Notes. Both connections have metadata access only." />
</p>

By default, clients can query names, paths, sizes, and dates. Expand **Access permissions** to allow more.

| Permission | What it allows |
| --- | --- |
| Read file contents | Read local files in the index, compute hashes, and compare files byte by byte |
| Read file events | View recent changes and process I/O already recorded by Folira |
| Show searches in Folira | Bring Folira forward and display a query |
| Read selection, searches, bookmarks and history | View the selection, searches, and custom filters in Folira. Requires **All enabled locations** |
| Add search bookmarks | Requires read access to Search Library. Saving the same query returns its existing bookmark |

MCP file access is read-only. Your client may send search results and any file contents it can read to its model provider.

- To pause all connections, turn off **Local MCP service**. Verify your identity once to resume all saved connections.
- To revoke one connection, click its trash icon and confirm. Its configuration stops working immediately.

macOS also verifies your identity when you copy a configuration again, replace a key, or expand access.

## Connection and index status

| What you see | What to check |
| --- | --- |
| You moved Folira or changed formats | Copy the configuration again and replace the old entry. This also applies to legacy configurations with `--root`, `--exclude`, or `--allow-content` |
| The original key is missing from Keychain | Choose **Replace key & copy** and update the client. The old key stops working immediately |
| `index_state` is `discovering` or `scanning` | Folira is preparing the index. Check again when indexing finishes |
| `paused` | Select folders in Folira or grant Full Disk Access to the current copy of the app. Reopen it if macOS asks |
| `unavailable` | Check that the disk is connected and the location is enabled. If the folder moved or was replaced, select it again in the connection |
| Missing results | Review exclusions and `folira_denied_paths`. If `coverage_known` is `false`, press ⌘R in Folira to rescan the current volume |

## Tool reference

Use `tools/list` for the tools and parameters available to this connection. When a path is required, use an absolute path from `folira_status` or a search result.

| Task | Tools |
| --- | --- |
| Check the index and access | `folira_status`, `folira_denied_paths` |
| Look up syntax, validate expressions, and list filters | `folira_query_help`, `folira_validate_query`, `folira_filters` |
| Search, browse folders, and inspect up to 100 paths | `folira_search`, `folira_list_directory`, `folira_inspect` |
| Calculate disk usage and group files by extension | `folira_space`, `folira_extensions` |
| Find large folders and development artifacts | `folira_largest_folders`, `folira_development_artifacts` |
| Return CSV or a list of paths | `folira_export` |
| Read, hash, and compare files | `folira_read_file`, `folira_hash_file`, `folira_compare_files` |
| Review file activity | `folira_events` |
| Read the selection and Search Library | `folira_selection`, `folira_current_search`, `folira_bookmarks`, `folira_history` |
| Show a search or save a bookmark | `folira_show_search`, `folira_save_bookmark` |

### Find Rust source files

`folira_search` uses the same [search expressions](README.md#search-syntax) as Folira. Omit `folder` to search all locations available to this connection.

```json
{
  "query": "file: ext:rs dm:last7d",
  "sort": "modified",
  "order": "desc",
  "limit": 10
}
```

With Search Library access, pass `bookmark_id`, `history_id`, or `current: true` in place of search criteria to reuse the original scope and options.

### Group builds by project

Pass these arguments to `folira_development_artifacts` to see the allocated size of Cargo debug builds by project. To compare projects, grant access to their common parent folder.

```json
{
  "toolchain": "cargo",
  "profile": "debug",
  "group_by": "project",
  "metric": "allocated",
  "limit": 10
}
```

- `group_by` also accepts `folder` or `category`. Folder results include the evidence for each match. An unknown project appears as `project: null`.
- `inactive_days` checks modification dates for artifacts and project inputs in UTC. It skips projects with missing dates or incomplete coverage. It can’t tell you when a project last ran.

`folira_largest_folders` ranks folders without counting nested paths twice. Set `max_depth: 1` for direct subfolders. Both tools accept `min_bytes` and `metric`. Choose `allocated` (default) for disk usage or `logical` for file length.

### Read the results

| Field or operation | Details |
| --- | --- |
| Shared index | `roots` lists authorized locations. Compare `desktop_pid` and `index_instance` across clients to check that they share an index |
| Volume capacity | With **All enabled locations**, `folira_status` gets `capacity_bytes` and `available_bytes` from macOS on each request. If a volume is unavailable, both values are `null` and `volume.error` gives the reason. Folder connections omit volume details |
| Disk usage | In `folira_space`, `direct` counts matching files. `covered` includes the contents of matching folders and counts nested paths once. Hard links, APFS clones, and snapshots affect how much space you can reclaim |
| Folder reports | `summary.covered` totals all matching folders. `summary.other` accounts for the remaining indexed space |
| Pages | The default page size is 25, with a maximum of 200. Pass `next_offset` as the next `offset`. Where supported, include the previous `snapshot` to detect changes. Start over if it expires |
| File events | Pass `next_before` as `before` to see older events, or use `after` for newer events |
| File contents | Read up to 64 KiB at a time from local, indexed regular files. Continue at the byte offset in `next_offset`. Use `format: "base64"` for binary data. BLAKE3 hashing and byte comparisons support files up to 4 GiB each |

MCP resources include `folira://index/status`, `folira://reference/search`, and `folira://reference/metadata`. Use `prompts/list` to find templates for search, disk usage, duplicate checks, and recent changes.
