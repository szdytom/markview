# Replaying layout, highlighting and frames

Measured on 20–21 December 2026 from `34431369` on Linux x86-64. Each
implementation starts at the same revision. The commits are experiments in
local worktrees. The two fingerprint changes were also applied together in
a disposable checkout to expose interactions.

## Repeating a completed layout

The 40,000-line stress input is a 1.90 MB Markdown document with one large
code fence. After a complete layout, resolving the same options and document
again took 939.11 µs in the baseline. A sealed block already identifies the
source and language. The active immutable stylesheet already has a stable
layout fingerprint while the engine holds its allocation. Reusing both
removed two independent scans on this path.

| Enabled on the 40,000-line stress input | Repeated layout | Speedup | Four paired ratios |
| --- | ---: | ---: | ---: |
| Baseline | 939.11 µs | 1.00× | — |
| Code identity only | 76.78 µs | 12.23× | 12.08–12.67× |
| Stylesheet only | 863.42 µs | 1.09× | 1.07–1.10× |
| Both | 6.12 µs | 153.56× | 149.50–157.09× |

Parsing and reaching the first viewport took 1,296 ms before and 1,294 ms
after the two changes. The first viewport required the full code block.
Peak process memory was about 334 MiB in both cases. The saved 0.93 ms on
a repeated pass cannot explain the roughly 1.29 s opening time.

Across the separate 16-document set, the geometric mean for repeated
layout was 1.15× for code identity, 2.20× for stylesheet reuse and 3.66×
for the combination. All 16 combined results improved in every paired
round. The corresponding geometric mean for parsing plus full layout was
1.00×. The code identity still accounts for theme and per-line limits.
Anchors and embeds fall back to the source identity for deduplication.
The sheet change keeps one strong reference and rechecks font and limit
inputs every pass.

| Single worker, both enabled | Baseline µs | Combined µs | Repeated layout |
| --- | ---: | ---: | ---: |
| Ordinary prose | 122.36 | 49.24 | 2.48× |
| Math | 126.05 | 49.46 | 2.55× |
| CJK | 534.03 | 454.63 | 1.17× |
| Long code | 74.14 | 3.61 | 20.56× |
| README | 126.25 | 55.98 | 2.26× |
| 4,000 paragraphs | 3,441.48 | 3,196.70 | 1.08× |
| 10,000 log lines | 286.21 | 6.66 | 42.96× |

## Opening and completing a document

The synchronous highlighting experiment assigns each deduplicated task
to its first consuming block after the global budget decision. It runs
the task before computing that block's geometry key. With four workers,
the document containing many code fences reached the first viewport in
7.05 ms including parsing, down from 341.84 ms (48.52×, paired range
44.72–53.04×). Two documents with prose followed by code improved 11.44×
and 11.07×. For a single long fence it took 45.42 ms versus 44.47 ms.
The direct executor is used on hosts without a background thread pool.
The desktop worker queues highlighting asynchronously, so these figures
cannot be attributed to desktop opening.

An earlier prototype combined deferred highlighting with lazy equation
and footnote metadata. When the highlight budget dropped to zero, a reused
engine painted old colors while a new engine painted plain text. The
baseline and code identity implementation agreed with a new engine.
That prototype was discarded before timing. The isolated implementation
retains global metadata and budget handling, passes the reduced-budget
test and leaves background scheduling eager.

There is a throughput cost. For many code fences, parsing plus complete
layout increased from 385.07 to 429.85 ms on four workers. On one worker,
the first viewport took 313.98 versus 6.21 ms (50.60×), while completion
took 395.90 versus 416.83 ms. Across 16 inputs the single-worker first
viewport improved 1.99× geometrically, with full layout at 1.00×.

The paragraph experiment keeps the measured layout only when the line
covers the full text without inserting a hyphen. Reusing that result cut
parsing plus full layout of 4,000 short paragraphs from 360.27 to 280.29 ms
(1.29×). The CJK workload went from 9.20 to 8.20 ms. Unique long prose
went from 125.30 to 125.86 ms. The overall geometric mean was 1.04×. A
separate experiment skipped unnecessary hyphen measurements and cached
the last advance by style and size. Its overall gain was 1.02×, including
360.27 to 346.19 ms for short paragraphs. These small gains need to be
weighed against the maintenance cost of each path.

