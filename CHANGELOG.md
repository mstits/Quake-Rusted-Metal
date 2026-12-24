# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

### Branch integration

- Merged `audit-fixes-dharness1-5` and its ancestor `perf-gpu-levers` in `4d37d5c`. See the [integration record](STAGE_TEST_PLAN.md) for the exact tips, verification results and commands.
- Added `r_rt_gi_halfres` and `r_rt_tg` as optional GPU controls. Both default to zero.
- Moved both GitHub Actions jobs to `macos-latest` after the macOS 14 runner became unavailable.

### Loading and stability

- Clear the loading plaque when a demo, save or map load fails. Skip the plaque when the demo list is empty.
- Keep Metal ray-tracing arguments separate for each frame in flight. Fix texture usage and acceleration structure scratch allocations flagged by Metal validation.
- Retain the shader archive until shutdown and replace the disk cache only after serialization succeeds.
- Restore saved audio volume, handle DMA wraparound and add playback checks for Core Audio and PHASE.

### Diagnostics

- Add `tests/verify_loading.py` for map changes and a failed demo during reconnect. `MQ_CAPTURE_DIR` saves composited frames and loading plaques.
- Add `tests/benchmark.py` for real-time windowed and offscreen FPS, GPU frame pacing and error counts. Classic `timedemo` now supports `-benchstats` for its best 60-frame interval.

### Performance

