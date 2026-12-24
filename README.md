# Quake Rusted Metal

Maintained by [mstits](https://github.com/mstits).

A native Apple Silicon port of Quake built on [Metal-Quake](https://github.com/mstits/Metal-Quake).
The game logic runs in Rust, with Metal ray tracing, MetalFX upscaling and
Core Audio or PHASE for sound. The project began as a way to learn Rust
by porting a working engine one subsystem at a time.

[Build and run](#build) · [FPS measurements](#performance) · [Tests and diagnostics](tests/README.md) · [Branch integration and verification](STAGE_TEST_PLAN.md)

https://github.com/user-attachments/assets/02becaa7-26ac-405a-abb8-07c354343af2


---

## Engine overview

- **Rendering** uses Metal ray tracing for the world and separate, depth-tested passes for particles and sprites. The experimental mesh shader pipeline is disabled.
- **Frame encoding** uses `dispatch_apply` to encode compute and compositing work in parallel. Each frame in flight gets its own ray-tracing argument buffer.
- **Post-processing** includes CRT scanlines, Liquid Glass HUD, SSAO, EDR, ACES tone mapping, depth of field, bloom and underwater distortion.
- **GPU denoising** uses a bilateral filter by default. Set `MQ_MPS_DENOISE=1` to try the MPS Gaussian blur.
- **Audio** supports a Core Audio mixer and PHASE spatial playback. For silent output, check the launcher volume, the console `volume` value and any `autoexec.cfg` overrides. `MQ_AUDIO_TRACE=1` prints playback counters on exit.

---

## Rust Core Migration

The Rust core builds as `libquakecore.a`. It includes the server, physics,
QuakeC VM, networking, audio mixer, client and rendering front end. The build
compiles two C files from `src/core/`. `console.c` and `host.c` handle
variadic output and the `setjmp` recovery point. The QuakeC interpreter
runs in Rust, with the variadic `PR_RunError` wrapper in
`src/macos/pr_runerror.c`. The platform layer
handles Metal command encoding, macOS windows and device integration.

The differential tests compare selected Rust functions with frozen C
implementations using identical inputs. They cover specific behaviors,
including floating-point bit patterns, particle randomness and sprite math.

```mermaid
flowchart LR
    subgraph Spine[Compiled C + Apple layer · native by design]
        Host[host.c + console.c shims<br/>variadic printf · setjmp landing pad]
        Apple[Metal RT · PostFX · CoreAudio · net_apple UDP driver]
    end

    subgraph Core[libquakecore.a — Rust]
        Sim[Server + physics<br/>sv_main / phys / move / user · world]
        Client[Client<br/>cl_main / parse / input / demo / tent]
        VM[QuakeC VM<br/>pr_exec · pr_edict · pr_cmds]
        Parse[Parsers / utils<br/>qcommon · model · wad · crc · math]
        Snd[Sound<br/>snd_mix mixer · snd_mem loader · snd_dma driver]
        Rfe[Render front-end<br/>r_main · r_misc · r_light · r_part · r_sprite · r_sky · r_efrag]
        Infra[cmd · cvar · host · keys · console · draw · screen · view · sbar · menu · zone · chase · net_main/dgrm/loop/vcr]
    end

    subgraph Diff[Differential harness · rust/difftest]
        Cref[frozen C reference]
        Cmp[bit-compare every ported fn]
    end

    Host --> Sim & Client & VM & Snd & Infra & Rfe
    Rfe -. camera/PVS · stages particles/sprites + 2D overlay .-> Apple
    Apple -. calls .-> Snd & Sim
    Core -. each fn .-> Cref --> Cmp
```

**Where it stands** (the [PLAN.md](PLAN.md) phases):

| Phase | Scope | Status |
|---|---|---|
| 0 — Scaffolding | build seam · `bindgen`/`cbindgen` FFI · diff harness | ✅ |
| 1 — Pure leaves | `mathlib`, `crc` | ✅ |
| 2 — Untrusted parsers | `qcommon` MSG/SZ, `cl_parse`, `model`, `wad` | ✅ |
| 3 — QuakeC VM | `pr_exec`, `pr_edict`, `pr_cmds` | ✅ |
| 4 — Simulation pivot | `world`, `sv_move`, `sv_phys` + the edict arena moved into **Rust ownership** | ✅ |
| beyond — spine + client + net + sound | `cmd`, `cvar`, `host`, `keys`, `console`, `draw`, `sbar`, `screen`, `view`, `menu`; the client (`cl_main`/`input`/`parse`/`demo`/`tent`); the net drivers (`net_main`/`dgrm`/`loop`/`vcr`); the whole sound system (`snd_dma`/`mix`/`mem`) | ✅ |
| renderer — rasterizer kill | software rasterizer **deleted**; world rendered solely by the Metal path tracer; particles + sprites moved to dedicated Metal passes | ✅ |

See [PLAN.md](PLAN.md) for migration goals. The engine still uses unsafe Rust and native interfaces.

---

## Feature Status

**Shipped** features are available in the build. Some require compatible
hardware, optional assets or a console setting. **In Motion** marks
experimental or disabled features.

| Layer | Apple Framework | Status | What It Does |
| --- | --- | --- | --- |
| **Rendering** | Metal | Shipped | Metal device, texture pipeline, path-traced world + Metal particle/sprite passes, chroma-key compositor over a 2D overlay |
| **Ray Tracing** | Metal RT | Shipped | BLAS from BSP geometry, RT intersection, dynamic GI + emissive surfaces |
| **Post-Processing** | Metal Fragment | Shipped | CRT scanlines, Liquid Glass HUD, SSAO, EDR/HDR, ACES tonemapping, DoF, bloom |
| **Upscaling** | MetalFX | Shipped | Temporal (640→1280, Halton jitter + RT depth/motion) — presented in the composite |
| **Legacy Audio** | Core Audio | Shipped | Lock-free ring buffer, async pull model |
| **Spatial Audio** | PHASE | Shipped | Physically-modeled sound with BSP triangle-mesh occluder, per-environment distance model (water/slime/lava/air), raw PCM float32 conversion |
| **Mouse Input** | CGEvent | Shipped | Raw delta input, continuous cursor warping, robust focus survival |
| **Keyboard** | Carbon / NSEvent | Shipped | Full key mapping |
| **Controllers** | GameController | Shipped | DualSense + Xbox — sticks, triggers, D-pad, weapon-aware adaptive triggers (reprogrammed on weapon switch), optional gyro aim, low-battery warnings |
| **Threading** | GCD | Shipped | `dispatch_apply` parallel command buffer encoding and BSP leaf marking |
| **Networking** | Network.framework | Shipped | UDP driver with NWConnection/NWListener, Multipath UDP, per-packet sender endpoint extraction, pending-connection queue for `UDP_CheckNewConnections` |
| **UI** | SwiftUI | Shipped | NSPanel launcher overlay, full settings bridge to engine cvars |
| **Settings Sync** | UserDefaults | Shipped | Cross-syncs `@AppStorage` values to engine variables; settings round-trip to `id1/metal_quake.cfg` on engine start/stop |
| **SVGF Denoise** | Compute | Shipped | `r_svgf` cvar: mode 1 temporal reprojection, mode 2 full variance-guided (RG16F moments + R16F variance + dedicated `svgfVariance` kernel) |
| **Frame Interpolation** | MetalFX | In Motion | `MTLFXFrameInterpolator` encode pass runs (`r_frameinterp`); the synthesized frame is not yet presented |
| **BLAS Split** | Metal RT | Shipped | `r_rt_split_blas` cvar: world BLAS cached per map + entity BLAS per frame + 2-instance IAS with per-instance metadata offsets for correct TriTexInfo lookup |
| **ReSTIR DI** | Compute | Shipped | `r_restir` cvar: CPU builds emissive-triangle list from 8×8 atlas-grid sampling; shader does 4-candidate RIS **plus temporal (motion-reprojected) and spatial (neighbor) reservoir reuse** persisted in ping-pong device buffers — true ReSTIR, converging with one shadow ray per pixel |
| **Argument Buffers** | Metal | Shipped | 6 RT device pointers (vertices, indices, triTexInfos, dynLights, instanceOffsets, emissiveTris) encoded in a separate argument buffer for each frame in flight at slot 5 with per-resource `useResource:` annotation |
| **PostFX Function Constants** | Metal | Shipped | 5 `[[function_constant]]` toggles (SSAO, CRT, Liquid Glass, chromatic aberration, high-contrast HUD); a settings-mask-keyed pipeline cache builds + selects the specialized variant each frame so disabled stages are dead-code-eliminated, not runtime-branched |
| **GPU Denoising** | MPS / MPSGraph | Shipped | Bilateral à-trous (primary) + MPSImageGaussianBlur (opt-in via `MQ_MPS_DENOISE=1` env) |
| **CoreML Upscaler** | MLModel + ANE | Shipped | `MLModel.modelWithContentsOfURL:` loads `MQ_RealESRGAN.mlmodelc` and runs on ANE at 320×240 baked input; MPSGraph (bilinear + unsharp conv) fallback for other sizes |
| **MetalFX Temporal** | MetalFX | Shipped | 640×480 → 1280×960 upscale with Halton(2,3) jitter + RT depth + motion vectors |
| **MTLResidencySet** | Metal | Shipped | macOS 15+ pins atlas + meshlet buffers as resident via `MQ_Residency.m` shim |
| **Mesh Shaders** | Metal 3.1 | In Motion | Experimental pipeline disabled for stability |

| **BLAS Refit** | Metal RT | Shipped | `refitAccelerationStructure` on stable-topology frames (3-5× faster than rebuild) |
| **Shader Caching** | MTLBinaryArchive | Shipped | Write the pipeline archive to a temporary file and replace the cache on shutdown |
| **Crash Reporting** | MetricKit | Shipped | `MXMetricManager` subscriber writes JSON payloads to `~/Library/Application Support/MetalQuake/` |
| **SharePlay** | GroupActivities | Shipped | `QuakeGroupActivity: GroupActivity` with `MQSharePlayManager` observer; auto-`connect` on incoming session joins |
| **Game Center** | GameKit | Shipped | Authentication sheet presented on the game window; achievement + leaderboard submission on intermission |
| **OS Integration** | Game Mode | Shipped | Bundled `.app` with `LSApplicationCategoryType` + `NSGameMode` for doubled Bluetooth polling + GPU priority |

---

## Performance

```sh
python3 tests/benchmark.py high-res
python3 tests/benchmark.py ultra --offscreen
python3 tests/benchmark.py low --offscreen
```

Apple M4 Max results in FPS, using the same game pack, Core Audio, a
2560×1920 output target and uncapped rendering. The comparison uses
[Metal-Quake c9af3c5](https://github.com/mstits/Metal-Quake/commit/c9af3c5)
and this Rust build. The resolutions below are the internal ray-tracing sizes.

| Mode | Metal-Quake median | Rust median | Metal-Quake peak | Rust peak |
| --- | ---: | ---: | ---: | ---: |
| Windowed, 1264×948, temporal MetalFX | 117.1 | 113.9 | 127 | 123 |
| Offscreen, 960×720, temporal MetalFX and SVGF 2 | 393.7 | 468.3 | 454 | 510 |
| Offscreen, 320×240, MetalFX off | 1,076.6 | 1,154.5 | 1,340 | 1,287 |

The windowed results overlapped across trials. Rust had a larger advantage
in the 960×720 offscreen test. These builds also differ in their rendering
code, so the measurements cannot isolate the effect of the language port.

Each profile runs `demo1` three times. After sign-on and a one-second
warm-up, the benchmark counts completed Metal frames for eight seconds.
The peak is the highest count in a rolling one-second window. Offscreen
runs draw into private textures and skip presentation. Windowed results
include drawable waits and can vary with macOS display pacing.

For gameplay, enable `showfps 1`. Check `host_maxfps` and `vid_vsync` if
a saved configuration limits the frame rate. Both default to zero on
the client. Use `r_gpuprofile 1` for CPU and GPU timings. See the
[benchmark guide](tests/README.md#metal-frame-rates) for the settings
and the difference between real-time playback and `timedemo`.

---

## Architecture

The Metal path tracer is the sole world renderer. `R_RenderView` gathers
particles and sprites for their dedicated Metal passes and draws the 2D
overlay (HUD / console / menu) into the 8-bit `vid.buffer`; a Metal
compute kernel path-traces the world. A fragment shader composites the
two by chroma-key (palette index 254 reveals the path tracer) and runs
the 12-stage PostFX pipeline.

```mermaid
flowchart TB
    subgraph Launcher[SwiftUI Launcher]
        MQ[MQSettingsStore AppStorage]
    end

    subgraph Engine[Engine core — Rust libquakecore.a + thin C shims]
        Host[Host_Frame]
        Physics[SV_Physics · Rust-owned edicts]
        RenderView[R_RenderView gathers particles/sprites + 2D overlay → vid.buffer]
    end

    subgraph RT[Metal RT path]
        Build[BuildRTXWorld]
        IAS[Instance AS unified / split]
        Kernel[raytraceMain compute]
        SVGF[SVGF reproject + variance]
        Bilateral[Bilateral atrous]
        MFX[MetalFX Temporal]
    end

    subgraph Passes[Metal billboard passes]
        Particles[Particle pass — depth-tested vs RT depth]
        Sprites[Sprite pass — depth-tested vs RT depth]
    end

    subgraph Composite[Composite + PostFX fragment]
        Chroma[Chromakey index 254]
        PostFX[12 stage PostFX]
    end

    subgraph Audio
        CA[Core Audio ring]
        PHASE[PHASE BSP occluder]
        Haptics[CHHaptic + DualSense]
    end

    subgraph Input
        NSE[NSEvent + FlagsChanged]
        CG[CGEvent mouse deltas]
        Ctrl[GCController + gyro]
    end

    MQ -->|bridge sync| Host
    Host --> Physics --> RenderView
    Host --> Build --> IAS --> Kernel --> SVGF --> Bilateral
    RenderView --> Particles & Sprites
    Bilateral --> Particles --> Sprites --> MFX

    RenderView -->|2D overlay| Chroma
    MFX --> Chroma
    Chroma --> PostFX --> Drawable[present drawable]

    Host --> CA
    Host --> PHASE
    Host --> Haptics

    NSE --> Host
    CG --> Host
    Ctrl --> Host
```

Deep dives: [TECHNICAL.md](TECHNICAL.md) covers acceleration-structure topology,
SVGF data flow, argument buffers, ReSTIR DI, PHASE BSP occluder, the
bridge/launcher design, and the complete cvar reference — each section
has its own mermaid diagram.

---

## Build

```bash
./build.sh              # Build Rust core + C/Metal/Swift + link → Quake.app (single command, ~60s)
open build/Quake.app    # Run the game
```

**Requirements:**
- **Apple Silicon Mac** (M1+; x86-64 will fail — see `mcpu=native` in `build.sh`)
- **macOS 14.0+** (Sonoma/Sequoia/Tahoe)
- **Xcode.app** with Metal Toolchain
  ```bash
  xcodebuild -downloadComponent MetalToolchain  # Ensures metal compiler is available
  ```
- **Rust** (installed via rustup, e.g. `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`)
- **`id1/pak0.pak`** (user-provided; Quake 1 game assets not included in repo)

**What `build.sh` does:**
1. Compiles Rust core (`cargo build --release`) → `libquakecore.a`
2. Compiles Metal shaders (`.metal` → `.metallib`) with `xcrun metal`
3. Compiles C/C++/ObjC/Swift sources with clang/clang++/swiftc
4. Links everything into a single `quake_metal` executable
5. Creates `build/Quake.app` macOS app bundle with Info.plist
6. Embeds `quake_rt.metallib` in Resources/

The build is **incremental**: source changes trigger only their own recompilation; unchanged sources skip recompile.

**To rebuild a specific component:**
```bash
(cd rust && cargo build --release)           # Rebuild Rust only
xcrun metal -c src/macos/rt_shader.metal   # Rebuild Metal shaders only
rm -rf build_obj && ./build.sh             # Full clean rebuild
```

**Troubleshooting build.sh:**
- If Metal toolchain is not found: `export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`
- If Rust build fails: `rustup update` and `cargo clean`
- If linking fails: Ensure `metal-cpp` directory exists (`./download_metal_cpp.sh` if missing)

## Testing & Validation

Run from the repository root after building the app.

```sh
(cd rust && cargo test --workspace --release)
(cd rust && cargo test -p quakecore --features engine --lib)
./tests/run.sh
./tests/verify_sim.sh
python3 tests/verify_audio.py
```

The last two checks use your local game data. The simulation check compares
serial and parallel state hashes. The audio check measures mixer output and
PHASE playback events. See [tests/README.md](tests/README.md) for screenshot
capture and loading-screen diagnostics.

---

## Project Structure

```text
Quake-Rusted-Metal/
├── src/core/                     # id Tech 1 engine core — C sources and headers
│                                 # compiled C shims are console.c and host.c
├── rust/                         # Rust core — compiled into libquakecore.a
│   ├── quakecore/                #   spine · sim · client · QuakeC VM · net · sound · parsers · render front-end
│   ├── difftest/                 #   differential parity harness — frozen C vs Rust
│   └── bench/                    #   parallel-sim benchmark (SV_Move scaling validation)
├── src/macos/                    # Apple platform layer + FFI shims (32 files)
│   ├── Rendering & PostFX:
│   │   ├── vid_metal.cpp/.hpp    # Metal device, textures, pipeline lifecycle
│   │   ├── Metal_Renderer_Main.cpp  # Settings orchestration
│   │   ├── rt_shader.metal       # RT intersection + GI compute kernel
│   │   ├── MQ_MeshShaders.metal  # Experimental clustering (disabled)
│   │   ├── MQ_LiquidGlass.metal  # Refractive HUD compositor
│   │   └── MQ_CoreML.m           # SVGF + bilateral denoise + CoreML upscaler
│   ├── Engine Frame & Simulation:
│   │   ├── sys_macos.m           # macOS event loop + system layer
│   │   ├── host_native.c         # Platform glue (version string, settings dump)
│   │   ├── Metal_Settings.h      # Struct definition for live settings
│   │   └── MetalQuakeBridge.h/.m # Bridge between launcher + engine
│   ├── Input & Haptics:
│   │   ├── Sys_Tahoe_Input.mm    # Unified mouse/keyboard/controller input
│   │   └── in_gamecontroller.mm  # GameController + DualSense + Core Haptics
│   ├── Audio:
│   │   ├── snd_coreaudio.cpp/.hpp  # Core Audio ring buffer (lock-free)
│   │   └── MQ_PHASE_Audio.m      # PHASE spatial audio + dynamic float32
│   ├── Graphics Bridges:
│   │   ├── mq_particles.c/.h     # CPU→GPU staging for particle pass
│   │   └── mq_sprites.c/.h       # CPU→GPU staging for sprite pass
│   ├── Networking & Integration:
│   │   ├── net_apple.cpp         # Network.framework UDP driver (Multipath)
│   │   ├── GCD_Tasks.m/.h        # dispatch_apply utilities
│   │   ├── MQ_Ecosystem.m        # Game Center + SharePlay + Accessibility
│   │   ├── MQ_FrameInterp.m      # MetalFX Frame Interpolation (macOS 15+)
│   │   └── MQ_Residency.m        # MTLResidencySet pinning (macOS 15+)
│   ├── FFI Shims (variadic wrappers, not Rust-expressible):
│   │   ├── com_va.c              # vsprintf forwarding
│   │   ├── pr_runerror.c         # Error reporter forwarding
│   │   └── d_stubs.c             # Stub device layer (software raster deleted)
│   ├── Headers & Utilities:
│   │   ├── circlebuffer.hpp      # Lock-free ring buffer template
│   │   └── MetalQuakeLauncher.swift  # SwiftUI launcher overlay
│
├── metal-cpp/                    # Vendored Apple metal-cpp headers
├── tests/                        # Test suite
│   ├── benchmark.py             # Real-time demo1 GPU measurements
│   ├── verify_loading.py        # Level changes and aborted loading
│   ├── verify_audio.py          # Core Audio and PHASE playback
│   ├── bench_timedemo.sh        # Fullscreen benchmark (demo1/2/3 A/B testing)
│   └── verify_sim.sh            # Deterministic parallel-sim gate
├── build.sh                      # Single-command build (clang, arm64) → build/Quake.app
│                                 # Compiles Rust + C/C++/ObjC + Metal shaders
└── id1/                          # Game data directory (user-provided pak0.pak)
```

---

## Running & Configuration

**Game execution:**
```bash
./build/Quake.app/Contents/MacOS/Quake        # Direct CLI (skips launcher)
open build/Quake.app                          # Via launcher (preferred)
open build/Quake.app --args +map start    # Direct with console args
```

**Console commands:**
- **`mq_info`** — dumps hardware + feature state (M4, GPU name, supported frameworks, current settings)
- **`dumpcvars`** — lists every registered cvar with current value
- **`map <name>`** — load a level (e.g. `+map dm4` at launch)

**Environment variables (set before launching):**
```bash
# Denoise backend selection (mutually exclusive)
MQ_MPS_DENOISE=1                      # Use MPSImageGaussianBlur (instead of default bilateral)

# Code signing (if using a real identity instead of ad-hoc)
MQ_SIGN_IDENTITY="Developer ID Application: Your Name"   # Custom code signing on build

# Profiling
MQ_BENCH_ARGS="+r_rt_split_blas 0"    # Benchmark cvar A/B test
```

**Configuration persistence:**
- The SwiftUI launcher syncs settings via `@AppStorage` ↔ `id1/metal_quake.cfg`
- In-game Video Options menu mirrors all toggles live
- Settings load on engine startup, save on engine shutdown
- Manual edit: `id1/metal_quake.cfg` (loaded before game start)

> [!CAUTION]
> This repository contains **no proprietary game assets**. You must provide your own `id1/pak0.pak` in the root.
>
> Compatible with **Quake 1 pak0.pak** (1996 release). Place it in `id1/` before building.
>
> The engine needs this file to start. Check the working directory if it cannot find `gfx.wad`.

---

## New Cvars

Beyond Quake's classic console variables, the Apple Silicon port adds:

| Cvar | Default | Description |
|---|---|---|
| `vid_rtx` | 1 | Toggle path-traced world |
| `sv_parallel` | 1 | 0 serial · 1 hybrid parallel sim (default) · 2 hybrid + per-frame serial-vs-parallel self-check |
| `sv_statehash` | 0 | Per-frame deterministic sim checksum (`STATEHASH` lines); 2 adds per-entity `EDUMP` |
| `sv_simframes` | 0 | Self-terminate a scripted run after N hashed frames (verify-sim harness) |
| `sv_debris` | 0 | QC bounce entities coming to rest leave permanent engine-owned debris chunks, simulated by the parallel set |
| `sv_simprof` | 0 | Once-a-second `SV_Physics` ms/frame readout |
| `r_rt_gi_halfres` | 0 | Set to 1 for a half-resolution diffuse bounce at RT quality 2 or higher. |
| `r_rt_tg` | 0 | Ray-tracing threadgroup edge in threads. Choose 8, 16, 32 or 0 for automatic sizing. |
| `r_svgf` | 0 | 0 off · 1 temporal reprojection · 2 full variance-guided SVGF |
| `r_frameinterp` | 0 | MetalFX Frame Interpolation encode pass (macOS 15+) |
| `r_rt_split_blas` | 1 | Split world (cached per map) + entity BLAS with 2-instance IAS + offset indirection; 0 = legacy whole-scene BLAS |
| `r_gpuprofile` | 0 | 60-frame avg perf split: BuildRTX phases + semaphore/drawable/encode/GPU times |
| `r_restir` | 0 | ReSTIR DI reservoir sampling over emissive world triangles |
| `vid_vsync` | 0 | `CAMetalLayer.displaySyncEnabled` |
| `vid_fullscreen` | 0 | Toggle native fullscreen via `-[NSWindow toggleFullScreen:]` |
| `joy_gyro_enabled` | 0 | Add controller gyro deltas to view angles |
| `joy_gyro_yaw` | 30.0 | Gyro yaw sensitivity |
| `joy_gyro_pitch` | 20.0 | Gyro pitch sensitivity |
| `joy_sensitivity` | 1.0 | Global stick / gyro sensitivity scale |
| `host_maxfps` | 0 client, 72 dedicated | Frame limit in FPS. Zero removes the cap. |
| `vid_vsync` | 0 | Synchronize presentation to the display. |
| `showfps` | 0 | Top-right FPS overlay (0.25 s smoothing window) |

---

## Controller Mapping

Full gamepad support for DualSense, Xbox, and MFi controllers:

| Button | Action |
| --- | --- |
| Right Trigger | Fire (Adaptive Resistance on DualSense) |
| Left Trigger / A | Jump |
| Y / Right Bumper | Next weapon |
| Left Bumper | Previous weapon |
| B | Swim down |
| X | Use / Interact |
| Menu | Pause (Escape) |
| Left Stick | Move |
| Right Stick | Look |
| D-pad | Move (alternate) |

---

## Core Haptics & DualSense Adaptive Triggers

Every weapon has a distinct haptic profile and adaptive trigger resistance tuned for its feel:

| Weapon | Trigger Pull (DualSense) | Haptic Rumble Feel |
| --- | --- | --- |
| Axe | None | Sharp thud |
| Shotgun | Heavy pull, sudden break | Medium punch |
| Super Shotgun | Heavy pull, sudden break | Heavy double-tap |
| Nailgun | Continuous machine-gun vibration | Light rapid |
| Super Nailgun | Continuous machine-gun vibration | Medium rapid |
| Grenade Launcher | Max resistance | Deep thump |
| Rocket Launcher | Max resistance | Heavy kick |
| Lightning Gun | Smooth, constant resistance | Sustained buzz |

Damage feedback scales proportionally. Nearby explosions produce distance-attenuated low-frequency feedback.

---

## License

**GPLv2** — Fork of the Quake source code originally released by id Software.

*Quake is a registered trademark of id Software / ZeniMax Media / Microsoft.*
