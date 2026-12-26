# Branch integration and validation

## What reached main

Both GitHub branches reached `main` through [merge 4d37d5c](https://github.com/mstits/Quake-Rusted-Metal/commit/4d37d5c).
The GPU branch was already an ancestor of the audit branch at merge time.

| Branch | Integrated tip | Changes |
| --- | --- | --- |
| `perf-gpu-levers` | [b4f09ce](https://github.com/mstits/Quake-Rusted-Metal/commit/b4f09ce) | Adaptive work distribution, optional half-resolution GI and RT threadgroup sizing |
| `audit-fixes-dharness1-5` | [0d8eca9](https://github.com/mstits/Quake-Rusted-Metal/commit/0d8eca9) | Audit fixes, differential tests, the GPU work and CI changes |

The local archive `local-history` at `0b0fc6f` has the same Git tree as
the initial repository snapshot `b3596db`. Its separate commit history stays
local. Both remote branches were deleted after verifying that their tips
were ancestors of `main`. The commit links above preserve the references.

To check for new work from the repository root, run

```sh
git fetch --prune origin
git branch -r --no-merged origin/main
```

An empty list means every fetched remote branch tip is reachable from
`origin/main`. Compare against the remote main branch so an unpushed
local merge cannot mask missing work.

## Verification record

The [stability pass](https://github.com/mstits/Quake-Rusted-Metal/commit/33da1b0)
added failed-load recovery, per-frame Metal argument buffers, shader cache
replacement and reproducible GPU benchmarks. The earlier [audio changes](https://github.com/mstits/Quake-Rusted-Metal/commit/3556168)
restored volume handling and fixed DMA wraparound.

Local checks on an M4 Max used the user's game data.

| Check | Result |
| --- | --- |
| Strict app build and signature verification | Passed |
| Rust workspace | 133 passed in debug and 133 in release |
| Engine library and native checks | 51 Rust tests and three native suites passed |
| Serial and parallel simulation | 600 matching frames with 800 gibs |
| Audio | Spatial playback, mute and console override passed. Playback counters cannot confirm speaker output. |
| Metal validation | Loaded `start`, `e1m1`, `e1m2` and `demo1`. A missing demo during reconnect cleared the plaque and the next map loaded. |
| GPU comparison | 18 runs across both builds with zero reported GPU errors. See [measurements and settings](README.md#performance). |
| Clippy | Completed with warnings |

The failed-demo test covers one reproducible way to leave the plaque on
screen. The cause of the originally reported hang remains unconfirmed.
The optional GI and threadgroup experiments below use separate settings
and have no claimed speedup in these results.

### Reading the benchmark data

The [M4 Max CSV](docs/benchmarks/m4-max-33da1b0.csv) records the tests
of Rust build `33da1b0` and Metal-Quake `c9af3c5`. The CSV retains the
original `Quake-Rust-Metal` build label. Each row is one eight-second
sample following warm-up. `high-res` used a window. `ultra` and `low`
rendered offscreen. All runs used a 2560×1920 target.

Group the rows by profile and build. The README uses the median of the
three `mean_fps` values and the maximum of the three `peak_1s_fps` values.
`median_ms` and `p99_ms` describe intervals between GPU completions
inside that run. A higher p99 means longer gaps at the slow end.
See the [profile definitions](tests/README.md#metal-frame-rates)
before repeating the comparison.

## 1. Build

```sh
STRICT_BUILD=1 ./build.sh
codesign --verify --deep --strict build/Quake.app
```

The [CI workflow](.github/workflows/ci.yml) schedules Rust checks and the
app build on macOS. Check both jobs individually. The app build allows
failure, and a canceled job provides no test result.

## 2. Rust and native tests

```sh
(cd rust && cargo test --workspace)
(cd rust && cargo test --workspace --release)
(cd rust && cargo test -p quakecore --features engine --lib)
(cd rust && cargo clippy --workspace --all-features)
./tests/run.sh
```

## 3. Runtime checks

Supply `id1/pak0.pak` and run these checks on a Mac with Metal and a
working audio output. See [tests/README.md](tests/README.md) for details.

```sh
./tests/verify_sim.sh
python3 tests/verify_audio.py
METAL_DEVICE_WRAPPER_TYPE=1 python3 tests/verify_loading.py
```

## 4. Half-resolution GI comparison (`r_rt_gi_halfres`)

Use the same indoor scene, resolution and RT quality for each pair of runs.
Set `r_gpuprofile 1` to collect 60-frame averages. Alternate between
`r_rt_gi_halfres 0` and `r_rt_gi_halfres 1` and compare the medians at
quality 2 and again at quality 4. Quality 1 has no diffuse bounce.

The half-resolution pass traces one bounce sample per 2×2 group. Compare
captures at a fixed viewpoint for seams, brightness shifts and changes
in sky pixels. Check the console for pipeline errors if the separate pass
does not activate.

## 5. Threadgroup comparison (`r_rt_tg`)

Compare automatic sizing (`0`) with square groups of `8`, `16` and `32`
threads per side. Keep the scene, quality and GI mode fixed. Requests
above the pipeline's thread limit fall back to automatic sizing.

## 6. Other rendering controls

Change one setting per comparison. Record the internal resolution printed
by the engine when adjusting `metalfx_scale`. Compare `r_svgf` modes 0, 1
and 2 at that resolution. For moving entities, compare `r_rt_split_blas 1`
(the default) with `r_rt_split_blas 0` and record acceleration structure
build time.

## 7. Record results

Record the commit, chip, output and internal resolutions, quality settings,
display mode, run count, median FPS and one-second peak. Keep visual
comparisons separate from speed measurements. Screenshot readback and
Metal validation can affect timings.
