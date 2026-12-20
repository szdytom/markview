# Viewport ablation, 2026-12-20

This follow-up separates the five changes in the
[combined experiment](viewport-performance.md). All worktrees share
`34431369c4a588d714ce5499cb0bdfac4d23aca9`. Their combined production
sources matched the original candidate byte for byte.

| Local branch and worktree suffix | Independent change | Layout library and new integration tests passed |
| --- | --- | ---: |
| `perf-bands` | Reject offscreen groups of glyphs before decoding them | 528 + 1 |
| `perf-images` | Skip image scans in buffers with no direct images | 528 + 2 |
| `perf-blocks` | Seek to candidate blocks for links and images | 529 + 0 |
| `perf-rows` | Seek to candidate text rows in eligible blocks | 529 + 1 |
| `perf-stop` | End text lookup when the next block starts below the pointer | 528 + 1 |

The [follow-up report](layout-frontier.md) lists the standalone commits.
The local evidence bundle at `artifacts/ablation/evidence.zip` preserves
the measured versions and their tests. Each of the 31 nonempty subsets has a standalone patch
against the common revision. Five further patches each remove one feature
from the split set. Every patch was applied and reversed, with file contents
compared in both directions. Only the 13 subsets specified below and the
baseline were benchmarked.

For example, from this checkout, try just the two long-block lookup changes
in a new worktree, then undo them.

```sh
D=$PWD/artifacts/ablation
git worktree add --detach ../mv-eval "$(cat "$D/head")"
git -C ../mv-eval apply "$D/sets/images+rows.patch"
git -C ../mv-eval apply -R "$D/sets/images+rows.patch"
```

The bundle README includes the full-set removal commands and replay recipe.
Use `original.patch` for the combined source tree and `sets/all.patch` for
the split tree. Their additional test files differ.

## Method

The same release driver and locked dependencies ran in every process.
The driver loads the repository test font directory with system discovery
disabled, uses the direct executor, and reuses the renderer across the same
ordered inputs. It clears the document cache before each layout. No external
image fetch or decode, native UI dispatch, compositor or application startup
is timed. The host was a Xeon Gold 5315Y with the schedutil governor, Rust
1.100.0 and single-threaded Lavapipe. All processes ran serially on logical
CPU 2 after the builds and tests finished.

Four groups each ran the baseline, full set, five singletons, five
leave-one-out builds and two pairs. The second group reversed the first.
The third rotated the first by seven positions and the fourth reversed
the third. Each of 56 processes loaded the same 11 files. No sample was
discarded. The reported time is the median of four process medians.
The effect of adding one change is baseline time divided by its solo time.
The cost of removing it is time without it divided by full-set time.
These ratios need not multiply.

- Hover uses three batches of 512 points, every eighth point from the
  4,096-point path across 64 viewports. Each batch reports mean time per
  call. This sampling, font setup and CPU affinity differ from the earlier
  experiment. Compare only within this run.
- A layout time covers one call after parsing. Rendering uses nine positions
  at 960 × 720 and scale 1, timing the last eight. Submission stops on return
  from `render`. Completed frame includes the wait. Readback is untimed.
  One prewarm call follows each readback with a 60-second budget.
- The separate 40,000-line stress run keeps the same rendering procedure
  and four groups for baseline, bands, all except bands, and all. Its eight
  pointer probes are excluded from hover conclusions.

## Which changes matter

| Change | Workload and phase | Baseline / solo | Without / full | Range of four paired without / full ratios |
| --- | --- | ---: | ---: | ---: |
| Bands | 1,000 log lines, completed frame | 1.43× | 1.43× | 1.42–1.46× |
| Images | Long code, hover | 3.24× | 287.61× | 270.11–297.53× |
| Blocks | 4,000 paragraphs, hover | 6.63× | 23.13× | 22.83–23.36× |
| Rows | Long code, hover | 1.43× | 118.95× | 110.18–127.42× |
| Stop | 4,000 paragraphs, hover | 1.08× | 3.02× | 2.98–3.04× |

On long code the old hover took 231.66 µs. Skipping image scans alone left
71.41 µs of work. The row index alone left 161.64 µs. Together they took
0.554 µs. Each eliminates a different scan over the same large block.
The full version took 0.567 µs. The small difference between those last
two numbers is not enough to rank them.

A separate four-group check replayed all 4,096 original points on long
code alone. Hover took 227.786 µs on baseline, 72.183 µs for images,
161.399 µs for rows, 0.540 µs for both and 0.560 µs for all changes.
The full version was 406.84× faster. All 20 processes returned the same
digest. This confirms the effect persists on the denser trajectory.

