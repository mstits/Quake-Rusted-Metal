# Metal Quake — Technical Architecture

Deep dive into the engine architecture. This document covers what the code
does, why it's shaped that way, and the trade-offs behind each design
choice. For a feature-level summary of what's shipped, see `CHANGELOG.md`
and `PROGRESS.md`; for build / run steps see `README.md`.

## Top-level pipeline

The Metal path tracer is the **sole world renderer** — the 1996 software
rasterizer has been deleted. A Metal compute kernel path-traces the world
into its own texture (and an RT depth texture); particles and sprites
render in **dedicated Metal billboard passes** depth-tested against that
RT depth; the legacy 8-bit `vid.buffer` carries **only the 2D overlay**
(HUD / console / menu). A fragment shader composites the overlay over the
path tracer by a palette-index sentinel (index 254 reveals the RT image).

```mermaid
flowchart TB
    subgraph Engine[Engine core — Rust libquakecore.a + thin C shims]
        Host[Host_Frame] --> Physics[SV_Physics · Rust-owned edicts]
        Physics --> Prediction[CL_SendMove + prediction · Rust]
        Prediction --> RenderView[R_RenderView — gathers particles/sprites + draws 2D overlay into vid.buffer]
        Host --> SoundMix[S_Update + SND_Paint · Rust snd_mix]
    end

    subgraph RT[Metal RT path]
        BuildWorld[BuildRTXWorld] --> Atlas[Texture atlas + meshlets]
        BuildWorld --> IAS[Instance AS over split BLAS - world cached per map]
        BuildWorld --> EmissiveList[Emissive triangle list for ReSTIR]
        IAS --> RTKernel[raytraceMain compute kernel]
        EmissiveList --> RTKernel
        Atlas --> RTKernel
        RTKernel --> RTOutput[RT output texture 640x480]
        RTKernel --> RTDepth[RT depth texture]
        RTOutput --> SVGF[SVGF reproject + variance]
        SVGF --> Denoise[Bilateral atrous OR MPS Gaussian]
    end

    subgraph Billboards[Metal billboard passes]
        Particles[Particle pass]
        Sprites[Sprite pass]
    end

    RenderView --> Particles & Sprites
    RTDepth -.depth test.-> Particles & Sprites
    Denoise --> Particles --> Sprites
    Sprites --> MetalFX[MetalFX Temporal 640x480 to 1280x960]
    MetalFX --> Composite[Compositor fragment shader]
    RenderView -->|2D overlay| Composite
    Composite --> FrameInterp[Frame Interpolator optional]
    FrameInterp --> Drawable[CAMetalDrawable present]

    subgraph Audio
        SoundMix --> CoreAudio[Core Audio ring buffer]
        SoundMix --> PHASE[PHASE spatial with BSP occluder]
    end

    subgraph Input
        Mouse[CGEvent deltas] --> Host
        Keyboard[Carbon keymap + FlagsChanged] --> Host
        Controller[GCController + gyro] --> Host
    end

    subgraph UI[SwiftUI launcher]
        Launcher[MetalQuakeLauncher] -->|MQBridge C ABI| Host
        Launcher -->|MQSharePlayManager| GroupActivities[SharePlay]
    end
```

Every box that writes a Metal command buffer is on its own `MTLCommandBuffer`
with an `MTLSharedEvent` sync. The RT + denoise + temporal buffer (`pCmdCompute`)
runs in parallel with the composite + HUD buffer (`pCmdRender`); the render
side waits on a shared event before presenting the drawable so composite
tearing against a half-finished RT dispatch can't happen.

---

## Rust core migration

The engine's game logic has been incrementally rewritten in Rust and linked into
the same binary as `libquakecore.a`. The Apple frameworks stay native; the spine,
simulation, the QuakeC VM, the client, the net drivers, parsers, and sound are all
Rust now, under a hard byte-exactness gate. **Only 2 compiled core `.c` files remain** — `console.c` + `host.c`, the
irreducible variadic-`printf`/`setjmp` shims forwarding to `#[no_mangle]`
Rust helpers (plus `com_va.c` in the Apple layer for the same reason). The whole render front-end is Rust, ported parity-first:
`r_light`, `r_part` (rand-stream exact), `r_sprite`, `r_sky` (live half;
dead compositors deleted), `r_efrag`, and `r_main`+`r_misc` (frame setup,
PVS marking, R_RenderView orchestration, the shared render globals) —
each slice bit-exact against its frozen C before retirement. Other
variadic/`setjmp` shims (`com_va`, `pr_runerror`, `host_native`, `d_stubs`) live
under `src/macos/`. Already-ported `.c` files stay on disk as the diff-test
reference but are not compiled.

**Build seam.** `rust/quakecore` is a `crate-type = ["staticlib"]` crate. `build.sh`
runs `cargo build --release --features engine` and adds `libquakecore.a` to the link
line alongside the C objects. A ported module exposes `#[no_mangle] pub extern "C"`
wrappers under the canonical C names (`SV_Physics`, `MSG_ReadCoord`, `S_PaintChannels`,
…); the C original is deleted from `build.sh` in the same commit that enables the
wrapper. `bindgen` mirrors the C structs (`edict_t`, `sizebuf_t`, `model_t`, …) as
`#[repr(C)]`; `cbindgen` emits the reverse header. `jemalloc` is the global allocator
for the engine build (the difftest harness keeps system malloc).

