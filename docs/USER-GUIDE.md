# DirectorySize user guide

[Download the app](../README.md#download) · [Release notes](../CHANGELOG.md) · [Security](../SECURITY.md) · [Build from source](BUILD.md)

## Start with a scan

Pick a drive or folder. Open a folder in the chart or list to see what’s inside. Select **Largest files** to look across its subfolders.

**Simple view** hides protected data, exclusions and, by default, system and application folders. The chart and list use the same filtered totals. Right-click an item to hide it from future suggestions. Use **Exclusions** to bring it back.

Choose **Expert mode** to see all scanned items without rescanning. To start there every time, select **Settings → On startup → Expert mode**.

### Hide small items

**From 1 GB** above the list shows only folders and files from that size. The arrow next to it changes the limit. A line below the list says how many items are hidden and how much they add up to; **Show all** brings them back. Two-pane view, ring and Top files always show everything.

### Why does the drive report more space in use?

In Expert mode, scan the whole drive and open **Where is the rest?** The app compares the drive’s reported usage with what it could read. Possible causes include access restrictions, snapshots, filesystem overhead and deleted files that are still open.

On macOS, access to Mail, Messages and some other folders requires **System Settings → Privacy & Security → Full Disk Access**. Grant access only if you need to scan those folders.

## Review cleanup suggestions

1. Choose **See cleanup suggestions**. Suggestions cover the whole scan.
2. Review the reason for each suggestion. Only low-risk items can be selected in Simple view. A cache marker alone is insufficient.
3. Choose **Review selection** to check every path. You can deselect individual entries.
4. Choose **Move selection to trash** when you’re ready. Check the contents before emptying the trash.

The expert basket has its own selection. In the ring, Ctrl-click or Cmd-click to select several items and Shift-click to select a range within one folder. Drag the selection into the basket.

**Cleanup history** shows processed bytes and observed changes in free space over 7, 30, 90 or 365 days. Other activity on the drive can affect those measurements. History follows the activity log setting.

## Investigate a storage profile

Open **Simple view → Storage profiles**. Pick one or more areas for **Deep analysis**. You can ignore a category across launches.

| Area | What to look for |
| --- | --- |
| Development | Build outputs, dependencies and idle Rust compiler caches |
| AI models | Duplicate model files and different quantizations |
| Photos and video | Identical files, possible RAW/JPEG pairs and render data |
| Documents and downloads | Extra copies and older installer versions |
| Virtual machines and disk images | Actual disk usage compared with logical file size |
| Logs | Growth, rotation and recent debug filenames |

Profiles use filenames, folders and sizes as clues. An app may include its own media and models. Deep analysis is local and read-only. It sends no AI requests. To track growth, save a reference under **Changes in the last 30 days**.

## Compare photos

Start with **Identical files** for a byte-for-byte comparison including metadata. Protect archive folders, rank preferred sources and check which copy will remain. Select individual files, a range with Shift-click or eligible copies in a folder.

**Similar photos** uses a brightness pattern. Even a 100% score can match different images. Use synchronized zoom to inspect details. You can resume reviewed groups and preview size without restoring a deletion selection.

**Merge archives** creates a separate archive with one copy per identical image. Both sources stay in place. Name conflicts are numbered. Only scanned JPG, PNG and WebP files participate. Keep your sources for other formats and sidecar files.

## Manage hard links

A hard-linked file has multiple names. Removing one name frees the file’s storage only if it was the last one. The basket accounts for the complete selection.

**In-place edits affect every linked name.** This includes updates to DLLs and changes to permissions. Use **Detach folder** before an independent update. **Exclude folder** prevents future linking and leaves existing links in place.

- **Copy-on-write** is the default. It creates an independent file that initially shares storage. If cloning fails, the operation stops.
- **Read-only hard links** can block updates. Applications may remove write protection. Keep the local action log to restore the previous permissions.
- **Backups** can be checked against SHA-512 references. Use separate physical drives for protection against drive failure. Recovery creates a new file without overwriting existing names.

Integrity checks run on demand. They cannot detect an edit that was reversed between checks. Clearing the activity log removes saved references and permission records.

## Terminal

Use the bundled `k-dirsize` command or install it with `npm i -g @k-lani/k-dirsize`.

```sh
k-dirsize -t ~                              # Interactive terminal, including over SSH
k-dirsize scan .                            # Everything from 1 GiB, smaller entries as one sum
k-dirsize scan . --min 100M                 # Choose the limit; --min 0 lists everything
k-dirsize profiles /work --only dev,ai,logs --deep --paths
k-dirsize sync ~/Photos /mnt/backup/Photos --dry-run
```

| Action | Key |
| --- | --- |
| Show terminal help | F1 |
| Explain the selected item | i |
| Show where the rest of the space went | E |
| Filter or export the Top 100 | / or X |
| Open a second pane | F9 |
| Move to trash | F8 |
| Undo a supported trash move | u |

With `sync`, review the preview before applying changes. The `--mirror` option moves extra destination files to the trash. Keep more than one copy of important backups and verify them independently.

See the [command reference in German](CLI.md) for reports, scheduling, snapshots and sync. The reference is also available offline with `k-dirsize --help`.

<details>
<summary>Terminal demos</summary>

![Terminal cleanup and disk usage explanations](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-tui-cleanup.gif)
![Terminal navigation](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-tui.gif)
![Two-pane terminal file manager](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-commander.gif)
![Scan speed comparison](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-speed.gif)

</details>

## Updates and AI

The desktop app checks the npm registry for updates daily. You can turn this off in Settings. Windows builds are unsigned. [Release checksums](https://github.com/MarvKalani/k-lani-directorysize/releases) are available for verification.

For optional AI advice, review the outgoing message before choosing **Send once**. Relative paths are off by default. See [AI access, privacy and MCP setup](MCP.md).
