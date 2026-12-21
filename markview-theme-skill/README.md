# `@markview/theme-skill`

A standalone Agent Skill named `markview-theme` for authoring and adapting
Markview MVSS themes from natural language. It covers focused overlays for
bundled themes, edits to existing `.mvss.toml` files, and new reader or
paper/PDF themes without requiring the Markview source repository.

The package includes Markview's built-in styles, the MVSS reference and upgrade
guide, and sample documents for previewing themes. The manifest in
`skills/markview-theme/assets/manifest.json` records the source version, commit
and file hashes.

## Build and test

Run these commands from the Markview repository root with Node.js 18 or newer
and npm. The package has no runtime dependencies.

```sh
npm --prefix markview-theme-skill run build
npm --prefix markview-theme-skill test
```

The tests rebuild the package, verify the snapshots and install the tarball in
a temporary directory. With Pi installed, they also check skill discovery.
With `markview` on your path, they render a link overlay and export a paper
theme using the repository's test fonts. Set `MARKVIEW_BIN` to select a
specific executable. Poppler tools enable additional PDF checks.

## Install locally

### Pi

From the repository root, build the assets before installing the directory.
Rebuild after updating the source styles or reference.

```sh
npm --prefix markview-theme-skill run build
pi install ./markview-theme-skill
```

To distribute a standalone copy, pack the project from the repository root.
Packing builds the assets automatically. Keep the unpacked directory in a
permanent location so Pi can find it on subsequent runs.

```sh
dest=$(mktemp -d "$HOME/markview-theme.XXXXXXXX")
npm pack ./markview-theme-skill --pack-destination "$dest"
tar -xzf "$dest"/markview-theme-skill-0.1.0.tgz -C "$dest"
pi install "$dest/package"
```

To load the unpacked skill for one session, run
`pi --skill "$dest/package/skills/markview-theme"`.

### Other Agent Skills clients

Install the tarball with npm into any prefix, then point the client at the
extracted skill directory (or copy it to the client's skill root):

```sh
tmp=$(mktemp -d)
npm pack ./markview-theme-skill --pack-destination "$tmp"
npm install --prefix "$tmp/install" "$tmp"/markview-theme-skill-0.1.0.tgz
# Skill directory:
# "$tmp/install/node_modules/@markview/theme-skill/skills/markview-theme"
```

For clients that read the cross-agent skill location, copy or symlink that
directory to `<skills-root>/markview-theme` (for example
`~/.agents/skills/markview-theme`). The skill has no runtime dependencies and
does not write user configuration by itself; validation and rendering require
the `markview` CLI, and previewing without installing uses an isolated config
directory.

## Use

Try one of these requests.

- "Based on Celadon, change only the link color and keep everything else."
- "Edit this existing `theme.mvss.toml` to use warmer paper colors."
- "Create a paper theme with running titles and page numbers."

The skill tells the agent when to write an overlay versus a standalone file,
which bundled source to inspect, how priority and targets work, and how to
validate and render with the real `markview` CLI.