## Four logical CPUs and background highlighting

The line worker experiment shapes independent code lines in batches of up
to 256. Input order, tab expansion, line wrapping and paint application
remain deterministic in the coordinator. The baseline already has parallel
block layout. The candidate adds its own line pool under the same CPU
affinity, retaining extra shapers, stacks and temporary line buffers. The
batch cap bounds line count. A batch of very long lines can still be large.

| Background executor, parsing included | First viewport ms | Speedup | Settled ms | Speedup |
| --- | ---: | ---: | ---: | ---: |
| Ordinary | 2.85 → 2.90 | 0.98× | 3.83 → 3.89 | 0.98× |
| Long Rust fence | 7.83 → 5.36 | 1.46× | 64.42 → 57.42 | 1.12× |
| Many code fences | 3.13 → 3.47 | 0.90× | 298.85 → 308.86 | 0.97× |
| 1,000 log lines | 33.68 → 19.06 | 1.77× | 65.41 → 35.68 | 1.83× |
| 10,000 log lines | 343.11 → 233.21 | 1.47× | 689.10 → 514.68 | 1.34× |
| Mixed-script fence | 28.85 → 11.72 | 2.46× | 52.05 → 21.44 | 2.43× |
| README | 9.35 → 13.05 | 0.72× | 37.46 → 39.72 | 0.94× |

The first viewport improved 1.11× geometrically and completion 1.12×.
The mixed-script first viewport improved 2.12–3.00× across pairs. The
README varied from 0.61–1.40×, and the many-fence first viewport lost
in all four pairs. The background baseline reached the first viewport
of the many-fence document in only 3.13 ms. Most work was already
off the critical path. Fingerprint reuse alone improved the background
driver's repeated layout by 3.59× geometrically.

A large first code block still requires expanding and shaping its lines,
emitting glyphs, ranges and hit-testing geometry before publication.
Background highlighting can trigger a second layout. The 10,000-line
case spent about 346 ms beyond the baseline first viewport before it
settled. Separating paint invalidation from shape invalidation and allowing
partial publication inside a fence are the most promising remaining
experiments. They must preserve highlighting state across lines, stable
text ranges, bidi shaping, wrapping, navigation and cancellation.

## Frame completion on a software renderer

The mask sampler experiment uses nearest sampling for device-aligned mask
quads. Scaled preview viewports, images and color glyphs retain their
existing filtering. The bands experiment rejects groups of offscreen glyphs.
At scale 1, changing the sampler alone improved completed frames by 1.34×
geometrically across 11 documents. The smallest input speedup was 1.26×
and the largest was 1.40×. Bands alone improved the geometric mean by
1.04× and the 1,000-line log by 1.43×.

| Scale 1.25 | Baseline ms | Bands ms | Sampler ms | Both ms | Both speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| README | 11.17 | 11.19 | 8.39 | 8.40 | 1.33× |
| log-1000 | 18.63 | 13.22 | 14.72 | 9.55 | 1.95× |
| many-blocks-100k | 8.18 | 8.15 | 5.92 | 5.92 | 1.38× |
| unique-100k | 9.42 | 9.51 | 7.05 | 7.08 | 1.33× |
| images | 8.09 | 8.28 | 5.95 | 6.00 | 1.35× |
| code-10k | 11.58 | 11.74 | 8.27 | 8.23 | 1.41× |
| details-10k | 12.62 | 12.48 | 9.11 | 9.04 | 1.40× |
| long-code-10k | 14.57 | 13.65 | 10.65 | 9.76 | 1.49× |
| math-10k | 8.74 | 8.78 | 6.50 | 6.54 | 1.34× |
| ordinary-10k | 8.87 | 8.99 | 6.55 | 6.50 | 1.36× |
| text-cjk-100k | 8.78 | 8.84 | 6.46 | 6.48 | 1.36× |

