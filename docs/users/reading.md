# Read documents

Open a UTF-8 Markdown file with **Open file**, drag it into the window, or run:

```sh
markview notes.md
markview path/to/notes
```

Markview is read-only. Keep editing in your own editor; saved changes refresh the
reader while preserving your position. Paste Markdown with `Ctrl+V` to read it
in a new tab. See [Android](android.md) for shared files and folders on mobile.

## Navigate and copy

Use Document info (`Ctrl+B`) → Contents for headings and Find (`Ctrl+F`) for text. `/` starts an
empty query; Ctrl+F uses selected text or restores the previous query. Search is
literal, case-insensitive by default, with case and whole-word options. Typing
keeps your position; navigating a result opens enclosing collapsed sections.

On desktop, click the pin beside Expand all and Collapse all to
[keep Document info open](settings.md#pinned-document-info).
The text reflows and centers in the remaining space.

Select and copy reading text with Ctrl+C. Code-block copy buttons copy the whole
block, including offscreen text and original whitespace. Wide code blocks and
tables scroll horizontally within the page.

Links to Markdown open reader tabs; middle-click opens them in the background.
Heading links use GitHub-style anchors; HTML `id` and legacy named anchors also
work. Other supported links go to the operating system. Unfamiliar local file
types ask for confirmation and offer to open the containing folder.

Drag tabs to reorder, use × or middle-click to close, and Ctrl+Tab to switch in
recent-use order. Each tab retains its search state. Session restoration saves
search visibility, query and options, but does not restore search input focus.

## Keyboard shortcuts

| Keys | Action |
|:--|:--|
| `Ctrl+O` | Open a file |
| `Ctrl+P` | List the open tabs, or search workspace and open-tab files once you type; use ↑/↓ to select, Enter to open, Esc to close |
| `Ctrl+Shift+O` | Open a folder |
| `Ctrl+Alt+R` | Show the active document's folder in the file manager |
| `/` | Start an empty document search |
| `Ctrl+F` | Find the selection or reopen the previous query |
| `Enter` / `Shift+Enter`, `F3` / `Shift+F3` | Next or previous search result |
| `Ctrl+B` | Hide or reopen Document info |
| `Ctrl+T` | Open a blank page |
| `Ctrl+N` | Open a new window |
| `Ctrl+E` | Export the document |
| `Ctrl+,` | Open settings |
| `Ctrl++` / `Ctrl+-` | Larger or smaller type |
| `Ctrl+[` / `Ctrl+]` | Narrower or wider reading column |
| `Ctrl+V` | Read Markdown or an HTTP(S) web article from the clipboard in a new tab |
| `Ctrl+W` | Close the tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Switch tabs in recently-used order |
| `Ctrl+A` / `Ctrl+C` | Select the document, or copy the selection |
| Wheel, arrows, `Home`/`End` | Scroll |
| `Page Down` / `Space`, `Page Up` / `Shift+Space` | Page forward or backward by rendered lines |

`Page Down` and `Space` page forward, keeping up to two complete lines of
context and advancing at least half the viewport. `Page Up` and `Shift+Space`
page backward the same way. Tall content with no suitable line boundary falls
back to 90% of the viewport. Panels, overlays and previews keep their own keys.

On macOS, **Open…** and `Command+O` select either a file or a folder in one
native panel; there is no separate `Command+Shift+O` shortcut. The start page
shows this single open action. Other shortcuts use Command in place of Ctrl,
except for `Ctrl+Tab` and `Ctrl+Shift+Tab`,
which stay on Control so they do not collide with the system app switcher.

## Folders and Obsidian vaults

Open a folder with **Open…** or Command+O on macOS; use **Open folder** or
Ctrl+Shift+O on other desktop platforms. A directory argument also works. The
sidebar lists `.md`, `.markdown` and `.mdown` files. The start page reopens recent
workspaces; Quick access and Ctrl+P find files by name or relative path.

Click folders to expand them and files to open tabs. With **Reuse preview tab
in file tree** enabled, single-clicking a file reuses one temporary tab per
window with an italic label. To keep it open, double-click the file or its tab,
drag the tab, or middle-click the file. Disabling the option also keeps the
current preview open as a regular tab. External changes update the
tree; **Refresh** requests an immediate check. **Hide excluded entries** hides
hidden names and common build/dependency directories. Turning it off reveals
those entries, but does not follow symbolic links or read `.gitignore` rules.
If the root moved, open its new location. In narrow windows the sidebar overlays
the page and closes when you choose a document.

For an Obsidian vault, open its root. Supported links include `[[Note]]`,
`[[Note|Label]]`, `[[Note#Heading]]` and `[[#Heading]]`. Relative folder paths
resolve from the current document before the vault root. Bare names search the
current directory, root, then an unambiguous suffix in the tree; use a folder path
when names collide. `![[image.png]]` resolves from the open folder root, and a
pipe label is alt text, not an image width.

In the Obsidian preset, put `![[Note#Heading]]` or `![[Note#^block-id]]` in
its own paragraph to embed a section or block. A section starts at its heading
and ends at the next heading of the same or higher level in the same container.
Omit the note name to embed from the current document. A trailing ` ^id` gives
the start of the embedded content a block ID. Relative links and images
use the note they appear in as their base. Unavailable targets display as links.
The native reader refreshes the embed when its source changes, and PDF and PNG
exports include the embedded content.

To embed an entire list, place its `^id` on a separate line after a blank
line. Place the ID within a list item to embed that item with its marker and
task state.

The status bar shows the open note's backlink count. Click the count or select
Backlinks in Document info. If the note’s folder is closed, use **Open folder**
to start indexing it. Expand a source note and click a reference to jump to it.
The count includes links and note embeds from other Markdown files in the
folder. It updates after external saves while the folder is open.

Markview reads notes and vault configuration without writing to them. See
[Markdown dialect](settings.md#markdown-dialect) for parsing choices.

## Resource permissions

Directly opened local files use Trusted resource permissions: relative images
and ordinary intranet/VPN/localhost images can load automatically. Clipboard
and web content use Untrusted permissions. Public images can load in either mode.
Click a blocked image to approve its particular file or network target; pasted
relative images require selecting the actual file because pasted text has no folder.

An Untrusted link to local Markdown asks for that file and keeps it Untrusted.
Grants end when content changes or the tab closes and are not restored later.
**Load all** lifts the image-count cap, not resource permissions.
Use `--offline` to prevent network requests. See [network settings](settings.md#network-and-image-cache).

## Supported content

Markview reads tables, highlighted code, footnotes, alerts, math, images and a
restricted HTML subset. YAML front matter starts collapsed. Mermaid fences render
natively without a browser or external process. Animated images show a static
frame. Unsupported browser behavior, scripts and arbitrary HTML/CSS are outside
the reader's scope. The [examples](../../examples) show representative content.

### HTML inside Markdown

Markview displays HTML tables with merged cells, captions and row groups.
It also recognizes lists, quotations, figures and formatted code. Keep a table
in one HTML block. A blank line can end the block and resume Markdown parsing.
Use `<br>` for an explicit line break inside a cell.

Inline tags can surround Markdown, as in `<mark>**important**</mark>`.
Unknown formatting tags keep their text. Markview uses the reader theme and
ignores page styles. Put HTML examples in a fenced code block to show the tags.

### Equation references

Numbered environments such as `equation`, `align` and `gather` share a counter
across math blocks. Put `\label{…}` on the row you want to reference. Write
`$\ref{…}$` for the number or `$\eqref{…}$` for the number in parentheses.
A reference on its own inside math delimiters links to the formula.

```markdown
See $\eqref{eq:energy}$.

$$
\begin{equation}
E = mc^2 \label{eq:energy}
\end{equation}
$$
```

Use `\tag{A}` to display `(A)` or `\tag*{A}` to display `A`. Neither advances
the automatic counter. Use `\notag` to skip a row. An unresolved
reference displays `??`. If a label occurs more than once, the first definition
wins. Equation tags stay compact beside the formula by default; the
`right-align-equation-numbers` style, or `tag_align = "right"` on a `["math"]`
rule, moves them to the right edge of the reading column.

## Web articles

```sh
markview web https://example.org/article
```

You can also paste an HTTP(S) URL. Web reading extracts static articles into
session-only tabs; links and images resolve against the final page URL. It does
not support JavaScript-dependent pages, authenticated browsing or offline page
loading. Failures appear in the tab. Opening a local web origin authorizes that
origin; unrelated local origins still need permission.

## Terminal behavior

Window launches detach by default. Add `--foreground` to keep the reader attached
and see startup errors/logs. Export, font and stylesheet commands run synchronously.
For output files, use [Export](export.md); for appearance, use
[settings](settings.md), [themes](appearance.md) and [fonts](fonts.md).
