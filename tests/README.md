# Quake Rusted Metal tests

Run commands from the repository root on Apple Silicon. Use Python 3 for
the Python scripts. Build with `STRICT_BUILD=1 ./build.sh` before tests
that launch the app. Those scripts require your own `id1/pak0.pak`.

## Choose a check

| Change | Command | What to inspect |
| --- | --- | --- |
| Engine behavior | `(cd rust && cargo test --workspace --release)` | Per-suite comparisons and unit tests |
| App-only Rust code | `(cd rust && cargo test -p quakecore --features engine --lib)` | Engine feature tests |
| Native settings, addresses or audio buffers | `./tests/run.sh` | Three native suites |
| Server physics | `./tests/verify_sim.sh` | Exact state hash agreement |
| Mixer or spatial sound | `python3 tests/verify_audio.py` | Effective volume, nonzero frames and event completions |
| Map transitions or failed loads | `python3 tests/verify_loading.py` | Ordered log markers, plaque and post-load frames |
| Renderer throughput | `python3 tests/benchmark.py ultra --offscreen` | FPS, pacing, completed RT passes and errors |
| Window pacing | `python3 tests/benchmark.py high-res` | Completed frames including presentation waits |

The audio, loading and real-time FPS scripts create temporary game
directories. The simulation and classic timedemo scripts use the checkout
and write results under `/tmp/`. Run benchmarks individually to avoid
resource contention. See the [recorded results](../STAGE_TEST_PLAN.md)
for the configurations already exercised.

## Native checks

`./tests/run.sh` links each check to the native sources it exercises.

- `test_settings.cpp` — round-trip `MQ_SaveSettings` / `MQ_LoadSettings`
  for the persisted settings, including defaults and round trips.
- `test_addr.cpp` — `UDP_AddrCompare` semantics against reference BSD
  sockaddr_in values.
- `test_ringbuffer.cpp` — `CircleBuffer` producer/consumer correctness
  under contention, including full DMA laps, clock resets, wraparound,
  underruns, and a multi-million-frame concurrent SPSC hand-off.

## Audio playback on macOS

Run `python3 tests/verify_audio.py` after building the app. The test uses
the local `id1/pak0.pak`, temporary settings, and a working default audio
device. It plays demo1 three times with spatial audio, mute, and a console
volume override. Each run checks the effective volume, the number of nonzero
frames delivered to Core Audio, and PHASE event completion. These counters
cannot verify the sound coming from the speakers.

Use `MQ_AUDIO_TRACE=1` when launching the binary to print the counters
at shutdown. The game reads saved launcher levels after `config.cfg`.
Commands in `autoexec.cfg` and command-line overrides take precedence.

## verify-sim — the parallel-sim byte-exact gate

```sh
./tests/verify_sim.sh            # e1m1, 600 frames, 800 gibs
./tests/verify_sim.sh e1m2 900 1500
```

Runs the same scripted headless (`-dedicated`) scenario twice — `sv_parallel 0`
and `sv_parallel 1` — with a fixed timestep (`host_framerate`), the
deterministic statehash harness (`sv_statehash 1` isolates server randomness
into `SV_RNG`), a fixed-seed `gibstorm` spawn so the parallel path is actually
exercised, and `sv_simframes` for self-termination. The per-frame `STATEHASH`
streams must diff empty: parallelism must not change observable results
([PIVOT.md](../PIVOT.md)). On divergence, rerun with `+sv_statehash 2` for the
per-entity `EDUMP` that pinpoints the first diverging edict.

## Metal frame rates

Build the app first and put your own `pak0.pak` in `id1/`. Run from the repository root.

```sh
python3 tests/benchmark.py high-res
python3 tests/benchmark.py ultra --offscreen
python3 tests/benchmark.py medium --offscreen --runs 1
python3 tests/benchmark.py low --offscreen
```

| Profile | Internal resolution | RT quality | MetalFX | SVGF |
| --- | --- | --- | --- | --- |
| high-res | 1264×948 | 4 | temporal | 0 |
| ultra | 960×720 | 4 | temporal | 2 |
| medium | 640×480 | 2 | off | 0 |
| low | 320×240 | 1 | off | 0 |

