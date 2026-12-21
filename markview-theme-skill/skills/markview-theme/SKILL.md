---
name: markview-theme
description: Create, edit, or adapt Markview MVSS reader and paper/PDF themes from natural language, including tweaking a bundled theme with a focused overlay, modifying an existing .mvss.toml, or designing a new theme. Use for Markview stylesheet authoring and validation; not for Markview application source or general UI layout changes.
license: MIT
---

# Markview theme

Author MVSS themes for the Markview CLI without needing the Markview source repository. This skill bundles the matching built-in stylesheet sources, the MVSS reference, and a preview document.

## Choose the right file shape

- **Overlay** for a small change to a bundled or already installed theme. Write only the rules and fields that change. Set `targets` for the destination being styled, then select the overlay **before** its base theme, for example `--style my-overlay --style celadon`. A link-color-only change to Celadon is one or two link rules, not a copy of Celadon.
- **Standalone** for a complete independent reader or paper theme. Define the palette and typography roles it owns and set `targets` to `["ui"]`, `["pdf"]`, or `["ui", "pdf"]`. Paper themes are always layered over bundled `print` by Markview, so inherit Print's geometry and 0.75em page furniture and override them only where the design differs.
- **Existing `.mvss.toml`** when the user supplies a file to modify. Preserve unrelated rules and fields, keep `format_version = 4`, and raise `version` when distributing a changed revision. Use a non-reserved ID when installing. Migrate older format versions with `references/mvss-v4-upgrade.md`.
- If the user asks to fork a bundled theme into a standalone file, start from its bundled source in `assets/builtin/` and edit it; keep an overlay minimal instead of forking when only a few properties change.

## Authoring invariants

- `targets` describes the whole file and applies before merging: `ui` is the reader window, `pdf` is PDF/PNG export. Every selected file must support the destination. Omitting `targets` defaults to both.
- Priority is leftmost-first. For `--style overlay --style celadon`, omitted fields come from Celadon and then `builtin`; arrays such as `font` replace the whole lower-priority array.
- Preserve the base style: an overlay declares only intentional differences. Do not copy `builtin` or the full base theme into an overlay. Do not put personal reading width, base font size, or alignment preferences in a theme.
- `when` is an unordered conjunction of the closed MVSS condition vocabulary, not a CSS selector. Duplicate condition sets in one file are rejected. More specific matching rules override broader ones; omitted fields inherit where the cascade allows.
- If changing body/heading fonts, retain ordered CJK and regular-weight Emoji candidates. Bundled themes prefer `min_weight = 500` for CJK and `weight = 400` for Emoji; changing body font does not automatically change `em`. Use installed families or bundled `fontdef` ids and keep fallbacks.
- Reader themes should cover their palette consistently, including code/syntax, quotes, lists/tasks, tables, captions/placeholders, selection, scrollbar, and UI surfaces. Keep text and focus contrast readable. Paper themes should check `[page]`, header/footer slots, page-number/header/footer rules, and `theme = "none"` on `code_block` when syntax colors would break the palette.
- Preserve what the user did not ask to change. For a bundled-theme tweak, inspect `assets/builtin/<id>.mvss.toml` first and override only the relevant conditions and states (for example, both `["link"]` and `["link", "hover"]` if the base styles hover).

## Read only what you need

- Full syntax, fields, cascade, media filters, fonts, Mermaid, and paper settings: `references/mvss.md` (verbatim snapshot of Markview's MVSS reference; links inside it point to the Markview docs site/repository).
- Migrating an older theme: `references/mvss-v4-upgrade.md`.
- Bundled sources: `assets/builtin/*.mvss.toml` (for example `celadon.mvss.toml`, `print.mvss.toml`, `monochrome.mvss.toml`, and utility overlays).
- Preview fixtures: `assets/preview/themes.md` for reader checks (it includes a deliberate unavailable image) and `assets/preview/paper.md` for PDF export (the same fixture without that unavailable image).
- Bundled Markview version and source hashes: `assets/manifest.json`.

## Validate, preview, and install with the real CLI

Do not claim a check ran unless it did. Use the installed `markview` CLI:

1. Validate every authored or edited file with `markview ss validate path/to/theme.mvss.toml`.
2. Preview reader themes without touching the user's styles by installing into an isolated config directory, then rendering the bundled fixture:
   ```sh
   tmp=$(mktemp -d)
   XDG_CONFIG_HOME="$tmp" markview ss install path/to/overlay.mvss.toml
   XDG_CONFIG_HOME="$tmp" markview render assets/preview/themes.md \
     --style overlay --style celadon --output "$tmp/preview.png"
   ```
   Inspect the rendered image, including Latin/CJK text, links, code, math, tables, and missing-image captions. Report missing font warnings.
3. Preview paper themes with a real PDF export and inspect multiple pages, running titles, and page counts:
   ```sh
   markview pdf assets/preview/paper.md --style-file path/to/paper.mvss.toml \
     --output "$tmp/paper.pdf"
   ```
   Rasterize a page if needed and check the PDF text/furniture. Installing a paper theme into an isolated config also lets `--style <id>` select it.
4. Install into the user's real stylesheet directory only when the user asks: `markview ss install path/to/theme.mvss.toml` (add `--force` to replace an equal or older revision). `ss validate` never installs. Reserved bundled IDs include `light`, `dark`, `celadon`, `blueprint`, `rosewood`, `8-bit`, `print`, `monochrome`, `qibaishi`, `vangogh`, `mondrian`, and `builtin`.

If `markview` is unavailable, you may still write or edit the MVSS file, but you cannot run real validation, rendering, or installation. Clearly state that CLI validation and rendering were not performed, and do not treat a TOML parse or visual inspection as equivalent. If validation works but rendering fails (for example no graphics backend), report the validated file and the rendering limitation separately.
