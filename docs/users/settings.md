# Configure reading

Open **Settings** with Ctrl+, (Command on macOS). Use settings for personal reading
preferences, [themes](appearance.md) for visual design and [Fonts](fonts.md) to
choose or download families. Export has its [own settings](export.md).

## Settings file

| Platform | File |
| --- | --- |
| Linux | `$XDG_CONFIG_HOME/markview/settings.toml` or `~/.config/markview/settings.toml` |
| macOS | `~/Library/Application Support/markview/settings.toml` |
| Windows | `%APPDATA%/markview/settings.toml` |

On Windows and Linux, [portable mode](installation.md#portable-mode) uses
`data/settings.toml` beside the executable. Styles, downloaded fonts, image
cache, sessions, history and instance communication files also stay under
`data/`, independently of the installed reader's configuration.

Android keeps settings in private app storage. Prefer the UI for ordinary changes.
Saved settings override defaults; explicit command-line options override the
session. Diagnostic and buffer-export commands do not inherit personal reader
preferences. Use the command's `--help` for its exact options and defaults.

## Reading and interface preferences

| To change… | Use… |
| --- | --- |
| Type size or reading measure | Settings, or Ctrl++/Ctrl+- and Ctrl+[/Ctrl+] |
| Justification, hyphenation or paragraph indent | Reading preferences; advanced bounds live under `[justification]` |
| Chinese/Japanese fonts and punctuation conventions | `cjk-type`: `SC`, `TC`, `JP` or `none` |
| Folder, outline or phone sidebar width | Sidebar controls; desktop sidebars also have draggable edges |
| Wheel/arrow speed | Scroll speed; touch scrolling is independent |
| Window controls | Window border; takes effect on the next launch |
| Interface language | Follow the system or select English, Simplified/Traditional Chinese or Japanese |
| Reuse an existing desktop window | Enable Single instance; later opens select or add tabs |
| Code-block copy buttons | Generic → Language & code → Code block copy button |
| Code-block syntax colors | Generic → Language & code → Code block theme |
| Reuse one temporary preview tab for file tree clicks | Generic → Interface → Reuse preview tab in file tree (`folder-preview-tabs`) |
| Keep document info docked on desktop | Generic → Interface → Pin document info (`outline-pinned`) |

The window border preference uses `window-border = "system"`, `"macos"`,
`"windows"` or `"breeze"`. The legacy key `window-layout` and value `"linux"`
remain readable; saving writes `window-border` and uses `"breeze"` for `"linux"`.

Code-block copying preserves the entire block's whitespace, including offscreen
content. Hiding its button (`codeblock-copy = false`) does not affect selection
copying or export. Phone/tablet-specific options are described in [Android](android.md).

## Temporary file preview tabs

**Settings → Generic → Interface → Reuse preview tab in file tree** is off by
default; set `folder-preview-tabs = true` in `settings.toml` for the same choice.
When enabled, single-clicking a file in the folder sidebar reuses one temporary
preview tab per window; its label is italic while the tab is temporary.
Double-clicking a file or its tab, dragging the tab, or middle-clicking the file
pins it as a regular tab and restores the regular label. Activating an already-open
document selects its existing tab instead of duplicating it. Temporary browsing
does not add recent-document visits, and disabling the option turns an open
preview into a regular tab. Session restoration preserves its temporary status
while the option is enabled and restores it as a regular tab when disabled.
Hover previews, Ctrl+P quick open and Ctrl+O keep their existing behavior.

## Pinned document info

Use `Ctrl+B` or the toolbar button to show or hide Document info. The two
tabs on the left switch between Contents and Backlinks. Both pages share the
same width, visibility and pin. Expand all and Collapse all act on the current
page.

By default the sidebar floats over the page and closes when you click the
document. On desktop, click the pin at the right of its header or enable
**Settings → Generic → Interface → Pin document info**. The reading column
recenters in the available space. The sidebar stays on the selected page as
you follow links or switch documents. In narrow windows it temporarily floats
over the document and keeps your pin preference.

Markview remembers whether the pinned sidebar was visible when you last
closed the app. Hiding the sidebar leaves the pin preference unchanged.

The corresponding top-level keys in `settings.toml` are `outline-pinned`
(default `false`) and `outline-visible` (the remembered visibility, default
`true`, used when the sidebar is pinned). Setting `outline-pinned = false`
restores the temporary overlay behavior.

## Previews

On a touchscreen, press and hold a footnote reference or a local document or
image link in the page you're reading, or a file in the folder sidebar. The
preview stays open when you lift your finger. Swipe inside the popup to scroll.
Tap outside or press Escape to close it. A quick tap follows the link or opens
the file. A hold uses the same action when previews are Off for that target or
the link type has no preview.

On desktop, **Settings → Generic → Interface** offers separate preview sizes
for footnote references, files in the folder sidebar and links. Each can be
**Off**, **Small**, **Medium** or **Large**. Footnotes default to Small;
file sidebar and link previews default to Medium.

Small keeps the original 420 × 320 px content limit; Medium uses 525 × 400 px
and Large uses 630 × 480 px. Popups shrink to fit short content and the available
window space.

**Hover preview delay** applies to footnote, file sidebar and link previews as
well as tab hover cards. Choose **Fast** (100 ms), **Medium** (250 ms, the
default) or **Slow** (500 ms) in the same settings section.

The corresponding top-level keys in `settings.toml` are:

```toml
footnote-preview = "small"
folder-preview = "medium"
link-preview = "medium"
preview-delay-ms = 250
```

The size keys accept `"off"`, `"small"`, `"medium"` or `"large"`.
For a custom delay, set `preview-delay-ms` to a TOML integer from `50` to
`5000` milliseconds. Values outside that range are rejected. The delay is set
when each hover begins. When the value differs from all three presets, the
settings panel leaves them unselected until you choose one.

## Code block syntax colors

**Settings → Generic → Language & code → Code block theme** chooses the
syntax-highlighting theme for code blocks in the reading window without editing
the selected MVSS theme. **Follow MVSS** is the default and uses the
`code_block` rule's `theme` (for example `InspiredGitHub`, `base16-ocean.dark`
or `none`). Choose **No syntax colors** to turn colors off only in the reader,
or choose any bundled syntax theme from the list.