On 4,000 paragraphs, block lookup alone reduced hover from 30.65 to 4.62 µs.
Combining it with the early stop took 2.31 µs. Adding the other three
changes brought it to 1.15 µs. For the same input the images and rows pair
alone still took 29.60 µs. Different block sizes expose different costs.

On the 1,000-line log, bands alone reduced frame time from 16.92 to 11.81 ms.
Removing them from the full set raised it from 11.77 to 16.83 ms. Skipping
image scans also reduced prewarm cost when bands were active. Removing the
image change raised prewarm from 0.69 to 1.42 ms. Removing bands raised it
to 10.52 ms. These separate timings must not be added to the completed frame.

## Coverage and limits

| Input | Hover before → full (µs) | Hover ratio | Layout before → full (ms) | Completed frame before → full (ms) |
| --- | ---: | ---: | ---: | ---: |
| Ordinary | 3.549 → 0.550 | 6.46× | 2.85 → 2.81 | 8.21 → 8.12 |
| Code | 3.917 → 0.448 | 8.75× | 64.07 → 63.36 | 10.39 → 10.32 |
| Long code | 231.657 → 0.567 | 408.78× | 40.66 → 39.84 | 13.15 → 12.21 |
| Math | 3.500 → 0.559 | 6.26× | 2.66 → 2.66 | 8.05 → 8.04 |
| CJK | 6.302 → 0.654 | 9.64× | 7.19 → 7.13 | 8.01 → 8.01 |
| Disclosures | 4.360 → 2.522 | 1.73× | 3.43 → 3.47 | 11.12 → 11.06 |
| Image markup | 2.286 → 1.596 | 1.43× | 4.76 → 4.81 | 7.42 → 7.33 |
| README | 5.104 → 1.362 | 3.75× | 49.35 → 49.14 | 9.53 → 9.44 |
| Unique prose | 7.306 → 1.012 | 7.22× | 124.21 → 123.03 | 8.86 → 8.85 |
| 4,000 paragraphs | 30.651 → 1.146 | 26.75× | 360.05 → 357.18 | 7.39 → 7.50 |
| 1,000 log lines | 607.969 → 0.553 | 1099.26× | 31.22 → 31.25 | 16.92 → 11.77 |

Layout times moved between −2.02% and +1.03%. The many-paragraph frame
grew by 1.46%. Four samples per layout do not resolve changes this small.
The full set leaves 357 ms in layout for 4,000 paragraphs. Faster pointer
queries do little for that initial wait. Full application results and the
unresolved peak memory measurement remain in the earlier report.

## Large-block rendering control

| 40,000 log lines | Baseline (ms) | Bands only | Without bands | All |
| --- | ---: | ---: | ---: | ---: |
| Layout | 1,287.17 | 1,292.45 | 1,297.91 | 1,294.06 |
| Submission | 220.24 | 4.18 | 218.46 | 3.92 |
| Completed frame | 229.33 | 12.18 | 226.78 | 12.03 |
| Prewarm | 461.17 | 33.95 | 429.20 | 0.74 |

Bands alone account for most of the 19.06× frame improvement. The paired
cost of dropping bands was 18.53–19.03× for completed frames, while the
submission ratio varied from 52.80 to 232.13×. A single prewarm call became
620.55× faster with all changes. This measures the work of preparing nearby
views after readback, separately from painting the visible frame. All 16
processes returned the same digest. The full block still takes about 1.29 s
to lay out.

## Checks

Each process hashes a layout summary, the debug representation of the
complete hover results and the RGBA bytes of all nine frames per input.
The code, long code, unique prose, many-paragraph and log fixtures each
had one digest across all 56 launches. Ordinary prose, math, CJK, disclosures
and image markup each had two. The README had four. Another 24 launches
of the baseline replayed the unchanged eight-file prefix. Across the
original and additional baseline launches, the baseline reproduced every
one of the 19 observed input/digest combinations. The source of the
cross-process variation remains unresolved. Matching digest sets cannot
prove equivalence for every document or isolate which component varied.

The single-change tests cover visible glyph order, image placement,
ordered and disordered row lookup, and block boundaries. For links, a new
test initially assumed that translating the bottom edge into document
coordinates and back preserved it exactly. The original code failed at
the same block 6 and y = 294.30002. The added test now compares against
the original local-coordinate scan at each edge and both adjacent
floating-point values on 128 blocks. No existing assertions or performance
thresholds were relaxed. The combined worktree retains its separate
full-scan comparison.