The script creates a temporary game directory for each trial, links the
same pack and bypasses saved launcher overrides. It requests Core Audio at
volume 0.522, split BLAS, ReSTIR off, VSync off and no host frame cap.
`--binary` selects another compatible `-mqbench` executable for comparisons.
Check the printed target and internal texture sizes before comparing machines.

The engine plays `demo1` at normal speed, waits one second after sign-on,
then measures eight seconds of GPU completions. The summary gives the median
of the run averages and the best rolling second. Pacing uses GPU completion
timestamps. The p99 interval highlights long gaps between frames. A run fails
on a process error, a settings mismatch, missing RT passes or GPU errors.

For a second compatible checkout, use the same profile and point the
script at its executable. Replace the path below with your local build.

```sh
python3 tests/benchmark.py ultra --offscreen --runs 3 \
  --binary ../Metal-Quake/build/Quake.app/Contents/MacOS/Quake
```

Check the output target, internal resolution and active modes in both logs.
The [published run data](../docs/benchmarks/m4-max-33da1b0.csv) and
[aggregation method](../STAGE_TEST_PLAN.md#reading-the-benchmark-data)
show how to compare the runs.

Use the default windowed mode for presentation. Keep the window visible.
`--offscreen` renders to private textures of the same output size. It
measures throughput without waiting for a drawable or presenting to a display.
Leave validation and screenshot capture off for performance comparisons.

### Classic timedemo

```sh
./tests/bench_timedemo.sh 3 demo1
MQ_BENCH_ARGS="+r_rt_split_blas 0" ./tests/bench_timedemo.sh 5 demo1
```

This script requests fullscreen and reports the mean, range and standard
deviation in FPS. Results are saved under `/tmp/mq_bench_timedemo/`.
Classic `timedemo` advances demo messages as quickly as possible. Its
`-benchstats` peak covers 60 consecutive host frames. Use `-mqbench` for
the GPU comparisons above.

## Loading and screenshots

```sh
METAL_DEVICE_WRAPPER_TYPE=1 python3 tests/verify_loading.py
```

This opens two game sessions with temporary game directories. The first
loads `start`, `e1m1` and `e1m2`. The second interrupts a reconnect with
a missing demo. Both must resume drawing, complete sign-on and finish
`demo1`. Each session saves a log and PNGs under `build/`. Review the
`-loading.png` captures alongside the following numbered frames. The
recovery run should show the console error before returning to gameplay.
The script checks for nonempty files at specific frames. Inspect the images
to confirm what was drawn. If the scripted waits change, update the expected
frame numbers. Avoid hyphens in `+exec` filenames because the classic
command-line parser treats a hyphen as the start of a launch flag.

For a short manual capture, run

```sh
mkdir -p build/screenshots
MQ_CAPTURE_DIR="$PWD/build/screenshots" build/Quake.app/Contents/MacOS/Quake \
  -basedir . -nocdaudio -timedemoexit +timedemo demo1
```

The capture hook copies the composited Metal drawable with the HUD every
240 host frames and on loading plaques. It writes full-size PNGs until exit.
Use a fresh directory to avoid overwriting earlier captures.

## Rust differential harness

```sh
(cd rust && cargo test --workspace --release)
(cd rust && cargo test -p quakecore --features engine --lib)
```

The [differential tests](../rust/difftest) exercise Rust implementations
alongside frozen C code with identical inputs. Engine-feature tests also
cover integration logic omitted from the default library build.

Some tests use the local pack when present. For example,
[pr_edict_validate.rs](../rust/difftest/tests/pr_edict_validate.rs)
loads `progs.dat` from the pack. Check the test setup before assuming
that a CI run without game data exercised the same inputs as a local run.
The [workflow](../.github/workflows/ci.yml) runs the workspace tests and
Clippy separately from the app build. The native and runtime checks above
are local checks.