The choice applies to open documents immediately, is saved as
`codeblock-theme-override = "Nord"` in `settings.toml`, and is restored on the
next launch. Selecting **Follow MVSS**, removing the key, or resetting defaults
returns to the MVSS theme. The override only changes syntax token colors; the
code-block surface, language label, wrapping, copy button and layout still come
from MVSS.

Exports and command-line rendering keep their own stylesheet boundary: in-app
PDF/PNG exports and command-line exports use the stylesheet selected for that
output and ignore the reader's `codeblock-theme-override`. Command-line options
and MVSS defaults are otherwise unchanged.

## Markdown dialect

**Settings → Generic → Language & code** chooses how Markview reads Markdown.

- **GFM (GitHub Flavored Markdown).** You can toggle `==highlight==` marks.
  See the
  [GFM specification](https://github.github.com/gfm/).
- **Obsidian (the default).** A restricted reading of
  [Obsidian Flavored Markdown](https://help.obsidian.md/obsidian-flavored-markdown):
  highlight marks are forced on, so the highlight toggle stays visible but is disabled.

**Single newline as hard break** is independent of the Markdown preset and is off
by default. Switching to Obsidian in Settings turns it off; you can enable it
again in either preset. A saved `hard-breaks` choice also applies when reopening
the app or exporting a document.

**Grid tables** is independent of the preset and on by default. It supports
`+---+` grid borders, spanning cells and block content inside cells. Toggle it
in the same settings section, or set `grid-tables = false` in `settings.toml`.
The choice also applies to exports.

**Block math ($$)** is independent of the preset and on by default. Standalone
`$$` lines delimit a literal display math block: list markers, headings and blank
lines inside stay part of the formula. Turn it off in the same settings section
or set `math-dollars-block = false` in `settings.toml` to use the previous
paragraph-based dollar math parsing. Inline math and other math delimiters remain
available. The choice also applies to exports.

Settings store this preset as `markdown-flavor = "obsidian"`; the former
`"ofm-lite"` value is still accepted. An explicit `"gfm"` choice is preserved.

Both presets support [embedded HTML](reading.md#html-inside-markdown),
including tables with merged cells and inline `sub`, `sup` and `mark` styles.

### What Obsidian reads

| Supported | Not supported |
| --- | --- |
| Callouts `> [!type] Title` with the built-in types and aliases, nesting, and foldable `+`/`-` bodies | Full Obsidian vault semantics |
| Wikilink image embeds `![[file.png]]` from the open folder root, with a pipe label read as alt text | Obsidian image width syntax |
| Standalone section and block embeds `![[note#Heading]]` and `![[note#^id]]` in the native reader and exports | Whole-note embeds `![[note]]` and other attachment embeds |
| `==highlight==` marks (forced on) | `#tags` |
| Trailing block IDs `text ^id`, standalone list IDs, and links `[[#^id]]`, `[[note#^id]]`, `[label](#^id)` | Standalone `^id` lines after other structured blocks |
| Hidden `%%inline comments%%` and line-start `%%` block comments | Callout title formatting (titles stay plain text) |

Wikilinks such as `[[note|label]]` and heading targets are supported by the core
reader in both presets. An open folder also resolves relative note links.

Block IDs are hidden from reading, selection/copy, search and exports. IDs use
ASCII letters, digits and hyphens, are case-sensitive, and allow no trailing
spaces. An inline ID follows whitespace at the end of the block's content.
Links land at the block's start. Headings also keep their normal heading links.
Duplicate IDs use the first target. The Obsidian preset recognizes block IDs,
and GFM keeps them literal. Put `^id` on its own line after a blank line to
label the preceding list. An ID indented within a list item labels that item.
Inline IDs work at the ends of paragraphs, headings, list items, quotes,
callouts and tables. For section boundaries and note lookup,
see [Folders and Obsidian vaults](reading.md#folders-and-obsidian-vaults).

Comments disappear from reading, selection/copy, search and reader exports.
Paired markers on one content line hide inline text; a marker at the start of a
content line (also inside lists/quotes) can hide across blank lines until the next
unescaped `%%`, or to EOF when unclosed. Unmatched midline markers stay literal.
For example, `word%%note%%word` reads as `wordword`. Code spans/blocks, atomic
math, supported HTML code/pre elements and front matter metadata stay protected;
`\%%` escapes a marker. GFM keeps comment markers literal.

Raw HTML blocks and `<summary>` contents keep `%%` markers literal, as in
Obsidian. Markdown paragraphs between HTML blocks, separated by blank lines,
still hide comments; inline HTML tags in a Markdown paragraph do not prevent
comment parsing.

Callout titles are plain text, and an escaped, coded or styled `[!type]`
marker leaves the quote an ordinary quote.

```markdown
> [!warning]- Folded by default
> Body with ==mark== and <sub>sub</sub> text.
> > [!note] Callouts nest.
```

Exports follow the reader: in-app PDF and PNG export parse with the selected
dialect and unfold callout bodies. Command-line `markview export` defaults to GFM and does not load the reader's
dialect settings; use `--markdown-flavor`, `--hard-breaks` and
`--highlight-marks` to select them explicitly. Grid tables are enabled by default;
use `--grid-tables false` to disable them. Block math is also enabled by default;
use `--math-dollars-block false` to restore paragraph-based dollar math parsing.

## Network and image cache

Network images (`http:` and `https:`) are cached on disk between runs. A body
the server marks cacheable is reused until it goes stale, then revalidated with
a conditional request rather than downloaded again; `--offline` serves a cached
body without touching the network. The cache lives beside `settings.toml` (on
Linux, `~/.config/markview/cache/images`), holds at most 128 MiB with the least
recently used entries dropped first, and is cleared by deleting that directory.

Web pages and remote images use a browser-style `User-Agent` ending in
`Markview/<version>.0` and an `Accept-Language` derived from the interface language.
Web page requests also send `Accept: text/html`. Override the browser headers with
optional top-level keys in `settings.toml` (no UI controls):

```toml
user-agent = "Mozilla/5.0 (...) MyReader/1.0"
accept-language = "zh-CN,zh;q=0.9,en;q=0.8"
```

Omit these keys to follow the defaults. Settings reloads and interface language
changes apply to subsequent requests. Font downloads always identify themselves
as `Markview/<version>`.

## Links and local resources

Remote images can contact their servers when you open a document. Use `--offline`
to prevent image network requests. Relative local image paths can reach outside
the document folder. Links open only after a click; unfamiliar local file types
require confirmation, whose default action opens the containing folder.
See the [security policy](../developers/security.md) for limits and accepted risks.
