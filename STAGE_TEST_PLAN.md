# STAGE_TEST_PLAN — runbook for the compile+test machine

Everything below can only be done where a Metal toolchain and a real GPU
exist. The dev machine verified all Rust gates (see PR #1 acceptance); this
runbook covers the rest. Work top to bottom; post results as a PR comment on
PR #1 using the section numbers.

## 1. Build

```
./build.sh
```

Expect: `build/Quake.app` produced, no compile errors, and the Metal shader
stage completing (`quake_rt.metallib` linked from `.air` files). The CI workflow (`.github/workflows/ci.yml`, macOS M1 runner) runs this build
on every push — but macOS runners are currently refused on the repo owner's
GitHub account (billing settings), so until that is flipped the CI job shows
as a skipped/error mark and steps 1-2 must be run by hand on this machine.
The Rust gates alone do NOT run in CI today: a Linux runner cannot compile
`quakecore` (its bindgen layer emits a different type set under Linux
libclang, and the layout-assert battery pins the Apple ABI), so the gates
stay Apple-only — exactly like the difftest oracle.

## 2. Rust gates (belt-and-suspenders; identical to CI)

```
cd rust
cargo test --workspace          # expect 133 passed / 0 failed
cargo test -p quakecore --features engine --lib   # subset: 50 passed
cargo test --test clparse_parity                  # subset: 1 passed (all ~20 cases)
```

## 3. Runtime smoke

Launch `build/Quake.app`. Expected console prints:
- `RT: argument buffer ready (<N> bytes)` — path-tracing pipeline built.
- MetalFX scaler lines when `metalfx_scale` is engaged.
- No Metal validation errors (run once with `MTL_SHADER_VALIDATION=1` and
  once with `METAL_DEVICE_WRAPPER_TYPE=1` if available).

## 4. Half-res GI A/B (`r_rt_gi_halfres`) — the main new lever

Methodology: interleaved A/B (drift-proof), not single runs. `r_gpuprofile 1`
prints 60-frame GPU averages.

| run | cvars | what to record |
|-----|-------|----------------|
| A1  | `r_rt_gi_halfres 0`, `rtQuality` preset giving `rtQuality 2` | fps avg over >= 60 frames, static scene |
| B1  | `r_rt_gi_halfres 1`, same preset | same |
| A2/B2 | repeat once (interleave: A,B,A,B) | medians |
| A4/B4 | `rtQuality 4` preset (2-bounce regime) | same — biggest expected delta |

Scene notes: pick a scene with indoor geometry (bounces matter); note the
expected win is on the GI term only (4x fewer bounce rays), so the end-to-end
gain shrinks as rtQuality drops (rtQuality < 2 has no GI at all — the cvar is
a no-op there, which is itself a good sanity check).

Visual parity: with the scene paused (or a fixed timedemo tick), capture
frames with `r_cappath`/`r_capframe` for A and B. Half-res GI is NOT
pixel-identical to inline GI (different RNG stream + bilinear reconstruct);
judge: no visible banding/seams at quad boundaries, sky pixels identical,
overall brightness equivalent.

Failure mode to watch: if `r_rt_gi_halfres 1` silently renders like 0, the GI
library failed to build at runtime (by design the main pipeline survives) —
check the console for the library/function error.

## 5. Threadgroup shape A/B (`r_rt_tg`)

| run | cvars | what to record |
|-----|-------|----------------|
| auto | `r_rt_tg 0` | fps avg |
| 16 | `r_rt_tg 16` | fps avg |
| 8 | `r_rt_tg 8` | fps avg |

Expect the win (if any) where the pipeline is register-bound (ULTRA
rtQuality). Interleave the runs. If 8 regresses, the shape is too small to
hide intersector latency — that is a real result, record it.

## 6. Already-in-tree levers (quick sweep)

- `metalfx_scale` (settings file): 2.0 default; try 1.5 / 2.5 for the
  internal-res vs upscaler tradeoff.
- `r_svgf`: 0 / 1 / 2 (mode 2 = variance-aware) — fps and stability.
- Split-BLAS is default-on since 4be9a72; nothing to toggle, just confirm the
  refit console lines appear with moving entities.

## 7. Report back

Post to PR #1: build result (or link to the CI run), the A/B medians per
section, and the visual-parity verdict. Any regression = do not merge further
perf commits until triaged; everything defaults OFF so a revert is a cvar
reset, not a rebuild.
