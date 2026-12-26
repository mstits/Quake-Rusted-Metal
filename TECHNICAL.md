# Quake Rusted Metal architecture

[Build and play](README.md) · [Tests](tests/README.md) · [Behavior changes](DEVIATIONS.md) · [Console reference](#13-cvar-reference)

Start with the host loop if a game state is wrong. Start with the frame
pipeline if the state is correct but the screen is wrong. A successful
GPU completion alone cannot tell you whether the client completed sign-on.

| If you are investigating | Start here |
| --- | --- |
| Saved settings or resolution | [Startup](#settings-and-startup) and [launcher precedence](#10-launcher-and-configuration) |
| A stopped game or stuck plaque | [Host frame](#host-frame-and-simulation) and [loading](#loading-and-recovery) |
| Wrong textures or flickering geometry | [Frame lifetime](#metal-frame-pipeline) and [instance offsets](#why-the-indirection) |
| Lighting noise or soft edges | [Filtering](#5-ray-tracing-and-filtering) and [ReSTIR](#6-restir-direct-lighting) |
| Audio or controller issues | [Sound routing](#8-audio) and [input](#9-input) |
| A slow build or low FPS | [Build](#11-build-and-distribution) and [measurement](#performance-measurement) |

## Code and ownership

```mermaid
flowchart TB
    App["AppKit event loop in sys_macos.m"] --> API["C ABI and shared layouts"]
    API --> Core["Rust quakecore static library"]
    Core --> Server["Server, physics and QuakeC"]
    Core --> Client["Client, sound and view"]
    Core --> IO["Filesystem, commands and network drivers"]
    Client --> Metal["Metal renderer in vid_metal.cpp"]
    Client --> Sound["Core Audio and PHASE"]
    IO --> Net["Network.framework transport"]
```

[build.sh](build.sh) is the source of truth for the linked app. Rust
exports C ABI entry points with the `engine` feature. Shared headers and
generated bindings describe layouts on both sides. See
[quakecore/build.rs](rust/quakecore/build.rs) and
[the engine modules](rust/quakecore/src/lib.rs).

- `src/core/console.c` and `src/core/host.c` retain variadic entry points
  and the host recovery boundary. `src/macos/com_va.c` and
  `src/macos/pr_runerror.c` handle additional variadic calls.
- The remaining C sources under `src/core` are useful for reference.
  The differential harness compiles selected C routines alongside Rust
  for tests. The app links a single engine implementation.
- Rust owns the entity arena, parsers, QuakeC interpreter, client and
  render front end. Shared global state and raw pointers still cross the
  ABI. Release builds use `panic = "abort"`. Check the [audit](AUDIT_REPORT.md)
  and [deviation register](DEVIATIONS.md) for specific malformed-input cases.

## Settings and startup

```mermaid
flowchart TB
    Root["Resolve working directory and game pack"] --> Defaults["MQ_InitSettings"]
    Defaults --> File["Read id1/metal_quake.cfg"]
    File --> Init["Host_Init and video initialization"]
    Init --> Bench{"Benchmark mode?"}
    Bench -->|No| Swift["Read saved launcher preferences"]
    Bench -->|Yes| Apply["Apply engine settings"]
    Swift --> Apply
    Apply --> Scripts["Process queued startup commands"]
```

[sys_macos.m](src/macos/sys_macos.m) uses the working directory by default.
On a Finder launch without `-basedir`, if the pack is missing there,
the app checks two directories above the bundle. This supports
`build/Quake.app` in a checkout. An explicit `-basedir` sets the engine's
search base. Settings and cache paths still use the working directory.

[Metal_Renderer_Main.cpp](src/macos/Metal_Renderer_Main.cpp) initializes
medium RT quality, a scale of 2, spatial scaling mode, Core Audio and an
effects volume of 0.7. A saved game configuration can change those values.
The settings file contains numeric key/value pairs and accepts comment lines.

`VID_Init` allocates textures before the later launcher preference sync.
Changing `metalfx_scale` requires a restart. The renderer accepts 1 through
4 and uses 2 outside that range. It rounds the scaled height and derives
width from the output aspect ratio unless stretch is selected. A 4:3
target at scale 2 gives 640×480. Read the startup line beginning
`MetalFX: internal RT resolution` to verify the actual size.

## Host frame and simulation

```mermaid
sequenceDiagram
    participant OS as macOS
    participant H as Rust host
    participant S as Local server
    participant C as Client
    participant V as Video and sound
    OS->>H: Pump input and pass elapsed time
    H->>H: Filter frame, run commands and poll network
    opt Local game
        H->>S: Send input and advance server
        S->>S: Run clients, QuakeC and physics
        S-->>C: Send client messages
    end
    H->>C: Read server or demo messages
    H->>V: Update screen then sound
```

The [host](rust/quakecore/src/host.rs) handles local and remote games
differently. Local input reaches the server before its simulation step.
Remote play sends commands to the peer. Demo playback supplies recorded
messages. Dedicated servers skip the graphical client. The host cap
defaults to 0 on clients and 72 on dedicated servers.

[Server physics](rust/quakecore/src/sv_phys.rs) keeps order-sensitive
QuakeC and entity interactions on the main thread. With `sv_parallel 1`,
it selects safe entities for worker execution. Forced retouch uses the
serial path. `sv_parallel 2` adds a snapshot-based comparison against
serial execution. `tests/verify_sim.sh` separately compares state hashes
from two dedicated runs. Do not use self-check timings to estimate
gameplay performance.

### Client messages and network paths

[net_main.rs](rust/quakecore/src/net_main.rs) selects a driver through
the network table. Local games use [loopback](rust/quakecore/src/net_loop.rs).
Network games combine [datagram handling](rust/quakecore/src/net_dgrm.rs)
with the [native transport](src/macos/net_apple.cpp). A demo reads
recorded messages through [cl_demo.rs](rust/quakecore/src/cl_demo.rs).
These sources converge in the [client parser](rust/quakecore/src/cl_parse.rs).

```mermaid
flowchart TB
    Local["Local server"] --> Loop["Loopback driver"]
    Remote["Remote peer"] --> UDP["Network.framework and datagram driver"]
    Loop --> Live["Network message"]
    UDP --> Live
    Live --> Read["CL_GetMessage"]
    Demo["Demo file"] --> Read
    Read --> Parse["Parse server message and update client"]
```

A demo can reproduce client parsing and rendering without exercising
network transport. Test the transport separately when investigating a
connection issue.

## Loading and recovery

```mermaid
flowchart TB
    Request["Map change or reconnect"] --> Ready{"Connected and fully signed on?"}
    Ready -->|Yes| Plaque["Draw one loading frame"]
    Plaque --> Hold["Suspend regular screen updates"]
    Ready -->|No| Load["Process the load"]
    Hold --> Load
    Load -->|Sign-on complete| Clear["End loading and request redraw"]
    Load -->|Handled load failure| Clear
    Clear --> Draw["Draw game or console"]
```

[screen.rs](rust/quakecore/src/screen.rs) distinguishes the one-frame
`scr_drawloading` flag from `scr_disabled_for_loading`, which suppresses
subsequent updates. `SCR_EndLoadingPlaque` clears both. Successful sign-on
and handled failures must release the screen. Follow [cl_main.rs](rust/quakecore/src/cl_main.rs),
[cl_demo.rs](rust/quakecore/src/cl_demo.rs) and
[host_cmd.rs](rust/quakecore/src/host_cmd.rs) for the demo list, missing
demo, failed save and map paths. The [loading test](tests/README.md#loading-and-screenshots)
checks both a normal transition and a missing demo during reconnect.

## Metal frame pipeline

```mermaid
flowchart TB
    Slot["Wait for a free frame slot"] --> Target{"Output mode"}
    Target -->|Window| Window["Acquire drawable"]
    Target -->|Offscreen| Private["Select private target"]
    Window --> World["BuildRTXWorld and upload frame data"]
    Private --> World
    World --> Compute["Encode RT, filtering and billboards"]
    World --> Render["Encode composite and HUD"]
    Compute --> Queue["GPU executes compute before composite"]
    Render --> Queue
    Queue --> Done["Present if windowed and retire frame slot"]
```

[vid_metal.cpp](src/macos/vid_metal.cpp) uses three frames in flight.
The CPU acquires a slot before updating shared upload data. Compute and
render command buffers are enqueued in order, then encoded concurrently
with `dispatch_apply`. The render completion handler releases the slot.
Parallel CPU encoding still preserves GPU dependencies. The diagnostic
capture hook copies the composited drawable before presentation and
encodes the PNG after GPU completion.

## 1. Compositing: RT world + 2D overlay + billboard passes

The path tracer is the only world renderer; the software rasterizer is
gone (`vid_rtx 1` is the only path). The 8-bit `vid.buffer` (`indexTex`)
now holds **only the 2D overlay** — HUD, console, menu — drawn by the Rust
`draw`/`sbar`/`console`/`screen` modules. The world region of that buffer
is cleared to palette index **254**, the RT sentinel.

- [r_main.rs](rust/quakecore/src/r_main.rs) gathers the visible scene.
  [screen.rs](rust/quakecore/src/screen.rs) orchestrates the view and
  draws the HUD, console, menus and loading state over it.

- Particles and sprites render in **dedicated Metal billboard passes**
  (textured/colored quads) depth-tested against the path tracer's
  `_pRTDepthTexture`, so they occlude against world geometry correctly —
  no software Z-buffer is involved.
- The compositor fragment shader reads `indexTex`; index 254 samples
  `rtTex` (the path-traced output) instead of the palette LUT. Any other
  index goes through normal palette conversion, drawing the 2D overlay.

## 2. Ray tracing acceleration structures

```mermaid
flowchart TB
    Geometry["World and animated entities"] --> Split{"r_rt_split_blas"}
    Split -->|1| World["Cached world BLAS"]
    Split -->|1| Entities["Dynamic entity BLAS"]
    World --> Two["Two-instance IAS"]
    Entities --> Two
    Split -->|0| Whole["Whole-scene BLAS"]
    Whole --> One["Single-instance IAS"]
    Two --> Event["Signal shared event"]
    One --> Event
    Event --> Trace["Ray dispatch waits on GPU"]
```

A bottom-level acceleration structure (BLAS) indexes triangles. An
instance acceleration structure (IAS) references the BLAS objects.
The default split path caches the world per map. The unified path is
available for comparison. The GPU waits for the IAS build through a
shared event, so the CPU can continue encoding commands.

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

The renderer can refit an existing structure when the triangle count
is stable and the required BLAS exists. A map change, mode change or
topology change can require a rebuild. Compare the BuildRTX phases with
`r_gpuprofile 1` when diagnosing a slow transition.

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
flowchart TB
    Geometry["Vertices, indices and triangle metadata"] --> Encoder["MTLArgumentEncoder"]
    Lighting["Dynamic lights and emissive triangles"] --> Encoder
    Offsets["Instance offsets"] --> Encoder
    Encoder --> Slot["Argument buffer for this frame"]
    Slot --> Kernel["raytraceMain at buffer 5"]
    Scalars["Camera and scalar uniforms"] --> Kernel
```

`BuildPipeline` creates the encoder from `raytraceMain`. The compute
encoder declares the indirectly referenced resources with `useResource`.
The frame slot protects both the pointers and their upload buffers.

## 4. Post-processing pipeline

```mermaid
flowchart TB
    Scene["RT image or temporal output"] --> Color["Warp UVs and select base color"]
    UI["Indexed overlay and palette"] --> Color
    Color --> Grade["Bloom, sharpening, tone mapping and grading"]
    Grade --> Lens["Depth of field, vignette and optional SSAO"]
    Lens --> Effects["Screen blends, CRT and HUD effects"]
    Effects --> Out["Chromatic effects, contrast and EDR output"]
```

These are groups of operations in `fragmentMain`. The renderer selects
a pipeline using a five-bit mask for SSAO, CRT, Liquid Glass, chromatic
aberration and HUD contrast. `GetPostFXPipeline` looks up the mask,
compiles a specialized variant on a miss and falls back to the default
pipeline if necessary. This in-process lookup differs from the Metal
binary archive used across launches.

`BuildPipeline` opens `id1/quake_shader_cache.bin` or creates an empty
archive. The renderer retains the archive until `VID_Shutdown`. It
serializes to a temporary file beside the cache and renames the file
only after a successful write. This avoids overwriting a mapped archive.

## 5. Ray tracing and filtering

```mermaid
flowchart TB
    Main["Primary rays and direct lighting"] --> GI{"Half-resolution GI?"}
    GI -->|No| Inline["Inline diffuse lighting"]
    GI -->|Yes| Half["Trace smaller grid and reconstruct"]
    Inline --> Filter["Optional SVGF and spatial denoising"]
    Half --> Filter
    Filter --> History["Save filtered history if enabled"]
    History --> Billboard["Depth-tested particles and sprites"]
    Billboard --> Temporal{"Temporal scaler active?"}
    Temporal -->|Yes| Upscale["MetalFX temporal output"]
    Temporal -->|No| Source["RT texture"]
    Upscale --> Composite["Composite with overlay"]
    Source --> Composite
```

RT quality 1 skips the diffuse bounce. Levels 2 and 3 use one bounce,
and level 4 uses two. `r_rt_gi_halfres 1` moves the diffuse term into
a separate pass when its pipelines and textures exist. A normal buffer
and depth allow position and orientation reconstruction. A full-size
apply pass combines lighting before tone mapping. The reduction in ray
count applies only to the diffuse term.

`r_rt_tg` controls the main RT dispatch shape. Automatic mode derives the
width from `threadExecutionWidth`. A requested square must fit the
pipeline's maximum thread count. See the [comparison protocol](STAGE_TEST_PLAN.md).

### Scaling and interpolation

When temporal mode is active, MetalFX receives color, depth, motion and
jitter after the billboard passes. The compositor samples that output.
Otherwise it samples the RT texture directly. A spatial scaler creation
message alone does not establish that the active frame used it.
`r_frameinterp` can encode an intermediate image on supported systems.
The present path does not display that image or count it as a second frame.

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

### Spatial filtering and texture processing

`neural_denoise` gates spatial filtering. With it enabled,
[MQ_CoreML.m](src/macos/MQ_CoreML.m) checks `MQ_MPS_DENOISE=1` to
opt into MPS Gaussian blur. Otherwise the renderer uses the bilateral
à-trous shader with step widths 1 and 2. The variance texture can
modulate the filter. SVGF history is saved before billboard rendering.

The `coreml_textures` setting belongs to a separate atlas upscaler.
`kCoreMLTexturesSupported` is false in `vid_metal.cpp` after an MPSGraph
driver crash. Model loading code remains in `MQ_CoreML.m`. The current
atlas path skips the upscaler even if a saved preference requests it.
The mesh shader pipeline is also disabled independently by
`kMeshShadersSupported` following a driver validation crash.

## 6. ReSTIR direct lighting

`r_restir 1` enables sampling of emissive world triangles identified
from the texture atlas. This complements the existing dynamic lights.

```mermaid
flowchart TB
    New["Sample four emissive candidates"] --> Merge["Merge at current shading point"]
    Prev["Prior frame reservoirs"] --> Reproject["Reproject history and read two neighbors"]
    Reproject --> Merge
    Merge --> Final["Choose one light and normalize its weight"]
    Final --> Shadow["Trace a visibility ray"]
    Final --> Next["Store reservoir for next frame"]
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

## 7. Memory and resource lifetime

The platform allocates a 256 MiB engine heap before `Host_Init`.
[zone.rs](rust/quakecore/src/zone.rs) implements the engine allocation
interfaces. [pr_edict_arena.rs](rust/quakecore/src/pr_edict_arena.rs)
owns server entity storage. Do not retain map-owned pointers across
a level change. Check the active Rust modules and shared headers when
changing limits. Constants in retired software rasterizer sources do
not determine Metal buffer sizes.

Transient CPU writes use the frame slots described above. Map geometry,
lighting history, GPU pipelines and the shader archive have different
lifetimes. When tracking a stale image, distinguish a suppressed screen
update from old scene data or stale history.

## 8. Audio

```mermaid
flowchart TB
    Start["Load sound and choose a channel"] --> Eligible{"Eligible spatial sound?"}
    Eligible -->|No| Mix["Rust channel mixer"]
    Eligible -->|Yes| Try{"PHASE accepts?"}
    Try -->|Yes| Spatial["PHASE event and spatial listener"]
    Try -->|No| Mix
    Mix --> DMA["Quake DMA samples"]
    DMA --> Ring["Stereo ring buffer"]
    Ring --> Core["Core Audio callback"]
    Core --> Output["System audio output"]
    Spatial --> Output
```

[snd_dma.rs](rust/quakecore/src/snd_dma.rs) keeps player sounds,
unattenuated UI audio, stereo sounds and loops on the software mixer.
A sound from an entity other than the view entity can use PHASE if it
is mono, attenuated and non-looping. Both the PHASE audio mode and the
spatial switch must be enabled, and the engine must be healthy. A
successful handoff clears the mixer source to prevent double playback.
Channel replacement stops the corresponding spatial event.

[MQ_PHASE_Audio.m](src/macos/MQ_PHASE_Audio.m) updates the listener
and builds a BSP occluder from world geometry. The [Core Audio driver](src/macos/snd_coreaudio.cpp)
tracks consumed stereo frames separately from the proxy ring's indices.
It reports the DMA cursor as `(consumed_frames * 2) % sn.samples`.
Submission tracks the painted range so complete laps and wraparound
can be distinguished. The [native tests](tests/test_ringbuffer.cpp)
cover these cases.

`MQ_AUDIO_TRACE=1` prints diagnostic counts at shutdown. Nonzero mixer
frames and completed PHASE events are evidence of activity inside the
engine. Verify the selected output device and speaker volume separately.

## 9. Input

```mermaid
flowchart TB
    Events["AppKit events"] --> Focus{"Launcher handling input?"}
    Focus -->|Yes| Swift["SwiftUI controls"]
    Focus -->|No| Keys["Key events and mouse deltas"]
    Pad["GameController"] --> Buttons["Button to key mapping"]
    Buttons --> Keys
    Pad --> Axes["Stick and optional gyro input"]
    Keys --> Client["Rust keys and client movement"]
    Axes --> Client
```

[sys_macos.m](src/macos/sys_macos.m) handles Tab and Escape for the
launcher and translates modifier changes into key events. Mouse capture
depends on the active window and the game input destination. Benchmarks
skip normal mouse capture. [keys.rs](rust/quakecore/src/keys.rs) resolves
bindings, including shifted console characters. The [controller bridge](src/macos/in_gamecontroller.mm)
supplies stick motion and optional gyro deltas. See the
[button mapping](README.md#controls).

### Haptics

The Rust client calls the native controller bridge from three paths.
[cl_parse.rs](rust/quakecore/src/cl_parse.rs) passes the active weapon,
[view.rs](rust/quakecore/src/view.rs) passes the damage count and
[cl_tent.rs](rust/quakecore/src/cl_tent.rs) supplies explosion distance.
The bridge selects a weapon pattern or scales the impulse by severity
or distance. Check the controller capability and `haptic_intensity`
before diagnosing missing feedback.

## 10. Launcher and configuration

```mermaid
sequenceDiagram
    participant L as SwiftUI
    participant B as Settings bridge
    participant E as Engine
    participant Q as Command queue
    L->>B: Save or apply preferences
    B->>E: Update settings and mapped cvars
    L->>B: Request a map, save, demo or connection
    B->>Q: Queue console command
    Q->>E: Execute on the host thread
```

[MetalQuakeLauncher.swift](src/macos/MetalQuakeLauncher.swift) stores
preferences with `@AppStorage`. [MetalQuakeBridge.m](src/macos/MetalQuakeBridge.m)
reads saved keys and maps selected fields to engine settings. A launch
can read values from several places.

1. `metal_quake.cfg` supplies saved numeric settings before video setup.
2. Normal startup reads saved launcher preferences after `Host_Init`.
3. Quake startup scripts execute `config.cfg`. The bridge restores
   explicitly saved audio levels once before `autoexec.cfg` or, for mods
   skipping that file, during `stuffcmds`.
4. Later console or command-line volume overrides take priority.

`Host_WriteConfiguration` skips dedicated, `-timedemoexit` and `-mqbench`
shutdown paths. The native settings writer is separate and skips
`-mqbench`. Use temporary game directories when automating tests that
might otherwise write settings. The test scripts do this for audio,
loading and real-time benchmarking.

## 11. Build and distribution

```mermaid
flowchart TB
    Cargo["Cargo release with engine feature"] --> Lib["libquakecore.a"]
    C["C shims and native platform code"] --> Link["Link executable"]
    Swift["SwiftUI launcher object"] --> Link
    Lib --> Link
    Shader["Metal source files"] --> AIR["AIR objects and quake_rt.metallib"]
    AIR --> Bundle["build/Quake.app"]
    Link --> Bundle
    Bundle --> Sign["Code signing"]
```

Use [build.sh](build.sh) from the repository root. Rust uses release
optimization, fat LTO and a single codegen unit. Native compilation uses
the local CPU target. The build caches native objects under `build_obj/`.
`STRICT_BUILD=1` treats a Swift compile failure as fatal. The script
copies the executable and shader library into the app. Game data remains
external. The renderer also compiles embedded Metal source at runtime,
so a successful build does not exercise all pipeline creation paths.

### Build and diagnostic switches

| Variable | Where to use it | Effect |
| --- | --- | --- |
| `STRICT_BUILD=1` | Build | Stop on a Swift compiler failure |
| `MQ_SIGN_IDENTITY` | Build | Select the signing identity. The local default is ad hoc. |
| `MQ_AUDIO_TRACE=1` | Run | Print Core Audio and PHASE counters at shutdown |
| `MQ_CAPTURE_DIR` | Run | Save composited PNGs to an existing directory |
| `MQ_MPS_DENOISE=1` | Run | Try MPS Gaussian blur when spatial denoising is enabled |
| `MQ_BENCH_ARGS` | Classic timedemo script | Supply extra engine arguments for a comparison |

The build can continue after a signing warning. Verify the resulting
bundle with `codesign --verify --deep --strict build/Quake.app`.
For audio tracing and screenshot capture, unset the variable to turn
the hook off. Those hooks test for its presence.

## 12. Test coverage

See [tests/README.md](tests/README.md) for commands and
[STAGE_TEST_PLAN.md](STAGE_TEST_PLAN.md) for recorded results.

| Question | Check |
| --- | --- |
| Does the Rust implementation match reference behavior on tested inputs? | Release workspace tests in `rust/` |
| Do engine-only routines work? | `cargo test -p quakecore --features engine --lib` in `rust/` |
| Do settings, addresses and audio buffers behave correctly? | `tests/run.sh` |
| Do serial and parallel states agree in the scripted scenario? | `tests/verify_sim.sh` |
| Does drawing resume after sign-on and a failed demo? | `tests/verify_loading.py` |
| Does audio reach the mixer and spatial event paths? | `tests/verify_audio.py` |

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

These defaults apply before saved settings or console overrides. See the [startup sequence](#settings-and-startup) for precedence.

| Cvar                   | Default | Where                          | Effect                                                        |
| ---------------------- | ------- | ------------------------------ | ------------------------------------------------------------- |
| `vid_rtx`              | 1       | `vid_metal.cpp`                | Toggle path-tracing world                                     |
| `r_rt_gi_halfres` | 0 | `vid_metal.cpp` | Separate diffuse GI pass at half width and height. Requires RT quality ≥ 2 and both GI pipelines. |
| `r_rt_tg` | 0 | `vid_metal.cpp` | Square RT groups of 8, 16 or 32 threads per side. Invalid or oversized requests fall back to automatic sizing. |
| `r_svgf`               | 0       | `vid_metal.cpp`                | 0 off, 1 reprojection, 2 full variance-guided                 |
| `r_frameinterp`        | 0       | `vid_metal.cpp`                | Encode only, no extra presentation                                   |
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
| `showfps`              | 0       | `screen.rs`                     | Top-right FPS overlay (0.25s smoothed)                        |

### Simulation controls

| Cvar | Default | Effect |
| --- | --- | --- |
| `sv_parallel` | 1 | 0 serial, 1 hybrid, 2 hybrid with serial self-check |
| `sv_statehash` | 0 | 1 per-frame checksums, 2 adds entity dumps |
| `sv_simframes` | 0 | Stop after the requested number of hashed frames |
| `sv_simprof` | 0 | Periodic physics timings |
| `sv_debris` | 0 | Enable extra engine-managed debris |

Use `dumpcvars` to inspect registered cvars. Settings such as `rt_quality`,
`metalfx_scale`, `neural_denoise` and `spatial_audio` belong to
[MetalQuakeSettings](src/macos/Metal_Settings.h). Use the corresponding
settings interface or file for them.

## 14. Scope and limitations

The [status report](PROGRESS.md) tracks disabled and experimental
features. The reproducible tests cover local gameplay and selected
renderer, audio and simulation paths. They do not exercise every
controller, multiplayer session, entitlement or third-party mod.
