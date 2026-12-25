<div align="center">

<img src="src/assets/logo.png" width="96" height="96" alt="DewClip app icon" />

# DewClip

**Keep your Mac clipboard history, search text inside images, filter by app and date, and paste multiple items in order.**

Free and open source. Your clipboard history stays on your Mac.

[![Download for macOS](https://img.shields.io/badge/Download_for_macOS-0a66e0?style=for-the-badge&logo=apple&logoColor=white)](https://github.com/REXKEV214/dew-clip/releases/latest)

[![Latest Release](https://img.shields.io/github/v/release/REXKEV214/dew-clip?label=Release&color=0a84ff)](https://github.com/REXKEV214/dew-clip/releases/latest)
[![Platform](https://img.shields.io/badge/macOS-14%2B%20%C2%B7%20Apple%20silicon-1d1d1f)](https://github.com/REXKEV214/dew-clip/releases/latest)
[![License](https://img.shields.io/badge/License-GPL--3.0-22b05a)](LICENSE)

English · [简体中文](README.zh-CN.md) · [User Guide](docs/guide.md) · [Changelog](CHANGELOG.md)

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-en-dark.webp" />
    <img src="docs/images/search-en-light.webp" width="100%" alt="Searching for “invoice”. The list shows a matching favorite, an image found by its recognized text, an email, and a PDF file. The Preview panel displays the full image and the Text in Image section with highlighted matches." />
  </picture>
</p>

</div>

Press <kbd>⌥</kbd> <kbd>Z</kbd> in any app and start typing. DewClip searches the text, links, code, images, files, and videos you have copied. Text inside images is recognized on your Mac in Simplified Chinese, Traditional Chinese, and English, so you can search screenshots or extract their text with **Paste as Text**. Press <kbd>↩</kbd> to paste back where you were working.

## Highlights

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/filter-en-dark.webp" />
        <img src="docs/images/filter-en-light.webp" width="100%" alt="Filter history popover with Mail, Date copied, and Last 7 days selected" />
      </picture>
      <h3>Filter by app and date</h3>
      <p>Even if you forget the exact words, you can narrow results by source app and by <b>Date copied</b> or <b>Date first saved</b>.</p>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/queue-en-dark.webp" />
        <img src="docs/images/queue-en-light.webp" width="100%" alt="Sequential Paste panel with five queued items in order, the first marked Next, and a Paste Next (⌥V) button" />
      </picture>
      <h3>Paste several items in order</h3>
      <p>Start <b>Sequential Paste</b>, copy items one by one, then press <kbd>⌥</kbd> <kbd>V</kbd> to paste them in the same order (active only while items are queued). Right-click multi-line text and choose <b>Paste Line by Line</b> to queue each line.</p>
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/favorites-en-dark.webp" />
        <img src="docs/images/favorites-en-light.webp" width="100%" alt="Favorites panel showing Phrases and Images &amp; Files tabs, tag filters, and saved phrases with titles and tags" />
      </picture>
      <h3>Save what you use often</h3>
      <p>Save phrases, images, videos, and files in <b>Favorites</b> with titles and tags, and matching items appear above history when you search. Saved images and files are kept as separate copies, so they still work after moving the original file or clearing history.</p>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/edit-en-dark.webp" />
        <img src="docs/images/edit-en-light.webp" width="100%" alt="Edit panel with line-broken text, a Join Lines button at the top right, and Paste Without Saving, Save &amp; Paste, Save, and Save as New buttons below" />
      </picture>
      <h3>Clean up text before pasting</h3>
      <p>Text copied from a PDF often breaks at every line. <b>Join Lines</b> merges it back into paragraphs, and <b>Paste Without Saving</b> pastes your edits once while leaving the original item unchanged.</p>
    </td>
  </tr>
</table>

More in DewClip:

- **Preview and partial paste**: Press <kbd>Space</kbd> (or <kbd>⌘</kbd> <kbd>Y</kbd> while searching) to inspect full text, original images with recognized text, videos, or multi-file lists. Select any passage to copy or paste only that part.
- **Paste formats and batch actions**: Right-click text to paste in original format, plain text, or Markdown, and set a per-app default format for rich text. Select multiple items to delete together, or join text with newlines, spaces, or punctuation for a single paste.
- **Undo history deletions**: Undo deleting history items or **Clear history** within one minute. Deleting from **Favorites**, automatic cleanup, and **Delete After Paste** cannot be undone.
- **Chinese ↔ English translation**: Uses on-device Apple Translation on macOS 26 or later. On earlier macOS versions, configure DeepL or an OpenAI-compatible service (including local servers such as Ollama).
- **Ignore temporary copies from selection tools**: Some text-selection tools, such as Doubao, copy what you highlight and quickly restore your clipboard. When DewClip recognizes this, nothing is added to your history.
- **Window and appearance**: Use **Keep window open** to paste several results from the same search. Supports System, Light, and Dark appearance, six theme colors, adjustable glass transparency, and English or Simplified Chinese UI.

## Privacy

- No account, no cloud sync, and no analytics.
- Clipboard items marked by password managers as concealed or temporary are never recorded. You can also ignore specific apps or pause recording.
- DewClip connects to the network in three cases only: checking and downloading updates from GitHub, downloading remote HTTPS images in copied web content, and calling a third-party translation service if you configure and use one. Update checks and remote image downloads can be turned off in Settings.
- The history database is not encrypted. If FileVault is turned on, the history database is encrypted along with your startup disk. Saved third-party translation API keys are stored encrypted using a master key in macOS Keychain.

[What DewClip stores and sends](docs/guide.md#data-storage--privacy)

## Install

Requires an Apple silicon Mac running macOS 14 or later. Only macOS 26 has been tested.

1. Download the `.dmg` from the [latest release](https://github.com/REXKEV214/dew-clip/releases/latest) and drag **DewClip.app** into **Applications**.
2. Open DewClip. Because DewClip is not notarized with Apple, macOS blocks the first launch with an unverified developer warning. Dismiss the dialog, open **System Settings → Privacy & Security**, click **Open Anyway**, and confirm with Touch ID or your password. You only need to do this once.
3. Grant **Accessibility** access when prompted so DewClip can press <kbd>⌘</kbd> <kbd>V</kbd> to paste automatically. Without it, DewClip copies the selected item to your clipboard and you paste manually.

New releases download in the background from GitHub and are installed only when you confirm.

## Shortcuts

| Action | Shortcut |
| --- | --- |
| Open or hide DewClip | <kbd>⌥</kbd> <kbd>Z</kbd> |
| Paste / paste as plain text | <kbd>↩</kbd> / <kbd>⇧</kbd> <kbd>↩</kbd> |
| Paste one of the first nine items | <kbd>⌘</kbd> <kbd>1</kbd>–<kbd>⌘</kbd> <kbd>9</kbd> |
| Preview | <kbd>Space</kbd>, or <kbd>⌘</kbd> <kbd>Y</kbd> while searching |
| Filter by app and date | <kbd>⌥</kbd> <kbd>⌘</kbd> <kbd>F</kbd> |
| Open Favorites | <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>F</kbd> |
| Paste the next item in the queue | <kbd>⌥</kbd> <kbd>V</kbd> |
| Undo a history deletion (within one minute) | <kbd>⌘</kbd> <kbd>Z</kbd> |

<kbd>⌥</kbd> <kbd>Z</kbd> is registered globally, so it no longer toggles word wrap in VS Code while DewClip is running. You can change the shortcut in **Settings → General**. Updating DewClip keeps the shortcut you already have. [All shortcuts](docs/guide.md#keyboard-shortcuts)

## Help and feedback

The [User Guide](docs/guide.md) covers every feature, [permissions](docs/guide.md#system-requirements--permissions) (including macOS 27), and how to [update or uninstall](docs/guide.md#updating-uninstalling--faq) DewClip.

Found a bug or want to suggest a feature? [Open an issue](https://github.com/REXKEV214/dew-clip/issues). If DewClip is useful to you, starring the repository helps others find it.

## Build from source

Requires Node.js, Rust, and Xcode with the macOS 26 SDK.

```bash
npm ci
npm run tauri:dev
```

[Tests, release builds, and data folders](docs/guide.md#building-from-source)

## License

Licensed under the GNU General Public License v3.0 (GPL-3.0).
Copyright © 2026 REXKEV214. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