**Differential harness (`rust/difftest`).** The non-negotiable constraint is
byte-exactness — ported code must reproduce the C *bit-for-bit* so original demos
still replay and existing servers still connect. Each module keeps a frozen copy of
the original C (`cref/*_ref.c`) compiled with `-ffp-contract=off`; the harness fuzzes
both implementations and asserts equality on `.to_bits()` (not `==`, so `-0.0` and
`NaN` payloads are caught). **29 differential suites** live in `rust/difftest`
(33 workspace test suites in total, all green) and cover the math, parsers, VM, sound
kernels, view, and net framing. The C is retired only once its suite is green.

```mermaid
flowchart LR
    Input[fuzzed / corpus input] --> C[cref/*_ref.c<br/>frozen original]
    Input --> R[quakecore Rust port]
    C --> CB[result.to_bits]
    R --> RB[result.to_bits]
    CB --> Eq{bit-identical?}
    RB --> Eq
    Eq -->|yes| Promote[retire C from build.sh]
    Eq -->|no| Fail[test fails — port is wrong]
```

**Memory safety.** The parsers that consume untrusted input — `model.c`
(`.bsp`/`.mdl`/`.spr`), `cl_parse.c` (network `svc_*`), `qcommon` MSG/SZ, `snd_mem`
WAV — are the classic Quake exploit surface. In Rust they read through bounds-checked
cursors: an over-read returns a clamped error instead of walking off the buffer.
Valid input stays bit-identical; malformed input that crashed the C build returns
cleanly.

**Parallel simulation.** The performance story needs Rust to *own* the entity state —
you cannot get `Send`/`Sync`-guaranteed parallelism while C mutates the global edict
arena freely. That pivot is landed: `pr_edict_arena` owns the arena behind the
`EDICT_NUM`/`ED_Alloc` accessors, and `rust/bench` validates the recipe — a full
`SV_Move` (world-hull trace + per-entity box clips) over real id1 geometry scales
**~14× across 12P+4E cores, bit-identical to single-threaded** via a work-stealing
dispatcher (`workpool`) and entity islanding (`sim_islands`). Amdahl on the serial
QuakeC `think` spine bounds end-to-end frame speedup below that collision figure —
see [PIVOT.md](PIVOT.md).

---

## 1. Compositing: RT world + 2D overlay + billboard passes

The path tracer is the only world renderer; the software rasterizer is
gone (`vid_rtx 1` is the only path). The 8-bit `vid.buffer` (`indexTex`)
now holds **only the 2D overlay** — HUD, console, menu — drawn by the Rust
`draw`/`sbar`/`console`/`screen` modules. The world region of that buffer
is cleared to palette index **254**, the RT sentinel.

- `R_RenderView` clears the world region to index 254, gathers the frame's
  particles and sprites for their Metal passes, and draws the 2D overlay.
- Particles and sprites render in **dedicated Metal billboard passes**
  (textured/colored quads) depth-tested against the path tracer's
  `_pRTDepthTexture`, so they occlude against world geometry correctly —
  no software Z-buffer is involved.
- The compositor fragment shader reads `indexTex`; index 254 samples
  `rtTex` (the path-traced output) instead of the palette LUT. Any other
  index goes through normal palette conversion, drawing the 2D overlay.

This keeps all the engine state (animations, particles, lightmaps,
monster AI) running exactly as 1996 Quake while the world surface and the
particle/sprite billboards are all Metal.

---

## 2. Ray tracing acceleration structures

The RT shader takes an `instance_acceleration_structure` and a small
per-instance metadata offset buffer. There are two CPU-side paths that
target the same shader:

```mermaid
flowchart LR
    subgraph Split["Split BLAS path — default"]
        WGeom[World-only tris] --> WBLAS[World BLAS - cached per map]
        EGeom[Entity-only tris] --> EBLAS[Entity BLAS - refit per frame]
        WBLAS --> SIAS[2-instance IAS]
        EBLAS --> SIAS
        SOff["offsets = 0 and worldTriCount"] --> SIAS
    end

    subgraph Unified[Unified BLAS path — r_rt_split_blas 0]
        UGeom[World + entity tris] --> UBLAS[Unified BLAS]
        UBLAS --> UIAS[1-instance IAS]
        UOff["offsets = 0"] --> UIAS
    end

    SIAS --> Shader[raytraceMain]
    UIAS --> Shader

    SOff -.-> Shader
    UOff -.-> Shader

    Shader -->|"indices/vertices/triTexInfos[offset + primId]"| Metadata[Unified-buffer reads]
```

The split path is the default: the world BLAS builds once per map, so the
per-frame GPU build work is only the (small) entity BLAS plus a 2-instance
IAS. Before the flip, the unified path rebuilt the whole scene's BLAS every
frame and the IAS build's `waitUntilCompleted` drained it on the CPU —
an `r_gpuprofile` phase split read ~6.5-6.9 ms/frame on e1m1; the same
phase now reads ~0.3 ms. No CPU waits remain anywhere in the build path:
the IAS command buffer signals a `MTLSharedEvent` that the RT dispatch
GPU-waits on, and BLAS→IAS ordering rides same-queue commit order plus
hazard tracking.

### Why the indirection

Naively splitting world and entity into separate BLASes breaks the
1:1 mapping between `result.primitive_id` and
the global unified buffers — each BLAS reports primitive IDs local
to itself, so without a per-instance base offset you read the wrong
data for any instance after the first.

