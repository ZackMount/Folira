# Use Folira with an AI client

English · [简体中文](MCP.zh-CN.md)

Ask a local MCP client to find files, analyze disk usage or inspect what you selected in Folira.

## Connect to the desktop app

1. Put Folira in its usual location. Launch it and wait for the folders you want to search to finish indexing.
2. In **Preferences → MCP**, choose **Enable & add**. If the service is already on, choose **New connection**.
3. Optionally name the connection. Choose **Standard JSON** or **Codex (TOML)** and select an indexed folder or **All enabled locations**. By default, clients can search by name, path, size and date. Expand **Access permissions** to allow more.
4. Select **Create & copy config** and confirm with Touch ID, Apple Watch, or your Mac login password. For JSON, merge the `folira` entry into your client’s `mcpServers` object. For Codex, paste the copied tables into your [Codex configuration](https://developers.openai.com/codex/mcp/).
5. Reload the client’s MCP configuration. Authorized clients connect to Folira’s live index. If the app is closed, the first connection starts it in the background with its main window hidden.

Try asking **“Use Folira to list the folders I’ve shared with you, then find the ten largest videos modified in the last seven days.”**

In **Authorized connections**, click the copy icon to copy the configuration again. Click the pencil to edit the name, format, search scope or permissions. A permission change disconnects the affected client until it reconnects. After moving Folira or changing formats, copy the configuration again and update the client.

Folira saves new keys in this Mac’s Keychain. For older connections or missing keys, confirm **Replace key & copy** to generate a new configuration. The previous configuration stops working once you replace the key.

macOS also verifies your identity when you copy a configuration again, replace a key, expand permissions, or switch to a folder outside the current scope. Authorized clients can reconnect and search in the background automatically.

Click the trash icon and confirm to revoke a connection immediately. Turning MCP off disconnects clients and keeps their grants. Turning it back on with saved grants requires one verification for all of them.

### Optional permissions

| Permission | What it allows |
| --- | --- |
| Read file contents | Read chunks of text or binary files, compute hashes and compare bytes |
| Read file events | Inspect recent changes in scope, including process-level I/O already captured by Folira |
| Read selection, searches, bookmarks and history | Read the current desktop context, custom filters and saved searches. Available with all enabled locations |
| Add search bookmarks | Save queries in Search Library. Repeated saves return the existing bookmark |
| Show searches in Folira | Bring Folira forward and change the query in the Search panel |

Folira uses local [stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio). Your client may send results to its model provider. File access is read-only. Exports are returned to the client.

## Shared desktop index

Clients share the desktop index and follow its enabled locations, exclusions and connection grants. Folira keeps processing file events when the client disconnects. Quitting Folira closes active sessions. The next authorized connection starts it again.

If your configuration uses `--mcp --root`, `--exclude` or `--allow-content`, select a scope and permissions in **Preferences → MCP** and replace the old entry with the copied configuration. It contains `--mcp` and a dedicated key.

Check `folira_status` for the current state. Compare `desktop_pid` and each root’s `index_instance` across clients to verify that they share the same process and index.

With access to all enabled locations, `folira_status` and `folira://index/status` read volume capacity and available space from macOS on every request, including in the background. If a volume is unavailable, its `capacity_bytes` and `available_bytes` are `null` and `volume.error` gives the reason. Folder-only connections omit volume information.

- `discovering` and `scanning` mean Folira is preparing the index. Queries wait for an available index.
- `paused` means indexing has stopped. Select folders in Folira or grant the current copy of Folira Full Disk Access in macOS. Check status or search again to have Folira recheck access in the background.
- `unavailable` indicates an unavailable grant. A moved or replaced folder requires a new selection.
- `ready` means data is available. Check `incomplete` for missing or pending data. The `excluded_standard_folders` field lists standard locations omitted by policy and `permission_denials` counts denied paths.
- `coverage_known: false` means the saved index lacks a scan coverage record. Searches still work. To verify coverage or filter inactive development folders, rescan once in Folira with ⌘R. Subsequent snapshots retain denied paths.

## Disk and project reports

Ask **“Which ten folders use the most space, without counting parent and child folders twice?”** The `folira_largest_folders` tool splits containers dominated by subfolders, keeping projects, application bundles and virtual machines together. Use `folder` to drill down or `max_depth: 1` for direct children. Results default to allocated bytes, largest first.

For **“Which projects have the largest Rust debug builds?”**, call `folira_development_artifacts` with these arguments.

```json
{
  "toolchain": "cargo",
  "profile": "debug",
  "group_by": "project",
  "limit": 10
}
```

Group by `folder`, `project` or `category`. Categories cover build outputs, dependencies, environments and caches. Folira uses indexed manifest names, tool markers and directory structures, including custom output locations. Folder results include the evidence. Unknown project ownership appears as `project: null`.

The `inactive_days` filter checks the latest change in the artifact tree and the latest indexed project input, using UTC day boundaries. It excludes unknown dates and known gaps. Modification times cannot establish when a project last ran.

Both tools accept `min_bytes` and an `allocated` or `logical` metric. The `summary.covered` total spans all matching folders. The `summary.other` total accounts for the remaining indexed bytes. Review structural estimates before cleanup. Shared blocks and snapshots affect reclaimable space.

## Tools

Use `tools/list` for the available tools and their input schemas. For paths, use an exact absolute path from `folira_status` or a search result.

| Tool | Purpose |
| --- | --- |
| `folira_status` | Check authorized roots, index status, capacity and permissions |
| `folira_query_help`, `folira_validate_query` | Get syntax examples, diagnostics, fixes and completions |
| `folira_filters`, `folira_search` | Discover named filters and search by name, path, type, size, dates and flags |
| `folira_list_directory`, `folira_inspect` | Browse direct children or inspect up to 100 paths with non-overlapping totals |
| `folira_space`, `folira_extensions` | Analyze matches and group files by extension |
| `folira_export` | Return paged CSV or an array of paths |
| `folira_denied_paths`, `folira_events` | Review permission gaps and filter activity by path, event type or process |
| `folira_read_file`, `folira_hash_file`, `folira_compare_files` | Read local files, compute BLAKE3 digests and verify equal content |
| `folira_bookmarks`, `folira_history`, `folira_current_search` | Inspect saved, recent and current searches |
| `folira_selection` | Page through selected entries and identify the primary item |
| `folira_show_search`, `folira_save_bookmark` | Display a search in Folira or save a bookmark |
| `folira_largest_folders` | Rank non-overlapping folders by size |
| `folira_development_artifacts` | Analyze development storage by folder, project or category |

### Example

Call `folira_search` with these arguments to find videos over 1 GiB modified in the last seven days. Substitute an authorized folder.

```json
{
  "folder": "/Users/me/Projects",
  "query": "file: ext:mov;mp4;m4v dm:last7d size:>1gb",
  "sort": "size",
  "order": "desc",
  "limit": 10
}
```

- **Pages** default to 25 entries and allow up to 200. Pass `next_offset` as the next `offset`. Include the previous `snapshot` to detect a changed query or index. Restart at the first page if it expires. Event pages use `next_before` and `after`.
- **Replay** a query with `bookmark_id`, `history_id` or `current: true` in place of search criteria. Desktop context requires its own permission.
- **File reads** take a byte `offset` and `max_bytes` up to 64 KiB. Continue using `next_offset`. Use `format: "base64"` for binary data. Hashing and comparison read up to 4 GiB per file. Only indexed, locally available regular files are eligible.
- **Space** results report matched files under `direct`. The `covered` totals also include matched folders and count nested paths once. Hard links, APFS clones and snapshots affect reclaimable space. Equal names or sizes only identify potential duplicates.

MCP resources include `folira://reference/search`, `folira://reference/metadata` and `folira://index/status`. Prompt templates cover file search, disk usage, potential duplicates and recent changes.
