<div align="center">

<img src="src/assets/logo.png" width="88" height="88" alt="DewClip app icon" />

# DewClip

**A local-first clipboard history manager for macOS.**

[![Latest Release](https://img.shields.io/github/v/release/REXKEV214/dew-clip?label=Release&color=0a84ff)](https://github.com/REXKEV214/dew-clip/releases/latest)
[![Platform](https://img.shields.io/badge/macOS-14%2B%20%C2%B7%20Apple%20silicon-1d1d1f)](https://github.com/REXKEV214/dew-clip/releases/latest)
[![License](https://img.shields.io/badge/License-GPL--3.0-22b05a)](LICENSE)

English · [简体中文](README.zh-CN.md)

</div>

## Features

### History & Search
- **Automatic multi-type capture**: Records plain text, rich text (including large preview images and RTF), code, links, images (including HEIC), and copied files or videos, showing source app icons and timestamps. Identical copies merge automatically (rich text with different HTML formatting is kept separately), and images copied from Finder keep their original file name and paste as both a file and an image. When DewClip recognizes that a text-selection tool such as Doubao copied the highlighted words and quickly restored your clipboard, it ignores the change: nothing is added to history, no notice appears and the original item keeps its source.
- **Type to search**: Open the panel and start typing. DewClip searches text, file and video names, source apps and text extracted from images. Separate words with spaces to match all of them across fields. Matches are highlighted and pinned items stay first. When the match is far into a long text or inside an image, the card shows that passage. Up to three matching favorites appear above history. Select them with the arrow keys and paste with Return. They are hidden while you filter by app or date.
- **Filter by type, source app and date**: Use the type tabs to narrow the results. The filter button beside the search box picks a source app and a date (today, yesterday, last 7 days, last week, last 30 days or a custom range), by **Date copied** or **Date first saved**. From 1.6.0 on, with **Keep History** on, content copied from several apps can be found under each of them; **Date first saved** looks only at the app it was first copied from. If there are no matches, the list offers **Clear filters** or **Show all history**. Finishing a paste or a batch paste clears the search, the app and the date. While the window is pinned they stay, so you can keep pasting from the same results; they clear when you close it.
- **Instant & sticky side-panel preview**: Hover or select a history card or favorite and tap <kbd>Space</kbd> to keep the preview open (tap <kbd>Space</kbd> again or press <kbd>Esc</kbd> to close), or hold <kbd>Space</kbd> and release to close. Previews show full text, original images with recognized OCR text (for history images), videos, and full file lists with paths for multi-file copies. While you search, the preview highlights up to 500 matches and jumps to the first one. Select part of the text to paste or copy only that part.

### Fast Paste, Batch & Sequential Paste
- **Keyboard-first pasting**: Press <kbd>↩</kbd> to paste, <kbd>⇧</kbd> <kbd>↩</kbd> to paste as plain text, <kbd>⌘</kbd> <kbd>1</kbd>–<kbd>⌘</kbd> <kbd>9</kbd> to paste any of the top nine items (hold <kbd>⌘</kbd> to show number badges), or <kbd>⌘</kbd> <kbd>C</kbd> to copy without pasting. Auto-paste follows your current macOS keyboard layout; without Accessibility permission, items still copy to the clipboard so you can paste manually with <kbd>⌘</kbd> <kbd>V</kbd>.
- **Paste formats**: Right-click text items to paste in original format, plain text, or Markdown (converting HTML to Markdown and wrapping code in fenced blocks), or choose **Join Lines** to turn broken lines copied from a PDF back into paragraphs. For rich text you can also set a default format for one app, for example plain text for Notes. See and remove these rules in **Settings → Paste → Paste Format by App**.
- **Editing & file actions**: Edit an item and **Paste Without Saving** to use the changed text once and leave the item as it was, or save, save and paste, or save as a new entry. Saving rich text turns it into plain text; to keep the original formatting, use **Paste Without Saving** or save a new entry. Right-click files, videos, and saved images to **Show in Finder**, **Copy Path**, or **Save Image As…** (for images). If some files of a multi-file copy are missing, DewClip names them and asks before pasting the rest. Sequential Paste skips them and tells you.
- **Undo for deletions**: After deleting one item, several items or clearing history, you have one minute to undo it. Saved items can be restored even after you reopen DewClip; items kept only in memory must be restored before you quit. Clearing history keeps pinned items, older items with tags and favorites. Items removed by **Delete After Paste** or automatic cleanup, and deleted favorites, cannot be restored. Deleting a pinned history item asks for confirmation first.
- **Batch actions**: Select multiple items to delete together, or reorder them and join text with newlines, spaces, or punctuation for a single paste that restores your previous clipboard afterward. If you switch to another app partway through, the paste stops. **Copy as One** puts the joined text on the clipboard and works without auto-paste permission.
- **Sequential paste**: Start a collecting session from the header or menu bar so each copy queues up automatically, launch a one-off round from Batch mode, or right-click an item with several lines and choose **Paste Line by Line** (blank lines are skipped, up to 500 lines). Reorder or trim the queue in the side panel, then paste step by step with <kbd>⌥</kbd> <kbd>V</kbd> (customizable; active only while items are queued). While collecting, a new copy made after you have started pasting clears the rest of the queue and starts over. To finish the queue first, choose **Stop Collecting and Keep Pasting**. Text split into lines stays in the queue even if you delete the original item.

### Favorites
- **Saved phrases & media**: Save phrases manually or right-click text, images, videos, and files in history to add them. Media favorites are copied into DewClip's data folder so they stay available even if the original file moves or history is cleared; the add dialog stays open while copying and shows the reason if copying fails.
- **Keyboard control, context menu, titles & tags**: When adding from history, a small dialog lets you set an optional title and tags (with suggestions from tags you already use)—press **Return** right away to skip them, or update the current title and tags if that text is already a favorite. Favorites support full keyboard navigation (<kbd>↑</kbd>/<kbd>↓</kbd>, <kbd>↩</kbd>, <kbd>⇧</kbd> <kbd>↩</kbd>, <kbd>⌘</kbd> <kbd>C</kbd>, <kbd>⌘</kbd> <kbd>1</kbd>–<kbd>⌘</kbd> <kbd>9</kbd>, <kbd>⌘</kbd> <kbd>⌫</kbd>, and <kbd>Space</kbd> preview), a right-click action menu, delete confirmation, drag reordering, tag filtering, renaming a tag across all favorites, and multi-word live search across titles, tags, phrase text, and media file names.

### On-Device OCR & Translation
- **Local image OCR**: Uses Apple Vision on your Mac to recognize Simplified Chinese, Traditional Chinese, and English text in copied images (including HEIC) for search, viewing in the image preview panel, and one-click "Paste as Text".
- **Chinese ↔ English translation**: Translates text and rich text entries. Uses on-device Apple Translation by default on macOS 26+, or switch to DeepL or any OpenAI-compatible API (including local loopback servers such as Ollama).

### Window, Appearance & Menu Bar
- **Native macOS appearance**: Choose **System**, **Light**, or **Dark** appearance, 6 theme colors, and adjustable glass transparency across both the main panel and the copy notification capsule.
- **Flexible window behavior**: Summons over native full-screen spaces, opens at cursor / last position / fixed position, and supports both **Always on Top** and **Normal Window** pin modes.
- **Copy notification & menu bar**: Optional top-of-screen copy capsule (Glass Pill, Black Notch, or Black Pill with adjustable duration, created only when enabled), hideable menu bar or Dock icons, live English / Simplified Chinese switching (including the menu bar menu), **Settings…** in the menu bar, and quick **Pause Recording** timers from both the main window header and the menu bar.

## Installation

Download `DewClip_1.6.1.dmg` (Apple silicon) from [GitHub Releases](https://github.com/REXKEV214/dew-clip/releases/latest).

1. Open the `.dmg` and drag `DewClip.app` into **Applications**.
2. Launch DewClip from **Applications**.
3. If macOS blocks the first launch with an unverified developer warning, dismiss the dialog.
4. Open **System Settings → Privacy & Security**, scroll to the **Security** section, and click **Open Anyway** next to DewClip.
5. Confirm **Open Anyway** and authenticate with Touch ID or your password.

> [!NOTE]
> DewClip releases are signed with a fixed self-signed certificate ("DewClip Release Signing") rather than an Apple Developer ID, and are not notarized with Apple. When you download the `.dmg` in a browser, macOS still requires this one-time **Open Anyway** approval on first launch.

## Keyboard Shortcuts

| Action | Shortcut | Notes |
| --- | --- | --- |
| Show / hide panel | <kbd>⌃</kbd> <kbd>Z</kbd> | Default for new installs and migrated once from <kbd>⌥</kbd> <kbd>Z</kbd>; customizable in Settings (intercepts terminal `Ctrl+Z` while active) |
| Move selection | <kbd>↑</kbd> / <kbd>↓</kbd> | Navigate items in History, or in Favorites when Favorites has focus |
| Paste selected item | <kbd>↩</kbd> or click | Works in History and Favorites; copies only if Accessibility permission is not granted |
| Paste as plain text | <kbd>⇧</kbd> <kbd>↩</kbd> | Pastes the selected text item without formatting (History and Favorites) |
| Quick paste top 9 items | <kbd>⌘</kbd> <kbd>1</kbd>–<kbd>⌘</kbd> <kbd>9</kbd> | Works in History (hold <kbd>⌘</kbd> for badges) and Favorites |
| Copy without pasting | <kbd>⌘</kbd> <kbd>C</kbd> | Places the selected History or Favorite item on the clipboard |
| Quick preview | Tap or hold <kbd>Space</kbd>, or <kbd>⌘</kbd> <kbd>Y</kbd> | Tap to keep open (tap <kbd>Space</kbd> or press <kbd>Esc</kbd> to close), or hold and release to close. With text in the search box <kbd>Space</kbd> types a space, so use <kbd>⌘</kbd> <kbd>Y</kbd>. Works on text, images (with OCR text), videos, files, and Favorites |
| Next / previous match in the preview | <kbd>⌘</kbd> <kbd>G</kbd> / <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>G</kbd> | While searching |
| Paste only the text selected in the preview | <kbd>⌘</kbd> <kbd>↩</kbd> | Select part of the preview with the mouse first |
| Edit selected item | <kbd>⌘</kbd> <kbd>E</kbd> | For text history items and Favorites. While editing a history item, <kbd>⌘</kbd> <kbd>↩</kbd> pastes without saving and <kbd>⌘</kbd> <kbd>S</kbd> saves. While editing a favorite, <kbd>⌘</kbd> <kbd>↩</kbd> saves |
| Open the action menu | <kbd>⌘</kbd> <kbd>K</kbd> | Same as the right-click menu |
| Open Favorites | <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>F</kbd> | |
| Filter by app and date | <kbd>⌥</kbd> <kbd>⌘</kbd> <kbd>F</kbd> | Press again to close |
| Search | Start typing, or <kbd>⌘</kbd> <kbd>F</kbd> | The search box has the focus when the panel opens. Searches Favorites when focus is in Favorites |
| Switch type filter | <kbd>Tab</kbd> / <kbd>⇧</kbd> <kbd>Tab</kbd> | Cycle through All and content type tabs when focus is in the History list or search box |
| Batch select all | <kbd>⌘</kbd> <kbd>A</kbd> | With an empty search box, enters Batch mode and selects all loaded items |
| Paste next in sequence | <kbd>⌥</kbd> <kbd>V</kbd> | Default; active only while items are in the queue |
| Delete item | <kbd>⌘</kbd> <kbd>⌫</kbd> or <kbd>Delete</kbd> | With an empty search box, deletes the History item you selected with the arrow keys or mouse (asks before deleting pinned items) or confirms batch deletion. While the cursor is in the empty search box, use <kbd>⌘</kbd> <kbd>⌫</kbd>. In Favorites, <kbd>⌘</kbd> <kbd>⌫</kbd> deletes the selected item (with confirmation) |
| Undo deletion | <kbd>⌘</kbd> <kbd>Z</kbd> | Within one minute of deleting history items, with an empty search box. You can also right-click and choose **Undo Delete**, or click **Undo** below the list (shown for 10 seconds, or for the whole minute when the list is empty) |
| Open Settings | <kbd>⌘</kbd> <kbd>,</kbd> | Opens Settings from the main window |
| Close window | <kbd>⌘</kbd> <kbd>W</kbd> | Hides and unpins the window; prompts if edits are unsaved |
| Dismiss / unpin | <kbd>Esc</kbd> | Closes the preview or dialog, clears the search and filters, closes the side panel, then hides and unpins |
| Item actions | Right-click a card or favorite | History: Open, Paste as, Paste Line by Line, Batch Actions, Add to Sequential Queue (while active), Add to Favorites, Edit, Translate, Pin to top, Delete, Show in Finder, Copy Path, Save Image As…, Stop Recording This App, Share. Favorites: Paste, Paste as Plain Text, Copy Only, Edit, Open, Show in Finder, Delete |

## System Requirements & Permissions

| Requirement | Details |
| --- | --- |
| **Minimum macOS** | macOS 14 or later (Apple silicon). Only macOS 26 is tested. |
| **macOS 26+** | Required for native Liquid Glass styling and on-device Apple Translation. |

### Permissions & System Prompts
- **Accessibility (recommended)**: Used only to simulate <kbd>⌘</kbd> <kbd>V</kbd> for automatic, batch, and sequential pasting. Without it, DewClip still records and searches history, and clicking an item copies it so you can paste manually with <kbd>⌘</kbd> <kbd>V</kbd>. macOS 27 renamed this permission and changed how you grant it. See the FAQ below.
- **Reading the clipboard**: From macOS 15.4, the system can limit apps that read the clipboard in the background. If it is set to **Deny**, new copies are not recorded, and the panel and the menu bar say so. If it is set to **Ask**, the panel suggests changing it to **Allow**.
- **Launch at Login**: Uses a standard login agent (`~/Library/LaunchAgents/io.github.rexkev214.dewclip.autostart.plist`) so it keeps working across updates. On a fresh install launched from Applications, DewClip enables Launch at Login once (macOS may show a "Background Items Added" notification). You can toggle it off anytime in **Settings → General** (which removes the login agent file; resetting settings does not turn it back on).
- **Folder access**: Asked by macOS on demand only when you copy or open files inside protected folders such as Desktop or Downloads.
- **Keychain access**: macOS may ask when DewClip saves or reads a third-party translation API key, or reads existing protected items.

## Data, Storage & Privacy

- **Local-first storage**: History and favorites are stored in `~/Library/Application Support/io.github.rexkev214.dewclip`, thumbnails in `~/Library/Caches/io.github.rexkev214.dewclip` and downloaded update installers in `~/Library/Caches/io.github.rexkev214.dewclip/updates/`. To filter by app and date, DewClip also records which apps each item was copied from and when. All of this stays on your Mac. In **Settings → Data** you can move the data to an empty folder (one that only contains Finder's `.DS_Store` is fine). The old folder stays, and you can delete it once the new location works.
- **Turning off Keep History**: Recorded items then stay in memory for the current session only, usually up to 500 of them. Items you pin, save as new or add to Favorites are still saved. Copied images are written to the data folder for that time and deleted when you quit, except any that the clipboard still uses or that DewClip cannot check at that moment.
- **Retention, cleanup and undo**: Set **Keep History For** (7 days to 1 year, or Forever) and an optional **Storage Limit** (500 MB to 5 GB), see what uses space and clear the thumbnail cache. Automatic cleanup keeps pinned items, older items with tags and favorites. Every day it checks files in `attachments/` that are older than 24 hours and removes them once it has confirmed that no item uses them. Deleted items stay in the database for one more minute so you can undo. DewClip then removes them, or removes them the next time it opens if you have quit by then.
- **Backup, restore & startup recovery**: In **Settings → Data**, you can export a portable ZIP backup containing a database snapshot, history attachments, favorite media, and user settings. Exports exclude third-party translation API keys, other sensitive settings, encrypted/protected items (and media used only by them), caches, downloaded updates, your Keychain master key, in-memory session items, and deleted items that can still be undone; re-enter translation API keys after restoring. The archive is not encrypted and contains clipboard content, source apps and copy times, so keep it somewhere safe. Restoring checks the archive before restarting, swaps it in atomically, keeps a complete dated copy of your previous data beside the data folder (`DewClip-before-restore-...`), and swaps back if startup fails. If a custom data folder is disconnected or the database cannot be opened at launch, DewClip lets you **Retry**, **Choose Folder…**, or **Use Default Location** instead of quitting.
- **Privacy protections**: Password-manager concealed and transient clipboard items (`org.nspasteboard.ConcealedType`, `TransientType`, `AutoGeneratedType`, and similar markers) are never recorded. You can also add apps to **Ignored Apps** (or right-click any card and choose **Stop Recording This App**) and pause recording temporarily from the main window header or the menu bar.
- **Local key protection**: Third-party translation API keys are stored encrypted in the local database using a master key kept in your macOS Keychain.

### Network Use

DewClip has no accounts, no analytics, and no cloud sync. It only connects to the network in these three cases — nothing else:

| Feature | What is sent | Control & behavior |
| --- | --- | --- |
| **Third-party translation** (DeepL / OpenAI-compatible) | The item's text as soon as the Translate panel opens (and when re-translating), plus a fixed English test sentence when clicking **Test Connection** | Only when you configure and use a third-party provider. Apple Translation runs on-device (macOS manages language packs), and loopback servers (such as Ollama) stay local. |
| **Remote images in copied rich text** | Requests to `https://` image URLs referenced in copied web content | Automatic while enabled in **Settings → Privacy** (on by default) so copied web content keeps its images. Non-HTTPS links and local/private network addresses are blocked; per-image size limit is configurable (2–16 MB) and downloading can be turned off. |
| **Updates** | By default, one automatic request every 6 hours to the GitHub Releases API (`api.github.com/repos/REXKEV214/dew-clip/releases/latest`), one more each time you check manually, plus downloading the release `.dmg` from `github.com` release download URLs (redirected to `release-assets.githubusercontent.com`). All requests send only `User-Agent: DewClip`, with no device information or cookies | On by default; can be disabled in **Settings → General** (which also clears any cached installer) or triggered manually via **Check for Updates**. Automatic downloads are skipped on metered connections and in Low Data Mode, stop if stalled for 15 seconds or below about 100 KB/s (retrying an hour later), and verify size and SHA-256 against GitHub's published checksum. Nothing is ever installed without asking. |

## Updating, Uninstalling & FAQ

<details>
<summary><strong>How do I update DewClip?</strong></summary>

**Updating to 1.6.1 from 1.2.0 or later**

DewClip 1.2.0 and later download the update in the background. Click **Install and Reopen** when prompted. DewClip 1.6.1 uses the same signing certificate and keeps your history, favorites and settings. The database stays at schema version 21, and 1.5.0 can still open it.

- **Sources and dates of older items**: The first time you open 1.6.0 or later, DewClip adds copy times and sources to existing items for the new filters. Earlier versions kept only the time an item was first saved and its latest source, so items copied several times get part of this information. Some of them may be missing from, or wrongly included in, a filter that combines an app and a date.

- **Wake shortcut update**: If your saved wake shortcut is the previous default <kbd>⌥</kbd> <kbd>Z</kbd>, updating from 1.2.0 or 1.3.x changes it once to <kbd>⌃</kbd> <kbd>Z</kbd> (skipped if Sequential Paste already uses <kbd>⌃</kbd> <kbd>Z</kbd>; custom shortcuts stay as they are). Because <kbd>⌃</kbd> <kbd>Z</kbd> is registered globally, it intercepts `Ctrl+Z` in apps such as Terminal (job suspension). If you prefer <kbd>⌥</kbd> <kbd>Z</kbd> or another combination, change it in **Settings → General**—DewClip will not change it again.
- **First-run orphan attachment cleanup**: On its first launch after upgrading (and daily thereafter), DewClip removes files in `attachments/` that are older than 24 hours and no longer referenced by any history entry or favorite.
- **Coming from 1.2.0**: Reopening also automatically moves an existing **Launch at Login** setting to the user login agent (for apps in `/Applications` or `~/Applications`, including subfolders); macOS may show a "Background Items Added" notification once, and if you had Launch at Login turned off (in DewClip or in **System Settings → General → Login Items & Extensions**), it stays off. If you keep DewClip outside `/Applications` and `~/Applications`, toggle **Launch at Login** off and back on in **Settings → General** after updating from 1.2.0.

**Updating manually (from a DMG, or from 1.0.x / 1.1.x)**

Download `DewClip_1.6.1.dmg`, quit DewClip, and drag the new `DewClip.app` into **Applications** to replace the old one (1.0.x and 1.1.x do not have in-app downloads; upgrading from them also requires re-granting Accessibility permission once). If you are upgrading from 1.2.0 or earlier, open DewClip once before restarting your Mac so the **Launch at Login** move completes—otherwise it will not start at that one login. Your clipboard history, favorites, and settings are preserved.

**How in-app updates work**

- By default, DewClip checks GitHub Releases every 6 hours and downloads the release `.dmg` in the background to `~/Library/Caches/io.github.rexkev214.dewclip/updates/`. Only GitHub release download hosts are accepted, and both file size and SHA-256 are verified against GitHub's published checksum.
- Automatic background downloads are skipped on metered connections (such as a Personal Hotspot) and in Low Data Mode, give up if stalled for 15 seconds or slower than about 100 KB/s, and retry an hour later. Clicking **Check for Updates** at the bottom of Settings starts the download right away, including on metered connections or in Low Data Mode.
- When a verified installer is ready, DewClip notifies you with a banner, a dot on the Settings button, and a menu bar item. Nothing is ever installed without asking, and your clipboard history, favorites, and settings are never touched.
- Click **Install and Reopen** to quit DewClip, replace the app, and reopen the new version. The old app is kept as a backup until the new one opens and is restored if anything fails.
- If automatic replacement is not possible (for example, the Applications folder is not writable, DewClip is run from elsewhere, or the new version is signed differently), DewClip quits and reveals the verified installer in Finder so you can drag `DewClip.app` into **Applications**.
- Clicking **Later** hides the banner until the next launch; the reminder returns every time you open an older version while the update is waiting.
- Only one installer is kept at a time. The update cache is cleared when you turn off update checks in **Settings → General**, skip a version, or reset settings. If a release has no suitable installer, DewClip links to the release page instead.

</details>

<details>
<summary><strong>Auto-paste stopped working after updating</strong></summary>

Starting with 1.2.0, DewClip releases are signed with a fixed self-signed certificate (`"DewClip Release Signing"`). Upgrading from 1.0.x or 1.1.x to 1.2.0 resets Accessibility permission **one last time** because the signature changes from ad-hoc to the fixed certificate.

From 1.2.0 onward, updates signed with the same certificate keep the Accessibility permission (tested on macOS 26 by replacing one build with another signed with the same certificate, with auto-paste continuing to work without granting again).

If you just upgraded from 1.0.x or 1.1.x (or replaced the app with an ad-hoc build from source) and auto-paste stopped working:
1. Click **Authorize** in DewClip's prompt or **Grant Access** in **Settings → General**, then re-enable DewClip in System Settings.
2. If it still only copies without pasting, open **System Settings → Privacy & Security → Accessibility**, select **DewClip**, click **−** to remove it, then click **+** to add `/Applications/DewClip.app` back and enable the switch. For macOS 27, see the next question.

If you use a third-party translation API key, macOS may also prompt for Keychain access again once after upgrading from 1.0.x or 1.1.x.

</details>

<details>
<summary><strong>How do I allow auto-paste on macOS 27?</strong></summary>

macOS 27 renamed this permission and changed how you grant it. DewClip has not been tested on macOS 27. These steps follow Apple's public documentation and notes from other developers.

- **27.0 to 27.2**: Open **System Settings → Privacy & Security → Device Control and Data Access** and turn on DewClip.
- **27.3 or later**: Open **System Settings → Privacy & Security → System & App Protection Override**, click **+** below the list, and choose DewClip from **Recently Requested** or from Applications.
  - Click **Override System Protections**, which lets DewClip send the auto-paste keystroke to every app. The system lists each risk and asks you to confirm it.
  - Click **Choose Apps**, and DewClip can paste only into the apps you pick. Set them to **At Any Time** so macOS does not ask every day.

When you paste one item into an app that is not allowed, DewClip only copies it and asks you to press <kbd>⌘</kbd> <kbd>V</kbd>. **Delete After Paste** does not run. A batch paste needs the permission before it starts, and Sequential Paste keeps its queue so you can continue once it is allowed. Recording, searching and copying do not need it.

Before you turn on **Delete After Paste** on macOS 27, check that auto-paste works in the apps you use.

</details>

<details>
<summary><strong>Why don't I see the Translate button on macOS 14 or 15?</strong></summary>

The default translation provider is Apple Translation, which requires macOS 26 or later. When the active provider is unavailable, cards hide the Translate button.

Open **Settings → Translation** and switch to **DeepL** or an **OpenAI-compatible** service (including local servers such as Ollama). Once configured, the Translate button appears on text and rich text cards.

</details>

<details>
<summary><strong>How do I completely uninstall DewClip?</strong></summary>

1. If **Launch at Login** is enabled, turn it off in **Settings → General** before deleting the app so its login agent file is removed automatically. *(If you already deleted the app, the leftover file in `~/Library/LaunchAgents` is harmless and does nothing once the app is gone; step 4 below removes it, or you can delete it by hand.)*
2. Quit DewClip from the menu bar icon (or Activity Monitor if the icon is hidden).
3. Move `/Applications/DewClip.app` to the Trash.
4. Remove local data, caches, preferences, and any LaunchAgent file:
   ```bash
   rm -rf ~/Library/Application\ Support/io.github.rexkev214.dewclip
   rm -rf ~/Library/Caches/io.github.rexkev214.dewclip
   rm -rf ~/Library/WebKit/io.github.rexkev214.dewclip
   rm -f ~/Library/Preferences/io.github.rexkev214.dewclip.plist
   rm -f ~/Library/LaunchAgents/io.github.rexkev214.dewclip.autostart.plist
   ```
   *(If you moved the data folder in Settings, delete every folder you used. Copies left by restoring a backup, named `DewClip-before-restore-...`, also need to be deleted by hand.)*
5. In **Keychain Access**, delete the `io.github.rexkev214.dewclip.clipboard` item if present.
6. In **System Settings → Privacy & Security → Accessibility**, remove DewClip from the list. On macOS 27 this page is called **Device Control and Data Access**, and from 27.3 **System & App Protection Override**.

</details>

## Building from Source

### Prerequisites
- **Node.js**
- **Rust**
- **Xcode** with the **macOS 26 SDK** (needed to compile the Swift bridges)
- **Git** (needed to fetch Rust dependencies)

### Commands

Install frontend dependencies:

```bash
npm ci
```

Run in development mode (press `Ctrl+C` to stop):

```bash
npm run tauri:dev
```

Run tests and linting:

```bash
npm test
npm run test:rust
npm run lint
```

Build an ad-hoc signed bundle (works for anyone):

```bash
npm run tauri:build
```

Build a maintainer-signed release bundle (signs with the `"DewClip Release Signing"` certificate; fails without it):

```bash
npm run tauri:build:release
```

- Development builds store data separately in `~/Library/Application Support/io.github.rexkev214.dewclip.dev`.
- Built `.app` and `.dmg` bundles are written to `src-tauri/target/release/bundle/`.

## License

DewClip is licensed under the GNU General Public License v3.0 (GPL-3.0).
Copyright © 2026 REXKEV214. See [LICENSE](LICENSE) and [NOTICE](NOTICE) for details.
