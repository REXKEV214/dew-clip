# Changelog

## 1.6.2 — 2026-12-25

New installs now open DewClip with `⌥Z` instead of `⌃Z`, leaving `Ctrl+Z` free to suspend programs in Terminal. Updating keeps the shortcut you have. If you are updating from 1.5.0 or earlier, you also get everything in [1.6.0](https://github.com/REXKEV214/dew-clip/releases/tag/v1.6.0): type to search, filter by app and date, undo a deletion for one minute, and more.

### Changed

- **New default shortcut**: New installs and **Restore Defaults** use `⌥Z`. When set to `⌥Z`, it no longer toggles word wrap in VS Code while DewClip is running. You can change it in **Settings → General**.
- **Your shortcut stays when you update**: This includes `⌃Z` from 1.4.0 to 1.6.1 and `⌥Z` from 1.3.x or earlier.

### Updating

- DewClip 1.2.0 and later can download this update in the background. Choose **Install and Reopen** when prompted. For a manual update on Apple silicon, download `DewClip_1.6.2.dmg`, quit DewClip and drag the app into Applications.
- History, favorites and settings are kept. So is the Accessibility permission when you update from 1.2.0 or later.

## 1.6.1 — 2026-12-25

Pasting from a pinned window no longer clears the search and filters, so you can paste several results in a row. If you are updating from 1.5.0 or earlier, you also get everything in [1.6.0](https://github.com/REXKEV214/dew-clip/releases/tag/v1.6.0): type to search, filter by app and date, undo a deletion for one minute, and more.

### Changed

- **Search and filters stay while the window is pinned**: After you paste from a pinned window, the search, the app and the date stay until you close it. They also stay when other windows cover it for a while. When the window is not pinned, finishing a paste still clears them.

### Updating

- DewClip 1.2.0 and later can download this update in the background. Choose **Install and Reopen** when prompted. For a manual update on Apple silicon, download `DewClip_1.6.1.dmg`, quit DewClip and drag the app into Applications.
- History, favorites and settings are kept. So is the Accessibility permission when you update from 1.2.0 or later. The database is the same as in 1.6.0.

## 1.6.0 — 2026-12-25

Open the panel and type to search, filter history by app and date, and undo a deletion for one minute. When DewClip detects that a text-selection tool such as Doubao copied a word and quickly restored your clipboard, it ignores the change. Auto-paste follows the new permission on macOS 27, but has not been tested on macOS 27 yet.

### Find things faster

- **Type to search**: Open the panel and start typing. The search box has the focus each time, and Return pastes the highlighted item. While the box is empty, Space previews, `⌘A` selects all loaded items and `⌘⌫` deletes the item you chose with the arrow keys or the mouse.
- **Filter by app and date**: The filter button beside the search box picks a source app and a date: today, yesterday, last 7 days, last week, last 30 days or a custom range. From this version on, with **Keep History** on, content copied from several apps can be found under each of them. Completing a regular or batch paste clears the search, the app and the date.
- **Favorites in search results**: Up to three matching favorites appear above history. Select them with the arrow keys and paste with Return.
- **See why an item matched**: When the match is far into a long text or inside an image, the card shows that passage. The preview highlights the matches and jumps to the first one. `⌘G` and `⇧⌘G` move between them.
- **More shortcuts**: `⌘Y` previews, `⌘E` edits text items and favorites, `⌘K` opens the action menu, `⌥⌘F` opens the filters and `⇧⌘F` opens Favorites. The preview and the item an action applies to are now always the same.

### Paste what you need

- **Paste part of an item**: Select text in the preview and press `⌘↩` to paste only that part.
- **Paste without saving**: Edit an item, press `⌘↩` and the changed text is pasted once. The item in history stays as it was.
- **Join Lines**: Turns text copied from a PDF back into paragraphs. Find it in the editor, the translation panel and the **Paste as** menu.
- **Paste format by app**: Choose a default format for rich text pasted into one app, for example plain text for Notes.
- **Copy as One**: Joins the selected texts and puts them on the clipboard. It works without auto-paste permission.
- **Paste Line by Line**: Queues an item's lines (blank ones skipped, up to 500) and pastes one per press of the Sequential Paste shortcut.
- **Stop collecting**: While collecting, a new copy made after you have started pasting clears the rest of the Sequential Paste queue. Choose **Stop Collecting and Keep Pasting** to finish the queue first.

### Undo and safety

- **Undo a deletion for one minute**: After deleting an item, several items or clearing history, press `⌘Z`, or click **Undo** below the list while it is shown. It also works after reopening DewClip, except for items that were kept only in memory. Items removed by **Delete After Paste** or automatic cleanup, and deleted favorites, cannot be restored.
- **Text-selection tools leave history alone**: When DewClip recognizes that a tool such as Doubao copied a selected word and quickly put your clipboard back, it records nothing, shows no notice and keeps the original item's source.
- **A batch paste stops when you switch apps**, and the panel says how many paste commands were sent.
- **Missing files are listed** before a group of files is pasted. You decide whether to paste the rest. Sequential Paste skips them and tells you.
- **Batch paste sends web content that has pictures but no text** as its own step. Earlier versions skipped it, and **Delete After Paste** could still delete the item.
- **Pausing until you resume** now survives a restart or an update.
- **Backups contain only the files that exported items use.** Leftover pictures from deleted or protected items stay out of the archive.
- **With Keep History off**, copied images are deleted from disk when you quit instead of at the next launch, except any that the clipboard still uses or that DewClip cannot check at that moment.

### macOS 27

- Instructions for allowing auto-paste follow the new names on macOS 27. On 27.3 and later DewClip checks the permission for the app you paste into. If that app is not allowed, DewClip only copies and tells you to press `⌘V`. **Delete After Paste** does not run in that case. A batch paste needs the permission before it starts, and Sequential Paste keeps its queue.
- DewClip has not been tested on macOS 27. This part follows Apple's public documentation and reports from other developers.
- If the system does not let DewClip read the clipboard in the background, or asks each time, the panel says so and how to change it (macOS 15.4 or later).

### Updating

- DewClip 1.2.0 and later can download this update in the background. Choose **Install and Reopen** when prompted. For a manual update on Apple silicon, download `DewClip_1.6.0.dmg`, quit DewClip and drag the app into Applications.
- History, favorites and settings are kept. So is the Accessibility permission when you update from 1.2.0 or later (tested on macOS 26). The database stays at schema version 21, and 1.5.0 can still open it.
- On first launch DewClip adds copy times and sources to existing items for the new filters. Earlier versions kept only the time an item was first saved and its latest source, so items copied several times get part of this information. Some may be missing from, or wrongly included in, a filter that combines an app and a date.

## 1.5.0 — 2026-12-24

### History and search

- Switch between **All** and the type tabs. If a search returns no matches, **Show all history** clears the search and type filter together.
- The history list uses slimmer rows, clearer keyboard selection and compact actions. Settings groups have distinct icons in light and dark mode.
- Two-character Chinese searches now use the in-memory search index. DewClip checks the original text before showing a match.
- Deep history pages can skip earlier text and previews when there are no protected values to check. The database uses smaller caches, and drag controls load when you open a panel that uses them.

### Keyboard and window behavior

- Pressing Return on a focused toolbar button or type tab activates that control. Return in the search box still pastes the selected result.
- Changing the window pin mode and toggling the pin now run in order. Closing settings saves the last position of the transparency slider.

### Updating

DewClip 1.2.0 and later can download this update in the background. Choose **Install and Reopen** when prompted. For a manual update on Apple silicon, download `DewClip_1.5.0.dmg`, quit DewClip and drag the app into Applications.

## 1.4.2 — 2026-12-11

### Fixed
- **Copy notice after a selection tool restores the clipboard**: Tools such as Doubao's selection toolbar read selected text by copying it and then putting your previous clipboard back. DewClip showed a copy notice for that earlier content, often copied minutes before. The notice is now skipped when the clipboard only returns to the content it already had: when a write DewClip did not see is followed by the same content, when the same content is captured again within 5 seconds of its last notice, or when the content from before returns within 1 second. History recording is unchanged.
- **Release notes in the update dialog**: The update dialog now shows formatted release notes (headings, nested lists, bold and inline code) instead of raw Markdown. The preview keeps whole lines and list indentation, up to about 1,200 bytes; **Read the full release notes on GitHub** still opens the full text.

### Changed
- **Update checks every 6 hours**: Automatic update checks now run every 6 hours instead of once a day, so new versions show up sooner. Each check is still a single request to the GitHub Releases API with only `User-Agent: DewClip`.

### Upgrading
- **In-app update from 1.2.0 or later**: DewClip downloads 1.4.2 in the background and prompts you to **Install and Reopen**. Because 1.4.2 uses the same signing certificate, your Accessibility permission is kept, and your clipboard history, favorites, and settings are preserved. The database schema is unchanged.
- Versions before 1.4.2 still show the first lines of these notes as plain text in the update dialog.

## 1.4.1 — 2026-12-11

### Fixed
- **Rename Tag dialog**: The Favorites **Rename Tag** dialog now has its panel background, shadow, and title instead of showing its field and buttons directly over the cards behind it. The tag name is selected when the dialog opens.
- **Renaming a tag**:
  - **Rename Tag** stays disabled until the name changes (changing only its case counts).
  - A name longer than 24 characters is refused with a message instead of being shortened silently.
  - After a rename, the renamed tag stays selected and keyboard focus returns to where it was.
  - If the rename fails, the dialog stays open with what you typed.
  - Renaming a tag to a name another favorite already uses with different capitalization now applies one spelling to all favorites.

### Upgrading
- **In-app update from 1.2.0 or later**: DewClip downloads 1.4.1 in the background and prompts you to **Install and Reopen**. Because 1.4.1 uses the same signing certificate, your Accessibility permission is kept, and your clipboard history, favorites, and settings are preserved. The database schema is unchanged.

## 1.4.0 — 2026-12-10

### New
- **Backup export and restore**: Export your clipboard history, favorites, attachments, favorite media, and settings to a ZIP archive in **Settings → Data**, and restore from a verified backup later.
  - Exports omit third-party translation API keys, other sensitive settings, machine-local state, encrypted/protected items (and media used only by them, showing how many protected items were skipped), caches, downloaded installers, and in-memory session items.
  - Before restoring, DewClip verifies the archive, schema version, SQLite integrity, and media files, then atomically swaps the restored folder in on restart while keeping a complete dated copy of your previous data beside the data folder (swapping back automatically if the next launch fails).
- **Startup recovery for unavailable data folders**: If a custom data folder is disconnected or the database cannot be opened at launch, DewClip now offers **Retry**, **Choose Folder…** (empty folder or existing DewClip data folder), or **Use Default Location** instead of quitting, leaving your original data in place.
- **Favorites keyboard workflow, context menu & tag renaming**: Opening Favorites now moves focus into the panel and supports <kbd>↑</kbd>/<kbd>↓</kbd>, <kbd>↩</kbd>, <kbd>⇧↩</kbd>, <kbd>⌘C</kbd>, <kbd>⌘1</kbd>–<kbd>⌘9</kbd>, <kbd>⌘⌫</kbd>, and <kbd>Space</kbd> preview. Right-click any favorite for Paste, Paste as Plain Text, Copy Only, Edit, Open, Show in Finder, and Delete, or use **Rename Tag** to rename a selected tag across all favorites.
- **Sticky Space preview, OCR text & multi-file lists**: Tap <kbd>Space</kbd> to keep the side preview open (tap <kbd>Space</kbd> again or press <kbd>Esc</kbd> to close), or hold <kbd>Space</kbd> and release to close. Image previews now display recognized OCR text (for history images), and file previews list every copied file name and path.
- **File & image actions and delete confirmations**: Right-click history files, videos, and saved images to **Show in Finder** or **Copy Path**, and right-click images to **Save Image As…**. Deleting a pinned history item or a favorite now asks for confirmation first.
- **In-window pause & Settings shortcuts**: Pause recording directly from the main window header, and open Settings with <kbd>⌘,</kbd> or **Settings…** in the menu bar menu.

### Changed
- **Default wake shortcut changed from <kbd>⌥Z</kbd> to <kbd>⌃Z</kbd>**: New installs and **Reset Settings** now default to <kbd>⌃Z</kbd>. Existing installs whose saved wake shortcut is still <kbd>⌥Z</kbd> migrate once to <kbd>⌃Z</kbd> on upgrade (skipped if Sequential Paste already uses <kbd>⌃Z</kbd>; custom shortcuts stay untouched). If you change it back to <kbd>⌥Z</kbd> or another shortcut in **Settings → General**, it will not be changed again. Because <kbd>⌃Z</kbd> is registered globally, terminal job suspension (`Ctrl+Z`) and other apps using `Ctrl+Z` are intercepted while it is active.

### Improved
- **Multi-word search, paging & in-memory full-text index**:
  - History, current session, and Favorites search now match every space-separated word across fields (including source app names and OCR text) with Unicode case folding, and highlight each matched word on cards (including source app names).
  - Search results now page like the normal history list and keep pinned matches first instead of capping at 300 results or dropping older pinned matches. Hiding the window for more than 5 minutes also clears the active search.
  - A temporary in-memory SQLite FTS5 trigram index builds in the background after launch (encrypted and sensitive rows stay outside the index and are checked against the original record), and retention cleanup, file/video deduplication, and type-filtered search now walk indexes without temporary sorts.
  - *Measured on a 50,000-item test history*: zero-match search P95 went from 123.67 ms to 0.29 ms; cross-field multi-word search P95 (`gamma TextEdit`) was 2.44 ms (returning 81 items where single-substring search returned 0).
- **Database concurrency & off-main-thread commands**:
  - History paging, single-entry reads, and Favorites lists now read through a dedicated read-only SQLite connection so background cleanup and indexing do not block list loads. Favorites lists no longer run delete writes or send unused HTML on every open, and the copy notice and menu bar read the active language from memory.
  - Favorites, settings, history, and system commands that touch SQLite, files, Keychain, or subprocesses now run off the macOS main thread.
  - *Measured on a 50,000-item test history with 100 favorites*: history page lock wait P95 during attachment sweeps dropped from 427.7 ms to 0.36 ms (Favorites list from 429.0 ms to 3.04 ms).
- **On-demand copy notice, lazy panels & lower idle overhead**:
  - The copy notice window is now created only on first use while enabled, waits for its page to render before appearing, and is destroyed when disabled; it uses CSS transitions and only its own strings instead of loading Framer Motion and the full locale table.
  - Settings, Favorites, Edit, Translate, Batch, Sequential Queue, and Preview panels now load on demand. Collapsed Settings sections fetch data only when expanded, Accessibility permission polling stops once granted or hidden, and the copy notice duration slider saves on release.
  - Arrow-key selection re-renders only the history list, cached thumbnails no longer render or fetch twice on remount, update checks sleep until their next scheduled deadline instead of waking every minute, and full-screen overlay reinforcement no longer spawns a thread per show.
  - *Measured in a debug build with the copy notice disabled*: resident process count dropped from 5 to 4 (WebKit content processes from 2 to 1) with median RSS down by 49.6 MiB (266.4 MiB to 216.8 MiB); static JS dropped 43.7% for the copy notice (371.5 KB to 209.2 KB) and 10.1% for the main window initial load (601.8 KB to 540.8 KB).
- **Rich text, Finder images, HEIC & OCR capture**:
  - Rich text containing large preview images or large RTF is no longer dropped before externalization, and RTF is encoded once instead of twice.
  - Images copied from Finder keep their original file name under `attachments/` and paste as both a file URL and an image. HEIC images now get dimensions, thumbnails, and OCR.
  - OCR jobs are bounded, deduplicated, and skipped if the entry was deleted or replaced before recognition starts. Remote image capture reuses one HTTP client per copy and decodes HTML entities such as `&amp;` in signed image URLs.

### Fixed
- **Auto-paste reliability & no-Accessibility fallback**:
  - Favorites, plain text, OCR text, Markdown, edited text, and translated text now copy to the clipboard before checking Accessibility permission, matching regular history items so you can paste manually with <kbd>⌘V</kbd> when permission is not granted.
  - Auto-paste now resolves the <kbd>⌘V</kbd> key code from the current keyboard layout (fixing non-QWERTY layouts such as Dvorak), waits until the panel has hidden or resigned key on the main thread before posting <kbd>⌘V</kbd>, prevents a stale hide from closing a newer show, waits briefly for held <kbd>⇧</kbd>/<kbd>⌥</kbd>/<kbd>⌃</kbd> keys to release, and skips **Delete After Paste** if the target app or clipboard changed.
  - Missing-file, shortcut, and data-folder errors now use localized messages instead of raw Chinese text in English UI.
- **Attachment cleanup & storage limits**:
  - A single unreadable encrypted row or a large delete batch no longer stalls attachment cleanup permanently; replacing an entry's image or rich text queues the old files for removal; a daily sweep removes unreferenced files older than 24 hours from `attachments/`.
  - **Storage Limit** now counts only attachments still referenced by records so orphan files cannot cause valid history to be pruned.
- **Frontend compatibility & interaction fixes**:
  - Fixed dark mode on macOS 14–15 (systems without Liquid Glass) rendering a white tint behind light text.
  - Hotkey recording now accepts shortcuts previously blocked as browser accelerators (such as <kbd>⌘⇧C</kbd>).
  - Fixed IME <kbd>↩</kbd> selection in the app selector, <kbd>Tab</kbd> and <kbd>Space</kbd> interference inside side panels and on focused buttons, spinning icon loops under Reduce Motion, repeated submits in Edit and Translate, literal `$` substitution in messages, and error recovery with a **Retry** button if the first history page fails to load.
- **Window placement, Keychain & Apple Translation**:
  - Multi-monitor window placement now picks the display with the largest visible-frame overlap and keeps a moved or resized window when a side panel closes.
  - Apple Translation gives offline language-pack downloads their own 30-minute timeout instead of cutting them off at 60 seconds.
  - Keychain access runs outside the database lock and retries after temporary failures (such as a locked Keychain) without re-prompting after an explicit denial.
  - Moving the data folder now accepts target folders containing only Finder's `.DS_Store`, and turning **Launch at Login** off twice no longer writes to the database.
  - Updated video preview failure hints and retention hints to match actual UI actions and existing tagged history behavior.

### Upgrading
- **In-app update from 1.2.0 or 1.3.x**: DewClip 1.2.0 and 1.3.x download 1.4.0 in the background and prompt you to **Install and Reopen**. Because 1.4.0 uses the same `"DewClip Release Signing"` certificate, your Accessibility permission, clipboard history, favorites, and settings are preserved.
- **Wake shortcut change (<kbd>⌥Z</kbd> → <kbd>⌃Z</kbd>)**: If your saved wake shortcut was the previous default <kbd>⌥Z</kbd>, 1.4.0 updates it once to <kbd>⌃Z</kbd> (unless Sequential Paste already uses <kbd>⌃Z</kbd>). Custom shortcuts stay unchanged. If you rely on <kbd>⌃Z</kbd> in Terminal or prefer <kbd>⌥Z</kbd>, change it back in **Settings → General**—DewClip will not overwrite it again.
- **First-run orphan attachment cleanup**: On its first launch after upgrading (and daily thereafter), DewClip removes files inside `attachments/` that are older than 24 hours and no longer referenced by any history entry or favorite. Previously these files were never reconciled.
- **Automatic database update**: The database stays on schema version 21, adds one index for file/video deduplication, removes four unused legacy indexes, and cleans stale favorite metadata. The FTS5 search index lives in memory only and does not modify the on-disk database format.
- **Coming from 1.2.0**: Reopening also completes the **Launch at Login** migration to the user LaunchAgent for apps in `/Applications` or `~/Applications` (including subfolders); if DewClip lives elsewhere, toggle **Launch at Login** off and back on in **Settings → General**.
- **Unchanged**: No changes to privacy guarantees, network endpoints/requests, or data location.

## 1.3.1 — 2026-12-02

### Fixed
- **Blank history list on open**: Fixed an issue where the history list could stay blank when DewClip was opened with <kbd>⌥Z</kbd> until a filter was clicked. The list now resets only after the window is really visible, applies changes that arrived while hidden on the next frame, repaints itself when shown, and recovers by itself if it has data but shows no cards.
- **Previews removed when history persistence is off**: With history persistence turned off, previews of images and video covers are no longer kept after those items are removed.
- **Cropped image size after pinning**: A cropped image now keeps the right size after pinning.
- **Duplicate pinned session items**: Pinned session items no longer show twice.

### Improved
- **Faster scrolling and opening with large histories**:
  - File and app icons load in the background and are cached on disk. Files of the same type share one icon (so a file with a custom Finder icon shows its type's icon); apps and folders keep their own icons and update when their icon changes.
  - Image cards have their final size before the picture loads.
  - Pinning, editing, deleting, and pasting update just that item instead of reloading the whole list.
  - The next page loads ahead of time, type tabs (**Text**, **Images**, and others) are faster, and opening DewClip after it has been hidden for more than about 5 minutes returns the list to the first page.
  - *Measured on a 50,000-item test history*: loading an app icon went from 35 ms to 1.5 ms; loading another file of the same type went from 36 ms to under 0.1 ms; updating one item with 5,000 loaded went from 35 ms and 5.7 MB of data to under 0.1 ms and about 0.5 KB.
- **Faster startup and opening**:
  - Checking a downloaded update, cleaning up after installs, and checking **Launch at Login** now happen in the background.
  - Showing and hiding the window no longer waits on the database.

### Upgrading
- **In-app update from 1.2.0 or 1.3.0**: DewClip 1.2.0 and 1.3.0 download 1.3.1 in the background and prompt you to **Install and Reopen**. Because 1.3.1 uses the same signing certificate, your Accessibility permission is kept, and your clipboard history, favorites, and settings are preserved.
- **Coming from 1.2.0**: Reopening completes the **Launch at Login** move automatically for apps in `/Applications` or `~/Applications` (including subfolders). If you install 1.3.1 manually by dragging `DewClip.app` from the DMG, open DewClip once before restarting your Mac so the move finishes; if DewClip lives outside `/Applications` and `~/Applications`, open **Settings → General** after updating and turn **Launch at Login** off and back on.
- **Automatic database update**: The database gains two optional columns and an index automatically; nothing to do.
- **Unchanged**: No changes to privacy, network use, or data location.

## 1.3.0 — 2026-12-01

### New
- **Title and tags when favoriting from history**: Right-clicking a history item and choosing **Add to Favorites** (or **Add Image to Favorites**, **Add Video to Favorites**, or **Add File to Favorites**) now opens a small dialog where you can add an optional title and tags, with suggestions from tags you already use.
  - Press **Return** right away to add the item without a title or tags.
  - If that text is already a favorite, the dialog shows its current title and tags, and saving updates them.
  - For images, videos, and files, the dialog stays open while the file is copied and shows the reason if copying fails.

### Fixed
- **Launch at Login across updates**: Fixed an issue where **Launch at Login** stopped working after updating DewClip (and could leave a "Code Signature Invalid" crash report). Because DewClip is signed with its own certificate rather than an Apple Developer ID and has no Apple Team ID, macOS tied the previous login item to the exact app build and refused to start newer builds at login. DewClip 1.3.0 uses a standard login agent at `~/Library/LaunchAgents/io.github.rexkev214.dewclip.autostart.plist` instead, which keeps working across updates.
  - On first launch, 1.3.0 moves an existing **Launch at Login** setting over automatically if DewClip is in `/Applications` or `~/Applications` (including subfolders). macOS may show a "Background Items Added" notification once.
  - If you had turned **Launch at Login** off—either in DewClip or in **System Settings → General → Login Items & Extensions**—it stays off.
  - Resetting settings no longer turns **Launch at Login** back on.
  - If you later downgrade to 1.2.0, 1.2.0 still recognizes the login agent file so its **Launch at Login** switch can turn it off.

### Upgrading
- **In-app update from 1.2.0**: DewClip 1.2.0 downloads 1.3.0 in the background and prompts you to **Install and Reopen**. Reopening completes the **Launch at Login** move automatically. Your Accessibility permission (same signing certificate as 1.2.0), clipboard history, favorites, and settings are preserved.
- **Manual install from the DMG**: If you install 1.3.0 by dragging `DewClip.app` from the DMG, open DewClip once before restarting your Mac; otherwise it will not start at that one login.
- **App stored outside Applications**: If DewClip lives outside `/Applications` and `~/Applications`, open **Settings → General** after updating and turn **Launch at Login** off and back on.
- **Unchanged**: No changes to privacy, network use, or data location.

## 1.2.0 — 2026-11-28

### New
- **Background update downloads**: When the automatic update check (on by default in **Settings → General**) finds a new release, DewClip downloads the release DMG in the background to `~/Library/Caches/io.github.rexkev214.dewclip/updates/` and verifies its size and SHA-256 against the checksum GitHub publishes for the release file.
  - Only GitHub release download hosts (`github.com` release download URLs, redirected to `release-assets.githubusercontent.com`) are accepted, only verified files are offered, and requests send only `User-Agent: DewClip` with no device information.
  - Automatic downloads are skipped on metered connections (such as a Personal Hotspot) and in Low Data Mode, give up if stalled for 15 seconds or below about 100 KB/s, and retry an hour later. Manual **Check for Updates** starts the download right away, including on metered connections or in Low Data Mode.
  - Only one installer is kept at a time (older ones are deleted), and the cache is cleared when the update check is turned off, a version is skipped, or settings are reset.
- **In-app update installation**: When a verified installer is ready, a banner, a dot on the Settings button, and a menu bar item show that the update is downloaded and ready to install. Nothing is ever installed without asking, and user data (clipboard history and settings) is never touched.
  - **Install and Reopen** quits DewClip, replaces the app, and reopens the new version, keeping the old app as a backup until the new one opens and restoring it if anything fails.
  - When automatic replacement is not possible (the app folder is not writable, the app is run from elsewhere, or the new version is signed differently), DewClip quits and shows the verified installer in Finder so you can drag DewClip into Applications.
  - **Later** hides the banner until the next launch; the reminder returns on every launch of an older version while the downloaded update is waiting. If an install did not complete, DewClip notifies you once.
  - If a release has no suitable installer, DewClip falls back to linking to the release page with instructions for replacing the app manually.

### Changed
- **Fixed release code-signing certificate**: 1.2.0 is the first release signed with a fixed self-signed certificate (`"DewClip Release Signing"`, via `npm run tauri:build:release`, which fails without the maintainer's certificate; `npm run tauri:build` remains ad-hoc signed for building from source). The app is not signed with an Apple Developer ID and is not notarized. Tested on macOS 26 by replacing one build with another signed with the same certificate: Accessibility permission and auto-paste keep working across future updates without granting again.

### Upgrading
- **Manual install this time**: DewClip 1.1.0 can only notify about 1.2.0 and link to the release page, so download `DewClip_1.2.0.dmg`, quit DewClip, and drag `DewClip.app` into **Applications** to replace the old version. Starting with 1.2.0, future updates download in the app.
- **One-time Accessibility permission re-grant**: Upgrading from 1.0.x or 1.1.x to 1.2.0 resets Accessibility permission one last time because the signature changes from ad-hoc to the fixed `"DewClip Release Signing"` certificate. Re-grant it via the in-app prompt or **System Settings → Privacy & Security → Accessibility**. From 1.2.0 onward, updates signed with the same certificate keep the permission (tested on macOS 26).
- **First launch**: As before, a DMG downloaded in a browser still requires **System Settings → Privacy & Security → Open Anyway** on first launch.

## 1.1.0 — 2026-11-27

### New
- **Live search & file-name search**: Search now filters as you type (with IME composition support) and matches file and video names in addition to text, OCR text, and source app names.
- **Favorites search**: Search inside Favorites by title, tag, phrase text, or media file name.
- **Keyboard shortcuts**:
  - <kbd>⌘1</kbd>–<kbd>⌘9</kbd> to paste the top nine items, with number badges shown while holding <kbd>⌘</kbd>.
  - <kbd>⇧↩</kbd> to paste the selected item as plain text.
  - <kbd>⌘C</kbd> to copy the selected item without pasting.
  - <kbd>⌘W</kbd> to close and unpin the window, prompting before discarding unsaved changes.
- **Sequential paste**: Start a collecting session from the header or menu bar (new copies queue automatically), or start a one-off round from Batch mode. Reorder or remove queued items in the side panel and paste step by step with <kbd>⌥V</kbd> (customizable; active only while items are queued).
- **Pause recording from the menu bar**: Pause clipboard capture for 5 minutes, 15 minutes, 1 hour, or until resumed, with a dimmed menu bar icon and an in-app resume banner.
- **Ignored apps**: Exclude specific apps from clipboard recording in **Settings → Privacy**, or right-click any card and choose **Stop Recording This App**.
- **Remote image controls & hardening**: Toggle downloading remote images in copied rich text and set a per-image size limit (2–16 MB) in **Settings → Privacy**. Downloads are restricted to HTTPS URLs, with localhost and private/local network addresses blocked.
- **History retention, storage limits & usage**: Set how long history is kept (7 days, 30 days, 90 days, 1 year, or Forever) and an optional storage limit (500 MB–5 GB) that keeps pinned items, tagged items, and favorites intact. View a storage usage breakdown and clear the thumbnail cache in **Settings → Data**.
- **Dark mode**: Choose **System**, **Light**, or **Dark** appearance in **Settings → Personalization**, applied to both the main panel and the copy notification capsule.
- **Update check**: Automatic daily check against GitHub Releases (on by default; can be turned off in **Settings → General**) plus a manual **Check for Updates** button at the bottom of Settings. Links to the release page and never installs updates automatically.

### Improved
- Default wake shortcut for new installs is now <kbd>⌥Z</kbd> (existing installs keep their saved shortcut).
- Clearer window close button in the panel header.
- Default-app settings now query macOS for actual system default and associated applications.
- Menu bar menu and tooltip now follow language switches immediately.

### Fixed
- <kbd>⌘F</kbd> now reliably focuses the search box (in History, or in Favorites when focus is inside Favorites) instead of being blocked by the WebView.
- Narrowed Tauri window capabilities and production Content Security Policy (removed unused filesystem plugin permissions and limited URL opening to `https://`).
- Added a 5 MB size cap with log rotation (`dewclip.log` and one `.1` backup) so log files do not grow indefinitely.
- Pinned the `tauri-nspanel` dependency to a fixed revision and removed stray debug logging from clipboard paste operations.

### Upgrading
- **Re-grant Accessibility permission**: Because releases use ad-hoc signing, replacing `DewClip.app` causes macOS to drop the previously granted Accessibility permission. Re-enable DewClip via the in-app prompt, **Settings → General**, or **System Settings → Privacy & Security → Accessibility** so auto-paste continues working.
- **Automatic update check**: Enabled by default in 1.1.0, making at most one daily request to the GitHub Releases API (`User-Agent: DewClip`, no device identifiers). You can disable it anytime in **Settings → General**.

## 1.0.0 — 2026-11-27

Initial release.
