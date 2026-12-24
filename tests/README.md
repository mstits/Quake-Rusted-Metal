# Metal Quake Tests

Minimal test harness for the Metal Quake engine. Tests live as plain C
programs in this directory rather than a linked XCTest bundle, because
the engine itself is not a static library — it compiles into the
executable. Each test file declares its own `main()` and exercises a
narrow slice of engine behavior by linking against the same sources.

## Running

```sh
./tests/run.sh
```

## What's covered

- `test_settings.cpp` — round-trip `MQ_SaveSettings` / `MQ_LoadSettings`
  across every struct field, verifying defaults + persistence.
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

## bench-timedemo — repeatable fps measurement

```sh
./tests/bench_timedemo.sh                 # 3 runs each of demo1/2/3
./tests/bench_timedemo.sh 5 demo1         # 5 runs of demo1
MQ_BENCH_ARGS="+r_rt_split_blas 0" ./tests/bench_timedemo.sh   # A/B a cvar
```

Runs each demo N times through `timedemo` with `-timedemoexit` (the engine
quits when the result line prints, so sweeps run unattended) and reports
per-demo mean/min/max/stdev. **Fullscreen is forced** — windowed presents
go through the WindowServer compositor, which paces `nextDrawable` to the
panel's adaptive refresh (~100 Hz), so windowed timedemos read ~99 fps
regardless of engine cost. Compare means against the run-to-run spread;
GPU power states make single runs noisy. Per-run fps values land in
`/tmp/mq_bench_timedemo/<demo>.txt` for diffing across builds.

For the in-engine breakdown, run with `+r_gpuprofile 1` (BuildRTX phase
split + semaphore/drawable/encode/GPU times) or `+host_speeds 1`.

## Rust differential harness

The C→Rust port (see [`../PLAN.md`](../PLAN.md)) carries the project's largest test
surface under [`../rust/difftest`](../rust/difftest): **27 differential suites**
that compile a frozen copy of each ported module's original C (`cref/*_ref.c`, built
with `-ffp-contract=off`) alongside the Rust port, fuzz both, and assert
**bit-for-bit** equality on `.to_bits()`. The port is now ~95% done (~57 modules in
`rust/quakecore`; only 2 compiled core `.c` files remain), and a module's C is
retired from `build.sh` only once its suite is green. Run with:

```sh
cd rust && cargo test --release
```

## What's not covered

- Graphics / Metal pipeline — requires a live Metal device
- PHASE spatial audio — requires PHASE framework at runtime
- Game-loop / Host_Frame — requires mocked BSP data

Those would need the harness to pull in the whole `src/macos/` stack,
which we avoid to keep tests fast and hermetic.
