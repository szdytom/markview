# Viewport performance, 2026-12-20

The target was a 100× reduction in reader latency. The baseline was
`4ad33d8317aa488d9f9347d6c4677e96eacee046`. Android-only changes up to
`34431369` landed during the experiment. The candidate adds the layout and
renderer changes in this patch. Both sides used the locked dependencies,
Rust 1.100.0 and the repository release profile with diagnostics enabled.
The host was an eight-core Xeon Gold 5315Y running NixOS, with the schedutil
governor. Lavapipe used LLVM 21.1.8 and one software raster thread.
These timings exclude compositor presentation. They cannot predict hardware
GPU latency or native window startup.

## Experiment

Preserve each binary before switching revisions. Copy the two new example
sources to the baseline too. Build the application and examples separately.

```sh
cargo build --locked --release --features diagnostics
cargo build --locked --release --features diagnostics --example hover_bench --example scroll_bench
python3 scripts/generate_stress_fixtures.py --output-dir artifacts/speed100
```

Both examples take one or more paths. Use the same input order in each process.
For the paired samples pin processes to CPUs 2–5, alternate AB/BA across four
groups, and use the median of the four process medians. The files in
`artifacts/speed100` include the scripts, inputs, binary hashes, raw timings,
pixel digests and test logs from the run. The ordinary fixtures include prose,
math, code, long code, CJK, disclosures, emoji, images, the README and the
changelog. The stress set includes unique paragraphs and 4,000 short blocks.
The scroll set adds 300 code blocks, a collection of Rust source files and
single fenced request logs of increasing length.

- `hover_bench` replays 4,096 points spread across 64 viewports and checks
  the digest of the full hover result. Each of seven batches reports mean
  nanoseconds per call to `DocumentInteraction::hover`. This excludes host
  controls, event dispatch and repainting.
- `scroll_bench` lays out each file and settles highlighting first. It renders
  17 evenly spaced 960 × 720 viewports at scale 1. The first warms the
  renderer. The other 16 contribute submission and completed-frame times.
  All frames are read back and hashed outside the timer. These two examples
  use layout defaults without a resource loader. The separate application
  benchmark includes local image preparation.
- `scripts/compare_performance.py` runs the existing six-file application
  suite. We used four groups and 12 iterations per phase, followed by an
  A/A control using the same baseline on both sides. This short run has
  much less tail resolution than the normal 100-iteration release check.

## Why the work scales differently

The renderer previously expanded every command of each intersecting block
twice, once to stage it and again to paint it. Long buffers now carry
12 bytes of baseline bounds and maximum size per 256 commands plus buffer
metadata. The renderer skips a group only when every glyph would fail its
existing vertical clip test. Mixed groups and displaced footnote markers
retain the original path. Group checks still grow with block length.

Link and image queries now seek to the first possible block. Packed buffers
record whether a direct image is present. Ordered, uniform-height text can
use two binary searches on rows followed by two on cluster indices. The
original rectangle tests decide hits. Clipped or displaced text, varying
heights and unordered clusters retain the full scan.

## Paired results

The two examples used a Fontconfig inventory restricted to the 16 repository
test faces. The application benchmark used system fonts. The table reports
medians. The frame columns include software GPU completion. A dash means
the phase was not sampled for that file.

| Input | Hover before → after (µs) | Hover speedup | Frame before → after (ms) |
| --- | ---: | ---: | ---: |
| Ordinary 10 KiB | 3.84 → 0.61 | 6.34× | 21.80 → 22.17 |
| Code 10 KiB | 3.86 → 0.49 | 7.90× | 26.25 → 25.35 |
| Long code 10 KiB | 136.66 → 0.64 | 214.14× | 37.70 → 28.57 |
| CJK 100 KiB | 6.27 → 0.74 | 8.45× | 26.27 → 11.67 |
| 4,000 short paragraphs | 33.17 → 0.89 | 37.17× | 19.78 → 10.22 |
| Rust source collection | — | — | 49.29 → 30.45 |
| 1,000 log lines | — | — | 63.62 → 15.18 |
| 10,000 log lines | — | — | 93.32 → 15.04 |
| 40,000 log lines | — | — | 260.51 → 23.95 |

The 40,000-line block reduced CPU preparation and submission from 229.28
to 1.29 ms (177×). Waiting for completion cuts that to 10.88×. The log
generator writes unique request URLs and durations in one fenced block.
This stresses a different case from the source collection, where each
file occupies its own fence. The CPU governor moved cores between 800 MHz
and 3.2 GHz during these runs. Even short pages without large buffers
showed large swings. Treat their frame differences as noisy.

## Other experiments and limits

