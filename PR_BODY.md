# Audit branch integration notes

The changes from [264cfa7](https://github.com/mstits/Quake-Rusted-Metal/commit/264cfa7)
reached `main` through [4d37d5c](https://github.com/mstits/Quake-Rusted-Metal/commit/4d37d5c)
along with the GPU changes. The remote topic branches were deleted after
their commit ancestry was verified. See [integration and validation](STAGE_TEST_PLAN.md)
for the resulting build. The original review text below records the
scope and results available before integration.

## Historical record

Branch: `audit-fixes-dharness1-5` at commit 264cfa73bbbd469e4202b32377b73a95af62dbc8 (50 files changed, 9459 insertions, 229 deletions vs main d4ff91b).

## What this PR contains

1. **Adversarial audit remediation.** ~110 findings across the Rust engine port and the macOS/Metal shell triaged to P0–P5; all 5 criticals and 21 highs fixed. Every fix gated.
2. **Hostile-input behavior register.** DEVIATIONS.md documents every deviation from the frozen 1996 C (`src/core/`) with D-NET-*, D-SV-*, D-CL-1..17, D-MDL-*, D-NA-*, D-CA-* IDs. Policy: the frozen C stays byte-pristine as the difftest oracle; fixes land in Rust only; deviations change behavior only where the 1996 C was already undefined (overflow, OOB, format-string smash, hang).
3. **Five parity harnesses** in `rust/difftest/` (C references under `cref/`):
   - D-HARNESS-1 PR_GetString parity
   - D-HARNESS-2 model-loader hostile tests (per-face validation)
   - D-HARNESS-3 sv_user movement parity (20k-case deterministic fuzz)
   - D-HARNESS-4 sv_main difftest (40k+ fuzzed states, bit-exact)
   - D-HARNESS-5 CL_ParseServerMessage suite: ~20 cases byte-comparing capture streams and full state dumps between `quakecore::clparse_pure` (Rust) and `cref/cl_parse_ref.c` (C). Coverage: signon/serverinfo, fast+slow entity updates (U_ bit packing incl. MOREBITS high byte, LONGENTITY, per-axis origin/angle interleave, ST_RAND syncbase, null-model forcelink), clientdata, damage/particle, scoreboard arms with CL_NewTranslation's full-16KB-copy-then-remap, lightstyle, sound packets, spawnstatic(+sound), full signon sequence, intermission/finale/cutscene, cvars/setangle/stufftext, disconnect, illegible commands, truncated updatestat/clientdata, out-of-range entity numbers, stale signon, shownet 1 and 2. The hostile cases exercise the D-CL-1..17 deviation paths end-to-end.
4. **Static hygiene.** static-mut eliminated crate-wide (`addr_of!`), `S_LoadSound` unified on `(*mut SfxT) -> *mut SfxCache`, private_interfaces 0, five lib warnings fixed.
5. **Benchmark baseline pinned** (ledger entry 101, release profile, fat-LTO): trace_bench 74.45 M/s all-cores (18 threads, 13.5x, 75% scaling); collision 2048 entities 1345 serial / 7048 P-cores / 18177 all-cores FPS; entity_bench all-cores byte-identical to serial; SoA 235.97 M/s (8.1x over serial, ~23% over AoS).

## Acceptance

- MET: clparse_parity 1 passed / 0 failed (all ~20 cases, capture + state dumps byte-identical), observed at 264cfa7.
- MET: `cargo test -p quakecore --features engine --lib` 50 passed / 0 failed, observed at 264cfa7.
- MET: `cargo test --workspace` 133 passed / 0 failed, observed at 264cfa7.
- MET: `cargo clippy --workspace --all-features` — 0 warnings in files added by this PR; remaining 99 warnings are pre-existing cosmetic conventions in engine files this PR does not claim to have cleaned (see ledger LINT_COSMETIC_INVENTORY).
- STAGE-REVIEW: full-app compile and Metal/GPU run — this machine has no Metal toolchain; the PR is handed to the external compile+test system for the final Metal build, game-run, and the live CoreAudio/Network.framework exercise.

## Notes for the compile+test system

- Build: `build.sh` (CMake + the `rust/` workspace), Apple clang 21, stable Rust 1.88. No new external dependencies.
- The difftest C references compile via `rust/difftest/build.rs` (cc crate, -std=c11, -ffp-contract=off).
- HUNK_LOCK serializes the difftest suites with C statics; do not parallelize test binaries.
- Known-unverified-on-this-machine list: live hostile-server desync replay (D-CL-12..17 are compile+parity verified only), S_LoadSound return-type change runtime behavior (CoreAudio), D-NA-2/D-CA-1 runtime behavior.
- Ledger: 102 entries at the audit notes file; DEVIATIONS.md is the behavior register; AUDIT_REPORT.md is the finding inventory.

## Performance: workpool adaptive grab (measured on this machine)

- MET: The sim-pool grab size is now sized once per job (span/(workers×4), clamped [32, 1024]) instead of a flat 256. The engine's real per-frame parallel pass is at most MAX_EDICTS = 2048 items, where a flat 256-grab fed only 8 of 18 workers: a 2048-item job measured 1.08 ms → 0.57–0.59 ms (1.8–1.9× faster), interleaved A/B via `bench/src/bin/scale_probe.rs`, observed post-change with gates re-run (lib 50/50 incl. the D-WP-1 hostile workpool test, workspace 133/0).
- MET: Bench scale unaffected-to-better: entity_bench SoA 249.4 (flat 256) → 247–258 M/s; the 1024 ceiling is the measured bench optimum (flat 256 vs 1024 A/B 4/4 rounds before the redesign).
- NOT MET (measured, not taken): `-C target-cpu=apple-m1` gave +1.3% on trace_bench only (3/3 interleaved rounds), SoA neutral — sub-noise on one of two benches; recorded in the ledger as an optional lever. The GPU-side levers (MetalFX internal render scale, SVGF mode 2, half-res secondary rays, threadgroup shape, BLAS refit) need the compile+test machine.
