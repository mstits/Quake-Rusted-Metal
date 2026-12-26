# Simulation ownership and parallel physics

The entity arena now lives in [pr_edict_arena.rs](rust/quakecore/src/pr_edict_arena.rs).
[sv_phys.rs](rust/quakecore/src/sv_phys.rs) selects the hybrid path by
default. QuakeC and order-sensitive work remain serial. The historical
scaling figure below applies to a collision benchmark. For gameplay FPS
see [measurements](README.md#performance). For state comparisons see
[the test guide](tests/README.md).

## Historical record

`rust/bench` proved the payoff empirically: a full `SV_Move` (world-hull trace +
entity box-hull clips) over real id1 geometry scales **~14× across 12P+4E cores**,
**bit-identical to single-threaded** (demo-safe), with the P-cores carrying it
near-linearly and a *dynamic* work-stealing scheduler needed to reclaim the
E-cores. That spike works today only because `world.c` is already ported and
*pure* (`Send` as-is). To run that pattern on the **actual** per-frame sim, Rust
must own the entity state. This is that plan.

## Status — June 2026

The **ownership pivot is landed** (steps 1–2 below): the edict arena is now
Rust-owned — `pr_edict_arena` backs `EDICT_NUM`/`NUM_FOR_EDICT`/`ED_Alloc`/
`ED_Free`, validated byte-exact in-game, with C still calling the same symbols.
The parallel-sim scaffolding is in place (`workpool` work-stealing dispatch +
`sim_islands`), and `rust/bench` validates the recipe end to end: `SV_Move`
collision over real id1 geometry scales **~14× across 12P+4E cores, bit-identical
to single-threaded**. Remaining: route the *live* per-frame `SV_Physics` loop
through the parallel path under the byte-exact gate (steps 4–5), and land the
`sv_phys`/`pr_cmds` differential coverage (step 3) — `sv_phys_pure`/`pr_cmds_pure`
already carry the extracted leaves.

## The one blocker

`SV_Physics` mutates a web of C globals — chiefly the edict arena (`sv.edicts`,
`MAX_EDICTS` × `pr_edict_size` bytes) allocated from `Hunk_Alloc`, with raw
pointers into it held everywhere (`EDICT_NUM`, `NUM_FOR_EDICT`, `NEXT_EDICT`,
`PROG_TO_EDICT`, `EDICT_TO_PROG`, the areanode links, every `*mut edict_t` in
`pr_cmds`/`sv_phys`/`sv_move`/`sv_user`). You cannot get `Send`/`Sync`-guaranteed
parallel physics while C mutates that arena freely. So the pivot = **move the
edict arena into Rust ownership behind the existing accessors**, byte-exact, then
parallelize.

Two facts this session surfaced that shape the work:
- `sv_phys`/`pr_cmds` are **whole-module `#![cfg(feature = "engine")]`** — they
  don't compile in the difftest build at all, so they have zero differential
  coverage. `world`/`pr_exec` instead gate only their `#[no_mangle]` exports and
  keep the core logic non-gated (which is why they *are* diff-tested).
- The non-negotiable gate is **byte-exactness first, parallelism second**
  (PLAN.md). The bench's `assert(parallel == serial)` is the template.

## Sequence (small, individually verifiable steps)

1. **Inventory the arena holders.** Enumerate every raw access into `sv.edicts`
   and the areanode tree. These are the call sites that must go through Rust
   accessors. (Grep `EDICT_NUM|NUM_FOR_EDICT|NEXT_EDICT|PROG_TO_EDICT|sv.edicts`.)

2. **Rust-owned `EdictArena` behind the current FFI.** Introduce a Rust arena
   (`Vec<edict_t>` or a bump arena matching `Hunk` layout) and route
   `EDICT_NUM`/`NUM_FOR_EDICT`/`ED_Alloc`/`ED_Free` through it. C keeps calling
   the same symbols. **Gate:** every demo replays byte-identically (difftest +
   the C baseline) — no behavior change, just ownership moved.

3. **De-gate `sv_phys`/`pr_cmds` to per-item gating** (the `world`/`pr_exec`
   pattern), so the now-Rust physics is diff-testable. Land the `sv_phys`
   (`clip_velocity`, `SV_FlyMove`) and `pr_cmds` parity tests that were blocked
   this session (frozen `cref/*.c` already drafted in the bug-hunt notes).

4. **Move the `SV_Physics` entity loop onto the Rust arena**, still
   single-threaded, still calling QuakeC `think` serially. **Gate:** byte-exact
   vs the C sim on every demo.

5. **Parallelize the trace-heavy per-entity physics** with the bench's validated
   recipe: dynamic work-stealing dispatch at `userInteractive` QoS over the
   Rust-owned arena, `think` kept serial. **Gate:** `assert(parallel == serial)`
   on every demo — parallelism must not change one bit (the bench shows this is
   achievable for the collision portion).

## Honest ceiling: Amdahl on the QuakeC spine

The bench's ~14× is the *collision/trace* slice — the embarrassingly-parallel
part. The QuakeC `think` functions are serial and mutate globals; mods assume
sequential entity iteration. End-to-end frame speedup is bounded by that serial
fraction `f`: `speedup = 1 / (f + (1-f)/14)`. So if think is 30% of sim time,
the realistic sim speedup is ~2.7×, not 14× — still large, and the collision
headroom (~38k entities at >1000 FPS, all cores) is real. Pushing past it later
means **entity-island partitioning** (run non-interacting entities' think in
parallel) — a separate, harder effort with mod-compat risk. Don't start there.

## Risks to budget for

- **Hunk aliasing.** Other systems hold pointers into the same Hunk; moving the
  edict arena out must not invalidate them. (PLAN.md's named landmine.)
- **Mod compatibility.** QuakeC touch/think can spawn/free entities mid-iteration;
  the parallel loop must match C's iteration + deferred-free semantics exactly.
- **Float determinism.** Any *cross-entity* reduction (shared light styles, sound
  accumulation) is order-dependent in f32 → would break demo parity. Keep such
  reductions in a fixed order; per-entity work is safe.

## Definition of done

Single-threaded Rust-owned sim is byte-exact on every demo; then parallel sim is
*also* byte-exact and shows a measured speedup against the baseline FPS table at
high `MAX_EDICTS`. `sv_phys`/`pr_cmds` carry differential coverage. No commit ever
breaks the C baseline.