- **Split BLAS is the default** (`r_rt_split_blas 1`) — the world BLAS builds once per map; per-frame GPU acceleration-structure work is only the small entity BLAS (refit in place on stable topology) plus a 2-instance IAS. The `r_gpuprofile` BuildRTX phase dropped **6.9 ms → 0.3 ms per frame** on e1m1. Required fixing a latent split-path shader bug (entity hits sampled world-triangle UVs: `indices[]`/`vertices[]` reads weren't instance-rebased, only `triTexInfos[]` was) and releasing the cached world BLAS on map change.
- **No CPU waits in the AS build path** — the three `waitUntilCompleted` calls (world BLAS, entity BLAS, IAS) are replaced by one `MTLSharedEvent` signaled after the IAS build; the RT dispatch GPU-waits on it. The CoreML/MPS denoise pre-pass likewise encodes into the caller's command buffer instead of blocking a private queue mid-frame.
- **Per-frame buffer churn eliminated** — `MQUploadRing`, a grow-only triple-buffered upload ring for every per-frame CPU→GPU buffer (RT vertex/index, TriTexInfo, dynamic lights, instance descriptors, entity BLAS buffers, particles). Rings rather than one reused buffer because `contents()` writes aren't hazard-tracked against in-flight GPU reads. The sprite pass swapped two `newBuffer` calls per sprite per frame for `setVertexBytes` + a static index strip.
- **Occlusion-only rays end traversal at the first hit** — the key-light shadow, dynamic-light shadow, and ReSTIR visibility rays use an `accept_any_intersection` intersector; identical output, cheaper BVH walk.
- **Toolchain** — `lto = "fat"` + `codegen-units = 1` for `libquakecore.a`, `target-cpu=native` (Rust) and `-mcpu=native` (C/C++/ObjC). Byte-exact determinism re-verified by `tests/verify_sim.sh` after the flag change.
- **Benchmark harness** — `tests/bench_timedemo.sh` + a `-timedemoexit` engine flag run unattended timedemo sweeps with per-demo mean/min/max/stdev and `MQ_BENCH_ARGS` A/B support. The harness requests fullscreen. Display pacing can still affect results. `r_gpuprofile` now separates semaphore wait, `nextDrawable` wait, CPU encode, and true per-command-buffer GPU time (60-frame averages). The `sv_parallel 2` self-check reuses persistent snapshot buffers instead of two ~1 MB allocations per frame.

### Rust Core Migration

- **The render front-end is ALL Rust — 2 compiled core C files remain** (`console.c`/`host.c`, the irreducible variadic/setjmp shims). The finale, `r_main.c`+`r_misc.c`, moved the shared render globals (`r_refdef`, `vpn`/`vright`/`vup`, `r_framecount`, `d_lightstylevalue`, ...) into Rust-owned statics that `vid_metal.cpp` now links against, with `R_RenderView`/`R_SetupFrame`/`R_MarkLeaves` as Rust orchestration. The pure cores are parity-proven (`r_main_parity`): R_SetVrect, R_ViewChanged (bytewise across the whole refdef + 32 outputs — the suite caught two 1-ULP float-promotion transcription bugs before they shipped), R_InitTextures. Dead software-raster residue (R_InitTurb, the frustum-index machinery) deleted.
- **The render front-end is 5/7 Rust** — after `r_light`, four more slices landed parity-first, each bit-exact against its frozen C before retirement: `r_part` (the particle system — all 52 libc `rand()` call sites preserved 1:1 so the in-game stream stays byte-exact, free/active list order compared, staged Metal-pass sequence as an order probe), `r_sprite` (frame-group selection + the 5-type billboard orientation math), `r_sky` (the live `R_InitSky`/`R_SetSkyFrame` pair; the dead software compositors `R_MakeSky`/`R_GenSkyTile*` deleted — the RT shader does sky procedurally), and `r_efrag` (static-entity fragment linking with chain-order parity; dead `R_StoreEfrags`/`R_SplitEntityOnNode2` deleted).
- **r_light.c ported parity-first** — the first render-front-end slice. `quakecore::r_light` (lightstyle animation, dynamic-light BSP marking, lightmap point sampling) proven bit-exact against the frozen C over fuzzed lightstyle tables and synthetic lightmapped BSP trees (`r_light_parity`) before the C was retired. The "no byte-exact safety net" premise stalling RASTERIZER_FRONTEND_DECISION.md is disproven by example; the recipe extends to the remaining 6 front-end files.
- **SV_FlyMove extracted + diff-tested** (PIVOT step 3) — the sliding-clip loop now lives in `sv_phys_pure::fly_move` behind a driver trait isolating the impure edges (traces, FL_ONGROUND bookkeeping, QuakeC impact callbacks); 200k scripted moves bit-exact across every exit path, and the engine rewiring verified an observable no-op (bit-identical 600-frame STATEHASH streams pre/post). Plus `ftos`/`vtos`/`changeyaw` pure cores with parity suites (formatting verified against macOS printf including half-even ties).
- **Panic-class sweep** — the dominant port defect class (Rust bounds-checks turning C's guarded/benign OOB into aborts on hostile input) swept across the client parsers, QuakeC builtins, command buffer, keys, and menu: truncated svc_sound/svc_spawnstatic messages, hostile svc_setview entities, precache-table exhaustion, oversized command lines, and unbounded name cvars now clamp or no-op exactly where C fell through, instead of aborting.

The engine's game logic has been incrementally ported from C to Rust (compiled into `libquakecore.a`, linked into the same binary, validated **byte-for-byte** against the frozen C original by a differential harness). The engine is now almost entirely Rust: **57 modules in `rust/quakecore`**, with **only 2 compiled core `.c` files remaining** — `console.c`/`host.c`, the irreducible variadic-`printf`/`setjmp` shims. The entire render front-end ported parity-first. The C version of a module is removed from `build.sh` only after its Rust replacement passes byte-exact parity. See [PLAN.md](PLAN.md) / [PIVOT.md](PIVOT.md).

- **Simulation** — `world` (BSP hull tracing), `sv_phys`, `sv_move`, `sv_main`, `sv_user`. The **edict arena moved into Rust ownership** (`pr_edict_arena`), unblocking the parallel sim: `rust/bench` shows `SV_Move` collision scaling **~14× across cores, bit-identical to single-threaded** (work-stealing `workpool` + `sim_islands` scaffolding).
- **QuakeC VM** — `pr_exec` (bytecode dispatch), `pr_edict` (`progs.dat` load + field parsing), `pr_cmds` (builtins). Bounds-checked; untrusted bytecode can't escape the arena.
- **Untrusted parsers** (the memory-safety headline) — `qcommon` MSG/SZ cursor + string utils, `cl_parse` (network `svc_*`), `model` (`.bsp`/`.mdl`/`.spr` loaders), `wad`. Over-reads on malformed input become clean errors instead of walking off the buffer.
- **Sound** — the whole sound system is now Rust: `snd_mix` (mixer: scaletable, paint loops, transfer), `snd_mem` (WAV loader, bounds-hardened), and `snd_dma` (the driver — the sound-globals ownership pivot; Rust now owns `channels`/`shm`/the 11 cvars) all fully retired.
- **Client + view** — `cl_main`, `cl_input`, `cl_demo`, `cl_tent`; `view` (9 leaf calcs), `screen` (FOV + PCX screenshot), `chase`.
- **Net drivers** — `net_loop` (single-player loopback), `net_vcr` (VCR debug record/playback), and `net_dgrm` retired; the Network.framework UDP transport stays native (`net_apple.cpp`). The `net_drivers[]`/`net_landrivers[]` dispatch tables (formerly `net_macos.c`, the last platform net file) are now layout-asserted `#[no_mangle]` Rust statics — pure data whose function pointers already resolved to Rust.
- **Spine + leaves** — `cmd`, `cvar`, `zone` (the Hunk allocator), `mathlib`, `crc`, `keys`, `console`, `draw`, `sbar`, `screen`, `view`, `menu`, `host` frame clock.
- **`jemalloc`** as the engine's global allocator (engine build only; the difftest harness keeps system malloc).

### Renderer — software rasterizer deleted (path-traced-only)

The 1996 software rasterizer is **removed**. The Metal path tracer is now the sole world renderer; `vid.buffer` carries only the 2D HUD/console/menu overlay (drawn by the Rust `draw`/`sbar`/`console`/`screen` modules) and is composited over the path tracer by chroma-key (palette index 254 reveals the RT image).

- **Particles → Metal** — particle simulation now feeds a dedicated Metal billboard pass (colored quads) depth-tested against the path tracer's `_pRTDepthTexture`, replacing the software particle draw.
- **Sprites → Metal** — sprite rendering moved to a dedicated Metal pass (textured, alpha-keyed billboards), likewise depth-tested against the RT depth texture.
- **Software rasterizer deleted** — the `R_EdgeDrawing` scanline path was removed, the renderer made path-traced-only, and ~19 software-raster files (all `d_*` device rasterizers plus `r_bsp`/`r_surf`/`r_edge`/`r_alias`/`r_draw`/…) were deleted. The `D_*` device layer is now a no-op stub (`src/macos/d_stubs.c`) kept only so the surviving front-end links.
- **Render front-end retained in C** — a 7-file front-end (`r_efrag`/`r_light`/`r_main`/`r_misc`/`r_part`/`r_sky`/`r_sprite` — view setup, PVS, lighting, sky, particle/sprite gather) still feeds the path tracer and remains the next porting candidate.
- The migration now stands at **9 compiled core `.c` files** total.

### Added

- **ReSTIR temporal + spatial reservoir reuse** — `r_restir` is now true ReSTIR DI, not per-frame RIS. Per-pixel reservoirs persist across frames in ping-pong private device buffers (16 bytes/pixel). Each frame streams 4 fresh emissive candidates, then merges the motion-reprojected reservoir from the previous frame (temporal, `M` clamped to 20) and two neighbor reservoirs from the previous-frame buffer (spatial, `M` clamped to 8), re-evaluating each merged sample's target function at the current shading point. Converges with a single shadow ray per pixel. Reservoirs store the emissive-list slot (not a global triangle index) and reset for one frame on map load, so a stale entry can never index geometry out of bounds.
- **PostFX pipeline-variant cache wired** — `GetPostFXPipeline(mask)` lazily builds and caches a compositor pipeline specialized for a 5-bit function-constant mask (SSAO / CRT / Liquid Glass / chromatic aberration / high-contrast HUD), selected per-frame from current settings. Disabled stages are now dead-code-eliminated by the Metal compiler instead of runtime-branched per pixel. The all-on variant aliases the existing default pipeline, so the common path never rebuilds.
- **`CircleBuffer` concurrency test** (`tests/test_ringbuffer.cpp`) — wrap-around, underrun, and a 2,000,000-frame single-producer/single-consumer stress test verifying no torn frames, FIFO order, and a monotonic `framesConsumed`. The class moved to `src/macos/circlebuffer.hpp` so it can be tested without linking Core Audio.

### Changed

- **The parallel simulation is ON by default** — `sv_parallel` now defaults to 1 (hybrid: parallel-safe entities across the work pool, everyone else serial in index order). Gated by the new `tests/verify_sim.sh`, a headless byte-exact harness that runs the same scripted `-dedicated` scenario serial and parallel and diffs the per-frame `STATEHASH` streams; small parallel sets (< 32 entities, i.e. vanilla play) step serially since pool dispatch would cost more than it saves, with identical results by construction. `sv_parallel 2` remains the per-frame serial-vs-parallel self-check. New `sv_simprof` prints a once-a-second `SV_Physics` ms/frame readout — the live-frame measurement PIVOT's gate asks for.
- **`sv_debris` — the battlefield never cleans up** (off by default) — a QuakeC bounce entity coming to rest (a gib landing) leaves 3 permanent engine-owned `SOLID_NOT` bounce chunks, exactly the entity class the parallel set simulates for free. Spawns are deferred and index-sorted so edict allocation order is independent of thread scheduling: validated bit-identical serial-vs-parallel with the hook firing (`gibstorm n 1` tags its gibs as QC entities to exercise the path headlessly). Off by default because spawning edicts is observable to progs.
- **MetalFX Temporal output is now presented** — the temporal scaler was encoded every frame (Halton jitter, RT depth, motion vectors) but the composite sampled the internal-res RT texture, discarding the upscale. The composite now binds the MetalFX output when the scaler ran; the scaler encode moved after the particle/sprite billboard passes so billboards appear in the upscaled image; and the temporal-reset flag is latched at frame start (the mid-encode clear was hiding map-change resets from both the scaler and the SVGF reprojection gate).
- **SVGF variance is now consumed** — at `r_svgf 2` the bilateral à-trous kernel reads the `svgfVariance` output and scales its color edge-stop with `sqrt(variance)`: noisy/disoccluded pixels smooth harder, converged pixels tighten toward passthrough. Previously the variance texture was computed and never read.
- **Header-aware incremental build** — `build.sh` now consumes clang `-MMD` depfiles, so an object rebuilds when any header it includes changes, not just when its own source file is touched. Previously, editing a shared header (`quakedef.h`, `Metal_Settings.h`, …) silently produced a stale binary. The Swift launcher also rebuilds when its bridging header changes.

---

## [1.4.0] — 2026-04-19

### Added

- **BLAS refit path** — when the frame's triangle count matches the previous frame's, the per-frame BLAS update now uses `refitAccelerationStructure` instead of rebuilding from scratch. 3–5× faster on Apple Silicon for stable-topology frames.
- **Split world/entity BLAS** behind `r_rt_split_blas`. World BLAS is built once per map (cache keyed on worldmodel pointer + surface count) and reused; entity BLAS rebuilds per frame for moving geometry. The shader now always traverses an `instance_acceleration_structure` with a per-instance offsets buffer, so the single-BLAS fallback is a 1-instance IAS wrapping the unified BLAS — no shader fork.
- **ReSTIR DI** behind `r_restir`. Per-pixel weighted reservoir importance sampling over a CPU-side emissive-triangle list (built from the atlas' brightest texels via 8×8 grid-sample). 4 candidates per pixel, RIS-weighted selection feeding the shadow-ray probe.
- **Argument buffer consolidation**. RT ray dispatch now binds a single `MTLArgumentEncoder`-populated buffer at slot 5 holding the 6 device pointers previously passed one-slot-at-a-time (skins atlas, entities, motion vectors, emissive list, reservoirs, instance offsets). Per-frame encode cost is a cache-line write; shader decode is zero overhead.
- **PostFX function constants** — 5 `MTLFunctionConstantValues` (`fc_ssao`, `fc_crt`, `fc_liquidglass`, `fc_chroma`, `fc_hc_hud`) let the compositor fragment pipeline compile out disabled stages rather than runtime-branch. Default pipeline binds all 5 to true; infrastructure in place for cache-keyed specialized variants.
- **CoreML `MLModel` load at init** — `MQ_Denoiser.mlmodelc` / `MQ_RealESRGAN.mlmodelc` are loaded with `MLComputeUnitsAll` so they run on the ANE. `scripts/create_coreml_models.py` ships deterministic multi-layer conv networks (soft-Gaussian residual denoiser; bilinear 4× + unsharp 3×3 upscaler) as the baked weights; drop in a trained Real-ESRGAN checkpoint to override.
- **`vid_vsync`** cvar (0=uncapped, 1=display sync). Hot-applied via `CAMetalLayer.displaySyncEnabled` on the main thread.
- **`vid_fullscreen`** cvar. Flips the window through `-[NSWindow toggleFullScreen:]`; the collection behavior is set to `NSWindowCollectionBehaviorFullScreenPrimary` at window creation.
- **`MQBridge_ToggleCvar`** for the launcher to flip bool cvars atomically without relying on a legacy `toggle` console command.
- **Launcher header bar** gains **Screenshot** and **Fullscreen** buttons.
- **Launcher Settings bottom bar** gains **Reset Defaults** — mirrors `MQ_InitSettings`' values on the Swift side.
- **GPU command / encoder labels** (`MQ.RT+Compose`, `RT.Raytrace`, `SVGF.Reproject`, `SVGF.Variance`, `Denoise.Atrous`, `BLAS Build`/`BLAS Refit`) so Instruments and the Metal Debugger group work under readable names.
- **SVGF full variance-guided path** — separate `svgfVariance` compute kernel + RG16Float moments + R16Float variance textures. `r_svgf 2` enables the variance-aware bilateral modulation; `r_svgf 1` keeps the older reprojection-only path.
- **MetalFX Frame Interpolation** fully wired through `MQ_FrameInterp.m` (an ObjC shim that imports `<MetalFX/MetalFX.h>`). Creates a real `MTLFXFrameInterpolator`, encodes a synthesized middle frame between each render, blits the result back into a prev-frame history texture. Gated behind `r_frameinterp`.
- **MTLResidencySet** (macOS 15+) via `MQ_Residency.m` — texture atlas and meshlet buffer are pinned as resident across frames.
- **RT water refraction** — Snell's-law refracted secondary ray samples underwater geometry with depth-attenuated fog; Fresnel Schlick mixes reflection vs refraction.
- **Underwater volumetric fog** when the listener is submerged, with hash-noise density, distinct from the open-air fog curve.
- **Alpha-cutout atlas encoding** — palette index 255 now writes alpha=0 so transparent texels are distinguishable to the RT path.
- **In-game FPS overlay** via new `showfps` cvar; top-right corner, 0.25s smoothing window.
- **`mq_info` + `dumpcvars` console commands** — report hardware / feature state and list every registered cvar.
- **SharePlay Group Activity** (`QuakeGroupActivity`) with engine-side observer that auto-issues `connect <addr>` on incoming session joins; Multiplayer tab now has a **Share via FaceTime** button alongside **Scan LAN**.
- **Game Center auth UI** now presents the sign-in view controller as a sheet on the game window instead of logging "UI needed" and bailing.
- **MetricKit diagnostic subscriber** — crash / hang payloads write to `~/Library/Application Support/MetalQuake/` as JSON on the next launch.
- **Launcher hot-reload** — FOV, gamma, HUD scale, SFX/music volumes, sensitivity, deadzone, rumble intensity, invert-Y, raw-mouse all re-sync cvars as sliders move, not just on Apply.
- **Minimal test harness** (`tests/run.sh`) with two passing tests that covers settings round-trip (caught a real parser bug) and UDP address compare semantics.
- **Distribution pipeline docs** — `build.sh` now honors `MQ_SIGN_IDENTITY`, ships `--options runtime`, and the inline comment block documents the full `notarytool` + `stapler` flow.
- **Modifier-key event routing** — `NSEventTypeFlagsChanged` handler translates Shift/Ctrl/Option transitions to `Key_Event(K_SHIFT/K_CTRL/K_ALT)` so the console `~` + `_` path and bind targets that need modifier state actually receive it.
- **View-section launcher sliders** — FOV, gamma, HUD scale exposed in the SwiftUI settings tab, bound to `Metal_Settings` fields and hot-applied through `MQBridge_SetCvarFloat`.
- **PHASE asset dedup** by sound name; stereo-channel assignment fix (was collapsing to mono on any 2-ch sample).

### Fixed

- **Settings parser dropped every field** — the loader's `fscanf("%63s %f")` aborted on the first `//` comment line in the saved config, so loads silently fell back to defaults. Switched to line-by-line `fgets` with comment skipping.
- **Video Options menu label overlap** — `Chr. Aberration:` and `Underwater FX:` ran past the ON/OFF value column. Shortened to `Chroma AB:` / `Water FX:` and `Liquid Glass:` → `Glass HUD:`.
- **Bilateral denoiser "plastic wrap" look** — pass count cut from 3 to 2 (dropped the step-width-4 pass that was bleeding across pixel-art texel boundaries) and `sigmaColor` tightened from 0.1 to 0.035.
- **`MQ_ApplySettings` silently forced `neural_denoise` on** when `rt_quality >= HIGH`; now leaves the user's choice alone.
- **SharePlay class lookup failed** at runtime — added `@objc(MQSharePlayManager)` pinning so `NSClassFromString` resolves.
- **RT bias self-shadowing small geometry** — shadow-ray bias scales with hit distance now.
- **Core Audio ring buffer race** — added per-operation memory_order_acquire/release fences; introduced `framesConsumed` atomic so `SNDDMA_GetDMAPos` reports the right DMA index.

---

## [1.3.0] — 2026-04-19

### Fixed

- **Dead CoreML module**. `MPSGraph` executables were declared but never compiled, so `MQ_CoreML_Denoise` / `MQ_CoreML_UpscaleTexture` early-returned `-1` on every call — the whole module was inert. Rewritten to use `MPSImageGaussianBlur` for the per-frame denoiser (GPU-native, no CPU round-trip) and an honest `MPSGraph resizeBilinear` for the upscaler.
- **Settings never persisted**. `MQ_SaveSettings` / `MQ_LoadSettings` existed but had no callers. Now invoked from `sys_macos.m` at Host_Init / before Host_Shutdown, covering all 28 struct fields instead of 16. Forward-compatible (unknown keys silently skipped on load).
- **PHASE BSP occlusion**. Function body was a comment-only stub. Now triangulates `cl.worldmodel->surfaces` into an `MDLMesh`, builds a `PHASEShape` + `PHASEOccluder`, and logs the tri/vert count per map.
- **Net driver sender address**. `StartReceiving` wrote a zeroed `qsockaddr` for every inbound packet, making peers indistinguishable. Now extracts hostname/port via `nw_endpoint_get_hostname` + `nw_endpoint_get_port`.
- **`UDP_CheckNewConnections`** permanently returned `-1`; now dequeues from a `PushPendingConnection` ring populated by the `nw_listener` handler.
- **`UDP_OpenSocket`** returned a virtual index with no binding; now sets a local endpoint on the connection parameters.
- **`_blasEvent` leak** — static-inside-function allocated one `MTLSharedEvent` per process and never released. Moved to module scope and released in `VID_Shutdown`.
- **Per-frame BLAS buffer churn**. `_pRTVertexBuffer` / `_pRTIndexBuffer` were `release()`'d and re-`newBuffer()`'d every frame. Now grow-only with `memcpy` into shared storage.
- **`SNDDMA_GetDMAPos` unit mismatch**. Was returning the proxy ring-buffer's head modulo `sn.samples`, but the ring buffer is a different size than `sn.buffer`. Added a monotonic `framesConsumed` atomic that's scaled into `sn.samples`-space correctly.
- **ARC missing on `.m` files**. `build.sh` passed `-fobjc-arc` in `CXXFLAGS` only; Objective-C files compiled without ARC while using ARC idioms. Now `OBJCFLAGS` applies `-fobjc-arc` to `.m` files specifically.
- **`Info.plist` minimal**. Added `CFBundleShortVersionString`, `CFBundleVersion`, `LSMinimumSystemVersion`, `NSHumanReadableCopyright`, controller metadata, `NSSupportsAutomaticGraphicsSwitching`, and an ad-hoc codesign step.
- **`CMakeLists.txt` out of sync**. Missing six modern `src/macos/` sources; no MPS/PHASE framework links. Synced with `build.sh`.
- **Event-pump autorelease pressure**. Moved the `@autoreleasepool` to wrap each inner event-dequeue iteration so high-rate mouse events drain per-event instead of per-frame.

### Added

- **Weapon-aware adaptive triggers** (DualSense). On weapon-switch edge, right-trigger mode reprograms to match the weapon's feel (Axe=off, SSG=heavy break, Nailgun=vibration, Rocket=max resistance, etc.) rather than a fixed global profile.
- **Gyro aim** via `GCMotion`. `joy_gyro_enabled` / `joy_gyro_yaw` / `joy_gyro_pitch` cvars. Additive on top of stick aim.
- **Controller battery warnings**. `GCDeviceBattery` poll, throttled to once per minute, fires below 15% when not charging.
- **PHASE environment model swap**. Listener leaf `contents` (water / slime / lava / air) drives the `PHASEGeometricSpreadingDistanceModelParameters` cull distance.
- **Mesh-shader LOD uniforms** (`lodNearDistance`, `lodFarDistance`). Beyond the near threshold, object shader emits every *k*-th triangle up to a 4× reduction.
- **SVGF temporal reprojection** behind `r_svgf`. History texture + compute kernel that warps previous denoised output through current motion vectors and blends with current frame. Disabled by default; foundation for full SVGF.
- **Frame Interpolation probe** (`r_frameinterp` cvar + `objc_getClass("MTLFXFrameInterpolator")` at VID_Init). Detection only; encode wiring pending.

---

## [1.2.0] — 2026-04-02

### Added

- **Metal Underwater Warp Shader**: GPU-accelerated sine-wave UV distortion replaces broken software `D_WarpScreen` path. Multi-octave warp with organic feel, gated by BSP leaf contents.
- **CRT Scanline Filter**: Retro monitor emulation with barrel distortion, per-row scanline darkening, phosphor RGB sub-pixel tinting, warm edge vignette, and bright-pixel bloom.
- **Liquid Glass HUD**: Frosted glass overlay on the status bar region with 5-tap weighted blur, blue-white glass tint, animated specular edge ribbon, and chromatic aberration.
- **MetalFX Temporal Scaler**: Halton(2,3) jittered temporal upscaling (640×480 → 1280×960) using RT depth and motion vectors.
- **SSAO**: 8-sample hemisphere kernel with hash-based per-pixel rotation on the RT depth buffer. Range-checked with smoothstep falloff, 60% max darkening.
- **EDR/HDR Output**: Extended Dynamic Range for XDR displays. Highlight expansion allows bright pixels to exceed 1.0 (up to 2.0 peak).
- **Video Options Menu**: 12-item in-game settings panel: Resolution, Raytracing, MetalFX (OFF/Spatial/Temporal), Denoise, SSAO, EDR/HDR, Sensitivity, Auto-aim, CRT Mode, Liquid Glass, Underwater FX, Apply.
- **PostFX Pipeline**: Extensible `PostFXUniforms` struct with 12 fields for hot-toggleable GPU shader effects.
- **CoreML ANE Models**: Placeholder denoiser and Real-ESRGAN upscaler loading on Apple Neural Engine.
- **Settings Persistence**: All rendering features saved/loaded from `id1/metal_quake.cfg`.

### Changed

- **arm64 Memory Modernization**: Complete engine limit overhaul for Apple Silicon:
  - Hunk memory: 32MB → 256MB
  - Zone memory: 48KB → 512KB
  - Edge/surface/span buffers: 65K/16K/65K (from 2.4K/800/3K)
  - MAX_EDICTS: 600 → 2,048 (L2 cache friendly)
  - MAX_PARTICLES: 2,048 → 16,384
  - MAX_VISEDICTS: 256 → 2,048
  - MAX_EFRAGS: 640 → 4,096
  - MAX_DLIGHTS: 32 → 64
  - MAX_OSPATH: 128 → 1,024
  - MAX_MSGLEN: 8,000 → 32,000
- **Static Edge Buffers**: `ledges[]`/`lsurfs[]` moved from stack to BSS — prevents 6MB stack overflow.
- **Edge Overflow Protection**: Bounds check in `R_EmitEdge` returns early instead of corrupting linked lists.

### Fixed

- **Water Area Freeze**: Disabled software `D_WarpScreen` path which generated edges with corrupt `u` values creating circular linked lists in `R_InsertNewEdges`.
- **CoreML Model Missing**: Both `.mlmodelc` assets now present and loading on ANE.

---

## [1.1.0] — 2026-04-02

### Added

- **RT Quality Gating**: `rtQuality` uniform controls shadow ray and GI bounce dispatch.
- **Settings Lifecycle**: `MQ_InitSettings()` → `MQ_LoadSettings()` at startup; `MQ_SaveSettings()` on quit.
- **Game Center Authentication**: `MQ_GameCenter_Init()` fires on engine startup.
- **CoreML Initialization**: `MQ_CoreML_Init()` called with Metal device reference in `VID_Init`.
- **Auto-Denoise**: Denoiser automatically enabled when RT quality is HIGH or above.

### Changed

- `MQ_ApplySettings()` now handles PHASE audio routing implicitly.
- `Host_Shutdown` now calls `MQ_CoreML_Shutdown()` for clean resource release.
- RT shader `raytraceMain` accepts quality parameter at `buffer(15)`.
- Compositor fragment shader accepts `postFX` uniform at `buffer(1)`.

---

## [1.0.0] — 2026-04-01

### Added

- **Metal Rendering Backend** via `metal-cpp` (`vid_metal.cpp`).
- **Hybrid Chromakey Compositing**: Software renderer bypasses 3D world when RT is enabled, clearing to palette index 255. Metal fragment shader composites RT world behind software HUD.
- **Hardware Raytracing**: BSP geometry extraction, BLAS/IAS acceleration structures, and Metal compute kernel for hardware-accelerated intersection.
- **MetalFX Spatial Upscaling**: `MTLFXSpatialScaler` upscales 320×240 internal buffer to window resolution.
- **Core Audio Driver**: Lock-free `CircleBuffer` bridging Quake's synchronous mixer with Core Audio's pull callback using atomic memory ordering.
- **Game Controller Support**: `GCExtendedGamepad` with hot-plug, dual thumbstick input, and `joy_sensitivity` cvar.
- **DualSense Adaptive Triggers**: Right trigger feedback on weapon fire.
- **Core Haptics Integration**: `CHHapticEngine` per-controller with transient haptic events.
- **Network.framework UDP Driver**: Replaces BSD sockets with Apple's modern networking stack.
- **Dynamic Resolution Menu**: Custom Video Options menu for live window resizing.
- **Unlimited Framerate**: VSync disabled, 100+ FPS on Apple Silicon.
- **ARM64 Alignment Fixes**: `UNALIGNED_OK` disabled, `SwapPic` endianness calls added.

### Changed

- Forced internal software renderer resolution to 320×240 for stable HUD proportions.
- Replaced legacy DMA audio with Core Audio `AudioUnit` pipeline.

### Fixed

- `EXC_ARM_DA_ALIGN` faults on Apple Silicon by disabling unaligned access.
- HUD alignment issues at non-standard resolutions.
