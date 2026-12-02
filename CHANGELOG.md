# Changelog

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
