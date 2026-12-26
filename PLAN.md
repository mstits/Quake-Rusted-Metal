# Quake Rusted Metal migration plan

The engine now links `libquakecore.a` with the native platform layer.
The core C build is down to `console.c` and `host.c`. Simulation, the
QuakeC VM, networking, sound, the client and the rendering front end
have moved to Rust. See [current ownership](TECHNICAL.md#code-and-ownership)
and [test coverage](tests/README.md). The original plan below records
the proposed ordering and design goals. Its counts and safety goals
describe that stage of development.

## Historical record

Incrementally port the Quake engine **core** from C to Rust while keeping the
Apple-native layer (Metal, MetalFX, Metal RT, MPS/MPSGraph, CoreML/ANE, PHASE,
GameController, Core Audio) in C/Objective-C behind a flat C ABI, and keeping
shaders in MSL. SwiftUI and SharePlay are dropped.

The goal is **not** "Quake, but in Rust." A straight language swap adds no
player-visible feature — Rust and C share the LLVM backend, so sequential code
is the same speed. The goal is what Rust *unlocks*:

1. **First memory-safe Quake** — malicious `.bsp`/`.pak`, hostile network
   packets, and untrusted QuakeC bytecode become clean errors, not memory
   corruption.
2. **Fearlessly parallel simulation** — untangle the global mutable state the
   1996 engine is built on, then parallelize physics / collision / PVS with
   `Send`/`Sync` guaranteeing no data races. This is the performance/scale story.
3. **Sandboxed QuakeC VM** — bounds-checked bytecode execution.

---

## Status — June 2026

**Phases 0–4 are landed**, plus a large "beyond" tail and the renderer phase — the
port is now ~95% done. The engine is **almost entirely Rust**: **57 modules in
`rust/quakecore`** (byte-exact under **27 differential suites**), with only **2
compiled core `.c` files** left.

- **0 Scaffolding** ✅ — build seam, `bindgen`/`cbindgen` FFI, the `rust/difftest` harness.
- **1 Pure leaves** ✅ — `mathlib`, `crc`.
- **2 Untrusted parsers** ✅ — `qcommon` MSG/SZ + string utils, `cl_parse`, `model`, `wad`.
- **3 QuakeC VM** ✅ — `pr_exec`, `pr_edict`, `pr_cmds`.
- **4 Simulation pivot** ✅ — `world`, `sv_move`, `sv_phys`, `sv_main`, `sv_user`; the
  **edict arena is Rust-owned** (`pr_edict_arena`), with the parallel-sim scaffolding
  (`workpool`, `sim_islands`) in place. `rust/bench` shows `SV_Move` collision scaling
  **~14× across cores, bit-identical to single-threaded** — see [PIVOT.md](PIVOT.md).
- **beyond** ✅ — the spine (`cmd`, `cvar`, `host`, `keys`, `console`, `draw`, `sbar`,
  `screen`, `view`, `menu`), the client (`cl_main`/`input`/`parse`/`demo`/`tent`), the
  whole sound system (`snd_dma`/`snd_mix`/`snd_mem`), the net drivers
  (`net_main`/`net_dgrm`/`net_loop`/`net_vcr`), and infra (`zone`, `chase`).
- **renderer** ✅ — the software rasterizer is **deleted** (~19 `d_*`/`r_*` files); the
  Metal path tracer is the sole world renderer (path-traced-only), with particles and sprites
  moved to dedicated Metal billboard passes depth-tested against the RT depth texture.

**Remaining compiled C** (2 core files) is the irreducible substrate: the
`console.c` + `host.c` shims (variadic `printf` families + the `setjmp` landing
pad that stable Rust can't express, forwarding to `#[no_mangle]` Rust helpers).
The platform LAN-driver tables moved into Rust statics, and the whole render
front-end (`r_efrag`/`r_light`/`r_main`/`r_misc`/`r_part`/`r_sky`/`r_sprite`)
ported parity-first — each slice bit-exact against its frozen C before
retirement. The other variadic/`setjmp` shims (`com_va`, `pr_runerror`,
`host_native`, `d_stubs`) live under `src/macos/`.

---

## The one fact that dictates everything

All 67 core `.c` files include `quakedef.h`, the god-header that declares the
global mutable state (`cl`, `sv`, `host`, `cls`, the static rasterizer buffers).
Quake is a web of shared globals, not modules. This splits the work into two
regimes:

- **Regime A — Rust as a safe library, C still owns the world.** Rust functions
  take pointers to C structs, validate, compute, return. Cheap, low-risk.
  **All the safety wins live here.**
- **Regime B — Rust owns the simulation state.** The entity array and world
  model move into Rust; C calls Rust accessors. Expensive, invasive, and the
  **only** way to get parallelism — you cannot get `Send`/`Sync` benefits while
  C mutates globals freely. **All the performance/scale wins live here.**

Safety is cheap and comes first. The perf/scale "wow" is real but it is
downstream of the Regime B ownership pivot (Phase 4), not a byproduct of
"rewrite in Rust."

---

## Non-negotiable constraint: byte-exactness

To keep playing original demos and connecting to existing servers, the ported
simulation and the QuakeC VM must reproduce the C behavior **exactly**. This is
the hardest correctness bar and the reason the whole project is incremental:
Rust and C link into one binary and run side-by-side so every ported function
can be diffed against the original before the C version is retired.

---

## Master ordering

| Phase | Modules | ~Lines | Regime | Payoff | Risk |
|---|---|---|---|---|---|
| **0 — Scaffolding** | build + FFI + diff harness | — | — | enables everything | low |
| **1 — Pure leaves** | `mathlib.c`, `crc.c` | 630 | A | proves toolchain | trivial |
| **2 — Untrusted parsers** | `qcommon.c` (MSG/SZ), `cl_parse.c`, `model.c` | 4,500 | A | first memory-safe Quake | medium |
| **3 — QuakeC VM** | `pr_exec.c`, `pr_edict.c`, `pr_cmds.c` (partial) | 2,700 | A→B | sandboxed mods | medium |
| **4 — Simulation pivot** | `world.c`, `sv_move.c`, `sv_phys.c` | 2,900 | **B** | parallel sim — the wow | high |
| **5 — Renderer + remaining islands** | software rasterizer (now **deleted**, Metal-replaced), `vid_metal.cpp` + Apple shims (stay native), the irreducible `console.c`/`host.c` shims | — | — | path-traced-only renderer; thin C surface | — |

---

## Phase 0 — Scaffolding (do this before porting one line)

Three pieces; the third is the spine of the project, not a nicety.

1. **Build seam.** A Rust crate with `crate-type = ["staticlib"]` producing
   `libquakecore.a`, linked by `build.sh` alongside the existing `.o` files.
   Rust and C live in one binary and call each other from day one.
   - Add a `rust/` workspace (Cargo). `build.sh` runs `cargo build --release`
     and adds `rust/target/release/libquakecore.a` to the link line.
2. **Type agreement.**
   - `bindgen` generates `#[repr(C)]` Rust mirrors of the C structs (`vec3_t`,
     `model_t`, `edict_t`, `sizebuf_t`, …) from `quakedef.h`. Neither side
     hand-writes the other's layout.
   - `cbindgen` generates a C header (`rust_core.h`) from Rust's `extern "C"`
     exports so C can call Rust.
3. **Differential harness.** Build *both* impls; run the same input through each;
   assert identical output. `id1/pak0.pak` + `demo1/demo2/demo3` are the
   fixtures. Wire a `MQ_DIFF=1` mode (or a standalone harness under `tests/`)
   that runs C and Rust side-by-side per ported function and fails on any
   divergence.

**Gate:** clean build with an empty Rust crate linked in; `cargo test` runs;
the diff harness can compare a trivial function (use Phase 1 as the first real
subject).

---

## Phase 1 — Pure leaves (prove the loop)

- `mathlib.c` (549) — `VectorNormalize`, `AngleVectors`, `BoxOnPlaneSide`,
  `R_ConcatTransforms`. Pure functions, no global mutation, `#[repr(C)] vec3_t`
  in/out. Trivially differential-testable.
- `crc.c` (80) — CRC16. Freebie.

**Seam:** `extern "C" fn` with primitive / `#[repr(C)]` array args. No ownership
questions.

**Gate:** diff harness shows **bit-identical** results for the full mathlib API
across a fuzzed input set; C versions removed from the build.

---

## Phase 2 — The parsers (the headline: first memory-safe Quake)

Still Regime A — C owns the world, Rust only validates bytes coming in.

- **`qcommon.c` MSG/SZ readers first** — the `MSG_ReadByte/Short/Long/String/
  Coord/Angle` family + `sizebuf_t`. Everything downstream parses through these.
  In Rust: a bounds-checked cursor over `&[u8]`; over-read returns an error
  instead of walking off the buffer. (Leave the `.pak` filesystem in C for now.)
- **`cl_parse.c` (986)** — `CL_ParseServerMessage`, the `svc_*` switch. Consumes
  attacker-controlled **network** data. Once on the safe cursor, a malicious
  server can't corrupt memory.
- **`model.c` (1874)** — `.bsp`/`.mdl`/`.spr` loaders. Pointer arithmetic over
  untrusted lump data — the classic Quake exploit vector. Biggest single parser,
  biggest single safety win.

**Seam:** C hands Rust `(ptr, len)` → Rust borrows `&[u8]`, validates, writes
into the C-owned `model_t` / client state via `#[repr(C)]` pointers. Rust never
frees C memory in this phase.

**Gate:** every demo replays byte-identically through the Rust parsers; a corpus
of malformed `.bsp`/packets that crashed the C build returns clean errors under
Rust. (Stand up a `cargo fuzz` target for the model loader and the MSG cursor.)

---

## Phase 3 — The QuakeC VM (sandboxed mods — genuinely novel)

- `pr_exec.c` (589) — `PR_ExecuteProgram`, the bytecode dispatch loop.
  Bounds-checked opcode handling; no OOB into the globals/edict arena.
- `pr_edict.c` (1065) — `progs.dat` loading + edict field parsing (more
  untrusted input).
- `pr_cmds.c` (1743) — builtins. Port the dispatch + pure builtins; builtins
  that reach into server state stay FFI'd to C until Phase 4.

Straddles A→B: the VM arena is the first candidate to move into Rust ownership.

**Gate:** a mod-heavy demo executes byte-identically; a fuzzed `progs.dat`
corpus cannot escape the arena.

---

## Phase 4 — The pivot (where the perf/scale wow actually is)

The expensive, invasive, novel step. To parallelize, Rust must **own** the
entity/edict array (`sv`) and the collision world.

- **`world.c` (962)** — BSP hull tracing / collision. Mostly pure (world + box
  in, trace out) → excellent parallelism candidate and a dependency of physics.
- **`sv_phys.c` (1527) + `sv_move.c` (397)** — once entity state is Rust-owned
  and `world.c` traces are `Send`, run **per-entity physics across cores** with
  the borrow checker guaranteeing no data races.

The current engine bumped `MAX_EDICTS` 600→2048 and `MAX_PARTICLES` 2048→16384
already — exactly the scale where a parallel sim pays off and where limits no
1996-derived port can reach become possible.

**Gate:** byte-exact vs. the C sim on every demo **first** (single-threaded Rust
matching C), *then* enable parallelism and measure speedup against the baseline
FPS table. Parallelism must not change observable results.

---

## Phase 5 — Renderer + remaining C islands

- **Software rasterizer (`d_*.c` + `r_*.c`):** the bulk is now **deleted**, not
  left in C. Once the Metal RT path superseded it, the ~19 dead `d_*`/`r_*` device
  rasterizers were removed and the renderer made path-traced-only; particles and sprites
  moved to dedicated Metal billboard passes depth-tested against the RT depth
  texture. The surviving **7-file render front-end**
  (`r_efrag`/`r_light`/`r_main`/`r_misc`/`r_part`/`r_sky`/`r_sprite` — view setup,
  PVS, lighting, sky, particle/sprite gather) was then **ported to Rust
  parity-first** — the "no byte-exact safety net" premise fell once the cores were
  frozen as cref references and fuzzed over synthetic inputs (see
  [RASTERIZER_FRONTEND_DECISION.md](RASTERIZER_FRONTEND_DECISION.md)); only the
  view-dependent frame glue rests on `r_capframe` eyes-on verification.
- **`vid_metal.cpp` + all Apple shims:** stay C/ObjC by design. This is the
  churniest, newest-API code; keeping it native avoids Rust-binding lag entirely.
- **`console.c` / `host.c`:** reduced to thin shims around the variadic `printf`
  families and the `setjmp` landing pad that stable Rust cannot express; they
  forward to `#[no_mangle]` Rust helpers. `cl_main`, `menu`, `sbar`, and the rest
  of the spine are already Rust.

---

## Concrete seam example

```rust
// Rust side — cbindgen exports this to C as part of rust_core.h
#[no_mangle]
pub extern "C" fn rs_msg_read_coord(buf: *const u8, len: usize, pos: *mut usize) -> f32 {
    let data = unsafe { std::slice::from_raw_parts(buf, len) }; // borrow C's buffer
    let cur = unsafe { &mut *pos };
    match read_coord(data, cur) {            // bounds-checked; Err on over-read
        Ok(v) => v,
        Err(_) => { *cur = len; 0.0 }        // clamp + signal instead of UB
    }
}
```

`cl_parse.c` calls `rs_msg_read_coord` exactly where it called `MSG_ReadCoord`.
Drop-in, diff-tested, and the former undefined-behavior over-read is now a
clamped error.

---

## The landmine to budget for: the Hunk allocator (`zone.c`)

The whole engine allocates from a linear bump allocator (`Hunk_Alloc`) and Zone,
and holds raw pointers into that memory everywhere. In Regime A this is fine —
Rust writes into Hunk memory C manages. But to truly **own** model/entity data
in Rust (Phase 4), `Hunk_Alloc` for those structures must be replaced with Rust
allocation, and that ripples through every holder of those pointers. This is the
real cost behind "safe + byte-exact" and the gate between cheap safety wins and
the parallelism payoff. Plan for it explicitly before starting Phase 4.

---

## Working agreement

- Never break the C baseline. Every commit builds and runs the game.
- Port behind the diff harness; retire the C version only after byte-exact parity.
- One module (or sub-module) per PR/commit, with its acceptance gate met.
- Measure against the baseline FPS table; a phase that regresses perf without a
  parallelism win is not done.
- Keep the Apple layer in C/ObjC; keep shaders in MSL. Rust drives, native executes.

## License

GPLv2 — derivative of the id Software Quake source. Stays GPLv2.
