# Quake Rusted Metal project status

[Play the game](README.md) · [Architecture](TECHNICAL.md) · [Validation record](STAGE_TEST_PLAN.md) · [Changes by release](CHANGELOG.md)

## What runs today

The app links a Rust engine to native macOS services. The original C
sources still help test the port. Metal is the only world renderer.
Normal play, a recorded demo and the benchmark share the renderer, but
they differ in how they feed and present frames.

```mermaid
flowchart TB
    Local["Local server and QuakeC"] --> Client["Rust client"]
    Peer["Remote server"] --> Client
    Demo["Recorded demo"] --> Client
    Client --> Frame["Screen update and Metal work"]
    Frame --> Window["Windowed or fullscreen presentation"]
    Frame --> Target["Offscreen benchmark target"]
    Client --> Mix["Mixer and optional spatial events"]
```

| Area | Current behavior | Evidence or limit |
| --- | --- | --- |
| Game logic | Rust owns the server, client, QuakeC interpreter, entity arena and render front end. | Two C files under `src/core` remain in the build. [Build inputs](build.sh) |
| Simulation | The hybrid path runs eligible work in parallel. QuakeC and order-sensitive updates remain serial. | The [simulation test](tests/verify_sim.sh) checks a fixed scenario with state hashes. |
| World | Metal traces the world and renders billboards against RT depth. Split acceleration structures are the default. | The [renderer](src/macos/vid_metal.cpp) also retains the unified option for comparisons. |
| UI | The compositor combines the indexed Quake HUD and console with the rendered scene. The SwiftUI overlay has a separate settings bridge. | [Startup and settings](TECHNICAL.md#settings-and-startup) |
| Loading | Successful sign-on and handled load errors release screen updates. | [Recovery tests](tests/verify_loading.py) cover transitions and a missing demo. The original reported hang has no confirmed single cause. |
| Audio | Core Audio handles the mixer. Eligible positional sounds can use PHASE. | [Playback tests](tests/verify_audio.py) exercise spatial playback, mute and a console override. |
| Networking | Rust network drivers use the native transport for UDP. | Local demo and simulation results do not establish live multiplayer interoperability. |

## Options and limits

| Feature | What to expect |
| --- | --- |
| Temporal MetalFX | The compositor uses the scaled texture when the temporal path runs. Restart after changing internal scale. |
| SVGF and denoising | `r_svgf` selects temporal or variance filtering. The spatial denoiser has its own setting. MPS blur is opt-in. |
| ReSTIR and half-resolution GI | Separate optional lighting paths. Both are off by default. The published FPS results do not establish a gain for either one. |
| Mesh shaders | Pipeline creation is disabled in the renderer because of a driver validation crash. |
| Core ML texture enlargement | The atlas upscaling call is disabled because of an MPSGraph crash. Model files and a saved switch do not activate it. |
| Frame interpolation | The optional encode path does not present generated frames. |
| Controller and OS integration | Gyro, adaptive triggers, haptics, Game Center and SharePlay require separate device or service checks. The app build alone cannot verify these. |

## How to interpret the tests

```mermaid
flowchart TB
    Change["Change under review"] --> Logic["Engine logic"]
    Change --> Graphics["Rendering or presentation"]
    Change --> Audio["Audio"]
    Logic --> Compare["Compare Rust and C"]
    Compare --> State["Compare serial and parallel state"]
    Graphics --> Load["Check sign-on and frames"]
    Load --> Rate["Time GPU completions"]
    Audio --> Sound["Check mixer samples"]
    Sound --> Spatial["Check PHASE events"]
```

The [M4 Max measurements](README.md#performance) report three trials per
profile and build. Offscreen runs measure rendering throughput. Windowed
runs include display pacing. Neither the highest one-second count nor a
collision microbenchmark predicts the frame rate in every level.

For a change affecting state or output, first reproduce it with the
[appropriate test](tests/README.md). For a performance claim, record the
commit, machine, settings, target and run distribution. Disable capture
and validation during timings.

## Development history

| Record | What it explains |
| --- | --- |
| [Migration plan](PLAN.md) | Why the Rust port began with small functions and differential tests |
| [Simulation design](PIVOT.md) | Why entity ownership matters for parallel updates |
| [Render front-end decision](RASTERIZER_FRONTEND_DECISION.md) | Why the project ported the remaining front-end routines with C comparisons |
| [Audit report](AUDIT_REPORT.md) and [behavior register](DEVIATIONS.md) | Findings at the audit snapshot, subsequent remedies and intentional differences |
| [Original review handoff](PR_BODY.md) | Scope and acceptance notes for the audit work |
| [Branch integration](STAGE_TEST_PLAN.md) | How the GPU and audit branches reached main, with the later runtime checks |
| [Earlier engineering journal](https://github.com/mstits/Quake-Rusted-Metal/blob/fc5f4e4/PROGRESS.md) | Historical measurements and development notes as originally recorded |
