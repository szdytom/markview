# Upgrade to MVSS 4

1. Set `format_version = 4`. Leave the separate `version` revision as it is when editing your own theme. Increase it when publishing a new revision.
2. Remove the retired `[mermaid]` keys listed below. If you set `pie_colors`, keep its first eight colors or choose a new set of eight. Charts with more than eight slices repeat the palette. `git_colors` still takes eight colors.
3. Run `markview ss validate your-theme.mvss.toml`. Save the migrated theme in place, or run `markview ss install your-theme.mvss.toml --force` to replace the installed copy with the same ID. Use `--force` for the one-time replacement of an installed MVSS 3 file, which the current reader rejects during the normal installer version check.

A format 3 file without a `[mermaid]` table needs only the format version edit. If you are starting from format 2, apply the [preview selector migration](mvss-v3-upgrade.md) as well.

## Retired Mermaid fields

| Area | Remove from `[mermaid]` |
| --- | --- |
| General diagram colors | `tertiary_color`, `edge_label_background` |
| Sequence diagrams | `sequence_note_border`, `sequence_activation_fill`, `sequence_activation_border` |
| Git graphs | `git_inv_colors`, `git_branch_label_colors`, `git_commit_label_color`, `git_commit_label_background`, `git_tag_label_color`, `git_tag_label_background`, `git_tag_label_border` |
| Pie text | `pie_title_text_size`, `pie_title_text_color`, `pie_section_text_size`, `pie_section_text_color`, `pie_legend_text_size`, `pie_legend_text_color` |
| Pie appearance | `pie_stroke_color`, `pie_stroke_width`, `pie_outer_stroke_width`, `pie_outer_stroke_color`, `pie_opacity` |

Pele uses shared palette colors for several parts of a diagram. In a sequence diagram, `sequence_actor_fill` colors both the participant box and the activation bar. `sequence_actor_border` also supplies the border for activation bars and notes. Adjust those shared settings when the previous theme relied on distinct colors.

The reader rejects older format versions and reports retired keys that are still present in a version 4 file. See the [stylesheet reference](stylesheets.md#diagrams) for the supported Mermaid settings.
