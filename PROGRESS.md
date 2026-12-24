# Engineering Progress Report: Quake Apple Silicon Modernization

> This report records earlier development milestones. See the [integration record](STAGE_TEST_PLAN.md) for merged branches and test results, and the [README](README.md#performance) for current FPS measurements.

## Rust Core Migration — June 2026

**State:** Alongside the Metal renderer, the engine's game logic has been ported from C to Rust — compiled into `libquakecore.a`, linked into the same binary, and validated **bit-for-bit** against the frozen C original (**27 differential suites**, compared on `.to_bits()` equality). The engine is now almost entirely Rust: **57 modules in `rust/quakecore`**, with **only 2 compiled core `.c` files remaining**. [PLAN.md](PLAN.md) Phases 0–4 are landed (pure leaves → untrusted parsers → QuakeC VM → the simulation-ownership pivot), plus the spine, client, net drivers, sound system, and the renderer phase (software rasterizer deleted, path-traced-only).

```mermaid
flowchart TB
    subgraph Done[In Rust · libquakecore.a · 57 modules]
        Sim[Sim · world · sv_phys/move/main/user]
        VM[QuakeC VM · pr_exec/edict/cmds]
        Parse[Parsers · qcommon · model · wad · crc · math]
        Client[Client · cl_main/parse/input/demo/tent]
        Sound[Sound · snd_dma · snd_mix · snd_mem]
        Spine[Spine · host · keys · console · draw · sbar · screen · view · menu · cmd · cvar · zone · chase]
        Net[Net · net_main · net_dgrm · net_loop · net_vcr + the dispatch tables]
        Render[Render front-end · r_main/misc/light/part/sprite/sky/efrag → feeds the path tracer]
    end
    subgraph Native[Compiled C · 2 core files]
        Shims[console.c + host.c shims · variadic printf + setjmp]
    end
    subgraph Apple[Apple-native by design]
        Metal[vid_metal · Metal RT · PostFX · particle/sprite passes]
        Audio[SNDDMA backend → CoreAudio]
    end
    Done -. each fn byte-exact .-> Harness[rust/difftest harness]
```

- **Memory safety** — the `.bsp`/`.mdl`/`.wav`/network/QuakeC parsers are bounds-checked; malformed input returns clean errors instead of corrupting memory.
- **Parallel simulation** — the edict arena is Rust-owned (`pr_edict_arena`); `rust/bench` proves `SV_Move` collision scales **~14× across cores, bit-identical to single-threaded** (`workpool` work-stealing + `sim_islands`).
- **Differential harness** — every ported function is fuzzed and compared on `.to_bits()` equality before the C is retired; no commit ever breaks the C baseline.
- **Renderer** — the software rasterizer is deleted; the Metal path tracer is the sole world renderer and particles/sprites render in dedicated Metal billboard passes depth-tested against the RT depth texture.

---

## Session Status: Performance overhaul — split BLAS default, zero CPU stalls, honest benchmarking

**Date:** June 10, 2026
**Current State:** The renderer's per-frame acceleration-structure economy is rebuilt and the frame profile is now fully instrumented. Engine CPU cost per frame dropped from ~7 ms (BLAS-pipeline stall) + ~3 ms (encode/alloc churn) to **~0.3 ms total**; fullscreen timedemos run ~150-175 fps, bound by presentation-pipeline latency and GPU power states rather than engine work.

- **`r_rt_split_blas` defaults ON** — the world BLAS builds once per map; only the (small) entity BLAS and a 2-instance IAS rebuild per frame, and the entity BLAS *refits* in place on stable-topology frames. The `r_gpuprofile` BuildRTX phase that read **6.9 ms/frame** (the IAS build's `waitUntilCompleted` draining the legacy whole-scene rebuild) now reads **0.3 ms**. All three CPU waits in the build path are replaced by a single `MTLSharedEvent` signaled after the IAS build, which the RT dispatch GPU-waits on.
- **Split-path shader bug fixed** (the likely reason split was never enabled): only `triTexInfos[]` reads were instance-rebased; `indices[]`/`vertices[]` (normals, UVs) used the BLAS-local `primitive_id`, so entity hits sampled world-triangle UVs. All four hit sites (main/reflection/refraction/GI-bounce) now rebase every unified-buffer read. Also fixed: map changes never released the cached world BLAS.
- **`MQUploadRing`** — every per-frame CPU→GPU buffer (RT vertex/index, TriTexInfo, dynamic lights, instance descriptors, entity BLAS buffers, particles) is a grow-only buffer triple-buffered to `MaxFramesInFlight`. `contents()` writes aren't hazard-tracked, so single-buffer reuse races in-flight GPU reads — the root cause of the earlier reverted reuse attempt. Sprites dropped their two-allocations-per-sprite-per-frame pattern for `setVertexBytes` + a static index strip.
- **Occlusion rays use `accept_any_intersection`** — the three binary-visibility rays (key-light shadow, dynamic-light shadow, ReSTIR visibility) stop at the first hit instead of finding the nearest. Identical output, cheaper traversal.
- **CoreML/MPS denoise is non-blocking** — encodes into the caller's command buffer instead of committing + waiting on a private queue mid-frame.
- **Build flags** — `lto = "fat"` + `codegen-units = 1` (release profile), `target-cpu=native` (rust/.cargo/config.toml), `-mcpu=native` (build.sh). `verify_sim.sh` re-confirmed byte-exact after the toolchain change; the `sv_parallel 2` self-check buffers stopped allocating ~2 MB/frame.
- **Honest benchmarking** — `tests/bench_timedemo.sh` (new `-timedemoexit` flag, per-demo mean/min/max/stdev, `MQ_BENCH_ARGS` for A/B). The harness forces fullscreen because **windowed presents are compositor-paced to ~100 fps** — a `sample` showed 92% of main-thread time in `nextDrawable`; every windowed timedemo reads ~99 fps no matter what the engine does. `r_gpuprofile` now separates semaphore wait / drawable wait / CPU encode / true GPU time per command buffer.
- **Verified** — `verify_sim.sh` bit-identical (600 frames), `sv_parallel 2` self-check clean, eyes-on screenshot review across demo1/demo2 (entities, world, particles, shadows, HUD), which also clears the eyes-on render check owed from the migration endgame.

Deferred with reasons: entity-island `think` partitioning (mod-compat risk, PIVOT.md), findradius spatial index (must preserve edict-order results for demo determinism), quality-knob fps (internal RT resolution — a visual tradeoff, not a free win).

---

## Session Status: Migration endgame — the render front-end is Rust, 2 C files remain

**Date:** June 10, 2026
**Current State:** The whole 7-file render front-end ported to Rust **parity-first**, closing RASTERIZER_FRONTEND_DECISION.md's Option A. Each slice froze its pure cores as a `cref/*_ref.c` reference with globals lifted to parameters, fuzzed both implementations over synthetic inputs, and retired the C only on bit-exact green — the "no byte-exact safety net" premise that had stalled the decision fell to the first slice.

- **r_light** — lightstyle animation, dynamic-light BSP marking, lightmap point sampling; ~150k samples over synthetic lightmapped BSP trees.
- **r_part** — the particle system, **rand-stream exact**: all 52 libc `rand()` call sites preserved 1:1, free/active list order and the staged Metal-pass sequence compared; the suite's mutation canaries (deleted rand site, flipped gravity) fail it on purpose.
- **r_sprite** — frame-group selection + the 5-type billboard orientation math, 600k samples.
- **r_sky** — the live `R_InitSky`/`R_SetSkyFrame` pair; the dead software compositors (`R_MakeSky`/`R_GenSkyTile*`) deleted — the RT shader does sky procedurally.
- **r_efrag** — static-entity fragment linking with chain-content-and-order parity; dead `R_StoreEfrags`/`R_SplitEntityOnNode2` deleted.
- **r_main + r_misc (the finale)** — frame setup, PVS marking, `R_RenderView` orchestration, and the shared render globals (`r_refdef`, `vpn`/`vright`/`vup`, `r_framecount`, `d_lightstylevalue`, …) now Rust-owned `#[no_mangle]` statics that `vid_metal.cpp` links against. The `r_main_parity` suite caught two real 1-ULP float-promotion bugs (C narrows `res_scale` to float pre-multiply; screenedges 0/2 multiply `origin*fov` in f32 while 1/3 promote to double) before they shipped. Dead residue (R_InitTurb, the frustum-index machinery) deleted.

Same session, the rest of the engine moved too: **the parallel sim is on by default** (`sv_parallel 1`), gated by the new `tests/verify_sim.sh` — a headless `-dedicated` harness that diffs serial-vs-parallel per-frame `STATEHASH` streams (600 frames of e1m1 + 800 gibs, bit-identical); `sv_debris` adds persistent engine-owned battlefield wreckage with deferred index-sorted spawns; the **MetalFX temporal upscale is now actually presented** (it was encoded and discarded every frame) with the scaler moved after the billboard passes; **SVGF's variance texture is consumed** by the à-trous filter at `r_svgf 2`; the **net dispatch tables** became layout-asserted Rust statics (net_macos.c retired); `SV_FlyMove` and `ftos`/`vtos`/`changeyaw` gained pure-core parity suites; and the **panic-class sweep** closed every known abort-on-hostile-input site, including the BSP leaf-count loader guard.

The migration stands at **2 compiled core `.c` files** — `console.c` + `host.c`, the irreducible variadic-`printf`/`setjmp` shims — with **57 Rust modules** under **27 differential suites**. Still owed: eyes-on `r_capframe` verification of the all-Rust render path in a live session.

---

## Session Status: Renderer phase — software rasterizer killed

**Date:** June 2026
**Current State:** The 1996 software rasterizer is gone. The Metal path tracer is now the only world renderer (path-traced-only — the non-RT path was removed). The legacy 8-bit `vid.buffer` carries only the 2D HUD/console/menu overlay (drawn by the Rust `draw`/`sbar`/`console`/`screen` modules); it is composited over the path tracer by chroma-key (palette index 254 reveals the RT image).

- **Particles → Metal.** The particle simulation now feeds a dedicated Metal billboard pass (colored quads) depth-tested against the path tracer's `_pRTDepthTexture`, replacing the software particle draw.
- **Sprites → Metal.** Sprite rendering moved to a dedicated Metal pass (textured, alpha-keyed billboards), depth-tested against the same RT depth texture.
- **Software rasterizer deleted.** `R_EdgeDrawing` removed, renderer made path-traced-only, and ~19 software-raster files (all `d_*` device rasterizers plus `r_bsp`/`r_surf`/`r_edge`/`r_alias`/`r_draw`/…) deleted. The `D_*` device layer is a no-op stub (`src/macos/d_stubs.c`) kept only so the surviving front-end links. Each step verified via the `r_capframe` capture harness; the camera is identical at spawn and the render is equivalent (the earlier apparent diff was path-tracer per-run stochasticity).
- **Render front-end retained in C.** A 7-file front-end (`r_efrag`/`r_light`/`r_main`/`r_misc`/`r_part`/`r_sky`/`r_sprite`) still feeds the path tracer — the next porting candidate. The C→Rust migration now stands at **10 compiled core `.c` files**.

---

## Session Status: v1.4.0 — Research Backlog Landed

**Date:** April 19, 2026
**Current State:** Every item that 1.3.0 left as "In Motion" or "deferred" is now landed. The four biggest holdovers — SVGF variance-guided denoise, MetalFX Frame Interpolation, BLAS split, ReSTIR DI — are fully wired, and the RT dispatch is now built around a single argument buffer + function-constant-specialized PostFX pipeline. The CoreML ANE path loads a real compiled `MLModel`.

### Pipeline at a glance

```mermaid
flowchart LR
    SW[Software renderer<br/>320×240 chromakey] --> COMP[Compositor<br/>function-const PostFX]
    RT[RT compute<br/>IAS + arg buffer] --> RESTIR[ReSTIR DI<br/>reservoir select]
    RESTIR --> SVGF[SVGF reproject + variance]
    SVGF --> DENOISE[Bilateral à-trous<br/>2 passes]
    DENOISE --> COMP
    COMP --> UP[MetalFX<br/>Spatial / Temporal]
    UP --> FI[Frame Interp<br/>r_frameinterp]
    FI --> DISPLAY[Drawable]
```

### v1.4.0 additions

- **SVGF variance-guided path** — separate `svgfVariance` compute kernel feeding RG16F moments + R16F variance. `r_svgf 2` enables full variance modulation of the bilateral stop function; `r_svgf 1` keeps the reprojection-only path.
- **MetalFX Frame Interpolation** end-to-end via `MQ_FrameInterp.m` (ObjC shim importing `<MetalFX/MetalFX.h>` since the vendored metal-cpp doesn't carry the header). Creates `MTLFXFrameInterpolator`, encodes the synthesized middle frame, blits into a prev-frame history. Gated behind `r_frameinterp`.
- **Split world/entity BLAS** behind `r_rt_split_blas`. World BLAS cached per-map, entity BLAS refit per-frame, both wrapped in a 2-instance IAS. Single-BLAS path is now just a 1-instance IAS — shader stays single-path with an `instanceOffsets` buffer.
- **ReSTIR DI** behind `r_restir`. CPU-side emissive-triangle list (built by 8×8 grid-sampling the atlas per triangle for any texel in the emissive palette range), 4-candidate weighted reservoir per pixel.
- **Argument buffers** — 6 device pointers (skins, entities, motion vectors, emissive list, reservoirs, instance offsets) packed into a single `MTLArgumentEncoder`-populated buffer at slot 5, with `useResource:` annotations so the ray kernel sees them as resident.
- **PostFX function constants** — 5 `MTLFunctionConstantValues` compile disabled stages out instead of runtime-branching.
- **CoreML `MLModel` load path** — `MQ_Denoiser.mlmodelc` / `MQ_RealESRGAN.mlmodelc` load with `MLComputeUnitsAll`, run on the ANE when input shape is 320×240. `scripts/create_coreml_models.py` bakes deterministic conv-network weights as the default; trained Real-ESRGAN checkpoints drop in place.
- **MTLResidencySet** (macOS 15+) via `MQ_Residency.m` — atlas + meshlet buffers pinned as resident across frames.
- **Modifier-key routing**: `NSEventTypeFlagsChanged` handler restores Shift/Ctrl/Option transitions so `_`, `~`, and modifier binds fire correctly.
- **View-section launcher sliders**: FOV / gamma / HUD scale exposed and hot-applied.
- **`mq_info` / `dumpcvars` console commands**.
- **`showfps` overlay** with 0.25s smoothing.
- **Underwater volumetric fog** + **RT water refraction** (Snell + Fresnel Schlick).
- **Test harness** (`tests/run.sh`) — settings round-trip and UDP address-compare tests; the first caught a real `fscanf` bug in the settings loader.

## v1.3.0 — Honesty + Depth Pass

**Date:** April 19, 2026
**Current State:** Previous "Shipped" claims in the README that were actually dead code or scaffolding have been either made real or reclassified as In Motion. The engine compiles and runs the same as 1.2.0, with these concrete additions:

- **GPU Gaussian denoiser**. The prior `MPSGraph` pipeline was dead code — its executables were never compiled, so every call early-returned `-1` and the bilateral à-trous ran alone. Replaced with `MPSImageGaussianBlur` consuming and producing `MTLTexture` directly — no CPU round-trip, no per-frame `malloc/free`, no pixel loops.
- **Settings persistence**. `MQ_SaveSettings`/`MQ_LoadSettings` are now called from `sys_macos.m` at Host_Init / shutdown, and cover all 28 struct fields instead of the prior 16. Forward-compatible on load (unknown keys skipped).
- **PHASE BSP occluder**. Walks `cl.worldmodel->surfaces`, fan-triangulates every non-sky/non-liquid face into an `MDLMesh`, and attaches a `PHASEOccluder` so sound geometry actually matches world geometry. Listener environment also drives a distance-model swap (water/slime/lava/air) so submerged sounds attenuate faster.
- **Network driver**. `StartReceiving` now extracts the remote endpoint into a `qsockaddr` so the engine can tell peers apart. `UDP_CheckNewConnections` dequeues from a pending-connection ring fed by the `nw_listener` callback. `UDP_OpenSocket` binds a local port instead of returning a virtual ID.
- **Controller polish**. Weapon-switch edge reprograms DualSense adaptive-trigger profile; gyro aim integrated when a motion sensor is present (`joy_gyro_*` cvars); battery-level warnings throttled to once per minute.
- **Core Audio ring buffer**. Added monotonic `framesConsumed` so `SNDDMA_GetDMAPos` reports the DMA buffer's play cursor in the right units; prior code returned the proxy ring buffer's head, which has a different size than `sn.samples`.
- **Per-event autoreleasepool** around the macOS event pump — input-heavy frames no longer accumulate autorelease objects until `Host_Frame`.
- **Mesh-shader LOD** gated on `lodNearDistance`/`lodFarDistance` uniforms — meshlets beyond the near threshold emit every *k*-th triangle, capped at 4× reduction.
- **SVGF scaffolding**. History texture + temporal-reprojection compute kernel, gated by `r_svgf` cvar. Variance-aware weights are the remaining SVGF half.
- **MetalFX Frame Interpolation** availability detection via `objc_getClass("MTLFXFrameInterpolator")`; `r_frameinterp` cvar registered. Full encode wiring pending (vendored metal-cpp lacks the header; runtime path works).
- **Cleanups**. `_blasEvent` no longer leaks on every process launch; per-frame vertex/index buffers grow-and-reuse instead of `release()` + `newBuffer()` churn; `Info.plist` carries full version metadata; `build.sh` applies `-fobjc-arc` to `.m` files (previously only `.mm`); `CMakeLists.txt` sources synced with `build.sh`.

## v1.2.0 — PostFX Pipeline Complete

**Date:** April 2, 2026
**State:** Full 12-stage GPU post-processing pipeline, MetalFX spatial + temporal upscaling, SSAO, EDR/HDR, CoreML ANE inference (see note above), and 12-item in-game settings menu. Legacy platform code (3dfx, OpenGL, DOS, X11) removed. Engine runs at 120+ fps with all effects active on Apple Silicon.

## Major Architectural Updates

### 1. Hybrid Rendering Pipeline (Metal RT)

- **Hardware Raytracing**: Full Metal RT pass for world geometry, entities, and brush models.
  - **Texture Atlas**: BSP textures + entity skins packed into a single GPU atlas with animation support.
  - **Entity Rendering**: Alias models (monsters, items, weapons) and brush entities (doors, lifts) rendered per-frame with proper transforms and UV mapping.
  - **Dynamic Lights**: `cl_dlights[]` extracted and shadow-tested in the RT shader.
  - **1-Bounce GI**: Stochastic path-traced global illumination with cosine-weighted hemisphere sampling.
- **Chromakey Compositing**: Software renderer bypasses 3D when RT enabled; Metal compositor blends RT world behind software HUD.
- **Quality Gating**: RT quality setting controls shadow ray and GI bounce dispatch. LOW = BSP lightmap only, MEDIUM+ = full shadow + GI.

### 2. Post-Processing Pipeline (12 stages)

All effects run in a single fragment shader pass with zero-cost branching when disabled:

| # | Stage | Controls |
|---|-------|----------|
| 1 | Underwater Warp | `underwater_fx` + BSP leaf type |
| 2 | Bloom & Adaptive Sharpen | Always on |
| 3 | Film Grain | Always on (2% intensity) |
| 4 | ACES Tonemapping | Always on |
| 5 | Color Grading | Always on |
| 6 | Cinematic DoF | Autofocus on RT depth |
| 7 | Cinematic Vignette | Always on |
| 8 | SSAO | `ssao_enabled` |
| 9 | Screen Blends | Quake cshift system |
| 10 | CRT Scanlines | `crt_mode` |
| 11 | Liquid Glass HUD | `liquid_glass_ui` |
| 12 | EDR/HDR Output | `edr_enabled` |

### 3. Dynamic Resolution & Upscaling

- **Fixed Internal Resolution**: Software renderer at stable 320×240 for classic HUD proportions.
- **MetalFX Spatial**: 320×240 → 1280×960 upscale.
- **MetalFX Temporal**: 640×480 → 1280×960 with Halton(2,3) jitter, RT depth + motion vectors.
- **GPU Bilateral Denoiser**: 3-pass À-trous wavelet filter with edge-aware depth stop function.
- **12-Item Video Menu**: Resolution, RT, MetalFX, Denoise, SSAO, EDR, Sensitivity, Auto-aim, CRT, Liquid Glass, Underwater FX, Apply.

### 4. Apple Ecosystem Integration

| Module | Status | Init Location |
|--------|--------|---------------|
| **Settings** (`Metal_Renderer_Main.cpp`) | ✅ Live — init/load/save/apply | `Host_Init` / `Host_WriteConfiguration` |
| **PHASE Audio** (`MQ_PHASE_Audio.m`) | ✅ Live — listener + source updates per-frame | `Host_Init` / `S_Update` / `S_StartSound` |
| **CoreML Pipeline** (`MQ_CoreML.m`) | ✅ Models loaded on ANE | `VID_Init` (after Metal device) |
| **Game Center** (`MQ_Ecosystem.m`) | ✅ Auth fires on launch | `Host_Init` |
| **Sound Spatializer** (`MQ_Ecosystem.m`) | ✅ Live — per-frame update | `Host_Frame` |
| **SwiftUI Launcher** (`MetalQuakeLauncher.swift`) | ✅ Compiled — macOS 26+ | `build.sh` (swiftc) |

### 5. High-Performance Platform Layer

- **Unlimited Framerate**: 120+ FPS with full PostFX pipeline on Apple Silicon.
- **ARM64 Alignment**: All unaligned access traps resolved.
- **Thread-Safe Audio**: Atomic `CircleBuffer` bridge between Quake mixer and Core Audio.
- **Raw Mouse Input**: CGEvent deltas via `Sys_Tahoe_Input.mm` with 8kHz support.
- **Game Controller**: `GCExtendedGamepad` with adaptive triggers and Core Haptics.

### 6. Legacy Code Removal

Removed 34 dead source files (−20,863 lines):

- **DOS drivers**: `vid_vga.c`, `vid_ext.c`, `vid_svgalib.c`, `vgamodes.h`, `snd_gus.c`, `cd_audio.c`
- **OpenGL renderer**: `gl_draw.c`, `gl_mesh.c`, `gl_model.c/h`, `gl_refrag.c`, `gl_rlight.c`, `gl_rmain.c`, `gl_rmisc.c`, `gl_rsurf.c`, `gl_screen.c`, `gl_test.c`, `gl_warp.c`, `gl_warp_sin.h`, `glquake.h`, `glquake2.h`
- **Serial networking**: `net_ser.c/h`, `net_comx.c`, `mplib.c`, `mplpc.c`
- **X11 driver**: `vid_x.c`
- **Null stubs**: `in_null.c`, `snd_null.c`, `vid_null.c`, `sys_null.c`, `net_none.c`
- **Legacy defines removed**: `GLQUAKE_VERSION`, `D3DQUAKE_VERSION`, `LINUX_VERSION`, `X11_VERSION`

## Current Performance

Measured via `tests/bench_timedemo.sh` (fullscreen — windowed timedemos
are compositor-capped at ~100 fps and don't reflect engine cost):

| Test | Result |
|------|--------|
| `timedemo demo1` (e1m1) | ~150-175 fps (RT + PostFX, fullscreen) |
| `timedemo demo2` (e1m4) | ~150-175 fps (RT + PostFX, fullscreen) |
| Engine CPU per frame | ~0.3 ms (BuildRTX 0.23 + encode 0.06, `r_gpuprofile 1`) |
| GPU compute per frame | ~3.4-5.5 ms (RT dispatch + denoise; DVFS-dependent) |
| Build time | ~8 seconds (incremental: <1s; fat-LTO Rust relink adds ~30s when quakecore changes) |

> The former "software-only compositing" baseline is gone — the software
> rasterizer was deleted and the renderer is path-traced-only.

## Build & Run

```bash
./build.sh
./quake_metal -window -width 1280 -height 720 +map start
```

> **Note:** You must provide your own `id1/pak0.pak` (and `pak1.pak` for the full game) in the project root or specify `-basedir`.