The original `parallel_bench` on the baseline measured geometry with
1, 4 and 8 workers, then in reverse order. Each process ran four iterations.
Medians for complete uncached passes after the initial iteration on 400 KiB
of distinct paragraphs were 546, 228 and 85 ms. The first viewport took
3.73 ms with one worker and 3.77 ms with eight. Workers start after that
prefix. For 100 KiB of repetitive CJK the corresponding complete times
were 7.87, 8.16 and 7.76 ms. Native readers already use this option.
The result does not add a second speedup to the patch.

In a separate profiled baseline run, parsing 100 KiB of distinct paragraphs
took 0.96 ms, layout 151.44 ms and completed rendering 38.72 ms.
Even eliminating layout would leave about 40 ms of a roughly 191 ms open.
The profile attributed 48.7 ms to shaping builds. Spans overlap. Cutting
Markdown into independent slices would miss later reference definitions
and open containers. Using paragraph glyphs unchanged at line boundaries
can change joining and ligatures. Neither shortcut was used.

## Equivalence

The fixed Linux rendering container passed both suites. Direct application
exports using explicit repository fonts and no system discovery matched
byte for byte for nine files at scales 1.25 and 2. These included CJK,
emoji, images and the 1,000-line log. The subset fonts do not cover every
character. With system discovery, the baseline alone produced several
different emoji exports. Fontconfig restricted to the test directory still
gave multiple outputs in fresh processes. Of the 289 file/viewport pairs
in the four main runs, 107 varied within each version. Across all four
processes per side, the sets of pixel hashes agreed at every position.
The per-run differences remain in the raw data.

A separate stress run used two alternating pairs on a 7.4 MiB block of
160,000 log lines. All 34 paired frames matched. Submission fell from
883.11 to 2.21 ms (399×), and completed frames from 914.44 to 29.12 ms
(31.4×). Opening and laying out this file still requires processing the
whole block. This is a scaling test, far outside the ordinary 10 KiB set.

## Application results

The four-CPU run exceeded the 5% threshold on 14 of 48 checks, including
cached code P95 (+49.89%) and full long-code P50 (+29.62%). A/A exceeded
it on one check. The baseline's long-code full P50 moved from 26.99 ms
in A/B to 43.31 and 44.44 ms in A/A. Within the A/B run the unchanged
Markdown parser averaged between 0.27 ms and 1.02 ms across processes
for the same math file in the cached phase. No samples were removed.

An independent one-core scroll check restricted both submission and
Lavapipe to CPU 2. Four groups confirmed smaller completed-frame gains
for long code (13.20 → 12.37 ms), 1,000 log lines (17.19 → 12.02 ms)
and 10,000 log lines (65.67 → 12.04 ms). Ordinary text, short code,
unique prose and many short blocks were all within 1%. The two affinity
settings describe different scheduling conditions and are kept separate.

Eleven of twelve hover files agreed in all four pairs. The README differed
in one pair. Ten more launches per side reproduced both README digests
on each build. A separate same-layout test compared 4,096 pointer queries
per file on the README, long code and disclosures against a full scan.
All matched. It also checks link identities and image titles.

We repeated the six-file application run with affinity restricted to CPU 2.
The table uses milliseconds for the medians of the four process groups.
First open excludes renderer initialization. Full and cached columns
include reading, parsing and a completed offscreen frame.

| File | First open before → after | Full P50 before → after | Cached P50 before → after |
| --- | ---: | ---: | ---: |
| Ordinary | 41.08 → 43.08 | 12.27 → 12.55 | 9.49 → 9.90 |
| Math | 39.75 → 39.98 | 11.42 → 11.33 | 8.98 → 9.07 |
| Code | 83.48 → 84.07 | 21.81 → 21.81 | 11.54 → 11.52 |
| Long code | 94.65 → 90.11 | 24.00 → 23.05 | 14.02 → 13.04 |
| Local images | 67.14 → 72.10 | 12.35 → 12.27 | 8.56 → 8.53 |
| Emoji | 116.69 → 101.36 | 8.02 → 7.96 | 6.47 → 6.46 |

Two of 48 checks crossed the 5% threshold on one core, image first open
(+7.39%) and emoji cached P95 (+10.37%). The one-core A/A run crossed
five times, including image first open (+6.23%). Neither setting cleared
the repository's performance gate. The evidence supports a narrower
claim for pointer queries and scrolling within long blocks.

A separate six-group, 100-iteration run on CPU 2 revisited both flagged
files. Image first open changed by +0.96% and emoji cached P95 by
−0.07%. Emoji peak RSS rose from 153.39 to 163.70 MB (+6.73%), while
post-scroll RSS changed by −0.26%. The short one-core A/A control had
shown an 8.06% peak RSS increase on the same file. The cause of this
peak difference remains unresolved. The original runs and the follow-up
use different sample counts and are reported separately.