The fix: a 2-entry `uint` buffer (or 1-entry for the unified case) bound
at argument-buffer slot 4. For EVERY unified-buffer access — `indices[]`/
`vertices[]` (face normals, UVs) and `triTexInfos[]`, at every hit site
(main hit, reflection hit, refraction hit, GI bounce hit) — the shader does:

```metal
uint globalPrim = instanceOffsets[result.instance_id] + result.primitive_id;
uint i0 = indices[globalPrim*3];          // normals + UVs: rebased too
TriTexInfo tti = triTexInfos[globalPrim]; // metadata: rebased
```

Rebasing only the metadata read is the trap that originally kept the split
path disabled: entity hits then fetch world-triangle UVs and every entity
renders with the wrong texture. If the unified vertex/index buffers are
re-uploaded each frame in the same world-then-entities order used to
compute `offsets`, the rebased reads are correct in both modes.

The unified-BLAS path wraps the single BLAS in a 1-instance IAS with
`offset = [0]`, so `instance_id` is always 0 and every expression reduces
to `primId` — bit-identical behavior to the pre-IAS direct-BLAS case,
at the cost of one extra BVH traversal level the hardware handles natively.

### BLAS refit

On stable-topology frames (same triangle count as the prior frame) both
build paths call `refitAccelerationStructure` instead of a full rebuild,
which is 3-5× faster on Apple Silicon: the unified path refits the
whole-scene BLAS, the split path refits the entity BLAS (monsters
animating, projectiles moving — vertex data changes, topology doesn't).
Topology-change frames (map load, entity entering/leaving the PVS) fall
back to full rebuild, anchored on BLAS existence so map changes and mode
switches can never refit a stale structure.

### Per-frame upload rings

All per-frame CPU→GPU buffers (unified vertex/index, TriTexInfo, dynamic
lights, IAS instance descriptors, entity BLAS vertex/index, particle
vertices) go through `MQUploadRing`: grow-only buffers triple-buffered to
`MaxFramesInFlight`. The ring exists because `contents()` writes are not
hazard-tracked — with 3 frames in flight, a single reused buffer gets
rewritten while a prior frame's BLAS build or RT dispatch still reads it.
A slot is only rewritten three frames later, after its frame's GPU work
retired. (An earlier single-buffer reuse attempt shipped exactly that race
and was reverted for visual corruption; the rings are the correct form.)
Sprite quads bypass buffers entirely via `setVertexBytes` + a one-time
static index strip.

### Intersector tags

The shader declares two intersectors:
```metal
intersector<triangle_data, instancing> isect;  // nearest hit
intersector<triangle_data, instancing> occl;   // occlusion only
occl.accept_any_intersection(true);
```
The `instancing` tag is required — without it `result.instance_id` is
undefined for IAS hits, which is how the world first rendered black during
the IAS rollout. Caught via that exact symptom.

`occl` serves the three binary-visibility rays (key-light shadow,
dynamic-light shadow, ReSTIR visibility): they read nothing but
hit-vs-miss, so `accept_any_intersection` lets traversal stop at the
first intersection instead of walking the BVH for the nearest one —
identical output, cheaper traversal.

---

## 3. Argument buffers for the RT dispatch

The six RT device pointers (vertices, indices, triTexInfos, dynLights,
instanceOffsets, emissiveTris) are encoded into the current frame's argument
buffer and bound at `[[buffer(5)]]`. The CPU waits for a free frame slot
before `BuildRTXWorld` writes the upload buffers. Each of the three slots
owns its argument buffer so a later frame cannot change resource pointers
while an earlier dispatch is reading them. Scalar uniforms (camera basis, time,
rtQuality, underwaterFlag, emissiveCount, useReSTIR) stay as direct
`setBytes` at their per-slot positions.

```mermaid
flowchart LR
    subgraph CPU[CPU — BuildRTXWorld + dispatch]
        VB[RTVertexBuffer] --> ENC[ArgumentEncoder]
        IB[RTIndexBuffer] --> ENC
        TB[TriTexInfoBuffer] --> ENC
        DB[DynLightBuffer] --> ENC
        OB[InstanceOffsetsBuffer] --> ENC
        EB[EmissiveTriBuffer] --> ENC
        ENC --> ArgBuf["Arg buffer at slot 5"]
    end

    subgraph GPU[GPU — raytraceMain]
        ArgBuf --> RTArgs["constant const RTArgs rtArgs"]
        RTArgs --> rv["rtArgs.vertices"]
        RTArgs --> ri["rtArgs.indices"]
        RTArgs --> rt["rtArgs.triTexInfos"]
        RTArgs --> rd["rtArgs.dynLights"]
        RTArgs --> ro["rtArgs.instanceOffsets"]
        RTArgs --> re["rtArgs.emissiveTris"]
    end

    CPU -.->|"useResource on each buffer"| GPU
```

The argument encoder is derived once at `BuildPipeline` time from the
retained `MTL::Function*` for `raytraceMain`; the arg buffer is shared-
storage and repopulated each frame. `useResource:MTL::ResourceUsageRead`
on the compute encoder tells the driver to page each underlying buffer
in for the dispatch — without those calls the indirect pointer loads
would read zero.

---

## 4. Post-processing pipeline

The fragment shader runs 12 stages in a single pass per composite
drawable. Optional stages are guarded by 5 function constants so the
compiler dead-code-eliminates them when the matching setting is off:

```mermaid
flowchart TB
    uv[Screen UV] --> W0[Underwater warp]
    W0 --> W1[Base color lookup]
    W1 --> W2[Bloom + adaptive sharpen]
    W2 --> W3[ACES tonemap]
    W3 --> W4[Color grading]
    W4 --> W5[Cinematic DoF — crosshair autofocus]
    W5 --> W6[Vignette]

    W6 --> W7{"fc_ssao and settings.ssao_enabled"}
    W7 -->|yes| SSAO[SSAO hemisphere]
    W7 -->|no| W8[Screen blends]
    SSAO --> W8
    W8 --> W9{"fc_crt and settings.crt_mode"}
    W9 -->|yes| CRT[CRT scanlines + phosphor]
    W9 -->|no| W10
    CRT --> W10{"fc_liquidglass and settings.liquid_glass_ui"}
    W10 -->|yes| LG[Liquid Glass HUD band]
    W10 -->|no| W11
    LG --> W11{"fc_chroma and settings.chromatic_aberration"}
    W11 -->|yes| CA[Chromatic aberration]
    W11 -->|no| W12
    CA --> W12{"fc_hc_hud and settings.high_contrast_hud"}
    W12 -->|yes| HC[HUD saturation boost]
    W12 -->|no| EDR
    HC --> EDR[EDR highlight expand]
    EDR --> Out["drawable.texture"]
```

The default pipeline built at `VID_Init` binds all five function constants
to `true` via `MTLFunctionConstantValues`, giving identical behavior to
the pre-specialization code. The infrastructure is ready for a
settings-hash-keyed pipeline cache that builds specialized variants on
demand — the variants just aren't wired to the cache yet.

---

## 5. Denoising pipeline

RT output hits up to three denoise passes depending on cvars.

```mermaid
flowchart LR
    RTOut[RT output texture] --> RestirBranch{r_svgf?}

    RestirBranch -->|0: off| NeuralBranch
    RestirBranch -->|1: reprojection| SVGFReproj[svgfReproject kernel]
    RestirBranch -->|2: variance| SVGFReproj

    SVGFReproj --> History[(SVGF history texture)]
    SVGFReproj --> Moments[(moments buffer RG16F)]
    SVGFReproj --> NeuralBranch

    Moments -->|"r_svgf equals 2"| SVGFVar[svgfVariance kernel]
    SVGFVar --> Variance[(variance texture R16F)]

    NeuralBranch{neural_denoise?}
    NeuralBranch -->|off| Final[To MetalFX temporal]
    NeuralBranch -->|on: env MQ_MPS_DENOISE=1| GPUGauss[MPSImageGaussianBlur]
    NeuralBranch -->|on: default| Bilateral[Bilateral atrous 2 passes]

    GPUGauss --> Final
    Bilateral --> Final
```

### SVGF

Two compute kernels in a single shader library:

- **`svgfReproject`** reads current color + prior history + motion vectors.
  Warps the history through the motion vectors into current-frame screen
  space, blends current × history with an alpha reduced when the motion
  speed is large (disocclusion guard). Updates the moments buffer with
  running luma mean + mean-squared.
- **`svgfVariance`** reads the moments buffer, does a 3×3 box smooth, and
  writes `E[X²] − E[X]²` per pixel to a scalar R16F variance texture.
  Feeds the bilateral's color-stop modulation in modes that consume it.

The history + moments + variance textures are RT-resolution (640×480 by
default) private-storage Metal textures allocated at `VID_Init`.

### Bilateral à-trous

Two-pass edge-preserving filter with tightly-tuned sigmas (`sigmaColor =
0.035`, `sigmaDepth = 0.02`) and step widths 1, 2. The original 3-pass
step-width-4 was removed because it bled across pixel-art texel
boundaries, producing a visible "wrapped in plastic" look.

### CoreML / MPSGraph path

`MQ_CoreML_Init` tries to load `id1/MQ_Denoiser.mlmodelc` and
`id1/MQ_RealESRGAN.mlmodelc` via `MLModel.modelWithContentsOfURL:` with
`MLComputeUnitsAll` (ANE preferred). When present the upscaler path
calls `predictionFromFeatures:` against a baked 240×320 input shape,
routing pixels through `MLMultiArray` ↔ planar CHW float buffers.

The per-frame `MQ_CoreML_Denoise` (the `MQ_MPS_DENOISE=1` Gaussian
pre-pass) encodes into the caller's in-flight compute command buffer, so
it is ordered by the buffer itself with no commit and no CPU wait. It
originally ran on a private queue and had to `waitUntilCompleted` to
order against the caller's stream — a full GPU round-trip stall in the
middle of frame encode.

Mismatched input sizes fall through to the MPSGraph path: bilinear 4× →
depthwise 3×3 unsharp conv → clamp, whose weights are identical to the
ones `scripts/create_coreml_models.py` bakes into the shipped
`.mlmodelc`. So swapping in a trained Real-ESRGAN model means replacing
the `.mlmodelc` bundle and nothing else.

---

## 6. ReSTIR DI over emissive surfaces

Reservoir-based many-light direct illumination. Quake's dynamic-light
array (`cl_dlights[]`) caps at 16 and is fully summed per-pixel — cheap.
The sampled-light targets are world surface triangles whose atlas centers
pass an emissive heuristic:

```mermaid
flowchart TB
    subgraph MapLoad["Per map - in BuildRTXWorld"]
        Atlas[Atlas pixels + TriTexInfo list]
        Atlas --> Scan["8x8 grid sample per triangle"]
        Scan --> Heur{"peak_luma > 0.7 OR  maxCh > 0.7 AND chroma > 0.4"}
        Heur -->|yes| List[_emissiveTriIndices]
        Heur -->|no| Skip[skip]
        List --> Upload[_pEmissiveTriBuffer]
    end

    subgraph PerPixel["Per pixel in raytraceMain"]
        Upload --> Pick["Stream kRestir=4 fresh candidates (RIS)"]
        Pick --> Temporal["Merge reprojected reservoir (prev frame, M clamped to 20)"]
        Temporal --> Spatial["Merge 2 neighbor reservoirs (prev-frame buffer, M clamped to 8)"]
        Spatial --> Finalize["W = wSum / (M · pHat(chosen))"]
        Finalize --> Shadow[Cast one shadow ray to chosen centroid]
        Shadow --> Contrib["add chosen.color × atten × W × 0.15"]
        Contrib --> Store["write merged reservoir → curReservoirs[pixel]"]
    end
```

### Reservoir reuse

The per-pixel reservoir is stored across frames in two ping-pong device
buffers (`_pReservoirBuffers[2]`, private storage, 16 bytes/pixel:
`{uint slot, float wSum, float M, float W}`). Each frame:

1. **Initial sampling** — `kRestir = 4` fresh candidate emissive triangles
   are streamed in via weighted reservoir sampling (the original RIS step).
2. **Temporal reuse** — the hit point is reprojected through the previous
   camera basis (the same inverse-uv math the motion-vector pass uses); the
   reservoir at that pixel is merged in, with its `M` clamped to 20 so old
   history can't dominate and lighting stays responsive.
3. **Spatial reuse** — two neighbor reservoirs from the *previous-frame*
   buffer (reading last frame's data avoids a same-pass write race) are
   merged, `M` clamped to 8.

Each merge re-evaluates the neighbor's chosen light's target function
`pHat` at the current shading point, per the standard reservoir-combine
estimator. The reservoir stores the emissive-list **slot**, not a global
triangle index, so a stale reservoir surviving a map change is clamped into
the new list and can never index geometry out of bounds. History is reset
for one frame (`restirReset`) on map load (the emissive list — and thus the
valid slot range — has changed) and on the startup/camera-cut signal.

The `0.15` contribution scale is conservative so ReSTIR can't overpower the
existing BSP lightmap. Temporal accumulation is what lets the single shadow
ray per pixel converge — the prior build did the RIS step without reuse, so
it was effectively per-frame RIS rather than true ReSTIR.

---

## 7. ARM64 memory modernization

Engine limits scaled up for Apple Silicon's unified memory. The constants
live at their original file locations; what changed are the numeric
values.

| Constant       | Original | arm64  | File            | Rationale                        |
| -------------- | -------- | ------ | --------------- | -------------------------------- |
| Hunk memory    | 32 MB    | 256 MB | `sys_macos.m`   | Unified memory pool              |
| Zone memory    | 48 KB    | 512 KB | `zone.c`        | Dynamic allocation headroom      |
| Edge buffer    | 2,400    | 65,536 | `r_shared.h`    | Complex BSP geometry             |
| Surface buffer | 800      | 16,384 | `r_shared.h`    | Surface tracking                 |
| Span buffer    | 3,000    | 65,536 | `r_shared.h`    | Scanline rasterizer spans        |
| MAX_EDICTS     | 600      | 2,048  | `quakedef.h`    | L2-cache-friendly edict array    |
| MAX_PARTICLES  | 2,048    | 16,384 | `r_part.c`      | Rich effects                     |
| MAX_VISEDICTS  | 256      | 2,048  | `client.h`      | Visible entity count             |
| MAX_EFRAGS     | 640      | 4,096  | `client.h`      | Entity fragments                 |
| MAX_DLIGHTS    | 32       | 64     | `client.h`      | Dynamic lights                   |
| MAX_OSPATH     | 128      | 1,024  | `quakedef.h`    | macOS paths                      |
| MAX_MSGLEN     | 8,000    | 32,000 | `quakedef.h`    | Network messages                 |
| MAX_DATAGRAM   | 1,024    | 4,096  | `quakedef.h`    | Unreliable packets               |

### Stability hardening

The whole class of software-rasterizer stability bugs is now moot — that
code is deleted. The scanline edge/span emitters that used to overflow the
stack (`R_EdgeDrawing`/`R_EmitEdge`) and the `D_WarpScreen` path that
generated corrupt edge data (infinite loops in `R_InsertNewEdges`) no
longer exist. Underwater distortion is handled by the Metal fragment
shader's warp stage. The `r_shared.h` edge/surface/span constants in the
table above survive only as vestigial cvar seeds (`r_maxedges`/`r_maxsurfs`)
read by the Rust render front-end (`r_main.rs`); nothing rasterizes against them.

---

## 8. Audio

Two audio engines run in parallel. Core Audio handles the classic
Quake mixer output via a lock-free ring buffer; PHASE handles spatial
audio with real geometric occlusion.

```mermaid
flowchart TB
    subgraph Mixer[Quake mixer - snd_dma.rs (Rust)]
        SFX[Sound effects] --> Paint[SND_PaintChannels]
        Paint --> SnBuf[sn.buffer interleaved PCM]
    end

    SnBuf --> Submit[SNDDMA_Submit]
    Submit --> Ring[CircleBuffer acquire/release atomics]
    Ring --> CoreAudio[AudioUnit pull callback]
    CoreAudio --> Speaker[Output device]

    subgraph PHASE[PHASE spatial]
        Listener[MQ_PHASE_UpdateListener -vpn,vright,vup]
        EnvUpdate[MQ_PHASE_UpdateListenerEnvironment -leaf contents]
        BSP[MQ_PHASE_BuildOcclusionFromBSP] --> Occluder[PHASEOccluder + BSP triangle mesh]
        Source[MQ_PHASE_PlaySound asset registry] --> Event[PHASESoundEvent per asset]
        Listener --> Engine[PHASEEngine]
        EnvUpdate --> Engine
        Occluder --> Engine
        Event --> Engine
        Engine --> Spatializer[HRTF mixer]
        Spatializer --> Speaker
    end
```

### Core Audio ring buffer

`CircleBuffer` uses `std::atomic<uint32_t>` head/tail with
`memory_order_acquire`/`release` fences. A separate monotonic
`framesConsumed` counter lets `SNDDMA_GetDMAPos` report the right DMA
index to Quake's mixer — `head` alone is a position inside the proxy
ring, which is a different size than `sn.buffer`.

Sample rate queries the default output device's `kAudioDevicePropertyNominalSampleRate`
at `SNDDMA_Init` so modern 48 kHz output isn't resampled from 44.1 kHz.

### PHASE BSP occluder

`MQ_PHASE_BuildOcclusionFromBSP` walks `cl.worldmodel->surfaces`, filters
out sky/liquid faces, fan-triangulates each polygon, and builds an
`MDLMesh` wrapped in a `PHASEShape` + `PHASEOccluder`. The listener's
current leaf contents drives a `PHASEGeometricSpreadingDistanceModelParameters`
swap so underwater / lava / air all have distinct cull distances.

---

## 9. Input

Each input source feeds Quake's `Key_Event` + `IN_Move` callbacks.

```mermaid
flowchart LR
    subgraph macOS[macOS event loop - sys_macos.m]
        NSE[NSEventMaskAny]
        NSE --> KD[KeyDown/KeyUp]
        NSE --> MM[MouseMoved]
        NSE --> FC[FlagsChanged — modifiers]
        NSE --> MB[Mouse buttons]
    end

    KD --> MapKey[Carbon keycode → K_ constant]
    FC --> ShiftMap["Shift/Ctrl/Option → K_SHIFT, K_CTRL, K_ALT"]
    MapKey --> KeyEvent[Key_Event]
    ShiftMap --> KeyEvent

    MM --> Mouse{raw_mouse cvar}
    Mouse -->|1 default| CGE[CGEvent delta X/Y]
    Mouse -->|0| NSD[NSEvent deltaX/deltaY]
    CGE --> MouseXY[mouse_x/mouse_y accumulator]
    NSD --> MouseXY

    subgraph Controller[in_gamecontroller.mm]
        GCE[GCExtendedGamepad polling]
        GCM[GCMotion gyro if available]
        GCB[GCDeviceBattery]
        GCE --> IC[IN_Commands — buttons]
        GCM --> GyroAim[joy_gyro_enabled]
        GCB --> BatteryWarn[Low-battery Con_Printf]
    end

    MouseXY --> INMove[IN_Move yaw/pitch]
    IC --> KeyEvent
    GyroAim --> INMove

    INMove --> Host[Host_Frame]
    KeyEvent --> Host

    subgraph Haptics[Core Haptics]
        IC --> IFP[Per-weapon adaptive trigger]
        IFP --> DS[DualSense setMode Weapon/Vibration]
        IC --> HapticEvent[IN_PlayWeaponHaptic]
    end
```

Modifier keys arrive as `NSEventTypeFlagsChanged` events, not
KeyDown/KeyUp. The dispatch table translates bitmask transitions to
Quake's `Key_Event(K_SHIFT, down)` etc., which then populates
`shift_down` in `keys.c` so the console's `keyshift[]` table converts
`-` → `_`, `1` → `!`, etc. This is the code path the initial "underscore
doesn't work in console" bug landed on.

---

## 10. SwiftUI launcher ↔ engine bridge

```mermaid
flowchart TB
    subgraph SwiftUI[SwiftUI launcher - MetalQuakeLauncher.swift]
        Store[MQSettingsStore AppStorage]
        Store --> Maps[Maps tab]
        Store --> Saves[Saves tab]
        Store --> Demos[Demos tab]
        Store --> MP[Multiplayer tab]
        Store --> Settings[Settings tab]
        Store --> About[About tab]
    end

    subgraph Bridge[MetalQuakeBridge.m C ABI]
        BridgeFuncs["MQBridge_*()"]
        BridgeFuncs --> Cvars[Cvar_SetValue]
        BridgeFuncs --> Cbuf[Cbuf_AddText - console queue]
        BridgeFuncs --> SaveCfg[MQ_SaveSettings]
    end

    subgraph Engine[Engine]
        CvarStore[cvar_vars linked list]
        SettingsStruct[MetalQuakeSettings struct]
        Cbuffer[Console command buffer]
    end

    Maps --> BridgeFuncs
    Saves --> BridgeFuncs
    Demos --> BridgeFuncs
    MP --> BridgeFuncs

    Settings --> |onChange hot reload| BridgeFuncs
    Settings --> |Apply button| BridgeFuncs

    BridgeFuncs --> SyncSettings[MQBridge_SyncSettings - UserDefaults to struct to cvars]
    Cvars --> CvarStore
    Cbuf --> Cbuffer
    SaveCfg --> Disk[id1/metal_quake.cfg]

    SyncSettings --> SettingsStruct
```

### Settings persistence

- `Metal_Renderer_Main.cpp` owns `MetalQuakeSettings* MQ_GetSettings()`.
- `MQ_InitSettings` populates defaults.
- `MQ_LoadSettings("id1/metal_quake.cfg")` runs at `Host_Init` — parses
  key/value lines, skipping `//` comments (the comment-line bug caught
  by `tests/test_settings.cpp` was that `fscanf` aborted on the header).
- `MQ_SaveSettings` writes all 28 struct fields on shutdown and after
  Apply-button clicks.
- The SwiftUI side uses `@AppStorage` keys prefixed `mq_*`;
  `MQBridge_SyncSettings` reads them into the C struct and pushes into
  cvars.

### Console command interplay

The Maps / Saves / Demos / Multiplayer tabs all funnel through
`Cbuf_AddText` rather than calling engine primitives directly — they
queue console commands like `map e1m1`, `load quick`, `playdemo demo1`,
`connect 192.168.1.5:27500`. This ensures every UI action is also
reachable from the console and goes through Quake's normal command
parsing.

### SharePlay

`QuakeGroupActivity: GroupActivity` is declared in the Swift launcher
with `@objc(MQSharePlayManager)` pinning so `NSClassFromString` can find
the ObjC-exported class. The C bridge in `MQ_Ecosystem.m` looks up the
class by name and calls `observeIncoming` / `startSession(serverAddress:mapName:)`
via `performSelector:` / `NSInvocation` so the engine never has to link
Swift concurrency directly.

---

## 11. Build & distribution

```mermaid
flowchart LR
    Rust[rust/quakecore] --> Cargo["cargo build --release --features engine"]
    Cargo --> LibQC[libquakecore.a]
    Src[src/core 2 shims + src/macos] --> Clang[clang / clang++]
    Swift[MetalQuakeLauncher.swift] --> Swiftc[swiftc]
    Metal[*.metal files] --> MetalToolchain["xcrun metal + metallib"]

    Clang --> Obj[build_obj/*.o]
    Swiftc --> Obj
    MetalToolchain --> Metallib[quake_rt.metallib]

    Obj --> Link[clang++ link]
    LibQC --> Link
    Link --> Bin[quake_metal binary]
    Bin --> Bundle[build/Quake.app bundle]
    Metallib --> Bundle
    InfoPlist[Info.plist heredoc] --> Bundle

    Bundle --> Sign{"MQ_SIGN_IDENTITY set?"}
    Sign -->|No| AdHoc[codesign --sign -]
    Sign -->|Yes| DevID[codesign --sign DevID Application + options runtime]
    DevID --> Notary["ditto + notarytool submit + stapler staple"]
```

The build script (`./build.sh`) does incremental compile keyed on
clang `-MMD` depfiles (`build_obj/*.d`) — an object rebuilds when its
source **or any header prerequisite** changes, not just the translation
unit's own mtime. It weak-links MetalFX + PHASE so older macOS versions boot but
degrade, and generates the bundle's `Info.plist` via a heredoc. Metal
shaders compile through `xcrun metal`; the Metal Toolchain is a separate
Xcode download (`xcodebuild -downloadComponent MetalToolchain`) on
macOS 15+.

---

## 12. Test harness

`tests/run.sh` compiles + runs each `test_*.cpp` as a standalone
executable. Tests that reference `MQ_GetSettings` / `MQ_SaveSettings`
auto-link `Metal_Renderer_Main.cpp`; others (like the address-compare
semantics test) are self-contained.

Current coverage:

| Test                  | Coverage | Catches                                      |
| --------------------- | -------- | -------------------------------------------- |
| `test_settings.cpp`   | 34 fields| `MQ_Save`/`MQ_Load` round trip + defaults    |
| `test_addr.cpp`       | 4 cases  | `UDP_AddrCompare` semantics contract         |
| `test_ringbuffer.cpp` | 3 cases  | `CircleBuffer` wrap-around, underrun, and a 2M-frame concurrent SPSC hand-off (no tears, FIFO order, monotonic `framesConsumed`) |

The ring-buffer test exercises the lock-free audio hand-off described in
§8. `CircleBuffer` was extracted into `src/macos/circlebuffer.hpp` so the
test can include it without linking Core Audio.

The settings test caught a real regression: the fscanf loop in
`MQ_LoadSettings` was aborting at the top-of-file `//` comment line,
silently dropping every saved setting on load. The line-oriented `fgets`
+ comment-skip rewrite is what replaced it.

The differential suites in `rust/difftest` compare Rust output with
frozen C implementations. See [tests/README.md](tests/README.md) for
those checks, audio playback tests and loading recovery.

### Performance measurement

`tests/benchmark.py` runs `-mqbench` in a temporary game directory.
The host starts `demo1` and waits for sign-on and one second of warm-up.
The eight-second average counts successful render command buffer
completions per elapsed second. The render completion handler also records
`GPUEndTime`. Sorting those timestamps gives the busiest one-second window
and the median and 99th percentile intervals between completions.
The Metal diagnostic totals include warm-up frames.

Windowed runs acquire and present a drawable. Even with `vid_vsync 0`,
`nextDrawable` may block while the compositor is using earlier frames.
`-offscreen` uses one private render target per frame slot and skips
presentation. Both paths run the RT, post-processing and HUD passes.

```sh
python3 tests/benchmark.py high-res
python3 tests/benchmark.py ultra --offscreen
./tests/bench_timedemo.sh 3 demo1
```

The classic fullscreen `timedemo` script measures playback speed with
one demo message per host frame after sign-on. Pass `-benchstats` to the
engine for the best 60-frame interval. The script extracts the overall
FPS line separately from that optional peak.

In-engine profiling: `host_speeds 1` (frame tot/server/gfx/snd + the
per-60-frame `scr(avg/60)` present split), `r_gpuprofile 1` (BuildRTX
phase split + a `gpuprofile` line separating semaphore wait, `nextDrawable`
wait, CPU encode, and true GPU execution time of the compute and render
command buffers, averaged over 60 frames).

---

## 13. Cvar reference

New cvars introduced by the Apple Silicon port (beyond Quake's 1996 set):

| Cvar                   | Default | Where                          | Effect                                                        |
| ---------------------- | ------- | ------------------------------ | ------------------------------------------------------------- |
| `vid_rtx`              | 1       | `vid_metal.cpp`                | Toggle path-tracing world                                     |
| `r_rt_gi_halfres` | 0 | `vid_metal.cpp` | Separate diffuse GI pass at half width and height. Requires RT quality ≥ 2 and both GI pipelines. |
| `r_rt_tg` | 0 | `vid_metal.cpp` | Square RT groups of 8, 16 or 32 threads per side. Invalid or oversized requests fall back to automatic sizing. |
| `r_svgf`               | 0       | `vid_metal.cpp`                | 0 off, 1 reprojection, 2 full variance-guided                 |
| `r_frameinterp`        | 0       | `vid_metal.cpp`                | MetalFX Frame Interpolation                                   |
| `r_rt_split_blas`      | 1       | `vid_metal.cpp`                | Split world + entity BLAS with instance offsets (0 = legacy whole-scene BLAS) |
| `r_gpuprofile`         | 0       | `vid_metal.cpp`                | 60-frame avg: BuildRTX phases + sem/drawable/encode/GPU split |
| `r_restir`             | 0       | `vid_metal.cpp`                | ReSTIR DI over emissive world triangles                       |
| `host_maxfps` | 0 client, 72 dedicated | `host.rs` | Frame cap in FPS. Zero uncaps the host. |
| `vid_vsync`            | 0       | `vid_metal.cpp`                | `CAMetalLayer.displaySyncEnabled`                             |
| `vid_fullscreen`       | 0       | `vid_metal.cpp`                | `-[NSWindow toggleFullScreen:]`                               |
| `joy_gyro_enabled`     | 0       | `in_gamecontroller.mm`         | Add controller gyro deltas to view                            |
| `joy_gyro_yaw`         | 30      | `in_gamecontroller.mm`         | Gyro yaw sensitivity                                          |
| `joy_gyro_pitch`       | 20      | `in_gamecontroller.mm`         | Gyro pitch sensitivity                                        |
| `joy_sensitivity`      | 1.0     | `in_gamecontroller.mm`         | Stick/controller global scale                                 |
| `showfps`              | 0       | `screen.c`                     | Top-right FPS overlay (0.25s smoothed)                        |

Settings-struct-driven (set via launcher or in-game menu rather than
raw cvar): `fov`, `gamma`, `hud_scale`, `crt_mode`, `ssao_enabled`,
`edr_enabled`, `underwater_fx`, `liquid_glass_ui`, `chromatic_aberration`,
`high_contrast_hud`, `neural_denoise`, `mesh_shaders`, `spatial_audio`,
`audio_mode`, `master_volume`, `music_volume`, `haptic_intensity`,
`controller_deadzone`, `raw_mouse`, `invert_y`, `auto_aim`,
`mouse_sensitivity`, `rt_quality`, `metalfx_mode`, `metalfx_scale`,
`coreml_textures`, `subtitles`.

Console commands: `mq_info` dumps current state, `dumpcvars` lists every
registered cvar.

---

## 14. Deferred / honest scope-outs

| Item                                      | Status                              | Why                                                                                     |
| ----------------------------------------- | ----------------------------------- | --------------------------------------------------------------------------------------- |
| PostFX pipeline cache over 5 FCV variants | Wired                               | `GetPostFXPipeline(mask)` builds + caches a specialized variant per 5-bit settings mask; selected per-frame in the composite pass. Disabled stages are dead-code-eliminated instead of runtime-branched. |
| Trained Real-ESRGAN weights               | Load path ready                     | `.mlmodelc` is deterministic conv; trained weights need a training pipeline we don't run|
| macOS Game Mode assertions                | Info.plist category set             | Gates require runtime assertion + Game Center sign-in                                   |
| App Sandbox entitlements                  | Not configured                      | Distribution via Mac App Store would need a sandbox plist + access prompts              |
