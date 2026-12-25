<div align="center">

<img src="src/assets/logo.png" width="96" height="96" alt="DewClip 应用图标" />

# DewClip

**在 Mac 上记录剪贴板历史，能搜到图片里的文字，能按应用和日期筛选，也能按顺序粘贴多条内容。**

免费开源，剪贴板历史只保存在你的 Mac 上。

[![下载 macOS 版](https://img.shields.io/badge/%E4%B8%8B%E8%BD%BD_macOS_%E7%89%88-0a66e0?style=for-the-badge&logo=apple&logoColor=white)](https://github.com/REXKEV214/dew-clip/releases/latest)

[![Latest Release](https://img.shields.io/github/v/release/REXKEV214/dew-clip?label=Release&color=0a84ff)](https://github.com/REXKEV214/dew-clip/releases/latest)
[![Platform](https://img.shields.io/badge/macOS-14%2B%20%C2%B7%20Apple%20silicon-1d1d1f)](https://github.com/REXKEV214/dew-clip/releases/latest)
[![License](https://img.shields.io/badge/License-GPL--3.0-22b05a)](LICENSE)

[English](README.md) · 简体中文 · [使用手册](docs/guide.zh-CN.md) · [更新日志](CHANGELOG.md)

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-zh-dark.webp" />
    <img src="docs/images/search-zh-light.webp" width="100%" alt="搜索「发票」。列表里包含常用内容、靠图中文字找到的图片、邮件文本、PDF 文件和备忘录记录；右侧预览显示原图以及高亮匹配的「图片中的文字」。" />
  </picture>
</p>

</div>

在任何应用里按 <kbd>⌥</kbd> <kbd>Z</kbd> 唤出面板，直接打字就能找回复制过的文字、网址、代码、图片、文件和视频。图片里的简体中文、繁体中文和英文会在本机识别，截图也能按文字搜到，或者点「粘贴为文字」直接提取。按 <kbd>↩</kbd> 即可贴回刚才输入的位置。

## 主要功能

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/filter-zh-dark.webp" />
        <img src="docs/images/filter-zh-light.webp" width="100%" alt="筛选记录面板，选中了「邮件」、按「复制日期」筛选「最近 7 天」" />
      </picture>
      <h3>按来源应用和日期筛选</h3>
      <p>想不起原文，只记得从哪个应用、大概哪天复制过时，可以直接按来源应用，结合「复制日期」或「首次记录日期」缩小范围。</p>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/queue-zh-dark.webp" />
        <img src="docs/images/queue-zh-light.webp" width="100%" alt="顺序粘贴面板，五条内容按顺序排在队列里，第一条标着「下一项」，底部有「粘贴下一项 (⌥V)」按钮" />
      </picture>
      <h3>按顺序粘贴多条内容</h3>
      <p>开启「顺序粘贴」后依次复制几条内容，再按 <kbd>⌥</kbd> <kbd>V</kbd> 逐条贴出（该快捷键只在队列里有内容时生效）。多行文字也可以右键选「逐行粘贴」，每次贴一行。</p>
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/favorites-zh-dark.webp" />
        <img src="docs/images/favorites-zh-light.webp" width="100%" alt="常用面板，显示「常用语」与「图片与文件」分类、标签筛选，以及带标题和标签的常用内容" />
      </picture>
      <h3>保存常用内容</h3>
      <p>把常用语、图片、视频和文件存进「常用」，加上标题和标签，搜索时会排在历史上方。收藏的图片和文件会另存一份，移动原文件或清空记录后照样能粘贴。</p>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/edit-zh-dark.webp" />
        <img src="docs/images/edit-zh-light.webp" width="100%" alt="编辑面板，框内是一段断行文字，右上角有「合并断行」按钮，底部有「只粘贴这一次」「保存并粘贴」「保存」「另存」按钮" />
      </picture>
      <h3>改好再粘贴</h3>
      <p>从 PDF 复制来的文字常常每行断开，点「合并断行」就能接成完整段落。临时修改后点「只粘贴这一次」，不会改动原来的记录。</p>
    </td>
  </tr>
</table>

其他功能：

- **预览与局部粘贴**：按 <kbd>Space</kbd>（搜索框有文字时按 <kbd>⌘</kbd> <kbd>Y</kbd>）查看全文、原图与识别出的文字、视频或多文件列表；在预览里选中一段，可以只复制或只粘贴那一段。
- **粘贴格式与批量操作**：文字记录可按原格式、纯文本或 Markdown 粘贴，带格式的文字还能按目标应用指定默认粘贴格式。多选几条记录可以一起删除，或用换行、空格、标点连接后一次性粘贴。
- **撤销删除**：删除历史记录或「清空记录」后，一分钟内可以撤销。常用内容的删除、自动清理和「粘贴后自动删除」不能撤销。
- **中英互译**：macOS 26 及以上默认使用本机 Apple 翻译；其他系统版本需自行配置 DeepL 或 OpenAI 兼容服务（包括 Ollama 等本机服务）。
- **忽略划词工具的临时复制**：豆包等划词工具会在选词时先复制、再写回原剪贴板。DewClip 识别出来后不会记进历史。
- **固定窗口与外观**：开启「固定窗口」后，可以从同一次搜索结果里连续粘贴。支持跟随系统、浅色和深色外观、六种主题色、可调玻璃透明度，以及中英文界面切换。

## 隐私与数据

- 不用注册账号，没有云同步，也不做统计。
- 密码管理器标记为隐藏或临时的内容不会被记录；你也可以忽略指定应用，或随时暂停记录。
- 只在三种情况下联网：从 GitHub 检查并下载更新、下载复制的网页内容里的 HTTPS 图片，以及使用你自己配置的第三方翻译服务。前两项都可以在设置里关闭。
- 历史数据库没有加密。打开「文件保险箱」后，历史数据库会随启动磁盘一起加密。保存的第三方翻译 API Key 会通过 macOS 钥匙串里的主密钥加密存放。

[DewClip 保存和发送哪些内容](docs/guide.zh-CN.md#数据存储与隐私)

## 安装

需要 Apple 芯片的 Mac 和 macOS 14 或更新版本，目前只在 macOS 26 上测试过。

1. 从[最新版本](https://github.com/REXKEV214/dew-clip/releases/latest)下载 `.dmg`，把 **DewClip.app** 拖进「应用程序」。
2. 打开 DewClip。由于应用没有经过 Apple 公证，首次启动时 macOS 会提示无法验证开发者。先关闭提示框，打开「系统设置 → 隐私与安全性」，点「仍要打开」并用触控 ID 或密码确认，只需操作一次。
3. 按提示授予「辅助功能」权限，DewClip 才能替你按下 <kbd>⌘</kbd> <kbd>V</kbd> 自动粘贴。不授权时，点选记录会把内容放进剪贴板，由你自己粘贴。

新版本会在后台从 GitHub 下载，经你确认后才安装。

## 快捷键

| 操作 | 快捷键 |
| --- | --- |
| 唤出 / 隐藏 DewClip | <kbd>⌥</kbd> <kbd>Z</kbd> |
| 粘贴 / 粘贴为纯文本 | <kbd>↩</kbd> / <kbd>⇧</kbd> <kbd>↩</kbd> |
| 粘贴前九条中的一条 | <kbd>⌘</kbd> <kbd>1</kbd>–<kbd>⌘</kbd> <kbd>9</kbd> |
| 预览 | <kbd>Space</kbd>，搜索时用 <kbd>⌘</kbd> <kbd>Y</kbd> |
| 按来源应用和日期筛选 | <kbd>⌥</kbd> <kbd>⌘</kbd> <kbd>F</kbd> |
| 打开常用面板 | <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>F</kbd> |
| 粘贴队列里的下一条 | <kbd>⌥</kbd> <kbd>V</kbd> |
| 撤销删除历史（一分钟内） | <kbd>⌘</kbd> <kbd>Z</kbd> |

<kbd>⌥</kbd> <kbd>Z</kbd> 为全局快捷键，DewClip 运行时，在 VS Code 里按它不会再切换自动换行。你可以在「设置 → 常用设置」更换快捷键。更新 DewClip 不会改动你已有的快捷键。[全部快捷键](docs/guide.zh-CN.md#快捷键与常用操作)

## 帮助与反馈

[使用手册](docs/guide.zh-CN.md)里有完整功能说明、[权限说明](docs/guide.zh-CN.md#系统要求与权限)（含 macOS 27 授权步骤），以及[更新和卸载](docs/guide.zh-CN.md#更新卸载与常见问题)方法。

遇到问题或有功能建议，欢迎[提交 issue](https://github.com/REXKEV214/dew-clip/issues)。如果 DewClip 对你有帮助，点一个 star 可以让更多人看到它。

## 从源码构建

需要 Node.js、Rust，以及包含 macOS 26 SDK 的 Xcode。

```bash
npm ci
npm run tauri:dev
```

[测试、发布构建和数据目录](docs/guide.zh-CN.md#从源码构建)

## 许可证

本项目基于 GNU General Public License v3.0（GPL-3.0）开源。
Copyright © 2026 REXKEV214，详见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