At 125% scale, the respective geometric means were 1.03× for bands,
1.35× for the sampler, and 1.42× together. All 11 inputs improved in every
paired round with both enabled. The combined improvement on the log was
1.93–2.15× across pairs. These are Lavapipe timings on one logical CPU.
The render target was 960 × 720. The driver waited for GPU completion,
timed eight positions after one initial frame, then compared readbacks
outside frame timing. Performance on a discrete GPU remains unmeasured.

## Reproduction and scope

All branches below are independent children of `34431369`. Start in a
disposable worktree at the baseline. Apply one commit with `git cherry-pick`
and undo with `git revert`. The fingerprint combination applies code first.
The rendering combination applies bands first. The original five viewport
experiments remain separate.

| Local branch | Commit | Experiment |
| --- | --- | --- |
| perf-bands | `e2a4f216` | Skip groups of offscreen glyphs |
| perf-images | `730690f8` | Skip scans for absent images |
| perf-blocks | `7c2405fe` | Seek candidate link and image blocks |
| perf-rows | `67cd6658` | Seek eligible text rows |
| perf-stop | `2da472af` | Stop hit testing below the pointer |
| perf-codekey | `35b26734` | Reuse sealed code identity |
| perf-stylekey | `7dde47e0` | Reuse the current stylesheet fingerprint |
| perf-hyphen | `894ad0a6` | Reuse the last hyphen advance |
| perf-prose | `f1412277` | Reuse intact measured lines |
| perf-linework | `00ab6580` | Shape independent lines concurrently |
| perf-defer | `ebd6a8f7` | Delay synchronous syntax work |
| perf-raster | `382ed7d0` | Sample aligned masks at texel centers |

Apply the harness commit `0b7dc886` to a baseline or candidate to replay
inline highlighting. Run from the workspace root on Linux.

```sh
cargo build --locked --release -p markview-layout --features parallel --example layout_replay
taskset -c 2 target/release/examples/layout_replay 1 tests/fixtures/ordinary-10k.md README.md
```

The measurement bundle under `artifacts/frontier` in the original workspace
contains exact driver sources, patches, generated inputs, raw samples, input
and binary hashes, process order, and scripts for reanalysis. The standalone
harness is the same Rust source as the inline driver. The recorded runs
build it through a temporary measurement package with the same dependencies
for every implementation.

* Host CPUs were Intel Xeon Gold 5315Y logical CPUs 2 or 2–5. All builds
  used Rust 1.100.0, locked dependencies and release settings. One process
  ran at a time after compilation. Four rounds used the original, reversed,
  rotated and reversed rotated build orders. Each ratio divides medians of
  process medians. The small sample sizes make close ratios inconclusive.
* The core set contains six repository fixtures, the README, image markup,
  unique prose, many short blocks, many fences, two log sizes, forward
  references, nested duplicate code and mixed scripts. Inputs run in the
  same order. Each layout uses a fresh engine and subset fonts. Global
  library caches may warm within a process. The 40,000-line case runs
  separately. Image examples use markup without remote downloads.
* Opening includes parsing to the first progressive callback covering 1,098
  layout units or completion. It excludes I/O, application startup, display
  and GPU work. The background driver waits for highlight completion and
  lays out the document again if necessary before timing settled output. The cached metric
  averages ten subsequent calls with identical inputs. Each layout driver
  asserts the initial settled digest matches the final cached digest.
* The digest includes text, glyph IDs and paints, positions, cluster ranges,
  direction and geometry. Render digests also cover pointer queries and
  nine RGBA readbacks. Extra baseline processes characterize existing
  cross-process differences. They never contribute timings. Matching an
  observed baseline digest is a regression check with limited coverage.
  It cannot establish equivalence for every document or font.

All 1,220 timed document replays across seven groups had output digests
observed in the corresponding baseline. Additional controls reproduced
differences in the late-reference and nested-code inputs. A separate
200% scale check matched all 44 input/build combinations against baseline
readbacks. Its timings are excluded. The original five optimizations and
the seven new ones each passed the 27 local checks including compilation,
Clippy, icons and fuzz-target compilation. Fuzz-target compilation exercises
the build, without running a fuzz campaign.
